//! Make Setups from ProShop (`cam.setups.from_job.preview`, then `cam.setups.from_job`): the Work
//! Order's machining ops that have no setup yet, listed with a check box, the machine and the
//! stock each would start with; OK makes the checked ones in one step (George, 2026-12-24).
//!
//! Each starts as New Setup starts it ([`manufacture_window::job_setup_starts`]), so the two never
//! drift apart: the design's first setup takes ProShop's stock size when there is one sure size,
//! and every later one what the setup before it leaves. A machine is filled in only when it is
//! exactly the planned one, and can be changed in the list. When the job or the design changes
//! while the list is open it is read again, and OK never makes what the list didn't show.

use serde_json::{Value, json};
use solidcraft_engine::cmd::manufacture_output::JobContext;

use crate::manufacture_window::{self, SetupForm};
use crate::{SolveApp, tr, ui_kit};

/// The id this file starts.
pub(crate) const MAKE_SETUPS: &str = "cam.setups.from_job";
const PREVIEW: &str = "cam.setups.from_job.preview";

/// The list, while it is open.
#[derive(Clone, Debug)]
pub(crate) struct MakeSetups {
    /// The preview it shows.
    shown: Value,
    rows: Vec<Row>,
    /// The machines to pick from, `(id, name)`.
    machines: Vec<(String, String)>,
    /// What the part's first setup starts with; none when it has setups already.
    first: Option<SetupForm>,
    /// What a later setup starts with.
    next: SetupForm,
    /// The job and the design it was read from.
    job: JobContext,
    revision: u64,
    /// The first setup's stock in words, and what it was worked out from: it reads the part's size.
    first_stock: (Value, (String, String)),
    /// It changed while it was open.
    pub(crate) changed: bool,
}

/// What the person set in one row.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Row {
    pub(crate) make: bool,
    /// A machine's id, empty for none.
    pub(crate) machine: String,
}

/// Starts Make Setups when `id` is its command; false for any other id.
pub(crate) fn start(app: &mut SolveApp, id: &str) -> bool {
    if id != MAKE_SETUPS && id != PREVIEW {
        return false;
    }
    match read(app) {
        Ok(list) => app.manufacture_job.make = Some(list),
        Err(e) => app.set_status(e, true),
    }
    true
}

fn read(app: &mut SolveApp) -> Result<MakeSetups, String> {
    manufacture_window::in_shop_unit(app, |app| {
        let resources = manufacture_window::shop_defaults(app).map(|d| d.machine_resources).unwrap_or_default();
        let shown = app.run(PREVIEW, json!({ "machine_resources": resources }))?;
        let (first, next) = manufacture_window::job_setup_starts(app, &part_setups(&shown));
        let rows = shown["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| Row {
                // One that would miss an earlier op's cuts waits for the person to check it.
                make: r["hold"].is_null() && r["after"].is_null(),
                machine: r["machine"].as_str().unwrap_or_default().to_string(),
            })
            .collect();
        Ok(MakeSetups {
            shown,
            rows,
            machines: next.machines.clone(),
            first,
            next,
            job: app.session.cam_job.clone(),
            revision: app.session.doc_revision(),
            first_stock: Default::default(),
            changed: false,
        })
    })
}

/// The ids of the setups the part has already, in a preview.
fn part_setups(shown: &Value) -> Vec<&str> {
    shown["setups"].as_array().into_iter().flatten().filter_map(Value::as_str).collect()
}

impl MakeSetups {
    fn listed(&self) -> impl Iterator<Item = (&Value, &Row)> {
        self.shown["rows"].as_array().into_iter().flatten().zip(&self.rows)
    }

    /// The checked rows, as the command takes them.
    fn picks(&self) -> Vec<Value> {
        let checked = self.listed().filter(|(r, row)| row.make && r["hold"].is_null());
        checked.map(|(r, row)| json!({ "op": r["op"], "name": r["name"], "machine": row.machine })).collect()
    }

    /// The command's parameters, or why the setups can't be started.
    fn params(&self, app: &SolveApp) -> Result<Value, String> {
        let mut p = json!({ "setups": self.picks(), "next": manufacture_window::setup_params(&app.session.doc, &self.next)? });
        if let Some(first) = &self.first {
            p["first"] = manufacture_window::setup_params(&app.session.doc, first)?;
        }
        Ok(p)
    }
}

