//! File > Open Fusion Export... (`cam.job.open`): a job exported from another CAM program becomes a
//! new, unsaved design with its model, setups and toolpaths. The person picks the export's folder,
//! or the app is started with it (`--cam-job <folder>`, the export button's own way in). The design
//! is read beside the window by the file loader; this file asks, then shows what came in: the
//! toolpaths that can be edited, the locked ones, and what was left out and why.

use std::sync::mpsc::{Receiver, TryRecvError};

use serde_json::{Value, json};

use crate::file_load::{Kind, Request};
use crate::{SolveApp, tr, ui_kit};

pub(crate) const OPEN_EXPORT: &str = "cam.job.open";

/// What the export screens hold between frames.
#[derive(Default)]
pub(crate) struct State {
    /// The export being opened: its answer comes here.
    pending: Option<Receiver<Value>>,
    /// The card, while it is open.
    pub(crate) card: Option<Card>,
}

/// The card shown once an export was opened, or could not be.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Card {
    Opened { name: String, editable: Vec<String>, locked: Vec<String>, left_out: Vec<String>, notes: Vec<String> },
    Failed(String),
}

/// Starts the command when it is ours; false for any other id.
pub(crate) fn start(app: &mut SolveApp, id: &str) -> bool {
    if id != OPEN_EXPORT {
        return false;
    }
    let current = first_folder(app);
    app.pick_folder(&current, |app, path| {
        if let Some(path) = path {
            app.open_cam_export(&path);
        }
    });
    true
}

/// Where the folder picker starts: the job's part folder, else the jobs folder.
fn first_folder(app: &SolveApp) -> String {
    let designs = app.session.cam_job.design_save().map(|(cam_data, _)| cam_data);
    designs.filter(|p| std::path::Path::new(p).is_dir()).unwrap_or_else(|| app.preferences.cam_jobs_folder.clone())
}

impl SolveApp {
    /// Opens the exported job in the folder at `path` as a new design, and says what came in.
    pub fn open_cam_export(&mut self, path: &str) {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut request = Request::new(path, Kind::Open);
        request.cam_job = true;
        request.reply = Some(tx);
        self.manufacture_export.card = None;
        self.manufacture_export.pending = Some(rx);
        if let Err(e) = crate::file_load::begin_request(self, request) {
            self.manufacture_export.pending = None;
            self.manufacture_export.card = Some(failed(&e));
        }
    }
}

/// The card for an export that didn't open, saying why in shop words.
fn failed(error: &str) -> Card {
    Card::Failed(crate::manufacture_window::shop_error(error).to_string())
}

fn texts(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
}

/// The card for an opened export's reply. The lines about what was left out are shown once.
fn opened_card(result: &Value) -> Card {
    let job = &result["job"];
    let left_out = texts(&job["left_out"]);
    let mut notes = texts(&job["notes"]);
    notes.retain(|n| !left_out.contains(n));
    notes.extend(texts(&result["warnings"]));
    Card::Opened {
        name: result["name"].as_str().unwrap_or_default().to_string(),
        editable: texts(&job["editable"]),
        locked: texts(&job["locked"]),
        left_out,
        notes,
    }
}

/// Takes the answer once the design is in the window: sets the part it is for, when the export lies
/// in that part's folder and the app was not started for a job, and shows the card.
fn settle(app: &mut SolveApp) {
    let Some(rx) = app.manufacture_export.pending.take() else { return };
    let answer = match rx.try_recv() {
        Ok(answer) => answer,
        Err(TryRecvError::Empty) => {
            app.manufacture_export.pending = Some(rx);
            return;
        }
        // Dropped unanswered: the load was let go.
        Err(TryRecvError::Disconnected) => return,
    };
    if answer["ok"] != true {
        app.manufacture_export.card = Some(failed(answer["error"].as_str().unwrap_or_default()));
        return;
    }
    let result = &answer["result"];
    if app.session.cam_job.is_empty()
        && let Some(part) = result["part"].as_str()
    {
        let mut job = json!({ "part": part });
        if let Some(folder) = result["sheet_folder"].as_str() {
            job["sheet_folder"] = json!(folder);
        }
        if let Err(e) = app.run("cam.job.set", job) {
            app.set_status(e, true);
        }
    }
    app.ui.tab = crate::manufacture_window::TAB.into();
    app.manufacture_export.card = Some(opened_card(result));
}

/// Takes an export's answer when it has come, and draws the card.
pub(crate) fn show(app: &mut SolveApp, ctx: &egui::Context) {
    if app.manufacture_export.pending.is_some() {
        settle(app);
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    let Some(card) = &app.manufacture_export.card else { return };
    let (title, id) = match card {
        Card::Opened { .. } => (tr!("manufacture.export.title"), "sc_cam_export"),
        Card::Failed(_) => (tr!("manufacture.export.failed"), "sc_cam_export_failed"),
    };
    let (closed, action) = ui_kit::Window::new(egui::Id::unique(id), "import", title)
        .label_icons(crate::manufacture_label_icons::for_label)
        .actions(tr!("manufacture.export.ok"), "", None)
        .show(ctx, true, |ui| match card {
            Card::Failed(why) => {
                ui_kit::status_line(ui, why, ui_kit::StatusTone::Error);
            }
            Card::Opened { name, editable, locked, left_out, notes } => {
                ui_kit::status_line(ui, name, ui_kit::StatusTone::Dim);
                list(ui, "editable", tr!("manufacture.export.editable"), "", editable, false, ui_kit::StatusTone::Dim);
                list(ui, "locked", tr!("manufacture.export.locked"), tr!("manufacture.export.locked_hint"), locked, false, ui_kit::StatusTone::Dim);
                list(ui, "left_out", tr!("manufacture.export.left_out"), "", left_out, true, ui_kit::StatusTone::Error);
                list(ui, "notes", tr!("manufacture.export.notes"), "", notes, false, ui_kit::StatusTone::Dim);
            }
        });
    if closed || action != ui_kit::Action::None {
        app.manufacture_export.card = None;
    }
}

/// One folding list with its count; nothing for an empty one.
fn list(ui: &mut egui::Ui, id: &str, title: &str, hint: &str, lines: &[String], open: bool, tone: ui_kit::StatusTone) {
    if lines.is_empty() {
        return;
    }
    ui_kit::section_count(ui, ("sc_cam_export", id), title, open, Some(lines.len()), |ui| {
        if !hint.is_empty() {
            ui_kit::status_line(ui, hint, ui_kit::StatusTone::Dim);
        }
        for line in lines {
            ui_kit::status_line(ui, line, tone);
        }
    });
}

#[cfg(test)]
#[path = "manufacture_export_tests.rs"]
mod tests;
