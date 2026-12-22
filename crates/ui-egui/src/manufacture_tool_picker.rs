//! "Add from library": the job's tool list is filled from a machine's shared tool library
//! (`cam.tools.library`), each tool given the pocket number it takes in this job, before any
//! operation is made (George, 2026-12-07: like the setup sheet's tool list).
//!
//! Only reads the library; the job's list changes through `cam.tools.add`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use solidcraft_engine::doc::manufacture::model::ToolKind;

use crate::length_input;
use crate::manufacture_tools::{kind_icon, kind_label};
use crate::ui_kit;

/// Rows shown before the library list scrolls.
const LIST_ROWS: f32 = 14.0;

/// The picker, open over the job's tool list.
#[derive(Default)]
pub struct LibraryPicker {
    /// The library folder (`preferences.cam_tool_library`, shared with the setup's Material
    /// row) these libraries were read from.
    pub folder: Option<String>,
    /// The library files in the folder.
    pub libraries: Vec<String>,
    /// The library shown: 0 is every library, then `libraries[n - 1]`.
    pub library: usize,
    /// Every library's tools, as `cam.tools.library` gives them (a tool in two libraries is
    /// listed once), and the index in `libraries` each came from.
    pub tools: Vec<Value>,
    pub tool_library: Vec<usize>,
    /// What the library reads left out.
    pub problems: usize,
    /// Ticked tools, by id, with the pocket number typed for each.
    pub ticked: BTreeSet<String>,
    pub pockets: BTreeMap<String, String>,
    pub filter: String,
    pub error: Option<String>,
    /// The library changed: read again after drawing.
    pub reload: bool,
    /// The library ticked tools are copied or moved into (an index in `libraries`, among the
    /// shared ones).
    pub copy_to: usize,
    /// Other job files read as libraries (George, 2026-12-09: each job file is a library of its
    /// own), as picked; kept between sessions.
    pub jobs: Vec<String>,
    /// How each library is shown, beside `libraries`; the first `shared` are the folder's, the
    /// rest job files (whose `libraries` entry is the path a link keeps).
    pub names: Vec<String>,
    pub shared: usize,
}

/// Where the job files read as libraries are kept between sessions.
fn jobs_id() -> egui::Id {
    egui::Id::unique("sc_cam_tool_library_jobs")
}

/// Most libraries read from one folder.
const MAX_LIBRARIES: usize = 200;

/// The folder George's Fusion add-in writes the shop's libraries to, used when no folder is set
/// yet and this PC has it.
pub const SHOP_FOLDER: &str = r"K:\SolidCraft Tool Library";

/// Where the last library picked is kept between sessions.
fn remembered_id() -> egui::Id {
    egui::Id::unique("sc_cam_tool_library_picked")
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or_default()
}

fn number(t: &Value) -> Option<u32> {
    t["number"].as_u64().and_then(|n| u32::try_from(n).ok())
}

/// The lowest pocket number from `wanted` up that no tool in `used` holds.
pub fn free_number(used: &BTreeSet<u32>, wanted: u32) -> u32 {
    let mut n = wanted.max(1);
    while used.contains(&n) {
        n = n.saturating_add(1);
        if n == u32::MAX {
            break;
        }
    }
    n
}

/// The job's tools by pocket number, leaving out the tool `except` (its own id).
fn job_numbers(job: &[Value], except: Option<&str>) -> BTreeMap<u32, String> {
    job.iter()
        .filter(|t| except.is_none_or(|id| t["id"] != id))
        .filter_map(|t| Some((number(t)?, t["description"].as_str().unwrap_or_default().to_string())))
        .collect()
}

/// The pocket number a library tool is offered at: its own, unless another job tool holds it.
pub fn offered_pocket(job: &[Value], tool: &Value) -> u32 {
    let id = tool["id"].as_str();
    let used: BTreeSet<u32> = job_numbers(job, id).into_keys().collect();
    free_number(&used, number(tool).unwrap_or(1))
}