/// Reads the list again when the job or the design changed since it was read, keeping what was
/// set in the rows still there. True when it shows something else now.
fn read_again(app: &mut SolveApp, list: &mut MakeSetups) -> Result<bool, String> {
    if list.revision == app.session.doc_revision() && list.job == app.session.cam_job {
        return Ok(false);
    }
    let mut new = read(app)?;
    let other = new.shown != list.shown;
    for i in 0..new.rows.len() {
        let kept = list.listed().find(|(r, _)| **r == new.shown["rows"][i]).map(|(_, row)| row.clone());
        if let (Some(row), Some(kept)) = (new.rows.get_mut(i), kept) {
            *row = kept;
        }
    }
    new.changed = list.changed || other;
    *list = new;
    Ok(other)
}

/// Makes the checked setups, unless the list changed under the person: then it shows the new one.
pub(crate) fn make(app: &mut SolveApp, mut list: MakeSetups) {
    let made = manufacture_window::in_shop_unit(app, |app| {
        if read_again(app, &mut list)? {
            return Ok(None);
        }
        let params = list.params(app)?;
        app.run(MAKE_SETUPS, params).map(Some)
    });
    match made {
        Ok(None) => app.manufacture_job.make = Some(list),
        Ok(Some(v)) => {
            app.manufacture_job.make = None;
            manufacture_window::open(app);
            let count = v["setups"].as_array().map_or(0, Vec::len);
            app.set_status(tr!("manufacture.job.setups_made", count = &count.to_string()).to_string(), false);
        }
        Err(e) => {
            app.manufacture_job.make = None;
            app.set_status(manufacture_window::shop_error(&e).to_string(), true);
        }
    }
}

/// Why a row can't be checked, or what to know before it is.
fn row_note(r: &Value) -> Option<String> {
    let setup = r["hold_setup"].as_str().unwrap_or_default();
    match r["hold"].as_str() {
        Some("lettered") => Some(tr!("manufacture.job.setup_lettered").to_string()),
        Some("before") => Some(tr!("manufacture.job.setup_before", setup = setup).to_string()),
        Some(_) => Some(tr!("manufacture.job.setup_unnamed", setup = setup).to_string()),
        None => r["after"].as_str().map(|op| tr!("manufacture.job.setup_after", op = op).to_string()),
    }
}

