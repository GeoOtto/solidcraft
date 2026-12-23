//! "Add from library": the job's tool list is filled from a machine's shared tool library
//! (`cam.tools.library`), each tool given the pocket number it takes in this job, before any
//! operation is made (George, 2026-12-07: like the setup sheet's tool list).
//!
//! Only reads the library; the job's list changes through `cam.tools.add`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use serde_json::{Value, json};
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind as ValueKind;
use solidcraft_engine::doc::manufacture::model::{Tool, ToolKind};
use solidcraft_theme::Tokens;

use crate::length_input;
use crate::manufacture_tools::list::{self, tip};
use crate::manufacture_tools::{kind_icon, kind_label};
use crate::ui_kit;

/// The tool types the picker's picture chips narrow the list to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    EndMill,
    Ball,
    Chamfer,
    Drill,
    Spot,
    Tap,
    Reamer,
    Other,
}

impl Group {
    pub const ALL: [Self; 8] = [Self::EndMill, Self::Ball, Self::Chamfer, Self::Drill, Self::Spot, Self::Tap, Self::Reamer, Self::Other];

    pub fn of(kind: ToolKind) -> Self {
        match kind {
            ToolKind::FlatEndMill | ToolKind::BullNoseEndMill => Self::EndMill,
            ToolKind::BallEndMill => Self::Ball,
            ToolKind::ChamferMill | ToolKind::CounterSink => Self::Chamfer,
            ToolKind::Drill => Self::Drill,
            ToolKind::SpotDrill | ToolKind::CenterDrill => Self::Spot,
            ToolKind::Tap => Self::Tap,
            ToolKind::Reamer => Self::Reamer,
            _ => Self::Other,
        }
    }

    /// The type whose picture and name stand for the group.
    fn picture(self) -> ToolKind {
        match self {
            Self::EndMill => ToolKind::FlatEndMill,
            Self::Ball => ToolKind::BallEndMill,
            Self::Chamfer => ToolKind::ChamferMill,
            Self::Drill => ToolKind::Drill,
            Self::Spot => ToolKind::SpotDrill,
            Self::Tap => ToolKind::Tap,
            Self::Reamer => ToolKind::Reamer,
            Self::Other => ToolKind::Other,
        }
    }

    fn help(self) -> &'static str {
        match self {
            Self::EndMill => tr!("ui.cam_tools_group_end_mill_help"),
            Self::Ball => tr!("ui.cam_tools_group_ball_help"),
            Self::Chamfer => tr!("ui.cam_tools_group_chamfer_help"),
            Self::Drill => tr!("ui.cam_tools_group_drill_help"),
            Self::Spot => tr!("ui.cam_tools_group_spot_help"),
            Self::Tap => tr!("ui.cam_tools_group_tap_help"),
            Self::Reamer => tr!("ui.cam_tools_group_reamer_help"),
            Self::Other => tr!("ui.cam_tools_group_other_help"),
        }
    }
}

/// Whether a diameter (mm) is in the typed range; a blank end is open. A size a hair past an end
/// still counts, so a metric tool rounded to the same inch size is found.
pub fn in_range(diameter: f64, from: Option<f64>, to: Option<f64>) -> bool {
    const HAIR: f64 = 0.0013;
    from.is_none_or(|v| diameter >= v - HAIR) && to.is_none_or(|v| diameter <= v + HAIR)
}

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
    /// Every library's tools, as `cam.tools.library` gives them (a tool copied
    /// to a second library is there twice), and the index in `libraries` each came from.
    pub tools: Vec<Value>,
    pub tool_library: Vec<usize>,
    /// How many tools the library reads left out, and why for those a library says it for.
    pub problems: usize,
    pub left_out: Vec<String>,
    /// Ticked tools, by [`key`](Self::key) (library and id: a copied tool keeps its id), with the
    /// pocket number typed for each.
    pub ticked: BTreeSet<String>,
    pub pockets: BTreeMap<String, String>,
    pub filter: String,
    /// The one tool type shown (`None` is every type), and the diameters shown, as typed.
    pub group: Option<Group>,
    pub from: String,
    pub to: String,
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
    /// The libraries being read: a thread puts them here.
    waiting: Option<Arc<OnceLock<Read>>>,
}

