//! The Manual NC form (plan "Manual NC finish", 2026-12-21): a line the program runs between two
//! operations, with no tool, speeds, heights or coolant. What it does is picked from a short list
//! and only that action's own boxes are shown. Nothing starts blank (George, 2026-12-17).

use serde_json::{Value, json};
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind as ValueKind;
use solidcraft_engine::doc::manufacture::model::manual::moves;

use crate::SolveApp;
use crate::length_input;
use crate::ui_kit;

/// What a Manual NC entry does, in the order the form lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManualChoice {
    OptionalStop,
    Stop,
    Dwell,
    Comment,
    Typed,
    BreakCheck,
}

impl ManualChoice {
    pub(crate) const ALL: [ManualChoice; 6] =
        [ManualChoice::OptionalStop, ManualChoice::Stop, ManualChoice::Dwell, ManualChoice::Comment, ManualChoice::Typed, ManualChoice::BreakCheck];

    fn label(self) -> &'static str {
        match self {
            ManualChoice::OptionalStop => tr!("ui.cam.manual.optional_stop"),
            ManualChoice::Stop => tr!("ui.cam.manual.stop"),
            ManualChoice::Dwell => tr!("ui.cam.manual.dwell"),
            ManualChoice::Comment => tr!("ui.cam.manual.comment"),
            ManualChoice::Typed => tr!("ui.cam.manual.typed"),
            ManualChoice::BreakCheck => tr!("ui.cam.manual.break_check"),
        }
    }

    fn tip(self) -> &'static str {
        match self {
            ManualChoice::OptionalStop => tr!("ui.cam.manual.optional_stop_tip"),
            ManualChoice::Stop => tr!("ui.cam.manual.stop_tip"),
            ManualChoice::Dwell => tr!("ui.cam.manual.dwell_tip"),
            ManualChoice::Comment => tr!("ui.cam.manual.comment_tip"),
            ManualChoice::Typed => tr!("ui.cam.manual.typed_tip"),
            ManualChoice::BreakCheck => tr!("ui.cam.manual.break_check_tip"),
        }
    }
}

/// The note a new stop or comment starts with.
pub(crate) const DEFAULT_NOTE: &str = "CHECK PART";
/// The seconds a new dwell starts with.
pub(crate) const DEFAULT_SECONDS: &str = "1";
/// The line new typed lines start with: an optional stop, which does nothing unless the operator
/// has Optional Stop on.
pub(crate) const DEFAULT_LINES: &str = "M01";
/// A new break check's tolerance, mm: 0.010 in (plan "Manual NC finish", open question 1).
pub(crate) const DEFAULT_BREAK_TOLERANCE_MM: f64 = 0.254;

/// A Manual NC entry being made or changed.
#[derive(Clone, Debug, PartialEq)]
pub struct ManualForm {
    pub setup: String,
    /// The entry being changed; `None` for a new one.
    pub editing: Option<String>,
    /// Where a new entry goes: before this operation; at the end of the setup when `None`.
    pub before: Option<String>,
    pub choice: ManualChoice,
    pub name: String,
    /// The name was typed, so it no longer follows the action.
    pub name_typed: bool,
    pub stop_note: String,
    pub comment: String,
    pub seconds: String,
    pub lines: String,
    /// The tool a break check checks: `None` for the tool of the operation before it.
    pub tool: Option<String>,
    pub tolerance: String,
}

impl ManualForm {
    /// A new entry in `setup`, right after operation `after` (at the end when `None` or not in
    /// the setup), with every box filled in.
    #[must_use]
    pub fn new(doc: &Document, program: &Value, setup: &str, after: Option<&str>) -> Self {
        let ops = setup_ops(program, setup);
        let before = after.and_then(|a| ops.iter().position(|o| o == a)).and_then(|i| ops.get(i + 1)).cloned();
        let mut f = ManualForm {
            setup: setup.to_string(),
            editing: None,
            before,
            choice: ManualChoice::OptionalStop,
            name: String::new(),
            name_typed: false,
            stop_note: DEFAULT_NOTE.into(),
            comment: DEFAULT_NOTE.into(),
            seconds: DEFAULT_SECONDS.into(),
            lines: DEFAULT_LINES.into(),
            tool: None,
            tolerance: length_input::shown(doc, DEFAULT_BREAK_TOLERANCE_MM),
        };
        f.name = f.default_name(program);
        f
    }