/// Why the machine is the one shown.
fn machine_note(r: &Value) -> String {
    let Some(planned) = r["resource"].as_str() else { return tr!("manufacture.job.machine_not_planned").to_string() };
    let same: Vec<&str> = r["same_machines"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if !same.is_empty() {
        return tr!("manufacture.job.machine_several", planned = planned, machines = &same.join(", ")).to_string();
    }
    match r["machine"].as_str() {
        Some(_) => tr!("manufacture.job.machine_planned", planned = planned).to_string(),
        None => tr!("manufacture.job.machine_no_match", planned = planned).to_string(),
    }
}

/// The stock each checked row starts with, and its hover; blank for a row that isn't checked.
/// `first` is what the design's first setup is sent with; its words are kept until that changes.
fn stocks(app: &SolveApp, list: &mut MakeSetups, first: Option<&Value>) -> Vec<(String, String)> {
    if let (Some(form), Some(params)) = (&list.first, first) {
        let from = json!([app.session.doc_revision(), form.stock.proshop.key(), params]);
        if list.first_stock.0 != from {
            list.first_stock = (from, manufacture_window::start_stock_words(app, form, params));
        }
    }
    let list = &*list;
    let mut before: Option<String> = list.first.is_none().then(|| {
        let last = part_setups(&list.shown).last().and_then(|id| app.session.doc.manufacture.setups.iter().find(|s| s.id == **id));
        last.map(|s| s.op_number.map_or_else(|| s.name.clone(), |n| tr!("ui.cam.setup_op", n = &n.to_string()).to_string())).unwrap_or_default()
    });
    list.listed()
        .map(|(r, row)| {
            if !row.make || !r["hold"].is_null() {
                return Default::default();
            }
            let this = tr!("ui.cam.setup_op", n = r["number"].as_str().unwrap_or_default()).to_string();
            let words = match &before {
                Some(op) => (tr!("manufacture.job.stock_left_by", op = op).to_string(), String::new()),
                None => list.first_stock.1.clone(),
            };
            before = Some(this);
            words
        })
        .collect()
}

/// Draws the list, while it is open.
pub(crate) fn show(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(mut list) = app.manufacture_job.make.take() else { return };
    let ready = manufacture_window::in_shop_unit(app, |app| {
        let other = read_again(app, &mut list)?;
        if let Some(first) = &mut list.first {
            manufacture_window::settle_start(app, ctx, first);
        }
        manufacture_window::settle_start(app, ctx, &mut list.next);
        let params = list.params(app)?;
        Ok::<_, String>((other, stocks(app, &mut list, params.get("first"))))
    });
    // Nothing left to make: the job or the setups changed so that every op has its setup.
    let (other, stocks, error) = match ready {
        Ok((other, stocks)) => (other, stocks, None),
        Err(e) if app.session.cam_job != list.job || app.session.doc_revision() != list.revision => {
            app.set_status(manufacture_window::shop_error(&e).to_string(), true);
            return;
        }
        Err(e) => (false, Vec::new(), Some(e)),
    };
    // A press in the very frame that brings a new list was meant for the old one.
    let ok = !other && error.is_none() && !list.picks().is_empty();
    let MakeSetups { shown, rows, machines, changed, .. } = &mut list;
    let names: Vec<&str> = machines.iter().map(|(_, name)| name.as_str()).chain([tr!("ui.cam.machine_none")]).collect();
    let (closed, action) = ui_kit::Window::new(egui::Id::unique("sc_cam_make_setups"), "cam_setup", tr!("cmd.cam.setups.from_job"))
        .cards(3.0)
        .actions(tr!("manufacture.job.make_setups"), tr!("ui.cancel"), None)
        .show(ctx, ok, |ui| {
            if *changed {
                ui_kit::status_line(ui, tr!("manufacture.job.setups_changed"), ui_kit::StatusTone::Warning);
            }
            let columns = [
                ui_kit::Column::new(tr!("manufacture.job.col_op"), 0.9),
                ui_kit::Column::new(tr!("manufacture.job.col_what"), 1.4).flex(),
                ui_kit::Column::new(tr!("ui.cam.machine"), 1.4).flex(),
                ui_kit::Column::new(tr!("ui.cam.section_stock"), 1.6).flex(),
            ];
            ui_kit::table_fitted(ui, "cam_make_setups", &columns, "", |ui, table| {
                table.headers(ui, |_, _| false);
                let blank = (String::new(), String::new());
                for (i, (r, row)) in shown["rows"].as_array().into_iter().flatten().zip(rows.iter_mut()).enumerate() {
                    let number = r["number"].as_str().unwrap_or_default();
                    let held = !r["hold"].is_null();
                    let note = row_note(r);
                    let name = r["name"].as_str().map(|n| tr!("manufacture.job.setup_named", name = n).to_string());
                    let tip = [name, note.clone()].into_iter().flatten().collect::<Vec<_>>().join("\n");
                    table.row(ui, number, false, |line| {
                        line.cell(|ui| {
                            let label = number;
                            let mut off = false;
                            let make = if held { &mut off } else { &mut row.make };
                            ui.add_enabled_ui(!held, |ui| ui_kit::checkbox(ui, label, make))
                                .inner
                                .on_hover_text(tip.as_str())
                                .on_disabled_hover_text(tip.as_str())
                        });
                        line.cell(|ui| {
                            let what = r["description"].as_str().unwrap_or_default();
                            ui_kit::text(ui, what, ui_kit::Text::Cell).on_hover_text(if what.is_empty() { tip.as_str() } else { what });
                        });
                        line.cell(|ui| {
                            if held {
                                let why = note.as_deref().unwrap_or_default();
                                ui_kit::text(ui, tr!("manufacture.job.setup_by_hand"), ui_kit::Text::Cell).on_hover_text(why);
                                return;
                            }
                            let mut pick = machines.iter().position(|(id, _)| *id == row.machine).unwrap_or(machines.len());
                            ui_kit::dropdown(ui, &format!("cam_make_setups_machine_{i}"), &mut pick, &names).on_hover_text(machine_note(r));
                            row.machine = machines.get(pick).map(|(id, _)| id.clone()).unwrap_or_default();
                        });
                        line.cell(|ui| {
                            let (words, more) = stocks.get(i).unwrap_or(&blank);
                            let shown = ui_kit::text(ui, words, ui_kit::Text::Cell);
                            if !words.is_empty() {
                                shown.on_hover_text(if more.is_empty() { words } else { more });
                            }
                        });
                    });
                }
            });
            match &error {
                Some(e) => ui_kit::status_line(ui, manufacture_window::shop_error(e), ui_kit::StatusTone::Error),
                None => ui_kit::status_line(ui, tr!("manufacture.job.setups_which_way_up"), ui_kit::StatusTone::Dim),
            };
        });
    match action {
        ui_kit::Action::Ok if ok => make(app, list),
        ui_kit::Action::Cancel => {}
        ui_kit::Action::None if closed => {}
        _ => app.manufacture_job.make = Some(list),
    }
}

#[cfg(test)]
#[path = "manufacture_job_setups_tests.rs"]
mod tests;
