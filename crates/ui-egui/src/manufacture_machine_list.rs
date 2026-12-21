//! The box under Post that makes the job's tools the setup machine's tool list (George,
//! 2026-12-21: "a ticked box at Post, on by default"; plan `cam-plan/Plan - Machine tool lists
//! that stay true (2026-12-21).md`, step 5).
//!
//! The box shows only when the setup's machine has a tool library in the shop's library folder
//! and the job changes something in it: the Load, Swap and Edited lines `cam.tools.machine_loadout`
//! finds are listed under it. After a post that wrote a program, with the box ticked,
//! `cam.tools.make_machine_current` writes the posted tools into the machine's library. That
//! never holds the post: a write that fails, or a pocket it leaves out, is a named red line on the
//! post's answer, and the program is as it was written.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::manufacture_actions::{Outcome, Revision, Tone};
use crate::{SolveApp, tr, ui_kit};

/// How long a read of the machine's tool list is shown before it is read again, seconds: another
/// PC may change the shared library file at any time.
const READ_AGAIN: f64 = 30.0;

/// The most change lines listed under the box; the rest are counted.
const SHOWN_LINES: usize = 8;

/// The box's state, kept with the Simulate and Post buttons.
#[derive(Default)]
pub(crate) struct MachineList {
    /// Setups whose box was unticked (ticked by default).
    unticked: BTreeSet<String>,
    /// The machine's tool list as last read.
    read: Option<Read>,
    /// A post's answer that waits to be made the machine's list: (setup, the answer).
    pub(crate) posted: Option<(String, Value)>,
    /// What the last write did, for its setup: the lines shown under the post's answer.
    written: Option<(String, Vec<String>)>,
    /// (setup, library folder) pairs whose list this job was told it has seen
    /// (`cam.tools.machine_seen`), asked once each.
    seeded: BTreeSet<(String, String)>,
}

/// One read of `cam.tools.machine_loadout`.
struct Read {
    setup: String,
    revision: Revision,
    /// The frame time it was read at.
    at: f64,
    loadout: Result<Value, String>,
}

/// The library folder and the setup machine's name, when the setup's machine has a tool library
/// and the shop's library folder is set.
fn library_of(app: &SolveApp, setup: &str) -> Option<(String, String)> {
    let m = &app.session.doc.manufacture;
    let machine = m.setup(setup).and_then(|s| s.machine.as_deref()).and_then(|id| m.machines.iter().find(|x| x.id == id))?;
    machine.tool_library.as_ref()?;
    let folder = app.preferences.cam_tool_library.trim();
    (!folder.is_empty()).then(|| (folder.to_string(), machine.name.clone()))
}

/// A job tool's words for a line: its description, else its id.
fn tool_words(app: &SolveApp, id: &str) -> String {
    app.session
        .doc
        .manufacture
        .tools
        .iter()
        .find(|t| t.id == id)
        .map(|t| t.description.trim().to_string())
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| id.to_string())
}

/// The Load, Swap and Edited lines of a `cam.tools.machine_loadout` answer, in its order, and the
/// pockets it would leave out with why. Same tools say nothing.
pub(crate) fn change_lines(loadout: &Value, tool_words: &dyn Fn(&str) -> String) -> Vec<String> {
    let Some(marks) = loadout.get("marks").and_then(Value::as_array) else { return Vec::new() };
    let mut lines = Vec::new();
    for m in marks {
        let field = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or_default();
        let number = m.get("number").and_then(Value::as_u64).map_or_else(|| "?".to_string(), |n| n.to_string());
        let tool = tool_words(field("tool"));
        let line = match field("mark") {
            "load" => tr!("manufacture.machine_list.load", number = &number, tool = &tool).to_string(),
            "swap" => {
                let replaces = machine_tool_words(loadout, field("replaces"));
                tr!("manufacture.machine_list.swap", number = &number, tool = &tool, replaces = &replaces).to_string()
            }
            "edited" => {
                // The engine's shop words, in inches ("stick-out 1.2500 -> 1.3750 in"); the bare
                // setting names only from an engine that has none.
                let words = |k: &str| -> Vec<&str> {
                    m.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default()
                };
                let changes = words("changes");
                let fields = if changes.is_empty() { words("fields").join(", ") } else { changes.join("; ") };
                tr!("manufacture.machine_list.edited", number = &number, tool = &tool, fields = &fields).to_string()
            }
            "left_out" => tr!("manufacture.machine_list.left_out", number = &number, tool = &tool, why = field("why")).to_string(),
            _ => continue,
        };
        lines.push(line);
    }
    lines
}

