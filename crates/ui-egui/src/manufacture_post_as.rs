//! What a post is for, picked under the Simulate and Post buttons (George, 2026-12-23: "do we have
//! a way to do try posts when proving a program?"), and the short part name for a control that
//! can't take a long program name ("a machine that can't have a long name like the mazak"). The
//! names, numbers and what goes to the archive are the engine's (`cam.post`'s `post_as`).

use serde_json::{Value, json};

use crate::{SolveApp, tr, ui_kit};

/// `cam.post`'s `post_as` for each choice, in the order the list shows them.
pub(crate) const CHOICES: [&str; 8] = ["program", "try_rough", "try_semi_finish", "try_finish", "try_drill", "try_other", "proven", "next_revision"];

/// What is picked, and the short part name being typed.
#[derive(Default)]
pub(crate) struct State {
    /// The setup the choice was made for: another setup starts on "Program" again.
    setup: String,
    pick: usize,
    /// The choice a post is running with that is posted once: Proven, or a new revision.
    once: Option<usize>,
    /// The name as typed; `None` when it is the design's own.
    typed: Option<String>,
    refused: Option<String>,
}

/// The choice for `setup`, as `cam.post` takes it.
pub(crate) fn choice(state: &State, setup: &str) -> &'static str {
    let pick = if state.setup == setup { state.pick } else { 0 };
    CHOICES.get(pick).copied().unwrap_or(CHOICES[0])
}

/// Adds the choice to a post of `setup` into the job's folder, saving a short part name typed and
/// not entered yet.
pub(crate) fn add_to(app: &mut SolveApp, setup: &str, params: &mut Value) {
    save_short_part(app);
    let state = &mut app.manufacture_actions.post_as;
    let picked = choice(state, setup);
    params["post_as"] = json!(picked);
    state.once = matches!(picked, "proven" | "next_revision").then_some(state.pick);
}

/// Takes `cam.post`'s answer for `setup`. A program posted as proven, or as a new revision, is
/// posted once: the next post is the plain one again. A post that was stopped or refused, or that
/// wrote no program, leaves the choice as it was.
pub(crate) fn answered(state: &mut State, setup: &str, answer: &Result<Value, String>) {
    let Some(pick) = state.once.take() else { return };
    let written = answer.as_ref().is_ok_and(|v| v["held"] != json!(true) && v["program"].is_string());
    if written && state.setup == setup && state.pick == pick {
        state.pick = 0;
    }
}

/// Saves the short part name typed, when it is not the design's already; a name the control won't
/// take stays in the box with the reason under it.
fn save_short_part(app: &mut SolveApp) {
    let Some(typed) = app.manufacture_actions.post_as.typed.take() else { return };
    let now = app.session.doc.manufacture.short_part.clone().unwrap_or_default();
    app.manufacture_actions.post_as.refused = None;
    if typed.trim() == now {
        return;
    }
    if let Err(why) = app.run("cam.short_part.set", json!({ "name": typed.trim() })) {
        app.manufacture_actions.post_as.typed = Some(typed);
        app.manufacture_actions.post_as.refused = Some(why);
    }
}

/// The rows for `setup`: what the post is for, and for the Mazak the short part name.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, setup: &str, files_into_job: bool) {
    if files_into_job {
        let names = [
            tr!("manufacture.post_as.program"),
            tr!("manufacture.post_as.try_rough"),
            tr!("manufacture.post_as.try_semi_finish"),
            tr!("manufacture.post_as.try_finish"),
            tr!("manufacture.post_as.try_drill"),
            tr!("manufacture.post_as.try_other"),
            tr!("manufacture.post_as.proven"),
            tr!("manufacture.post_as.next_revision"),
        ];
        let state = &mut app.manufacture_actions.post_as;
        if state.setup != setup {
            state.setup = setup.to_string();
            state.pick = 0;
        }
        ui_kit::with_row_label_tooltip(ui, tr!("manufacture.post_as.tip"), |ui| {
            ui_kit::choice_row(ui, tr!("manufacture.post_as.label"), "cam_post_as", &mut state.pick, &names);
        });
    }
    if crate::manufacture_actions::program_ext(app, setup) != "eia" {
        return;
    }
    let saved = app.session.doc.manufacture.short_part.clone().unwrap_or_default();
    let mut text = app.manufacture_actions.post_as.typed.clone().unwrap_or_else(|| saved.clone());
    let (enter, changed) = ui_kit::with_row_label_tooltip(ui, tr!("manufacture.post_as.short_part_tip"), |ui| {
        ui_kit::text_row(ui, tr!("manufacture.post_as.short_part"), &mut text, tr!("manufacture.post_as.short_part_hint"))
    });
    if changed {
        app.manufacture_actions.post_as.typed = Some(text);
        app.manufacture_actions.post_as.refused = None;
    }
    let left = !changed && app.manufacture_actions.post_as.refused.is_none() && ui.memory(|m| m.focused().is_none());
    if enter || left {
        save_short_part(app);
    }
    if let Some(why) = &app.manufacture_actions.post_as.refused {
        ui_kit::status_line(ui, why, ui_kit::StatusTone::Error);
    }
}

#[cfg(test)]
#[path = "manufacture_post_as_tests.rs"]
mod tests;