/// Where the libraries are read from.
#[derive(Clone)]
struct ReadFrom {
    folder: String,
    jobs: Vec<String>,
    /// The open design's file: a job file's link is kept relative to it.
    design: Option<String>,
}

/// One library as read: the name or path a link keeps, the name shown, and its tools.
#[derive(Clone, Debug)]
struct Library {
    link: String,
    name: String,
    job: bool,
    tools: Value,
}

/// Every library as read.
#[derive(Clone, Debug, Default)]
struct Read {
    libraries: Vec<Library>,
    /// Why the folder could not be read.
    no_folder: Option<String>,
    /// The libraries that could not be read, by name.
    failed: Vec<String>,
    problems: usize,
    left_out: Vec<String>,
}

impl ReadFrom {
    /// Read the folder's libraries, then the job files: a tool both hold shows from the shared
    /// one. Needs no design, only where the open one is.
    fn read(&self) -> Read {
        let mut session = solidcraft_engine::Session::default();
        session.path = self.design.clone();
        let folder = &self.folder;
        let mut out = Read::default();
        let mut names: Vec<String> = Vec::new();
        if !folder.is_empty() {
            match session.execute("cam.tools.library", &json!({ "folder": folder })) {
                Ok(listing) => {
                    let listed = listing["libraries"].as_array().into_iter().flatten();
                    names = listed.filter_map(|n| n.as_str().map(str::to_string)).take(MAX_LIBRARIES).collect();
                }
                Err(e) => out.no_folder = Some(e.to_string()),
            }
        }
        for name in names {
            match session.execute("cam.tools.library", &json!({ "folder": folder, "name": name })) {
                Ok(v) => {
                    let library = &v["library"];
                    for why in library["left_out"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                        out.problems += 1;
                        out.left_out.push(format!("{name}: {why}"));
                    }
                    out.libraries.push(Library { link: name.clone(), name, job: false, tools: library["tools"].clone() });
                }
                Err(_) => out.failed.push(name),
            }
        }
        for path in self.jobs.iter().take(MAX_LIBRARIES) {
            match session.execute("cam.tools.design_library", &json!({ "path": path })) {
                Ok(v) => {
                    out.problems += v["left_out"].as_u64().map_or(0, |n| usize::try_from(n).unwrap_or(usize::MAX));
                    let word = |key: &str| v[key].as_str().unwrap_or(path).to_string();
                    out.libraries.push(Library { link: word("library"), name: word("name"), job: true, tools: v["tools"].clone() });
                }
                Err(_) => out.failed.push(std::path::Path::new(path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().to_string())),
            }
        }
        out
    }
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

/// The pocket number a library tool is offered at when it is ticked: the one it has in the job
/// when it is there already, else its own unless another job tool or another ticked tool holds it.
pub fn offered_among(job: &[Value], tool: &Value, pockets: &BTreeMap<String, String>) -> u32 {
    if let Some(n) = in_job(job, tool).and_then(number) {
        return n;
    }
    let mut used: BTreeSet<u32> = job_numbers(job, None).into_keys().collect();
    used.extend(pockets.values().filter_map(|t| t.trim().trim_start_matches(['T', 't']).parse::<u32>().ok()));
    free_number(&used, number(tool).unwrap_or(1))
}

/// The job's copy of a library tool (they share the id).
fn in_job<'a>(job: &'a [Value], tool: &Value) -> Option<&'a Value> {
    job.iter().find(|t| t["id"] == tool["id"])
}

