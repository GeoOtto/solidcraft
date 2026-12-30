//! The shop-job commands in the Manufacture workspace: Open Work Order (`cam.job.work_order`), File >
//! Open Job... (`cam.job.find_part`) and Name Setups (`cam.setups.name.preview`, then
//! `cam.setups.name`). The commands decide; this file asks, shows and opens.
//!
//! - Open Work Order opens the job's own link in the browser, only on a press; for a job that came
//!   without one, or a design opened by hand, the page of the shop's system (its address is in
//!   Preferences) that finds the part's Active Work Order. Its hover names the host first, so a wrong
//!   link is seen before it opens.
//! - Open Job asks for a part number, finds the part's folder in the jobs folder (kept in
//!   Preferences), opens its newest design (or else its newest model), says which file it opened and
//!   when it was changed, and sets the job to that part with its `G-Code` folder.
//! - Name Setups shows each setup's name now and the one it would take, with the ones it leaves
//!   alone and why; only OK renames.
//!
//! - Make Setups from ProShop is in [`crate::manufacture_job_setups`].
//!
//! [`job_line`] is the job's line for the head of the setup tree.

use std::sync::mpsc::Receiver;

use serde_json::{Value, json};

use crate::{SolveApp, tr, ui_kit};

/// The ids this file starts.
pub(crate) const WORK_ORDER: &str = "cam.job.work_order";
pub(crate) const OPEN_JOB: &str = "cam.job.find_part";
pub(crate) const NAME_SETUPS: &str = "cam.setups.name";

/// What the job screens hold between frames.
#[derive(Default)]
pub(crate) struct State {
    /// A link to open in the browser on the next frame (the press happened where there was no
    /// window context).
    pub(crate) open_link: Option<String>,
    /// The Open Job card, while it is open.
    pub(crate) open_job: Option<OpenJob>,
    /// The Name Setups card, while it is open: the preview it shows.
    pub(crate) names: Option<Value>,
    /// The Make Setups list, while it is open.
    pub(crate) make: Option<crate::manufacture_job_setups::MakeSetups>,
    /// A design being opened for a part, and the job to set once it is in.
    pending: Option<(Receiver<Value>, Value)>,
    /// The part being looked for beside the window, and where its answer comes.
    search: Option<(String, Receiver<Result<Value, String>>)>,
}

/// The Open Job card.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct OpenJob {
    pub(crate) part: String,
    /// The last answer of `cam.job.find_part` that needs the person (several folders, none).
    pub(crate) answer: Option<Value>,
    pub(crate) error: Option<String>,
}

/// Starts `id` when it is one of the job commands; false for any other id.
pub(crate) fn start(app: &mut SolveApp, id: &str) -> bool {
    match id {
        WORK_ORDER => {
            let params = json!({ "site": app.preferences.cam_shop_site.trim(), "customers_folder": customers(app) });
            match app.run(WORK_ORDER, params) {
                Ok(v) => app.manufacture_job.open_link = v["url"].as_str().map(str::to_string),
                Err(e) => app.set_status(e, true),
            }
            true
        }
        OPEN_JOB => {
            app.manufacture_job.search = None;
            app.manufacture_job.open_job = Some(OpenJob { part: app.session.cam_job.part_number.clone().unwrap_or_default(), ..OpenJob::default() });
            true
        }
        NAME_SETUPS | "cam.setups.name.preview" => {
            let params = json!({ "customers_folder": customers(app) });
            match app.run("cam.setups.name.preview", params) {
                Ok(v) => app.manufacture_job.names = Some(v),
                Err(e) => app.set_status(e, true),
            }
            true
        }
        _ => crate::manufacture_job_setups::start(app, id),
    }
}

/// The folder with a folder for each customer, from Preferences; empty: the shop's usual one.
fn customers(app: &SolveApp) -> String {
    app.preferences.cam_customers_folder.trim().to_string()
}