/// The tools `cam.tools.add` gets for the ticked library tools: each a copy of the library's
/// record at its typed pocket number. A tool already in the job (same id) is brought up to the
/// library's record. Refused, with the reason, when a pocket is not a whole number from 1 or is
/// held by another tool, in the job or among the ticked.
pub fn additions(job: &[Value], library: &[Value], ticked: &BTreeSet<String>, pockets: &BTreeMap<String, String>) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    let mut taken: BTreeMap<u32, String> = BTreeMap::new();
    for tool in library.iter().filter(|t| t["id"].as_str().is_some_and(|id| ticked.contains(id))) {
        let id = tool["id"].as_str().unwrap_or_default();
        let name = tool["description"].as_str().filter(|d| !d.is_empty()).unwrap_or(id).to_string();
        let text = pockets.get(id).map(String::as_str).unwrap_or_default().trim().trim_start_matches(['T', 't']);
        let pocket = match text.parse::<u32>() {
            Ok(n) if n >= 1 => n,
            _ => return Err(tr!("ui.cam_tools_pick_bad_pocket", tool = &name).to_string()),
        };
        if let Some(other) = job_numbers(job, Some(id)).get(&pocket) {
            return Err(tr!("ui.cam_tools_pick_pocket_in_job", pocket = &pocket.to_string(), tool = &name, other = other).to_string());
        }
        if let Some(other) = taken.insert(pocket, name.clone()) {
            return Err(tr!("ui.cam_tools_pick_pocket_twice", pocket = &pocket.to_string(), tool = &name, other = &other).to_string());
        }
        let mut t = tool.clone();
        t["number"] = json!(pocket);
        out.push(t);
    }
    if out.is_empty() {
        return Err(tr!("ui.cam_tools_pick_none").to_string());
    }
    Ok(out)
}

/// A job copy of library tool `tool` from `library`, linked to it (George, 2026-12-09): the
/// library's record is kept as the link's copy, so a later change on either side shows in the
/// job's tool list.
pub fn linked(tool: &Value, library: &str) -> Value {
    let mut synced = tool.clone();
    if let Some(o) = synced.as_object_mut() {
        o.remove("source");
    }
    let mut t = synced.clone();
    t["source"] = json!({ "library": library, "tool": tool["id"], "synced": synced });
    t
}

/// Whether `tool` matches the typed filter: in its description, type or number.
pub fn matches(tool: &Value, filter: &str) -> bool {
    let filter = filter.trim().to_lowercase();
    if filter.is_empty() {
        return true;
    }
    let kind = serde_json::from_value::<ToolKind>(tool["kind"].clone()).unwrap_or(ToolKind::Other);
    let words = format!("t{} {} {}", tool["number"], tool["description"].as_str().unwrap_or_default(), kind_label(kind)).to_lowercase();
    filter.split_whitespace().all(|w| words.contains(w))
}

impl LibraryPicker {
    /// A picker showing the library picked last time (or every library); the folder is read
    /// afresh each time it opens, so a library exported since shows without an import.
    pub fn open(ctx: &egui::Context) -> Self {
        let library: String = ctx.data_mut(|m| m.get_persisted(remembered_id())).unwrap_or_default();
        let jobs: Vec<String> = ctx.data_mut(|m| m.get_persisted(jobs_id())).unwrap_or_default();
        LibraryPicker { libraries: vec![library], library: 1, reload: true, jobs, ..Default::default() }
    }

    fn library_name(&self) -> Option<&str> {
        self.library.checked_sub(1).and_then(|i| self.libraries.get(i)).map(String::as_str).filter(|n| !n.is_empty())
    }

