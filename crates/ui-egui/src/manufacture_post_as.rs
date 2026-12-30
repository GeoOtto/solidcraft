//! What a post is for, picked in an NC program's form or its menu, and the short part name for a control that
//! can't take a long program name ("a machine that can't have a long name like the mazak"). The
//! names, numbers and what goes to the archive are the engine's (`cam.post`'s `post_as`).

use serde_json::{Value, json};

use solidcraft_engine::doc::manufacture_program::TRY_LETTERS;

use crate::{SolveApp, tr, ui_kit};

/// `cam.post`'s `post_as` for each choice, in the order the list shows them.
pub(crate) const CHOICES: [&str; 8] = ["program", "try_rough", "try_semi_finish", "try_finish", "try_drill", "try_other", "proven", "next_revision"];

/// The names of [`CHOICES`], in their order.
pub(crate) fn names() -> [&'static str; 8] {
    [
        tr!("manufacture.post_as.program"),
        tr!("manufacture.post_as.try_rough"),
        tr!("manufacture.post_as.try_semi_finish"),
        tr!("manufacture.post_as.try_finish"),
        tr!("manufacture.post_as.try_drill"),
        tr!("manufacture.post_as.try_other"),
        tr!("manufacture.post_as.proven"),
        tr!("manufacture.post_as.next_revision"),
    ]
}

/// The try letter of the choice at `i` of [`CHOICES`]; `None` for one that is no try.
pub(crate) fn letter(i: usize) -> Option<char> {
    TRY_LETTERS.get(i.checked_sub(1)?).copied()
}

/// The place in [`CHOICES`] of the try with `letter`.
pub(crate) fn of_letter(letter: char) -> usize {
    TRY_LETTERS.iter().position(|l| *l == letter).map_or(0, |i| i + 1)
}

/// What is picked, and the short part name being typed.
#[derive(Default)]
pub(crate) struct State {
    /// The choice each saved program posts as, by its id; one not here posts as "Program".
    picks: std::collections::BTreeMap<String, usize>,
    /// The choice a post is running with that is posted once: Proven, or a new revision.
    once: Option<usize>,
    /// The name as typed; `None` when it is the design's own.
    typed: Option<String>,
    refused: Option<String>,
}

/// The choice for saved program `program`, as `cam.post` takes it.
pub(crate) fn choice(state: &State, program: &str) -> &'static str {
    state.picks.get(program).and_then(|i| CHOICES.get(*i)).copied().unwrap_or(CHOICES[0])
}

/// Saved program `program` posts as the choice at `pick` of [`CHOICES`] from now on.
pub(crate) fn pick(state: &mut State, program: &str, pick: usize) {
    state.picks.insert(program.to_string(), pick);
}

/// Adds the choice to a post of `program` into its folder: `only_now`, or what is picked for it.
/// A short part name typed and not entered yet is saved first.
pub(crate) fn add_to(app: &mut SolveApp, program: &str, only_now: Option<&'static str>, params: &mut Value) {
    save_short_part(app);
    let state = &mut app.manufacture_actions.post_as;
    let picked = only_now.unwrap_or_else(|| choice(state, program));
    params["post_as"] = json!(picked);
    let once = only_now.is_none() && matches!(picked, "proven" | "next_revision");
    state.once = state.picks.get(program).copied().filter(|_| once);
}

/// Takes `cam.post`'s answer for `program`. A program posted as proven, or as a new revision, is
/// posted once: the next post is the plain one again. A post that was stopped or refused, or that
/// wrote no program, leaves the choice as it was.
pub(crate) fn answered(state: &mut State, program: &str, answer: &Result<Value, String>) {
    let Some(once) = state.once.take() else { return };
    let written = answer.as_ref().is_ok_and(|v| v["held"] != json!(true) && v["program"].is_string());
    if written && state.picks.get(program) == Some(&once) {
        state.picks.remove(program);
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

/// The row under the buttons for the Mazak, picked for `setup` or for one of its saved programs: the
/// short part name its programs take.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, setup: &str) {
    use crate::manufacture_actions::{ext_of, program_ext};
    let mut programs = app.session.doc.manufacture.nc_programs.iter().filter(|p| p.setup == setup);
    if program_ext(app, setup) != "eia" && !programs.any(|p| ext_of(app, p) == "eia") {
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