    /// The form for the saved Manual NC entry `id`; `None` when `id` is not one.
    #[must_use]
    pub fn edit(doc: &Document, program: &Value, id: &str) -> Option<Self> {
        let (setup, op) = program["setups"].as_array()?.iter().find_map(|s| {
            s["operations"].as_array()?.iter().find(|o| o["id"] == id).map(|o| (s["id"].as_str().unwrap_or_default().to_string(), o.clone()))
        })?;
        let kind = &op["kind"];
        if kind["strategy"] != "manual_nc" {
            return None;
        }
        let mut f = ManualForm::new(doc, program, &setup, None);
        f.editing = Some(id.to_string());
        f.before = None;
        let text = |key: &str| kind[key].as_str().unwrap_or_default().to_string();
        f.choice = match kind["action"].as_str()? {
            "optional_stop" => ManualChoice::OptionalStop,
            "stop" => {
                f.stop_note = text("text");
                ManualChoice::Stop
            }
            "dwell" => {
                f.seconds = kind["seconds"].as_f64().map(|s| s.to_string()).unwrap_or_default();
                ManualChoice::Dwell
            }
            "comment" => {
                f.comment = text("text");
                ManualChoice::Comment
            }
            "pass_through" => {
                f.lines = kind["lines"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("\n");
                ManualChoice::Typed
            }
            "break_check" => {
                f.tool = kind["tool"].as_str().map(str::to_string);
                if let Some(mm) = kind["tolerance"].as_f64() {
                    f.tolerance = length_input::shown(doc, mm);
                }
                ManualChoice::BreakCheck
            }
            _ => return None,
        };
        f.name = op["name"].as_str().unwrap_or_default().to_string();
        // A name the engine gave ("Manual NC", "Manual NC 2") was not typed: it follows the action.
        f.name_typed = f.name != f.default_name(program) && !is_engine_name(&f.name);
        Some(f)
    }

    /// The typed lines, one per line, blank lines left out.
    fn typed_lines(&self) -> Vec<String> {
        self.lines.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()
    }

    /// The name that follows the action: "Optional stop", "Stop: CHECK PART", "Dwell 1 s",
    /// "Note: CHECK PART", "Typed lines (1)", "Break check T5".
    #[must_use]
    pub fn default_name(&self, program: &Value) -> String {
        match self.choice {
            ManualChoice::OptionalStop => tr!("ui.cam.manual.optional_stop").to_string(),
            ManualChoice::Stop if self.stop_note.trim().is_empty() => tr!("ui.cam.manual.stop").to_string(),
            ManualChoice::Stop => tr!("ui.cam.manual.name_stop", note = &self.stop_note.trim().to_uppercase()).to_string(),
            ManualChoice::Dwell => tr!("ui.cam.manual.name_dwell", seconds = self.seconds.trim()).to_string(),
            ManualChoice::Comment => tr!("ui.cam.manual.name_note", note = &self.comment.trim().to_uppercase()).to_string(),
            ManualChoice::Typed => tr!("ui.cam.manual.name_typed", lines = &self.typed_lines().len().to_string()).to_string(),
            ManualChoice::BreakCheck => match self.checked_tool(program) {
                Some(n) => tr!("ui.cam.manual.name_break_check_tool", tool = &n.to_string()).to_string(),
                None => tr!("ui.cam.manual.break_check").to_string(),
            },
        }
    }

    /// The number of the tool a break check checks: the one picked, or the tool of the operation
    /// before it in the setup (as the engine finds it, plan "Manual NC finish").
    fn checked_tool(&self, program: &Value) -> Option<u64> {
        let id = match &self.tool {
            Some(t) => Some(t.clone()),
            None => {
                let ops: Vec<&Value> = program["setups"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|s| s["id"] == self.setup.as_str())
                    .flat_map(|s| s["operations"].as_array().into_iter().flatten())
                    .collect();
                let end = match (&self.editing, &self.before) {
                    (Some(id), _) | (None, Some(id)) => ops.iter().position(|o| o["id"] == id.as_str()).unwrap_or(ops.len()),
                    (None, None) => ops.len(),
                };
                // Probe operations are passed over, as the engine does: a probe never goes to
                // the tool setter (Vera on #604).
                ops.iter()
                    .take(end)
                    .rev()
                    .filter(|o| o["suppressed"] != true && o["kind"]["strategy"] != "manual_nc" && o["kind"]["strategy"] != "probe")
                    .filter_map(|o| o["tool"].as_str().filter(|t| !t.is_empty()))
                    .find(|t| !is_probe(program, t))
                    .map(str::to_string)
            }
        }?;
        program["tools"].as_array()?.iter().find(|t| t["id"] == id.as_str())?["number"].as_u64()
    }

    /// What the entry can do: a tool break check only where the setup's machine has a tool setter
    /// (or nobody has said). One already saved stays listed, with why the post leaves it out.
    fn choices(&self, program: &Value) -> Vec<ManualChoice> {
        let no_setter = has_no_tool_setter(program, &self.setup) && self.choice != ManualChoice::BreakCheck;
        ManualChoice::ALL.into_iter().filter(|c| !(no_setter && *c == ManualChoice::BreakCheck)).collect()
    }

    /// Why the post leaves out the break check, if it does: a machine with no tool setter, a probe
    /// or a hand-loaded tool (cam-post `break_check_tool`).
    fn left_out_why(&self, program: &Value) -> Option<&'static str> {
        if has_no_tool_setter(program, &self.setup) {
            return Some(tr!("ui.cam.manual.no_tool_setter"));
        }
        let id = self.tool.as_deref()?;
        if is_probe(program, id) {
            Some(tr!("ui.cam.manual.tool_probe"))
        } else if is_hand_loaded(program, id) {
            Some(tr!("ui.cam.manual.tool_hand_loaded"))
        } else {
            None
        }
    }

