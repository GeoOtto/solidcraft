//! The Simulate and Post buttons of a setup in the Manufacture window, and the line under them that
//! says what the last press did. Both are commands (`cam.simulate`, `cam.post`); this file only
//! builds their parameters and words their answers.
//!
//! Post files into the job's sheet folder (`cam.job`: the part's `G-Code` folder, each setup in its
//! `OP<n>` folder) when the design was opened for a job; otherwise it asks where to save the
//! program, which only a press here does (a command never opens a dialog).

use serde_json::{Value, json};

use crate::{SolveApp, tr, ui_kit};

/// What the last press of either button gave, for the setup it was pressed on.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct State {
    pub(crate) last: Option<Outcome>,
}

/// One press's answer, already in words.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Outcome {
    pub(crate) setup: String,
    pub(crate) text: String,
    pub(crate) tone: Tone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    Done,
    Warning,
    Error,
}

/// A time in seconds as `m:ss` (or `h:mm:ss`), the way a cycle time is read at the machine.
pub(crate) fn clock(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "–".into();
    }
    let total = seconds.round() as u64;
    let (h, m, s) = (total / 3600, (total / 60) % 60, total % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn first_warning(v: &Value) -> Option<String> {
    v.get("warnings").and_then(Value::as_array).and_then(|w| w.first()).and_then(Value::as_str).map(str::to_string)
}

/// The words for `cam.simulate`'s answer.
pub(crate) fn simulated(setup: &str, v: &Value) -> Outcome {
    let issues = v.get("issues").and_then(Value::as_array).map_or(0, Vec::len);
    let time = match v.get("cycle_time").and_then(Value::as_f64) {
        Some(t) => clock(t),
        None => format!("{} {}", clock(v.get("feed_time").and_then(Value::as_f64).unwrap_or(0.0)), tr!("manufacture.output.at_feed")),
    };
    let checked = v.get("checked").and_then(Value::as_bool).unwrap_or(false);
    let mut words = if issues == 0 {
        tr!("manufacture.output.simulated", time = &time)
    } else {
        tr!("manufacture.output.simulated_issues", time = &time, issues = &issues.to_string())
    };
    let tone = if issues > 0 {
        Tone::Error
    } else if checked {
        Tone::Done
    } else {
        Tone::Warning
    };
    if !checked && let Some(w) = first_warning(v) {
        words = format!("{words} {w}.");
    }
    Outcome { setup: setup.into(), text: words, tone }
}

/// The words for `cam.post`'s answer.
pub(crate) fn posted(setup: &str, v: &Value) -> Outcome {
    let sheet = text(v, "sheet");
    match v.get("program").and_then(Value::as_str) {
        Some(program) => Outcome {
            setup: setup.into(),
            text: tr!("manufacture.output.posted", program = program, sheet = &sheet),
            tone: if first_warning(v).is_some() { Tone::Warning } else { Tone::Done },
        },
        None => {
            let mut words = tr!("manufacture.output.sheet_only", sheet = &sheet);
            if let Some(w) = first_warning(v) {
                words = format!("{words} {w}.");
            }
            Outcome { setup: setup.into(), text: words, tone: Tone::Warning }
        }
    }
}

fn failed(setup: &str, error: String) -> Outcome {
    Outcome { setup: setup.into(), text: error, tone: Tone::Error }
}

/// Runs `cam.simulate` on `setup` and keeps its answer.
pub(crate) fn simulate(app: &mut SolveApp, setup: &str) {
    let outcome = match app.run("cam.simulate", json!({ "setup": setup })) {
        Ok(v) => simulated(setup, &v),
        Err(e) => failed(setup, e),
    };
    app.manufacture_actions.last = Some(outcome);
}

/// Whether the design was opened for a job with a folder to file into.
fn has_sheet_folder(app: &SolveApp) -> bool {
    app.session.cam_job.sheet_folder.is_some()
}

/// Runs `cam.post` on `setup`: into the job's folder, or where the person saves it.
pub(crate) fn post(app: &mut SolveApp, setup: &str, setup_name: &str) {
    if has_sheet_folder(app) {
        post_to(app, setup, None);
        return;
    }
    let setup = setup.to_string();
    let name: String = setup_name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '-' } else { c }).collect();
    let name = if name.trim().is_empty() { "program".to_string() } else { name.trim().to_string() };
    app.pick_save(&format!("{name}.nc"), &["nc", "txt"], move |app, path| {
        if let Some(path) = path {
            post_to(app, &setup, Some(path));
        }
    });
}

fn post_to(app: &mut SolveApp, setup: &str, path: Option<String>) {
    let mut params = json!({ "setup": setup });
    if let Some(path) = path {
        params["path"] = json!(path);
    }
    let outcome = match app.run("cam.post", params) {
        Ok(v) => posted(setup, &v),
        Err(e) => failed(setup, e),
    };
    app.manufacture_actions.last = Some(outcome);
}

/// Draws the two buttons for `setup` and the last answer for it under them.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, setup: &str) {
    let setup_name = app.session.doc.manufacture.setup(setup).map(|s| s.name.clone()).unwrap_or_default();
    let has_operations = app.session.doc.manufacture.setup(setup).is_some_and(|s| s.operations.iter().any(|o| !o.suppressed));
    ui.horizontal(|ui| {
        let simulate_button = ui_kit::button(ui, tr!("manufacture.output.simulate"), ui_kit::Button::Enabled(has_operations));
        if simulate_button.clicked() {
            simulate(app, setup);
        }
        let post_button = ui_kit::button(ui, tr!("manufacture.output.post"), ui_kit::Button::Enabled(has_operations));
        if post_button.clicked() {
            post(app, setup, &setup_name);
        }
    });
    if !has_operations {
        ui_kit::status_line(ui, &tr!("manufacture.output.nothing_to_cut"), ui_kit::StatusTone::Dim);
        return;
    }
    if let Some(job) = app.session.cam_job.title() {
        ui_kit::status_line(ui, &tr!("manufacture.output.files_for", job = &job), ui_kit::StatusTone::Dim);
    }
    let Some(last) = app.manufacture_actions.last.as_ref().filter(|o| o.setup == setup) else {
        return;
    };
    let tone = match last.tone {
        Tone::Done => ui_kit::StatusTone::Dim,
        Tone::Warning => ui_kit::StatusTone::Warning,
        Tone::Error => ui_kit::StatusTone::Error,
    };
    let words = last.text.clone();
    ui_kit::status_line(ui, &words, tone);
}

#[cfg(test)]
#[path = "manufacture_actions_tests.rs"]
mod tests;