/// The settings of the job's copy that adding `tool` would change, by field name; none when the
/// job doesn't have the tool.
pub fn replaced_settings(job: &[Value], tool: &Value) -> Vec<String> {
    let read = |t: &Value| serde_json::from_value::<Tool>(t.clone()).ok();
    match (in_job(job, tool).and_then(read), read(tool)) {
        (Some(here), Some(library)) => here.settings_differing(&library),
        _ => Vec::new(),
    }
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

/// [`LibraryPicker::key`] from the picker's parts.
fn key_of(libraries: &[String], tool_library: &[usize], tools: &[Value], i: usize) -> String {
    let library = tool_library.get(i).and_then(|l| libraries.get(*l)).map_or("", String::as_str);
    format!("{library}\n{}", tools.get(i).and_then(|t| t["id"].as_str()).unwrap_or_default())
}

impl LibraryPicker {
    /// Names tool `i` of the list: the library it is in and its id.
    pub fn key(&self, i: usize) -> String {
        key_of(&self.libraries, &self.tool_library, &self.tools, i)
    }

    /// The listed tools that are ticked.
    fn ticked_tools(&self) -> impl Iterator<Item = usize> {
        (0..self.tools.len()).filter(|i| self.ticked.contains(&self.key(*i)))
    }

    /// The tools `cam.tools.add` gets for the ticked library tools: each a copy of its library's
    /// record, linked to that library, at its typed pocket number. A tool already in the job
    /// (same id) is brought up to the library's record. Refused, with the reason, when a pocket is
    /// not a whole number from 1 or is held by another tool, in the job or among the ticked.
    pub fn additions(&self, job: &[Value]) -> Result<Vec<Value>, String> {
        let mut out = Vec::new();
        let mut taken: BTreeMap<u32, String> = BTreeMap::new();
        for i in self.ticked_tools() {
            let tool = &self.tools[i];
            let id = tool["id"].as_str().unwrap_or_default();
            let name = tool["description"].as_str().filter(|d| !d.is_empty()).unwrap_or(id).to_string();
            let text = self.pockets.get(&self.key(i)).map(String::as_str).unwrap_or_default().trim().trim_start_matches(['T', 't']);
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
            let library = self.tool_library.get(i).and_then(|l| self.libraries.get(*l));
            let mut t = library.map_or_else(|| tool.clone(), |library| linked(tool, library));
            crate::manufacture_tool_offsets::set_number(&mut t, in_job(job, tool).unwrap_or(tool), pocket);
            out.push(t);
        }
        if out.is_empty() {
            return Err(tr!("ui.cam_tools_pick_none").to_string());
        }
        Ok(out)
    }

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

    /// Untick every tool.
    pub(crate) fn untick(&mut self) {
        self.ticked.clear();
        self.pockets.clear();
    }

    /// Whether the libraries are being read now.
    pub(crate) fn reading(&self) -> bool {
        self.waiting.is_some()
    }

    /// Read the folder again when it opens, when the folder setting changed, or on Refresh. The
    /// libraries are on the shop's shared drive, so a thread reads them and wakes the panel; what
    /// was read before stays listed meanwhile.
    pub fn refresh(&mut self, app: &mut crate::SolveApp, ctx: &egui::Context) {
        if let Some(slot) = self.waiting.take() {
            match slot.get() {
                Some(read) => self.take(read.clone()),
                None => {
                    self.waiting = Some(slot);
                    return;
                }
            }
        }
        if app.preferences.cam_tool_library.trim().is_empty() && std::path::Path::new(SHOP_FOLDER).is_dir() {
            app.preferences.cam_tool_library = SHOP_FOLDER.to_string();
        }
        let folder = app.preferences.cam_tool_library.trim().to_string();
        let moved = self.folder.as_deref() != Some(folder.as_str());
        if !self.reload && !moved {
            return;
        }
        if moved && self.folder.is_some() {
            // Another folder's tools are never added or copied as this one's.
            self.take(Read::default());
            self.error = None;
        }
        self.reload = false;
        self.folder = Some(folder.clone());
        let from = ReadFrom { folder, jobs: self.jobs.clone(), design: app.session.path.clone() };
        let slot = Arc::new(OnceLock::new());
        let (put, asked, wake) = (Arc::clone(&slot), from.clone(), ctx.clone());
        let started = crate::worker::spawn("tool libraries", move || {
            // A panic is a folder that could not be read, never a panel that waits for ever.
            let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| asked.read()));
            let _ = put.set(read.unwrap_or_else(|_| Read { no_folder: Some(asked.folder.clone()), ..Default::default() }));
            wake.request_repaint();
        });
        match started {
            Ok(()) => self.waiting = Some(slot),
            // No thread to be had (the browser has none): read here.
            Err(_) => self.take(from.read()),
        }
    }

    /// Show what was read. Ticks and typed T numbers stay on the tools still there.
    fn take(&mut self, read: Read) {
        let wanted = self.library_name().map(str::to_string);
        self.error = None;
        self.tools.clear();
        self.tool_library.clear();
        self.names = read
            .libraries
            .iter()
            .map(|l| if l.job { tr!("ui.cam_tools_pick_job_library", name = &l.name).to_string() } else { l.name.clone() })
            .collect();
        self.shared = read.libraries.iter().filter(|l| !l.job).count();
        self.problems = read.problems;
        self.left_out = read.left_out;
        self.libraries.clear();
        for (i, library) in read.libraries.into_iter().enumerate() {
            self.libraries.push(library.link);
            self.take_tools(&library.tools, i);
        }
        if self.folder.as_deref().is_none_or(str::is_empty) {
            self.error = Some(tr!("ui.cam_tools_pick_no_folder").to_string());
        } else if let Some(why) = &read.no_folder {
            self.error = Some(tr!("ui.cam_tools_pick_not_read", reason = why).to_string());
        }
        if !read.failed.is_empty() {
            self.error = Some(tr!("ui.cam_tools_pick_not_read", reason = &read.failed.join(", ")).to_string());
        } else if self.libraries.is_empty() && self.error.is_none() {
            self.error = Some(tr!("ui.cam_tools_pick_no_libraries").to_string());
        }
        if self.copy_to >= self.shared {
            self.copy_to = 0;
        }
        // A tool no longer in its library is not ticked any more.
        self.ticked = self.ticked_tools().map(|i| self.key(i)).collect();
        self.pockets.retain(|key, _| self.ticked.contains(key));
        self.library = wanted.and_then(|w| self.libraries.iter().position(|n| *n == w)).map_or(0, |i| i + 1);
    }

    /// List library `i`'s tools (an id given twice in one library is listed once).
    fn take_tools(&mut self, tools: &Value, i: usize) {
        let mut seen = BTreeSet::new();
        for tool in tools.as_array().into_iter().flatten() {
            if tool["id"].as_str().is_some_and(|id| seen.insert(id)) {
                self.tools.push(tool.clone());
                self.tool_library.push(i);
            }
        }
    }

    /// The listed tools in the library shown, in T order. With every library shown, a tool copied
    /// to a second one is there once: the ticked copy, else the first.
    fn shown(&self) -> Vec<usize> {
        let mut out: Vec<usize> =
            (0..self.tools.len()).filter(|i| self.library == 0 || self.tool_library.get(*i).is_some_and(|l| l + 1 == self.library)).collect();
        if self.library == 0 {
            let id = |i: usize| self.tools[i]["id"].as_str().unwrap_or_default();
            let ticked: BTreeMap<&str, usize> = self.ticked_tools().map(|i| (id(i), i)).collect();
            let mut seen = BTreeSet::new();
            out.retain(|i| ticked.get(id(*i)).is_none_or(|t| t == i) && seen.insert(id(*i)));
        }
        out.sort_by(|a, b| num(&self.tools[*a]["number"]).total_cmp(&num(&self.tools[*b]["number"])));
        out
    }

    /// The [`shown`](Self::shown) tools of the picked type, in the typed diameters, that the find
    /// box finds. An end that can't be read as a size is taken as blank.
    pub fn found(&self, doc: &Document) -> Vec<usize> {
        let size = |text: &str| if text.trim().is_empty() { None } else { length_input::eval(doc, text, ValueKind::Length).ok() };
        let (from, to) = (size(&self.from), size(&self.to));
        let mut out = self.shown();
        out.retain(|i| {
            let tool = &self.tools[*i];
            self.group.is_none_or(|g| Group::of(list::kind_of(tool)) == g)
                && in_range(num(&tool["diameter"]), from, to)
                && list::finds(doc, tool, &self.filter)
        });
        out
    }

    /// Tick tool `i` at the T number it is offered, or untick it. A job holds a tool once, so its
    /// copies in other libraries are unticked.
    pub fn tick(&mut self, job: &[Value], i: usize, on: bool) {
        let Some(tool) = self.tools.get(i) else { return };
        let same: Vec<String> = (0..self.tools.len()).filter(|j| self.tools[*j]["id"] == tool["id"]).map(|j| self.key(j)).collect();
        for key in &same {
            self.ticked.remove(key);
            self.pockets.remove(key);
        }
        if on {
            let offered = offered_among(job, tool, &self.pockets).to_string();
            let key = self.key(i);
            self.pockets.insert(key.clone(), offered);
            self.ticked.insert(key);
        }
    }

    /// The one library every ticked tool was read from; `None` when none is ticked or they come
    /// from more than one (a copy or move is from one library at a time).
    pub fn ticked_library(&self) -> Option<&str> {
        let mut from = self.ticked_tools().filter_map(|i| self.tool_library.get(i).copied());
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
        let to = self
            .libraries
            .get(self.copy_to)
            .filter(|_| self.copy_to < self.shared)
            .ok_or_else(|| tr!("ui.cam_tools_pick_no_libraries").to_string())?;
        if remove && self.libraries.iter().position(|l| l == from).is_some_and(|i| i >= self.shared) {
            return Err(tr!("ui.cam_tools_move_job").to_string());
        }
        if from == to {
            return Err(tr!("ui.cam_tools_copy_same", library = to).to_string());
        }
        let ids: Vec<&str> = self.ticked_tools().filter_map(|i| self.tools[i]["id"].as_str()).collect();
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
    let t = Tokens::get();
    line(ui, |ui| {
        ui_kit::text(ui, tr!("ui.cam_tools_pick_heading"), ui_kit::Text::Inline);
        settings(app, ui, p);
    });
    if let Some(e) = &p.error {
        ui_kit::text(ui, e, ui_kit::Text::Error("cam_tools_pick_error"));
    }
    if p.problems > 0 {
        let count = p.problems.to_string();
        let note = ui_kit::text(ui, &tr!("ui.cam_tools_pick_left_out", count = &count), ui_kit::Text::Note("cam_tools_pick_left_out"));
        if !p.left_out.is_empty() {
            const NAMED: usize = 12;
            let mut why = p.left_out.iter().take(NAMED).cloned().collect::<Vec<_>>().join("\n");
            if p.left_out.len() > NAMED {
                why.push_str("\n…");
            }
            tip(note, &why);
        }
    }
    if !p.names.is_empty() {
        let names: Vec<&str> = std::iter::once(tr!("ui.cam_tools_pick_all")).chain(p.names.iter().map(String::as_str)).collect();
        let before = p.library;
        ui_kit::choice_row(ui, tr!("ui.cam_tools_pick_library"), "cam_tools_pick_library", &mut p.library, &names);
        if p.library != before {
            p.remember(ui.ctx());
        }
    }
    ui_kit::search_field(ui, egui::Id::unique("cam_tools_pick_find"), &mut p.filter, tr!("ui.cam_tools_find_hint"));
    groups(ui, p);
    range(ui, p);
    let doc = &app.session.doc;
    let total = p.shown().len();
    let shown = p.found(doc);
    let count = shown.len();
    let full = ui.available_rect_before_wrap();
    // Copying or moving into another library is offered only once something is ticked.
    let copying = !p.ticked.is_empty() && p.shared > 0 && p.libraries.len() > 1;
    let strip = t.control_height + t.space_8 * 2.0;
    let footer = if copying { strip * 2.0 } else { strip };
    let height = (full.height() - footer).max(0.0);
    egui::ScrollArea::vertical().id_salt("cam_tools_pick_list").max_height(height).auto_shrink([false, false]).show(ui, |ui| {
        rows(ui, doc, job, &shown, p);
    });

    // Add and Cancel stay at the panel's bottom, as a form's Save does.
    let bottom = egui::Rect::from_min_max(egui::pos2(full.left(), full.bottom() - footer), full.max);
    ui.painter().hline(bottom.x_range(), bottom.top(), egui::Stroke::new(1.0, t.border));
    let row = |n: f32| {
        egui::Rect::from_min_size(bottom.min + egui::vec2(0.0, strip * n), egui::vec2(bottom.width(), strip)).shrink2(egui::vec2(0.0, t.space_8))
    };
    if copying {
        let area = egui::UiBuilder::new().id_salt("cam_tools_pick_copy").max_rect(row(0.0));
        ui.scope_builder(area.layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| copy_to(ui, p, run));
    }
    let mut open = true;
    let area = egui::UiBuilder::new().id_salt("cam_tools_pick_footer").max_rect(row(if copying { 1.0 } else { 0.0 }));
    ui.scope_builder(area.layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
        let ticked = p.ticked.len();
        let label = if ticked == 0 {
            tr!("ui.cam_tools_pick_add_none").to_string()
        } else if ticked == 1 {
            tr!("ui.cam_tools_pick_add_one").to_string()
        } else {
            tr!("ui.cam_tools_pick_add", count = &ticked.to_string()).to_string()
        };
        let add = ui_kit::icon_label_action(ui, &label, Some("new"), ticked > 0, true);
        if add.clicked() && ticked > 0 {
            match p.additions(job) {
                Ok(tools) => *run = Some(("cam.tools.add", json!({ "tools": tools }))),
                Err(e) => p.error = Some(e),
            }
        }
        if ticked > 0 {
            tip(add, tr!("ui.cam_tools_pick_add_help"));
        } else {
            ui_kit::BackingTooltipExt::backing_on_disabled_hover_text(add, tr!("ui.cam_tools_pick_none"));
        }
        if tip(ui_kit::icon_label_button(ui, tr!("ui.cam.cancel"), "close", true, false), tr!("ui.cam_tools_pick_cancel_help")).clicked() {
            open = false;
        }
        let words = tr!("ui.cam_tools_pick_shown", count = &count.to_string(), total = &total.to_string());
        let room = ui.available_rect_before_wrap();
        ui_kit::paint_text(ui, room, &words, egui::FontId::proportional(t.font_small), t.form_dim, false);
    });
    open
}