    /// The operation's `kind` as `cam.operation.create` takes it, or why it can't be saved.
    ///
    /// # Errors
    /// A dwell or a tolerance that does not read as a number.
    pub fn kind(&self, doc: &Document) -> Result<Value, String> {
        let base = json!({"kind": "three_axis", "strategy": "manual_nc"});
        let mut kind = base.as_object().cloned().unwrap_or_default();
        let action = match self.choice {
            ManualChoice::OptionalStop => json!({"action": "optional_stop"}),
            ManualChoice::Stop => json!({"action": "stop", "text": self.stop_note.trim()}),
            ManualChoice::Comment => json!({"action": "comment", "text": self.comment.trim()}),
            ManualChoice::Dwell => {
                let seconds: f64 = self
                    .seconds
                    .trim()
                    .parse()
                    .map_err(|_| tr!("ui.cam_op_bad_value", field = tr!("ui.cam.manual.seconds"), reason = self.seconds.trim()).to_string())?;
                json!({"action": "dwell", "seconds": seconds})
            }
            ManualChoice::Typed => json!({"action": "pass_through", "lines": self.typed_lines()}),
            ManualChoice::BreakCheck => {
                let mm = length_input::eval(doc, &self.tolerance, ValueKind::Length)
                    .map_err(|e| tr!("ui.cam_op_bad_value", field = tr!("ui.cam.manual.tolerance"), reason = &e.to_string()).to_string())?;
                json!({"action": "break_check", "tool": self.tool, "tolerance": mm})
            }
        };
        if let Some(a) = action.as_object() {
            kind.extend(a.clone());
        }
        Ok(Value::Object(kind))
    }

    /// The command that saves the form and its parameters, or why it can't.
    ///
    /// # Errors
    /// As [`ManualForm::kind`].
    pub fn save(&self, doc: &Document) -> Result<(&'static str, Value), String> {
        let kind = self.kind(doc)?;
        let name = self.name.trim();
        Ok(match &self.editing {
            Some(id) => {
                let mut p = json!({"operation": id, "kind": kind, "name": name});
                let m = &doc.manufacture;
                let op = m.find_operation(id).and_then(|(si, oi)| m.setups.get(si)?.operations.get(oi));
                // Pasted from elsewhere: saving it is having read its lines.
                if op.is_some_and(|o| o.pasted.is_some()) {
                    p["looked_at"] = json!(true);
                }
                ("cam.operation.update", p)
            }
            None => {
                let mut p = json!({"setup": self.setup, "kind": kind, "name": name});
                if let Some(b) = &self.before {
                    p["before"] = json!(b);
                }
                ("cam.operation.create", p)
            }
        })
    }
}