/// The machine list's tool `id` in words: its description from the answer's `tools`, else its id.
fn machine_tool_words(loadout: &Value, id: &str) -> String {
    let found = loadout.get("tools").and_then(Value::as_array).and_then(|a| a.iter().find(|t| t.get("id").and_then(Value::as_str) == Some(id)));
    found
        .and_then(|t| t.get("description").and_then(Value::as_str))
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map_or_else(|| if id.is_empty() { "?".to_string() } else { id.to_string() }, str::to_string)
}

/// Whether the answer changes anything in the machine's list: a Load, Swap or Edited mark.
fn changes_something(loadout: &Value) -> bool {
    loadout
        .get("marks")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|m| matches!(m.get("mark").and_then(Value::as_str), Some("load" | "swap" | "edited"))))
}

/// The machine's tool list for `setup`, read again when the design changed or it is old.
fn loadout(app: &mut SolveApp, setup: &str, folder: &str, now: f64) -> Option<Result<Value, String>> {
    let revision = (app.session.uid, app.session.doc_revision());
    let fresh = app
        .manufacture_actions
        .machine_list
        .read
        .as_ref()
        .is_some_and(|r| r.setup == setup && r.revision == revision && now - r.at < READ_AGAIN && now >= r.at);
    if !fresh {
        let loadout = app.session.execute("cam.tools.machine_loadout", &json!({ "folder": folder, "setup": setup })).map_err(|e| e.to_string());
        app.manufacture_actions.machine_list.read = Some(Read { setup: setup.to_string(), revision, at: now, loadout });
    }
    app.manufacture_actions.machine_list.read.as_ref().map(|r| r.loadout.clone())
}

/// Draws the box for `setup` under the Post button, with the lines it would write. Nothing when
/// the machine has no tool library or the job changes nothing in it.
pub(crate) fn show_box(app: &mut SolveApp, ui: &mut egui::Ui, setup: &str) {
    let Some((folder, machine)) = library_of(app, setup) else { return };
    let now = ui.input(|i| i.time);
    let Some(read) = loadout(app, setup, &folder, now) else { return };
    let mut read = read;
    // The list is on screen now, so the job has seen it (Fern's rule for the Tools section, and
    // the look Verify Vera's condition 4 on #587 is about): it is remembered once per setup and
    // folder, never at the Post press, and a design change never remembers it over a newer file.
    let unseen = read.as_ref().is_ok_and(|v| v.get("seen").and_then(Value::as_bool) == Some(false));
    if unseen && app.manufacture_actions.machine_list.seeded.insert((setup.to_string(), folder.clone())) {
        let _ = app.run("cam.tools.machine_seen", json!({ "folder": folder, "setup": setup }));
        app.manufacture_actions.machine_list.read = None;
        match loadout(app, setup, &folder, now) {
            Some(again) => read = again,
            None => return,
        }
    }
    let loadout = match read {
        Ok(v) => v,
        Err(e) => {
            ui_kit::status_line(ui, &tr!("manufacture.machine_list.unread", machine = &machine, why = &e), ui_kit::StatusTone::Dim);
            return;
        }
    };
    if !changes_something(&loadout) {
        return;
    }
    let mut on = !app.manufacture_actions.machine_list.unticked.contains(setup);
    if ui_kit::checkbox(ui, &tr!("manufacture.machine_list.make_current", machine = &machine), &mut on)
        .on_hover_text(tr!("manufacture.machine_list.make_current_hover", machine = &machine).to_string())
        .changed()
    {
        let unticked = &mut app.manufacture_actions.machine_list.unticked;
        if on {
            unticked.remove(setup);
        } else {
            unticked.insert(setup.to_string());
        }
    }
    let words = |id: &str| tool_words(app, id);
    let lines = change_lines(&loadout, &words);
    for line in lines.iter().take(SHOWN_LINES) {
        ui_kit::status_line(ui, line, ui_kit::StatusTone::Dim);
    }
    let more = lines.len().saturating_sub(SHOWN_LINES);
    if more > 0 {
        ui_kit::status_line(ui, &tr!("manufacture.output.more_notes", count = &more.to_string()), ui_kit::StatusTone::Dim);
    }
}