/// One line as tall as a field, its words level with the middle of its boxes and buttons.
fn line(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let size = egui::vec2(ui.available_width(), Tokens::get().control_height.max(ui_kit::row_height()));
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), add);
}

/// The library folder, other jobs' files and Refresh: set once, so they wait behind the dots.
fn settings(app: &mut crate::SolveApp, ui: &mut egui::Ui, p: &mut LibraryPicker) {
    let more = ui_kit::icon_action(ui, tr!("ui.cam_tools_pick_more"), "dots", true, false);
    let folder = app.preferences.cam_tool_library.trim().to_string();
    let entry = |id: &str, label: &str, icon: &str, why: &str| {
        let mut item = ui_kit::Item::action(id, label, icon);
        item.tip = Some(why.to_owned());
        item
    };
    let mut items = vec![entry("refresh", tr!("ui.cam_tools_pick_refresh"), "refresh", tr!("ui.cam_tools_pick_refresh_help"))];
    if app.services.pick_folder.is_some() {
        let shown = if folder.is_empty() { tr!("ui.cam_tools_pick_folder_none").to_string() } else { folder.clone() };
        let why = tr!("ui.cam_tools_pick_folder_help", folder = &shown);
        items.push(entry("folder", tr!("ui.cam_tools_pick_folder_choose"), "folder", &why));
    }
    items.push(entry("job", tr!("ui.cam_tools_pick_add_job"), "library", tr!("ui.cam_tools_pick_add_job_help")));
    if !p.jobs.is_empty() {
        items.push(entry("forget", tr!("ui.cam_tools_pick_forget_jobs"), "close", tr!("ui.cam_tools_pick_forget_jobs_help")));
    }
    match ui_kit::Menu::button_items(&more, &items).map(|i| i.id).as_deref() {
        Some("refresh") => p.reload = true,
        // The same folder setting as the setup's Material row.
        Some("folder") => app.pick_folder(&folder, |app, path| {
            if let Some(path) = path {
                app.preferences.cam_tool_library = path;
            }
        }),
        // Another job's file as a library: its tools are read, never changed from here.
        Some("job") => app.pick_file(tr!("ui.cam_tools_pick_add_job"), &[solidcraft_engine::io::DESIGN_EXT], |app, path| {
            if let (Some(path), Some(p)) = (path, app.manufacture_tools.as_mut().and_then(|w| w.picker.as_mut())) {
                if !p.jobs.contains(&path) {
                    p.jobs.push(path);
                }
                p.reload = true;
            }
        }),
        Some("forget") => {
            p.jobs.clear();
            p.reload = true;
        }
        _ => {}
    }
    if p.reload {
        let jobs = p.jobs.clone();
        ui.ctx().data_mut(|m| m.insert_persisted(jobs_id(), jobs));
    }
}

