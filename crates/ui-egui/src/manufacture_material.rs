//! The setup form's Material rows (George, 2026-12-06: "if we don't have a material set in the
//! design properties, we should be able to set it in the setup"). The list (`cam.materials`) is the
//! shop's materials file in the tool library folder, then the common materials; a typed name or ProShop grade that
//! matches a material's name or alias picks it. The typed words are kept as the job's own
//! (`material_text`), so a material the file lacks is still recorded.

use std::sync::{Arc, OnceLock};

use serde_json::{Value, json};
use solidcraft_cam_library::common;
use solidcraft_cam_library::materials::Material;
use solidcraft_engine::Session;

use crate::SolveApp;
use crate::manufacture_page as page;
use crate::manufacture_shop_feeds as shop_feeds;
use crate::manufacture_shop_folder as shop_folder;
use crate::ui_kit;

/// How a name is compared: the tool library's own rule (`cam_library::materials::normalise`,
/// checked equal in the tests), spaces collapsed and case ignored.
fn normalise(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// One material of the list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub aliases: Vec<String>,
    /// A saved id the file doesn't hold (or no file is read): kept as it is.
    pub missing: bool,
}

/// What `cam.materials` answered, or why it didn't; `None` when nothing came back.
type Read = Option<Result<Value, String>>;

/// The Material rows, as typed.
#[derive(Clone, Debug, Default)]
pub struct MaterialFields {
    /// The material as the job or print names it ("6061-T6").
    pub text: String,
    /// 0: not in the list; `i`: `list[i - 1]`.
    pub pick: usize,
    pub list: Vec<Entry>,
    /// The folder the list was asked of; `None` until asked.
    pub(crate) read_from: Option<String>,
    /// The answer on its way, and since when.
    waiting: Option<(Arc<OnceLock<Read>>, web_time::Instant)>,
    /// Why the shop's own materials are missing from the list.
    pub note: Option<String>,
    /// The text the pick last followed, so a hand pick stands until the text changes.
    matched: String,
    /// The material the text picked.
    text_pick: Option<String>,
    /// The setup is being edited: both values are sent, and blank clears.
    editing: bool,
}

/// A new setup: the design's own material of the first part body, when one is set.
pub fn new_fields(doc: &solidcraft_engine::doc::Document, part: &[String]) -> MaterialFields {
    let text = part.iter().find_map(|b| doc.materials.get(b)).cloned().unwrap_or_default();
    MaterialFields { text, ..Default::default() }
}

/// An existing setup's saved material.
pub fn edit_fields(setup: &Value) -> MaterialFields {
    let text = setup["material_text"].as_str().unwrap_or_default().to_string();
    let mut f = MaterialFields { matched: text.clone(), text, editing: true, ..Default::default() };
    if let Some(id) = setup["material"].as_str().filter(|id| !id.is_empty()) {
        f.list.push(Entry { id: id.into(), name: id.into(), aliases: Vec::new(), missing: true });
        f.pick = 1;
    }
    f
}