/// What a post leaves for the machine's list: the job tools it wrote and the program's name, or
/// `None` when it wrote no program (stopped, or nothing could be posted).
pub(crate) fn posted_tools(answer: &Value) -> Option<(Vec<String>, String)> {
    if answer.get("held").and_then(Value::as_bool).unwrap_or(false) || answer.get("program").and_then(Value::as_str).is_none() {
        return None;
    }
    let tools: Vec<String> =
        answer.get("tools").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
    let job = answer.get("job").and_then(Value::as_str).unwrap_or_default().to_string();
    (!tools.is_empty()).then_some((tools, job))
}

/// Folds `cam.tools.make_machine_current`'s answer into the post's: a failed write and each
/// pocket left out are red lines at the top (the program is as it was written), but for a tool
/// loaded by hand (`hand_loaded`), which never has a pocket and is a plain line (Verify Vera,
/// #587); what was written and the backup are the returned lines, shown under the answer.
pub(crate) fn fold_into(last: &mut Outcome, machine: &str, answer: Result<Value, String>, hand_loaded: &dyn Fn(&str) -> bool) -> Vec<String> {
    let v = match answer {
        Ok(v) => v,
        Err(e) => {
            last.alerts.push(tr!("manufacture.machine_list.not_written", machine = machine, why = &e).to_string());
            last.tone = Tone::Error;
            return Vec::new();
        }
    };
    let mut lines = Vec::new();
    for l in v.get("left_out").and_then(Value::as_array).into_iter().flatten() {
        let number = l.get("number").and_then(Value::as_u64).map_or_else(|| "?".to_string(), |n| n.to_string());
        let why = l.get("why").and_then(Value::as_str).unwrap_or_default();
        if hand_loaded(l.get("tool").and_then(Value::as_str).unwrap_or_default()) {
            lines.push(tr!("manufacture.machine_list.hand_loaded", machine = machine, number = &number).to_string());
            continue;
        }
        last.alerts.push(tr!("manufacture.machine_list.pocket_left_out", machine = machine, number = &number, why = why).to_string());
        last.tone = Tone::Error;
    }
    let written: Vec<&str> = v.get("written").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    if !written.is_empty() {
        lines.push(tr!("manufacture.machine_list.written", machine = machine).to_string());
        lines.extend(written.iter().map(|w| format!("  {w}")));
    }
    if let Some(backup) = v.get("backup").and_then(Value::as_str) {
        lines.push(tr!("manufacture.machine_list.backup", machine = machine, backup = backup).to_string());
    }
    lines
}

/// After a post that wrote a program, with its setup's box ticked and the list read as changing
/// something: makes the posted tools the machine's list and says how it went on the post's answer.
pub(crate) fn after_post(app: &mut SolveApp) {
    let Some((setup, answer)) = app.manufacture_actions.machine_list.posted.take() else { return };
    app.manufacture_actions.machine_list.written = None;
    if app.manufacture_actions.machine_list.unticked.contains(&setup) {
        return;
    }
    let Some((folder, machine)) = library_of(app, &setup) else { return };
    // Only what the box showed: with nothing to change it was not shown, so nothing is asked.
    let shown =
        app.manufacture_actions.machine_list.read.as_ref().is_some_and(|r| r.setup == setup && r.loadout.as_ref().is_ok_and(changes_something));
    if !shown {
        return;
    }
    let Some((tools, job)) = posted_tools(&answer) else { return };
    let result = app.run("cam.tools.make_machine_current", json!({ "folder": folder, "setup": setup, "tools": tools, "job": job }));
    // Read again: the list changed, and so did what this job saw.
    app.manufacture_actions.machine_list.read = None;
    let tools = app.session.doc.manufacture.tools.clone();
    let hand_loaded = |id: &str| tools.iter().any(|t| t.id == id && t.manual_tool_change);
    let Some(last) = app.manufacture_actions.last.as_mut().filter(|l| l.setup == setup) else { return };
    let lines = fold_into(last, &machine, result, &hand_loaded);
    app.manufacture_actions.machine_list.written = Some((setup, lines));
}

/// The lines the last write left for `setup`, under the post's answer.
pub(crate) fn written_lines(app: &SolveApp, ui: &mut egui::Ui, setup: &str) {
    if let Some((_, lines)) = app.manufacture_actions.machine_list.written.as_ref().filter(|(s, _)| s == setup) {
        for line in lines {
            ui_kit::status_line(ui, line, ui_kit::StatusTone::Dim);
        }
    }
}

#[cfg(test)]
#[path = "manufacture_machine_list_tests.rs"]
mod tests;