/// The tool types as pictures; one narrows the list, pressed again it shows every type.
fn groups(ui: &mut egui::Ui, p: &mut LibraryPicker) {
    let t = Tokens::get();
    let present: Vec<Group> = p.shown().into_iter().map(|i| Group::of(list::kind_of(&p.tools[i]))).collect();
    ui.horizontal_wrapped(|ui| {
        for group in Group::ALL {
            let on = p.group == Some(group);
            if !on && !present.contains(&group) {
                continue;
            }
            let kind = group.picture();
            // The buttons don't wrap by themselves, and one past the edge would widen the panel.
            let words = ui.painter().layout_no_wrap(kind_label(kind).to_owned(), egui::FontId::proportional(t.font_label), t.form_ink);
            if ui.available_size_before_wrap().x < words.size().x + t.control_height + t.space_12 * 2.0 {
                ui.end_row();
            }
            if tip(ui_kit::icon_label_action(ui, kind_label(kind), Some(kind_icon(kind)), true, on), group.help()).clicked() {
                p.group = if on { None } else { Some(group) };
            }
        }
    });
}

/// "Diameter from __ to __".
fn range(ui: &mut egui::Ui, p: &mut LibraryPicker) {
    let t = Tokens::get();
    line(ui, |ui| {
        for (label, value, help) in [
            (tr!("ui.cam_tools_pick_from"), &mut p.from, tr!("ui.cam_tools_pick_from_help")),
            (tr!("ui.cam_tools_pick_to"), &mut p.to, tr!("ui.cam_tools_pick_to_help")),
        ] {
            ui.label(egui::RichText::new(label).size(t.font_label).color(t.form_dim));
            ui.push_id(label, |ui| {
                ui.allocate_ui(egui::vec2(t.control_height * 2.6, ui_kit::row_height()), |ui| ui_kit::text_field_tip(ui, value, "", help));
            });
        }
    });
}