/// A new setup of `part` after `last`: the material that one is cut in, when it names any. For
/// another part of the design, that part's own material goes first.
pub fn next_fields(doc: &solidcraft_engine::doc::Document, part: &[String], last: &Value) -> MaterialFields {
    let own = new_fields(doc, part);
    let was = edit_fields(last);
    let mut of: Vec<&str> = last["part_bodies"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let mut now: Vec<&str> = part.iter().map(String::as_str).collect();
    of.sort_unstable();
    now.sort_unstable();
    let none = was.pick == 0 && was.text.trim().is_empty();
    if none || (of != now && !own.text.trim().is_empty()) { own } else { MaterialFields { editing: false, ..was } }
}

impl MaterialFields {
    /// The picked material's id.
    pub fn id(&self) -> Option<&str> {
        self.pick.checked_sub(1).and_then(|i| self.list.get(i)).map(|e| e.id.as_str())
    }

    /// Puts `read` in as the list. A saved or hand pick stays: one the shop's file lacks is put in
    /// by its common name, else marked. Only a pick the text made is made again from the text.
    pub fn set_list(&mut self, read: Vec<Entry>) {
        let picked = self.id().map(str::to_string);
        self.list = read;
        self.pick = 0;
        let Some(id) = picked.filter(|id| self.text_pick.as_deref() != Some(id)) else {
            self.matched.clear();
            self.follow_text();
            return;
        };
        self.pick = 1 + self.list.iter().position(|e| e.id == id).unwrap_or_else(|| {
            let kept = built_in().into_iter().find(|e| e.id == id);
            self.list.push(kept.unwrap_or_else(|| Entry { name: id.clone(), id, aliases: Vec::new(), missing: true }));
            self.list.len() - 1
        });
    }

    /// Puts an answer in as the list, with a note when it is short or didn't come.
    fn take(&mut self, answer: Read) {
        let (list, note) = match answer {
            Some(Ok(answer)) => read_answer(&answer),
            Some(Err(why)) if why != shop_folder::away() => (built_in(), Some(tr!("ui.cam.material_not_read", reason = &why).to_string())),
            _ => (built_in(), Some(shop_folder::away())),
        };
        self.set_list(list);
        self.note = note;
    }

    /// A changed text that names a material (by name or alias) picks it.
    pub fn follow_text(&mut self) {
        if self.text == self.matched {
            return;
        }
        self.matched = self.text.clone();
        let want = normalise(&self.text);
        if want.is_empty() {
            return;
        }
        let hit = self.list.iter().position(|e| !e.missing && (normalise(&e.name) == want || e.aliases.iter().any(|a| normalise(a) == want)));
        if let Some(i) = hit {
            self.pick = i + 1;
            self.text_pick = self.id().map(str::to_string);
        }
    }

    /// Adds `material` and `material_text` to a setup command's parameters: on a new setup only
    /// what is set, on an edit both (blank clears).
    pub fn params(&self, p: &mut serde_json::Map<String, Value>) {
        let id = self.id().unwrap_or_default();
        let text = self.text.trim();
        if self.editing || !id.is_empty() {
            p.insert("material".into(), json!(id));
        }
        if self.editing || !text.is_empty() {
            p.insert("material_text".into(), json!(text));
        }
    }
}

/// The common materials, for a shop whose folder isn't set or can't be read.
fn built_in() -> Vec<Entry> {
    let known = |m: &Material| Entry { id: m.id.clone(), name: m.name.clone(), aliases: m.aliases.clone(), missing: false };
    common::common().materials.iter().map(known).collect()
}

/// The list read from the `cam.materials` answer, and a note when something is short.
pub fn read_answer(answer: &Value) -> (Vec<Entry>, Option<String>) {
    let list: Vec<Entry> = answer["materials"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            Some(Entry {
                id: m["id"].as_str()?.to_string(),
                name: m["name"].as_str()?.to_string(),
                aliases: m["aliases"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect(),
                missing: false,
            })
        })
        .collect();
    let left_out = answer["problems"].as_array().map_or(0, Vec::len);
    // A folder with no materials file is not a fault: the common ones are listed.
    let note = (left_out > 0).then(|| tr!("ui.cam.material_left_out", n = &left_out.to_string()).to_string());
    (list, note)
}

/// Reads the list again when the library folder changed since it was asked; the common materials are
/// there from the start. The folder is on a shared drive, so with `ctx` it is read beside the window
/// and the rows are typed in meanwhile; without it (and in the browser) the answer is there at once.
pub fn refresh(app: &SolveApp, ctx: Option<&egui::Context>, f: &mut MaterialFields) {
    let folder = app.preferences.cam_tool_library.trim();
    if f.read_from.as_deref() == Some(folder) {
        let Some((slot, since)) = &f.waiting else { return };
        if let Some(answer) = slot.get().cloned() {
            f.waiting = None;
            f.take(answer);
        } else if f.note.is_none() {
            let left = shop_feeds::GIVE_UP.saturating_sub(since.elapsed());
            if left.is_zero() {
                // The list still comes in if the drive answers later.
                f.note = Some(shop_folder::away());
            } else if let Some(ctx) = ctx {
                ctx.request_repaint_after(left);
            }
        }
        return;
    }
    f.read_from = Some(folder.to_owned());
    (f.waiting, f.note) = (None, None);
    if folder.is_empty() || f.list.iter().all(|e| e.missing) {
        f.set_list(built_in());
    }
    if folder.is_empty() {
        return;
    }
    let p = json!({ "folder": folder });
    // Only the folder is read, so the question needs no design.
    let from = folder.to_owned();
    let ask = move || Some(Session::default().execute("cam.materials", &p).map_err(|e| shop_folder::why(&from, &e.to_string())));
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(ctx) = ctx {
        match shop_feeds::beside(ctx, ask) {
            Some(slot) => f.waiting = Some((slot, web_time::Instant::now())),
            // Too many reads are stuck on the drive already: asked again on a later frame.
            None => {
                f.read_from = None;
                f.note = Some(shop_folder::away());
                ctx.request_repaint_after(shop_feeds::GIVE_UP);
            }
        }
        return;
    }
    #[cfg(target_arch = "wasm32")]
    let _ = ctx;
    f.take(ask());
}

/// Draw the Material rows.
pub fn show(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut MaterialFields) {
    // Finds the shop's tool library folder by itself where Preferences names none.
    let _ = crate::manufacture_tool_shelf::place(app, ui.ctx());
    refresh(app, Some(ui.ctx()), f);
    // While the list is on its way nothing is known to be missing from it.
    let names: Vec<String> = std::iter::once(tr!("ui.cam.material_not_listed").to_string())
        .chain(
            f.list
                .iter()
                .map(|e| if e.missing && f.waiting.is_none() { tr!("ui.cam.material_missing", id = &e.id).to_string() } else { e.name.clone() }),
        )
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    page::pair(
        ui,
        f,
        |ui, f| {
            ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.material_tip"), |ui| {
                ui_kit::choice_row(ui, tr!("ui.cam.material"), "cam_setup_material", &mut f.pick, &names);
            });
        },
        |ui, f| {
            ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.material_text_tip"), |ui| {
                ui_kit::text_row(ui, tr!("ui.cam.material_text"), &mut f.text, tr!("ui.cam.on_machine_hint"));
            });
        },
    );
    f.follow_text();
    // What the typed words are cut as, so a grade the list lacks isn't taken for unknown.
    if f.pick == 0
        && let Some((group, _)) = solidcraft_engine::cmd::manufacture_feeds::material_group(&f.text)
    {
        ui_kit::text(ui, &tr!("ui.cam.material_cut_as", group = group), ui_kit::Text::Note("cam_material_cut_as"));
    }
    // A folder out of reach is said once, at the top of the form.
    if let Some(note) = f.note.as_ref().filter(|n| **n != shop_folder::away()) {
        ui_kit::text(ui, note, ui_kit::Text::Note("cam_material_note"));
    }
}

#[cfg(test)]
#[path = "manufacture_material_tests.rs"]
mod tests;