/// The operation ids of `setup`, in order.
fn setup_ops(program: &Value, setup: &str) -> Vec<String> {
    program["setups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["id"] == setup)
        .flat_map(|s| s["operations"].as_array().into_iter().flatten())
        .filter_map(|o| o["id"].as_str().map(str::to_string))
        .collect()
}

fn tip<R>(ui: &mut egui::Ui, text: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui_kit::with_row_label_tooltip(ui, text, add)
}

/// Draws the form; `false` once it is saved or cancelled.
pub fn show(
    app: &SolveApp,
    ui: &mut egui::Ui,
    program: &Value,
    f: &mut ManualForm,
    run: &mut Option<(&'static str, Value)>,
    error: &mut Option<String>,
) -> bool {
    let doc = &app.session.doc;
    let title = if f.editing.is_some() { tr!("ui.cam.manual.edit") } else { tr!("cmd.cam.operation.manual_nc") };
    ui_kit::text(ui, title, ui_kit::Text::Heading("cam_manual_nc"));
    let choices = f.choices(program);
    let labels: Vec<&str> = choices.iter().map(|c| c.label()).collect();
    let mut index = choices.iter().position(|c| *c == f.choice).unwrap_or(0);
    tip(ui, f.choice.tip(), |ui| ui_kit::choice_row(ui, tr!("ui.cam.manual.what"), "cam_manual_what", &mut index, &labels));
    f.choice = choices.get(index).copied().unwrap_or(ManualChoice::OptionalStop);
    match f.choice {
        ManualChoice::OptionalStop => {}
        ManualChoice::Stop => {
            tip(ui, tr!("ui.cam.manual.note_tip"), |ui| ui_kit::text_row(ui, tr!("ui.cam.manual.note"), &mut f.stop_note, ""));
        }
        ManualChoice::Comment => {
            tip(ui, tr!("ui.cam.manual.note_tip"), |ui| ui_kit::text_row(ui, tr!("ui.cam.manual.note"), &mut f.comment, ""));
        }
        ManualChoice::Dwell => {
            tip(ui, tr!("ui.cam.manual.seconds_tip"), |ui| ui_kit::text_row(ui, tr!("ui.cam.manual.seconds"), &mut f.seconds, ""));
        }
        ManualChoice::Typed => {
            tip(ui, tr!("ui.cam.manual.lines_tip"), |ui| {
                ui_kit::multiline_text_field(ui, tr!("ui.cam.manual.lines"), ui.make_persistent_id("cam_manual_lines"), &mut f.lines)
            });
            if moves(&f.typed_lines()) {
                ui_kit::status_line(ui, tr!("ui.cam.manual.lines_move"), ui_kit::StatusTone::Warning);
            }
        }
        ManualChoice::BreakCheck => {
            let tools: Vec<(String, String)> = program["tools"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| {
                    let id = t["id"].as_str()?.to_string();
                    // Probes and hand-loaded tools can't be checked (#604); one already saved
                    // stays shown, with why the post leaves it out.
                    if (is_probe(program, &id) || is_hand_loaded(program, &id)) && f.tool.as_deref() != Some(id.as_str()) {
                        return None;
                    }
                    let shown = format!("T{} {}", t["number"].as_u64().unwrap_or_default(), t["description"].as_str().unwrap_or_default());
                    Some((id, shown))
                })
                .collect();
            let mut shown: Vec<&str> = vec![tr!("ui.cam.manual.tool_before")];
            shown.extend(tools.iter().map(|(_, s)| s.as_str()));
            let mut at = f.tool.as_ref().and_then(|id| tools.iter().position(|(t, _)| t == id)).map_or(0, |i| i + 1);
            tip(ui, tr!("ui.cam.manual.tool_tip"), |ui| ui_kit::choice_row(ui, tr!("ui.cam.manual.tool"), "cam_manual_tool", &mut at, &shown));
            f.tool = at.checked_sub(1).and_then(|i| tools.get(i)).map(|(id, _)| id.clone());
            tip(ui, tr!("ui.cam.manual.tolerance_tip"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam.manual.tolerance"), &mut f.tolerance));
            if f.checked_tool(program).is_none() {
                ui_kit::status_line(ui, tr!("ui.cam.manual.no_tool_before"), ui_kit::StatusTone::Warning);
            }
            if let Some(why) = f.left_out_why(program) {
                ui_kit::status_line(ui, why, ui_kit::StatusTone::Warning);
            }
        }
    }
    if !f.name_typed {
        f.name = f.default_name(program);
    }
    let before = f.name.clone();
    tip(ui, tr!("ui.cam.manual.name_tip"), |ui| ui_kit::text_row(ui, tr!("ui.cam.name"), &mut f.name, ""));
    if f.name != before {
        f.name_typed = true;
    }
    crate::manufacture_window::form_buttons(ui, || f.save(doc), run, error)
}

/// The program's tool `id`, as `cam.program` lists it.
fn tool_of<'a>(program: &'a Value, id: &str) -> Option<&'a Value> {
    program["tools"].as_array()?.iter().find(|t| t["id"] == id)
}

/// Whether the machine of `setup` is known to have no tool setter on its table.
fn has_no_tool_setter(program: &Value, setup: &str) -> bool {
    let find = |list: &str, id: &Value| program[list].as_array().and_then(|l| l.iter().find(|x| x["id"] == *id));
    find("setups", &json!(setup)).and_then(|s| find("machines", &s["machine"])).is_some_and(|m| m["tool_setter"] == false)
}

/// Whether tool `id` is a probe.
fn is_probe(program: &Value, id: &str) -> bool {
    tool_of(program, id).is_some_and(|t| t["kind"] == "probe")
}

/// Whether tool `id` is loaded by hand (no tool changer pocket).
fn is_hand_loaded(program: &Value, id: &str) -> bool {
    tool_of(program, id).is_some_and(|t| t["manual_tool_change"] == true)
}

/// Whether `name` is one the engine gives an entry made without a name: "Manual NC", or
/// "Manual NC 2" when there are several (`cam.operation.manual_nc`).
fn is_engine_name(name: &str) -> bool {
    name.strip_prefix("Manual NC")
        .is_some_and(|rest| rest.is_empty() || rest.strip_prefix(' ').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
}

#[cfg(test)]
#[path = "manufacture_manual_form_tests.rs"]
mod tests;