/// The library's tools, one line each: tick, picture and name, diameter, stick-out, and the T
/// number it takes in this job once ticked.
fn rows(ui: &mut egui::Ui, doc: &Document, job: &[Value], shown: &[usize], p: &mut LibraryPicker) {
    let t = Tokens::get();
    let side = ui_kit::row_height();
    let columns = [
        ui_kit::Column::new(tr!("ui.cam_tools_pick_column_add"), 0.1).icon_only().min_content_width(side * 0.8),
        ui_kit::Column::new(tr!("ui.cam_tools_column_name"), 1.0).flex().min_content_width(side * 3.0),
        ui_kit::Column::new(tr!("ui.cam_tools_column_diameter"), 0.1).min_content_width(side * 1.9),
        ui_kit::Column::new(tr!("ui.cam_tools_column_stick_out"), 0.1).min_content_width(side * 1.9),
        ui_kit::Column::new(tr!("ui.cam_tools_pick_column_t"), 0.1).min_content_width(side * 2.2),
    ];
    let job_t: BTreeMap<&str, u32> = job.iter().filter_map(|t| Some((t["id"].as_str()?, number(t)?))).collect();
    let words = |ui: &mut egui::Ui, text: &str, ink: egui::Color32| {
        let rect = ui.available_rect_before_wrap();
        ui_kit::paint_text(ui, rect, text, egui::FontId::proportional(t.font_label), ink, false);
    };
    let empty = if p.tools.is_empty() && p.reading() { tr!("ui.cam_tools_pick_reading") } else { tr!("ui.cam_tools_none_found") };
    let mut press = None;
    let LibraryPicker { tools, tool_library, libraries, names, ticked, pockets, library: one, .. } = &mut *p;
    ui_kit::table_fitted(ui, "cam_tools_pick", &columns, empty, |ui, table| {
        table.headers(ui, |_, _| false);
        for i in shown {
            let Some(tool) = tools.get(*i) else { continue };
            let id = tool["id"].as_str().unwrap_or_default();
            let key = key_of(libraries, tool_library, tools, *i);
            let library = tool_library.get(*i).and_then(|l| names.get(*l).or(libraries.get(*l))).map_or("", String::as_str);
            let kind = list::kind_of(tool);
            let was = ticked.contains(&key);
            let mut on = was;
            // A row off the screen keeps its place and is not drawn: a shop's libraries hold a
            // thousand tools.
            let line = table.row_visible(ui, &key, was, false, |cells| {
                cells.cell(|ui| {
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(side * 0.6, side * 0.6), egui::Sense::hover());
                    ui_kit::checkbox_at(ui, rect, &list::name_of(tool), &mut on);
                });
                cells.cell(|ui| {
                    let from = (*one == 0 && !library.is_empty()).then_some((library, t.form_dim));
                    list::name_cell(ui, kind, &list::name_of(tool), was, from, false);
                });
                cells.cell(|ui| words(ui, &list::size_text(doc, &tool["diameter"]), t.form_ink));
                cells.cell(|ui| words(ui, &list::size_text(doc, &tool["body_length"]), t.form_ink));
                cells.cell(|ui| {
                    if was {
                        ui_kit::text_field_tip(ui, pockets.entry(key.clone()).or_default(), "T", tr!("ui.cam_tools_pick_pocket_help"));
                    } else if let Some(n) = job_t.get(id) {
                        words(ui, &tr!("ui.cam_tools_pick_in_job_as", number = &n.to_string()), t.agent_ok);
                    } else {
                        words(ui, &format!("T{}", tool["number"]), t.form_dim);
                    }
                });
            });
            // The hover says what a narrow panel cuts short.
            if line.hovered() {
                tip(line.clone(), &format!("{} ({})\n{library}", list::name_of(tool), kind_label(kind)));
            }
            if line.clicked() {
                on = !was;
            }
            if on != was {
                press = Some((*i, on));
            }
            // Adding it again would take the library's settings over the job's: say so first.
            let replaced = if was { replaced_settings(job, tool) } else { Vec::new() };
            if !replaced.is_empty() {
                let words = tr!("ui.cam_tools_pick_replaces", fields = &crate::manufacture_tools::settings(&json!(replaced)));
                let under = egui::Margin { left: 14, right: 12, top: 2, bottom: 8 };
                egui::Frame::NONE.inner_margin(under).show(ui, |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(words).size(t.font_small).color(t.warning)).wrap());
                });
            }
        }
    });
    if let Some((i, on)) = press {
        p.tick(job, i, on);
    }
}

/// Copy or move the ticked tools into another library (George, 2026-12-09).
fn copy_to(ui: &mut egui::Ui, p: &mut LibraryPicker, run: &mut Option<(&'static str, Value)>) {
    for (remove, label, icon, help) in [
        (false, tr!("ui.cam_tools_copy_to_library"), "copy", tr!("ui.cam_tools_copy_to_library_help")),
        (true, tr!("ui.cam_tools_move_to_library"), "move", tr!("ui.cam_tools_move_to_library_help")),
    ] {
        let button = tip(ui_kit::icon_label_action(ui, label, Some(icon), true, false), help);
        let items: Vec<_> =
            p.names.iter().take(p.shared).enumerate().map(|(i, name)| ui_kit::Item::action(&i.to_string(), name, "library")).collect();
        if let Some(to) = ui_kit::Menu::button_items(&button, &items).and_then(|i| i.id.parse::<usize>().ok()) {
            p.copy_to = to;
            match p.copy_command(remove) {
                Ok(params) => *run = Some(("cam.tools.library_copy", params)),
                Err(e) => p.error = Some(e),
            }
        }
    }
}

#[cfg(test)]
#[path = "manufacture_tool_picker_tests.rs"]
mod tests;