/// "changed today", "changed 3 days ago": when a file was last changed, without a time zone.
pub(crate) fn changed_words(modified: u64, now: u64) -> String {
    let days = now.saturating_sub(modified) / 86_400;
    match days {
        0 => tr!("manufacture.job.changed_today").to_string(),
        1 => tr!("manufacture.job.changed_yesterday").to_string(),
        n => tr!("manufacture.job.changed_days", days = &n.to_string()).to_string(),
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// What to open from a `cam.job.find_part` answer with one folder: the design, else the newest
/// model; and the words that say which file it is.
pub(crate) fn file_to_open(answer: &Value, now: u64) -> Option<(String, String)> {
    let (file, design) = match answer.get("design").filter(|d| !d.is_null()) {
        Some(d) => (d, true),
        None => (answer.get("models")?.as_array()?.first()?, false),
    };
    let path = file["path"].as_str()?.to_string();
    let name = file["file"].as_str().unwrap_or_default();
    let when = changed_words(file["modified"].as_u64().unwrap_or(0), now);
    let words = if design {
        tr!("manufacture.job.opened_design", file = name, when = &when).to_string()
    } else {
        tr!("manufacture.job.opened_model", file = name, when = &when).to_string()
    };
    Some((path, words))
}

/// The job to set for a part opened by number: the part, and its `G-Code` folder when it has one.
pub(crate) fn job_for(part: &str, answer: &Value) -> Value {
    let mut job = json!({ "part": part.trim() });
    if let Some(folder) = answer["sheet_folder"].as_str() {
        job["sheet_folder"] = json!(folder);
    }
    job
}

/// Looks for the part, under `customer` when the person picked one of several. It looks beside the
/// window, so a slow or missing drive never holds the window up; [`found`] takes the answer.
fn find(app: &mut SolveApp, part: &str, customer: Option<&str>) {
    let mut params = json!({ "part": part, "jobs_folder": app.preferences.cam_jobs_folder });
    if let Some(c) = customer {
        params["customer"] = json!(c);
    }
    if let Some(card) = &mut app.manufacture_job.open_job {
        card.error = None;
        card.answer = None;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (tx, rx) = std::sync::mpsc::channel();
        let given = params.clone();
        // The command reads folders only, nothing of the design, so an empty session runs it.
        let spawned = std::thread::Builder::new().name("find job".into()).spawn(move || {
            let mut session = solidcraft_engine::Session::default();
            let _ = tx.send(session.execute(OPEN_JOB, &given).map_err(|e| e.to_string()));
        });
        if spawned.is_ok() {
            app.manufacture_job.search = Some((part.to_string(), rx));
            return;
        }
    }
    let answer = app.run(OPEN_JOB, params);
    found(app, part, answer);
}

/// Takes the running search's answer when it has come.
fn poll_search(app: &mut SolveApp) {
    let Some((part, rx)) = app.manufacture_job.search.take() else { return };
    match rx.try_recv() {
        Ok(answer) => found(app, &part, answer),
        Err(std::sync::mpsc::TryRecvError::Empty) => app.manufacture_job.search = Some((part, rx)),
        Err(std::sync::mpsc::TryRecvError::Disconnected) => found(app, &part, Err(tr!("manufacture.job.search_failed").to_string())),
    }
}

/// What the search answered: opens the one folder's file, or shows on the card what the person
/// must settle.
fn found(app: &mut SolveApp, part: &str, answer: Result<Value, String>) {
    let mut card = app.manufacture_job.open_job.clone().unwrap_or_default();
    match answer {
        Ok(v) if v["found"] == "one" => match file_to_open(&v, now_secs()) {
            Some((path, words)) => {
                let job = job_for(part, &v);
                let rx = app.open_path_answered(&path);
                app.manufacture_job.pending = Some((rx, job));
                app.set_status(words, false);
                app.manufacture_job.open_job = None;
                return;
            }
            None => {
                card.error = Some(tr!("manufacture.job.nothing_to_open", folder = v["folders"][0]["folder"].as_str().unwrap_or(part)).to_string())
            }
        },
        Ok(v) => card.answer = Some(v),
        Err(e) => card.error = Some(e),
    }
    app.manufacture_job.open_job = Some(card);
}

/// Closes the Open Job card; a search still running is let go and opens nothing.
fn close_open_job(app: &mut SolveApp) {
    app.manufacture_job.open_job = None;
    app.manufacture_job.search = None;
}

/// Sets the job once the design opened for it is in (on the window's design then).
fn settle(app: &mut SolveApp) {
    let Some((rx, job)) = app.manufacture_job.pending.take() else { return };
    match rx.try_recv() {
        Ok(answer) if answer["ok"] == true => {
            if let Err(e) = app.run("cam.job.set", job) {
                app.set_status(e, true);
            }
        }
        Ok(_) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
        Err(std::sync::mpsc::TryRecvError::Empty) => app.manufacture_job.pending = Some((rx, job)),
    }
}

/// Draws whichever job card is open, opens a pressed link, and sets a job whose design came in.
pub(crate) fn show(app: &mut SolveApp, ctx: &egui::Context) {
    if let Some(url) = app.manufacture_job.open_link.take() {
        crate::links::open(ctx, &url);
    }
    if app.manufacture_job.pending.is_some() {
        settle(app);
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    if app.manufacture_job.search.is_some() {
        poll_search(app);
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    open_job_card(app, ctx);
    names_card(app, ctx);
    crate::manufacture_job_setups::show(app, ctx);
}

fn open_job_card(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(mut card) = app.manufacture_job.open_job.clone() else { return };
    let mut folder = app.preferences.cam_jobs_folder.clone();
    let mut browse = false;
    let mut pick: Option<String> = None;
    let searching = app.manufacture_job.search.is_some();
    let title = tr!("manufacture.job.open_title");
    let (closed, action) = ui_kit::Window::new(egui::Id::unique("sc_cam_open_job"), "open", title)
        .label_icons(crate::manufacture_label_icons::for_label)
        .actions(tr!("manufacture.job.find"), tr!("ui.cancel"), None)
        .fields()
        .show(ctx, !searching && !card.part.trim().is_empty() && !folder.trim().is_empty(), |ui| {
            ui_kit::text_row(ui, tr!("manufacture.job.part"), &mut card.part, tr!("manufacture.job.part_hint"));
            ui_kit::text_row(ui, tr!("manufacture.job.jobs_folder"), &mut folder, tr!("manufacture.job.jobs_folder_hint"));
            if app.services.pick_folder.is_some() && ui_kit::button(ui, tr!("manufacture.job.browse"), ui_kit::Button::Small).clicked() {
                browse = true;
            }
            if searching {
                ui_kit::status_line(ui, tr!("manufacture.job.searching"), ui_kit::StatusTone::Dim);
            }
            if let Some(e) = &card.error {
                ui_kit::status_line(ui, e, ui_kit::StatusTone::Error);
            }
            let Some(answer) = &card.answer else { return };
            if answer["found"] == "none" {
                ui_kit::status_line(ui, &tr!("manufacture.job.none", part = card.part.trim()), ui_kit::StatusTone::Warning);
            } else {
                ui_kit::status_line(ui, tr!("manufacture.job.several"), ui_kit::StatusTone::Warning);
                for f in answer["folders"].as_array().into_iter().flatten() {
                    let label = format!("{} / {}", f["customer"].as_str().unwrap_or_default(), f["folder"].as_str().unwrap_or_default());
                    if ui_kit::button(ui, label, ui_kit::Button::Small).on_hover_text(f["path"].as_str().unwrap_or_default()).clicked() {
                        pick = f["customer"].as_str().map(str::to_string);
                    }
                }
            }
            for w in answer["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                ui_kit::status_line(ui, w, ui_kit::StatusTone::Dim);
            }
        });
    if folder != app.preferences.cam_jobs_folder {
        app.preferences.cam_jobs_folder = folder;
    }
    app.manufacture_job.open_job = Some(card.clone());
    if browse {
        let current = app.preferences.cam_jobs_folder.clone();
        app.pick_folder(&current, |app, path| {
            if let Some(p) = path {
                app.preferences.cam_jobs_folder = p;
            }
        });
    }
    if let Some(customer) = pick {
        find(app, &card.part, Some(&customer));
        return;
    }
    match action {
        ui_kit::Action::Ok => find(app, &card.part, None),
        ui_kit::Action::Cancel => close_open_job(app),
        ui_kit::Action::None if closed => close_open_job(app),
        _ => {}
    }
}

fn names_card(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(shown) = app.manufacture_job.names.clone() else { return };
    let renames: Vec<Value> = shown["renames"].as_array().cloned().unwrap_or_default();
    let (closed, action) = ui_kit::Window::new(egui::Id::unique("sc_cam_name_setups"), "rename", tr!("cmd.cam.setups.name"))
        .label_icons(crate::manufacture_label_icons::for_label)
        .actions(tr!("manufacture.job.rename"), tr!("ui.cancel"), None)
        .show(ctx, !renames.is_empty(), |ui| {
            if renames.is_empty() {
                ui_kit::status_line(ui, tr!("manufacture.job.nothing_to_rename"), ui_kit::StatusTone::Dim);
            }
            for r in &renames {
                let line =
                    tr!("manufacture.job.rename_line", from = r["from"].as_str().unwrap_or_default(), to = r["to"].as_str().unwrap_or_default());
                ui_kit::text(ui, &line, ui_kit::Text::Report("rename", false));
            }
            for l in shown["left_alone"].as_array().into_iter().flatten() {
                let line =
                    tr!("manufacture.job.left_alone", name = l["name"].as_str().unwrap_or_default(), why = l["why"].as_str().unwrap_or_default());
                ui_kit::status_line(ui, &line, ui_kit::StatusTone::Dim);
            }
        });
    match action {
        ui_kit::Action::Ok => {
            app.manufacture_job.names = None;
            let params = json!({ "renames": renames, "customers_folder": customers(app) });
            match app.run(NAME_SETUPS, params) {
                Ok(v) => {
                    let count = v["renames"].as_array().map_or(0, Vec::len);
                    app.set_status(tr!("manufacture.job.renamed", count = &count.to_string()).to_string(), false);
                }
                Err(e) => app.set_status(e, true),
            }
        }
        ui_kit::Action::Cancel => app.manufacture_job.names = None,
        ui_kit::Action::None if closed => app.manufacture_job.names = None,
        _ => {}
    }
}

/// The job's line for the head of the setup tree: what the design is being programmed for, and an
/// Open Work Order button (its hover names the host it opens).
/// Under it, in red, what the job file left out or doubted, also when the job has no title.
/// Draws nothing for a design opened without a job.
pub fn job_line(app: &mut SolveApp, ui: &mut egui::Ui) {
    if let Some(title) = app.session.cam_job.title() {
        title_line(app, ui, &title);
    }
    // What the job file left out, or a file that may be out of date: in red, under the job.
    for note in &app.session.cam_job.notes {
        ui_kit::status_line(ui, note, ui_kit::StatusTone::Error);
    }
}

/// The job's title and its Open Work Order button.
fn title_line(app: &mut SolveApp, ui: &mut egui::Ui, title: &str) {
    use solidcraft_cam_sheet::job::host_of;
    let job = &app.session.cam_job;
    let placed = job.sheet_folder.is_some() || app.session.path.is_some();
    let site = placed.then(|| host_of(app.preferences.cam_shop_site.trim())).flatten();
    let host = job.link_host().or(site).map(str::to_string);
    ui.horizontal(|ui| {
        ui_kit::status_line(ui, title, ui_kit::StatusTone::Dim);
        let hover = match &host {
            Some(h) => tr!("manufacture.job.work_order_hover", host = h).to_string(),
            None => tr!("manufacture.job.no_link").to_string(),
        };
        let button = ui_kit::button(ui, tr!("cmd.cam.job.work_order"), ui_kit::Button::Enabled(host.is_some()))
            .on_hover_text(hover.clone())
            .on_disabled_hover_text(hover);
        if button.clicked() {
            start(app, WORK_ORDER);
        }
    });
}

#[cfg(test)]
#[path = "manufacture_job_tests.rs"]
mod tests;
