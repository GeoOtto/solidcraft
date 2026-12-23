//! The setup form's Material rows (George, 2026-12-06: "if we don't have a material set in the
//! design properties, we should be able to set it in the setup"). The list comes from the shop's
//! materials file (`cam.materials`) in the tool library folder; a typed name or ProShop grade that
//! matches a material's name or alias picks it. The typed words are kept as the job's own
//! (`material_text`), so a material the file lacks is still recorded.

use serde_json::{Value, json};

use crate::SolveApp;
use crate::manufacture_page as page;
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

/// The Material rows, as typed.
#[derive(Clone, Debug, Default)]
pub struct MaterialFields {
    /// The material as the job or print names it ("6061-T6").
    pub text: String,
    /// 0: not in the list; `i`: `list[i - 1]`.
    pub pick: usize,
    pub list: Vec<Entry>,
    /// The folder the list was read from; `None` until read.
    read_from: Option<String>,
    /// Why the list is empty or short.
    pub note: Option<String>,
    /// The text the pick last followed, so a hand pick stands until the text changes.
    matched: String,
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

impl MaterialFields {
    /// The picked material's id.
    pub fn id(&self) -> Option<&str> {
        self.pick.checked_sub(1).and_then(|i| self.list.get(i)).map(|e| e.id.as_str())
    }

    /// Puts `read` in as the list, keeping the pick (a saved id the file lacks stays, marked).
    pub fn set_list(&mut self, read: Vec<Entry>) {
        let picked = self.id().map(str::to_string);
        self.list = read;
        self.pick = 0;
        if let Some(id) = picked {
            match self.list.iter().position(|e| e.id == id) {
                Some(i) => self.pick = i + 1,
                None => {
                    self.list.push(Entry { name: id.clone(), id, aliases: Vec::new(), missing: true });
                    self.pick = self.list.len();
                }
            }
        }
        // The text picks again against the new list.
        self.matched.clear();
        self.follow_text();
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
    let note = if answer["found"] == false {
        Some(tr!("ui.cam.material_no_file").to_string())
    } else if left_out > 0 {
        Some(tr!("ui.cam.material_left_out", n = &left_out.to_string()).to_string())
    } else {
        None
    };
    (list, note)
}

/// Reads the list again when the library folder changed since it was read.
pub fn refresh(app: &mut SolveApp, f: &mut MaterialFields) {
    let folder = app.preferences.cam_tool_library.trim().to_string();
    if f.read_from.as_deref() == Some(folder.as_str()) {
        return;
    }
    f.read_from = Some(folder.clone());
    if folder.is_empty() {
        f.set_list(Vec::new());
        f.note = None;
        return;
    }
    match app.session.execute("cam.materials", &json!({ "folder": folder })) {
        Ok(answer) => {
            let (list, note) = read_answer(&answer);
            f.set_list(list);
            f.note = note;
        }
        Err(e) => {
            f.set_list(Vec::new());
            f.note = Some(tr!("ui.cam.material_not_read", reason = &e.to_string()).to_string());
        }
    }
}

/// Draw the Material rows.
pub fn show(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut MaterialFields) {
    refresh(app, f);
    let names: Vec<String> = std::iter::once(tr!("ui.cam.material_not_listed").to_string())
        .chain(f.list.iter().map(|e| if e.missing { tr!("ui.cam.material_missing", id = &e.id).to_string() } else { e.name.clone() }))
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
    if let Some(note) = &f.note {
        ui_kit::text(ui, note, ui_kit::Text::Note("cam_material_note"));
    }
    // Once its list is there, the folder is changed in Preferences.
    if f.list.is_empty()
        && app.services.pick_folder.is_some()
        && ui_kit::icon_label_button(ui, tr!("ui.cam.material_folder"), "folder", true, false)
            .on_hover_text(tr!("ui.cam.material_no_folder"))
            .clicked()
    {
        let current = app.preferences.cam_tool_library.clone();
        app.pick_folder(&current, |app, path| {
            if let Some(p) = path {
                app.preferences.cam_tool_library = p;
            }
        });
    }
}

#[cfg(test)]
#[path = "manufacture_material_tests.rs"]
mod tests;
