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
    pub library: usize,
    /// The picked library's tools, as `cam.tools.library` gives them.
    pub tools: Vec<Value>,
    /// What the library read left out, and how old its file is.
    pub problems: usize,
    pub age_seconds: Option<u64>,
    /// Ticked tools, by id, with the pocket number typed for each.
    pub ticked: BTreeSet<String>,
    pub pockets: BTreeMap<String, String>,
    pub filter: String,
    pub error: Option<String>,
    /// The library changed: read again after drawing.
    pub reload: bool,
}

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
    /// A picker on the library picked last time.
    pub fn open(ctx: &egui::Context) -> Self {
        let library: String = ctx.data_mut(|m| m.get_persisted(remembered_id())).unwrap_or_default();
        LibraryPicker { libraries: vec![library], reload: true, ..Default::default() }
    }

    fn library_name(&self) -> Option<&str> {
        self.libraries.get(self.library).map(String::as_str).filter(|n| !n.is_empty())
    }

    /// Read the libraries again when the library folder setting changed, or the library did.
    pub fn refresh(&mut self, app: &mut crate::SolveApp, ctx: &egui::Context) {
        let folder = app.preferences.cam_tool_library.trim().to_string();
        if !self.reload && self.folder.as_deref() == Some(folder.as_str()) {
            return;
        }
        self.reload = false;
        self.folder = Some(folder.clone());
        self.error = None;
        self.tools.clear();
        self.problems = 0;
        if folder.is_empty() {
            self.error = Some(tr!("ui.cam_tools_pick_no_folder").to_string());
            return;
        }
        let wanted = self.library_name().map(str::to_string);
        let listing = match app.session.execute("cam.tools.library", &json!({ "folder": folder })) {
            Ok(v) => v,
            Err(e) => {
                self.error = Some(tr!("ui.cam_tools_pick_not_read", reason = &e.to_string()).to_string());
                return;
            }
        };
        self.libraries = listing["libraries"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect();
        self.library = wanted.and_then(|w| self.libraries.iter().position(|n| *n == w)).unwrap_or(0);
        let Some(name) = self.library_name().map(str::to_string) else {
            self.error = Some(tr!("ui.cam_tools_pick_no_libraries").to_string());
            return;
        };
        match app.session.execute("cam.tools.library", &json!({ "folder": folder, "name": name })) {
            Ok(v) => {
                let library = &v["library"];
                self.tools = library["tools"].as_array().cloned().unwrap_or_default();
                self.tools.sort_by(|a, b| num(&a["number"]).total_cmp(&num(&b["number"])));
                self.problems = library["problems"].as_array().map_or(0, Vec::len);
                self.age_seconds = library["age_seconds"].as_u64();
            }
            Err(e) => self.error = Some(tr!("ui.cam_tools_pick_not_read", reason = &e.to_string()).to_string()),
        }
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
    let doc = &app.session.doc;
    if p.libraries.len() > 1 {
        let names: Vec<&str> = p.libraries.iter().map(String::as_str).collect();
        let before = p.library;
        ui_kit::choice_row(ui, tr!("ui.cam_tools_pick_library"), "cam_tools_pick_library", &mut p.library, &names);
        if p.library != before {
            p.reload = true;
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
        for tool in p.tools.iter().filter(|t| matches(t, &p.filter)) {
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
                Ok(tools) => *run = Some(("cam.tools.add", json!({ "tools": tools }))),
                Err(e) => p.error = Some(e),
            }
        }
        if ui_kit::icon_label_button(ui, tr!("ui.cam.cancel"), "close", true, false).clicked() {
            open = false;
        }
    });
    open
}

#[cfg(test)]
#[path = "manufacture_tool_picker_tests.rs"]
mod tests;