    /// Read the folder again when it opens, when the folder setting changed, or on Refresh.
    pub fn refresh(&mut self, app: &mut crate::SolveApp) {
        if app.preferences.cam_tool_library.trim().is_empty() && std::path::Path::new(SHOP_FOLDER).is_dir() {
            app.preferences.cam_tool_library = SHOP_FOLDER.to_string();
        }
        let folder = app.preferences.cam_tool_library.trim().to_string();
        if !self.reload && self.folder.as_deref() == Some(folder.as_str()) {
            return;
        }
        let wanted = if self.folder.is_none() || self.library > 0 { self.library_name().map(str::to_string) } else { None };
        self.reload = false;
        self.folder = Some(folder.clone());
        self.error = None;
        self.tools.clear();
        self.tool_library.clear();
        self.libraries.clear();
        self.names.clear();
        self.problems = 0;
        let mut seen = BTreeSet::new();
        let mut failed = Vec::new();
        if folder.is_empty() {
            self.error = Some(tr!("ui.cam_tools_pick_no_folder").to_string());
        } else {
            match app.session.execute("cam.tools.library", &json!({ "folder": folder })) {
                Ok(listing) => {
                    self.libraries = listing["libraries"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|n| n.as_str().map(str::to_string))
                        .take(MAX_LIBRARIES)
                        .collect();
                    self.names = self.libraries.clone();
                }
                Err(e) => self.error = Some(tr!("ui.cam_tools_pick_not_read", reason = &e.to_string()).to_string()),
            }
        }
        self.shared = self.libraries.len();
        for i in 0..self.shared {
            let name = self.libraries[i].clone();
            match app.session.execute("cam.tools.library", &json!({ "folder": folder, "name": name })) {
                Ok(v) => {
                    let library = &v["library"];
                    self.problems += library["problems"].as_array().map_or(0, Vec::len);
                    self.take_tools(&library["tools"], i, &mut seen);
                }
                Err(_) => failed.push(name),
            }
        }
        // Job files after the shared libraries: a tool both hold is listed from the shared one.
        for path in self.jobs.clone().iter().take(MAX_LIBRARIES) {
            match app.session.execute("cam.tools.design_library", &json!({ "path": path })) {
                Ok(v) => {
                    let i = self.libraries.len();
                    self.libraries.push(v["library"].as_str().unwrap_or(path).to_string());
                    self.names.push(tr!("ui.cam_tools_pick_job_library", name = v["name"].as_str().unwrap_or(path)).to_string());
                    self.problems += v["left_out"].as_u64().map_or(0, |n| usize::try_from(n).unwrap_or(usize::MAX));
                    self.take_tools(&v["tools"], i, &mut seen);
                }
                Err(_) => failed.push(std::path::Path::new(path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().to_string())),
            }
        }
        if !failed.is_empty() {
            self.error = Some(tr!("ui.cam_tools_pick_not_read", reason = &failed.join(", ")).to_string());
        } else if self.libraries.is_empty() && self.error.is_none() {
            self.error = Some(tr!("ui.cam_tools_pick_no_libraries").to_string());
        }
        if self.copy_to >= self.shared {
            self.copy_to = 0;
        }
        self.library = wanted.and_then(|w| self.libraries.iter().position(|n| *n == w)).map_or(0, |i| i + 1);
    }

    /// List a library's tools not listed yet (by id), from library `i`.
    fn take_tools(&mut self, tools: &Value, i: usize, seen: &mut BTreeSet<String>) {
        for tool in tools.as_array().into_iter().flatten() {
            if tool["id"].as_str().is_some_and(|id| seen.insert(id.to_string())) {
                self.tools.push(tool.clone());
                self.tool_library.push(i);
            }
        }
    }

    /// The listed tools in the library shown, in T order, with their library's name.
    fn shown(&self) -> Vec<(&Value, &str)> {
        let mut out: Vec<(&Value, &str)> = self
            .tools
            .iter()
            .zip(&self.tool_library)
            .filter(|(_, lib)| self.library == 0 || **lib + 1 == self.library)
            .map(|(t, lib)| (t, self.names.get(*lib).or(self.libraries.get(*lib)).map_or("", String::as_str)))
            .collect();
        out.sort_by(|a, b| num(&a.0["number"]).total_cmp(&num(&b.0["number"])));
        out
    }

    /// `additions` linked to the libraries they were read from, at their job pocket numbers.
    pub fn linked(&self, additions: Vec<Value>) -> Vec<Value> {
        additions
            .into_iter()
            .map(|t| {
                let from = self.tools.iter().position(|x| x["id"] == t["id"]);
                let library = from.and_then(|i| self.tool_library.get(i)).and_then(|l| self.libraries.get(*l));
                match (from.and_then(|i| self.tools.get(i)), library) {
                    (Some(original), Some(library)) => {
                        let mut l = linked(original, library);
                        l["number"] = t["number"].clone();
                        l
                    }
                    _ => t,
                }
            })
            .collect()
    }

    /// The one library every ticked tool was read from; `None` when none is ticked or they come
    /// from more than one (a copy or move is from one library at a time).
    pub fn ticked_library(&self) -> Option<&str> {
        let mut from = self.tools.iter().zip(&self.tool_library).filter(|(t, _)| t["id"].as_str().is_some_and(|id| self.ticked.contains(id))).map(|(_, l)| *l);
        let first = from.next()?;
        if from.any(|l| l != first) {
            return None;
        }
        self.libraries.get(first).map(String::as_str)
    }

