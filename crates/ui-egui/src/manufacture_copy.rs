//! Copy and Paste of toolpaths in the Manufacture tree: the right-click items, and Ctrl+C / Ctrl+V
//! while toolpaths are what is picked. They paste under the picked toolpath, in their order, in one
//! undo, and the new ones are picked after it.

use serde_json::{Value, json};
use solidcraft_engine::doc::manufacture::Manufacture;

use crate::SolveApp;
use crate::manufacture_window::{ManufactureWindow, Pick, RowAction, picked_operations};
use crate::ui_kit;

/// `ops` are how many the item copies: said when they are several.
pub(crate) fn copy_item(ops: &[String]) -> (ui_kit::Item, RowAction) {
    let words = tr!("ui.cam.copy");
    let label = if ops.len() > 1 { format!("{words} ({})", ops.len()) } else { words.to_string() };
    (ui_kit::Item::action("cam:copy", &label, "copy"), RowAction::Copy(ops.to_vec()))
}

/// Paste into `setup`, under `after` or at its end: gray until toolpaths are copied.
pub(crate) fn paste_item(app: &SolveApp, setup: &str, after: Option<&str>) -> (ui_kit::Item, RowAction) {
    let item = ui_kit::Item::action("cam:paste", tr!("ui.cam.paste"), "paste").on(app.copied_toolpaths.is_some());
    (item, RowAction::Paste { setup: setup.into(), after: after.map(Into::into) })
}

/// Copies `ops`, or says why not.
pub(crate) fn copy(app: &mut SolveApp, ops: &[String]) -> Result<(), String> {
    let answer = app.run("cam.operation.copy", json!({ "operations": ops }))?;
    let text = answer["text"].as_str().unwrap_or_default().to_string();
    let count = answer["count"].as_u64().unwrap_or_default().to_string();
    crate::edit_clipboard::toolpaths_copied(app, text.into(), tr!("ui.cam.copied", count = &count).to_string());
    Ok(())
}

/// Pastes what is copied into `setup`, and picks what it made.
pub(crate) fn paste(app: &mut SolveApp, w: &mut ManufactureWindow, setup: &str, after: Option<&str>) {
    let Some(text) = app.copied_toolpaths.clone() else { return };
    run_paste(app, w, json!({ "text": &*text, "setup": setup, "after": after }));
}

/// Toolpaths let go with Ctrl held: copies of them go into `setup`, over `before` or at its end.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Dropped {
    pub operations: Vec<String>,
    pub setup: String,
    pub before: Option<String>,
}

/// Copies what was dropped, leaving what Ctrl+V pastes as it is.
pub(crate) fn drop_copies(app: &mut SolveApp, w: &mut ManufactureWindow, d: &Dropped) {
    match app.run("cam.operation.copy", json!({ "operations": d.operations })) {
        Ok(answer) => run_paste(app, w, json!({ "text": answer["text"], "setup": d.setup, "before": d.before })),
        Err(e) => w.error = Some(e),
    }
}

/// What a paste or a move says of what it did, a line each.
pub(crate) fn notes(answer: &Value) -> Option<String> {
    let notes: Vec<&str> = answer["notes"].as_array()?.iter().filter_map(Value::as_str).collect();
    (!notes.is_empty()).then(|| notes.join("\n"))
}

fn run_paste(app: &mut SolveApp, w: &mut ManufactureWindow, params: Value) {
    w.note = None;
    match app.run("cam.operation.paste", params) {
        Ok(answer) => {
            let mut made = answer["operations"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned);
            w.pick = made.next().map(Pick::Operation);
            w.also = made.collect();
            w.error = None;
            w.note = notes(&answer);
        }
        Err(e) => w.error = Some(e),
    }
}

/// Where Ctrl+V puts them: under the last picked toolpath, at the end of the picked setup, or with
/// nothing picked at the end of the only one.
pub(crate) fn place(m: &Manufacture, w: &ManufactureWindow) -> Option<(String, Option<String>)> {
    let picked = picked_operations(w);
    for setup in m.setups.iter().rev() {
        if let Some(last) = setup.operations.iter().rev().find(|o| picked.contains(&o.id)) {
            return Some((setup.id.clone(), Some(last.id.clone())));
        }
    }
    match (&w.pick, m.setups.as_slice()) {
        (Some(Pick::Setup(id)), _) => Some((id.clone(), None)),
        (_, [only]) => Some((only.id.clone(), None)),
        _ => None,
    }
}

/// Ctrl+C with toolpaths picked: whether it was for them.
pub(crate) fn copy_key(app: &mut SolveApp) -> bool {
    let picked = app.manufacture.as_ref().map(picked_operations).unwrap_or_default();
    if picked.is_empty() {
        return false;
    }
    if let Err(e) = copy(app, &picked) {
        app.set_status(e, true);
    }
    true
}

/// Ctrl+V with toolpaths copied last.
pub(crate) fn paste_key(app: &mut SolveApp) -> bool {
    let Some(mut w) = app.manufacture.take() else {
        app.set_status(tr!("ui.cam.paste_where").to_string(), true);
        return false;
    };
    let at = place(&app.session.doc.manufacture, &w);
    match &at {
        Some((setup, after)) => paste(app, &mut w, setup, after.as_deref()),
        None => w.error = Some(tr!("ui.cam.paste_where").to_string()),
    }
    app.manufacture = Some(w);
    at.is_some()
}

#[cfg(test)]
#[path = "manufacture_copy_tests.rs"]
mod tests;