    /// `cam.tools.library_copy` for the ticked tools into the library picked to copy to, or why
    /// it can't be asked.
    pub fn copy_command(&self, remove: bool) -> Result<Value, String> {
        let from = self.ticked_library().ok_or_else(|| tr!("ui.cam_tools_copy_one_library").to_string())?;
        let to = self.libraries.get(self.copy_to).filter(|_| self.copy_to < self.shared).ok_or_else(|| tr!("ui.cam_tools_pick_no_libraries").to_string())?;
        if remove && self.libraries.iter().position(|l| l == from).is_some_and(|i| i >= self.shared) {
            return Err(tr!("ui.cam_tools_move_job").to_string());
        }
        if from == to {
            return Err(tr!("ui.cam_tools_copy_same", library = to).to_string());
        }
        let ids: Vec<&str> = self.ticked.iter().map(String::as_str).collect();
        Ok(json!({ "folder": self.folder.clone().unwrap_or_default(), "from": from, "to": to, "tools": ids, "remove": remove }))
    }

    /// Keep the library shown for next time.
    fn remember(&self, ctx: &egui::Context) {
        let name = self.library_name().unwrap_or_default().to_string();
        ctx.data_mut(|m| m.insert_persisted(remembered_id(), name));
    }
}

/// Draw the picker. `job` is the program's tools. Add puts `cam.tools.add` in `run`. Returns
/// whether it stays open.
pub fn show(app: &mut crate::SolveApp, ui: &mut egui::Ui, job: &[Value], p: &mut LibraryPicker, run: &mut Option<(&'static str, Value)>) -> bool {
    ui_kit::text(ui, tr!("ui.cam_tools_pick_heading"), ui_kit::Text::Heading("cam_tools_pick"));
    let folder = app.preferences.cam_tool_library.trim().to_string();
    let shown = if folder.is_empty() { tr!("ui.cam_tools_pick_folder_none").to_string() } else { folder.clone() };
    ui_kit::value_row(ui, tr!("ui.cam_tools_pick_folder"), &shown);
    // The same folder setting as the setup's Material row.
    if app.services.pick_folder.is_some() && ui_kit::icon_label_button(ui, tr!("ui.cam.material_folder"), "folder", true, false).clicked() {
        app.pick_folder(&folder, |app, path| {
            if let Some(path) = path {
                app.preferences.cam_tool_library = path;
            }
        });
    }
    // Another job's file as a library: its tools are read, never changed from here.
    ui.horizontal_wrapped(|ui| {
        if ui_kit::icon_label_button(ui, tr!("ui.cam_tools_pick_add_job"), "folder", true, false)
            .on_hover_text(tr!("ui.cam_tools_pick_add_job_help"))
            .clicked()
        {
            app.pick_file(tr!("ui.cam_tools_pick_add_job"), &[solidcraft_engine::io::DESIGN_EXT], |app, path| {
                if let (Some(path), Some(p)) = (path, app.manufacture_tools.as_mut().and_then(|w| w.picker.as_mut())) {
                    if !p.jobs.contains(&path) {
                        p.jobs.push(path);
                    }
                    p.reload = true;
                }
            });
        }
        if !p.jobs.is_empty()
            && ui_kit::icon_label_button(ui, tr!("ui.cam_tools_pick_forget_jobs"), "close", true, false)
                .on_hover_text(tr!("ui.cam_tools_pick_forget_jobs_help"))
                .clicked()
        {
            p.jobs.clear();
            p.reload = true;
        }
    });
    if p.reload {
        let jobs = p.jobs.clone();
        ui.ctx().data_mut(|m| m.insert_persisted(jobs_id(), jobs));
    }
    if ui_kit::icon_label_button(ui, tr!("ui.cam_tools_pick_refresh"), "refresh", true, false)
        .on_hover_text(tr!("ui.cam_tools_pick_refresh_help"))
        .clicked()
    {
        p.reload = true;
    }
    let doc = &app.session.doc;
    if !p.libraries.is_empty() {
        let names: Vec<&str> = std::iter::once(tr!("ui.cam_tools_pick_all")).chain(p.names.iter().map(String::as_str)).collect();
        let before = p.library;
        ui_kit::choice_row(ui, tr!("ui.cam_tools_pick_library"), "cam_tools_pick_library", &mut p.library, &names);
        if p.library != before {
            p.remember(ui.ctx());
        }
    }
    if let Some(e) = &p.error {
        ui_kit::text(ui, e, ui_kit::Text::Error("cam_tools_pick_error"));
    }
    if p.problems > 0 {
        ui_kit::text(ui, &tr!("ui.cam_tools_pick_left_out", count = &p.problems.to_string()), ui_kit::Text::Note("cam_tools_pick_left_out"));
    }
    ui_kit::text_row(ui, tr!("ui.cam_tools_pick_filter"), &mut p.filter, tr!("ui.cam_tools_pick_filter_hint"));
    let in_job: BTreeSet<&str> = job.iter().filter_map(|t| t["id"].as_str()).collect();
    let size = ui_kit::row_height();
    egui::ScrollArea::vertical().id_salt("cam_tools_pick_list").max_height(size * LIST_ROWS).show(ui, |ui| {
        let all = p.library == 0;
        let shown: Vec<(Value, String)> =
            p.shown().into_iter().filter(|(t, _)| matches(t, &p.filter)).map(|(t, l)| (t.clone(), l.to_string())).collect();
        for (tool, library) in &shown {
            let Some(id) = tool["id"].as_str() else { continue };
            let kind = serde_json::from_value::<ToolKind>(tool["kind"].clone()).unwrap_or(ToolKind::Other);
            ui.horizontal(|ui| {
                let mut on = p.ticked.contains(id);
                let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
                if ui_kit::checkbox_at(ui, rect.shrink(size * 0.2), id, &mut on).changed() {
                    if on {
                        p.ticked.insert(id.to_string());
                        p.pockets.entry(id.to_string()).or_insert_with(|| offered_pocket(job, tool).to_string());
                    } else {
                        p.ticked.remove(id);
                    }
                }
                if on {
                    let pocket = p.pockets.entry(id.to_string()).or_default();
                    ui.allocate_ui(egui::vec2(size * 2.2, size), |ui| ui_kit::text_field(ui, pocket, "T"));
                }
                let (icon, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
                solidcraft_ui_kit::tint::icon(ui.painter(), icon.shrink(size * 0.15), kind_icon(kind), 1.0);
                let mut line = format!(
                    "T{}  {}  {}  Ø{}",
                    tool["number"],
                    tool["description"].as_str().unwrap_or_default(),
                    kind_label(kind),
                    length_input::shown(doc, num(&tool["diameter"]))
                );
                if all && !library.is_empty() {
                    line.push_str("  · ");
                    line.push_str(library);
                }
                if in_job.contains(id) {
                    line.push_str("  ");
                    line.push_str(tr!("ui.cam_tools_pick_in_job"));
                }
                ui_kit::text(ui, &line, ui_kit::Text::NameCell(false));
            });
        }
    });
    let mut open = true;
    ui.horizontal(|ui| {
        let label = tr!("ui.cam_tools_pick_add", count = &p.ticked.len().to_string());
        if ui_kit::icon_label_button(ui, &label, "check", !p.ticked.is_empty(), false).clicked() {
            match additions(job, &p.tools, &p.ticked, &p.pockets) {
                Ok(tools) => *run = Some(("cam.tools.add", json!({ "tools": p.linked(tools) }))),
                Err(e) => p.error = Some(e),
            }
        }
        if ui_kit::icon_label_button(ui, tr!("ui.cam.cancel"), "close", true, false).clicked() {
            open = false;
        }
    });
    // Copy or move the ticked tools into another library (George, 2026-12-09).
    if p.shared > 0 && p.libraries.len() > 1 {
        let names: Vec<&str> = p.names.iter().take(p.shared).map(String::as_str).collect();
        ui_kit::choice_row(ui, tr!("ui.cam_tools_copy_to"), "cam_tools_copy_to", &mut p.copy_to, &names);
        ui.horizontal_wrapped(|ui| {
            let ready = p.copy_command(false);
            let help = |text: &'static str| ready.as_ref().err().cloned().unwrap_or_else(|| text.to_string());
            if ui_kit::icon_label_button(ui, tr!("ui.cam_tools_copy"), "copy", ready.is_ok(), false).on_hover_text(help(tr!("ui.cam_tools_copy_help"))).clicked()
                && let Ok(params) = p.copy_command(false)
            {
                *run = Some(("cam.tools.library_copy", params));
            }
            if ui_kit::icon_label_button(ui, tr!("ui.cam_tools_move"), "move", ready.is_ok(), false).on_hover_text(help(tr!("ui.cam_tools_move_help"))).clicked()
                && let Ok(params) = p.copy_command(true)
            {
                *run = Some(("cam.tools.library_copy", params));
            }
        });
    }
    open
}

#[cfg(test)]
#[path = "manufacture_tool_picker_tests.rs"]
mod tests;
