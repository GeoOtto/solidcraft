//! A setup's workholding drawn over the model, in the viewport's overlay pass: the vises, risers,
//! plates and parallels of the setup being edited (with the fixtures as picked in its form), else
//! of the setup or operation picked in the Manufacture tree. The engine places them and gives their
//! edges in design coordinates (`shown_fixtures`); nothing here measures or decides geometry.
//!
//! Reading a fixture's model is slow the first time (a STEP import), so it runs on a thread of its
//! own and the view draws once it is in; the last setup's answer is kept until something about it
//! changes.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use egui::{Pos2, Stroke};
use solidcraft_engine::cmd::manufacture_fixture_solids::{ShownFixtures, shown_fixtures};
use solidcraft_engine::doc::manufacture::model::{FixtureUse, Setup};
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::manufacture_window::{Form, Pick};
use crate::viewport::Proj;

/// The shop's fixture library when Preferences names none (this fork only: George's shop keeps it
/// there, 2026-12-07), used only when the folder is there.
const SHOP_LIBRARY: &str = r"K:\Fixtures\models";

/// The fixture library folder: the one in Preferences, else the shop's when this computer has it,
/// else none (empty).
pub(crate) fn library_folder(app: &SolveApp) -> String {
    let set = app.preferences.cam_fixture_library.trim();
    if !set.is_empty() {
        return set.to_string();
    }
    if cfg!(windows) && Path::new(SHOP_LIBRARY).is_dir() { SHOP_LIBRARY.to_string() } else { String::new() }
}

/// What is drawn for one setup, by what it was worked out from.
enum Answer {
    Working,
    Done(Arc<Result<ShownFixtures, String>>),
}

/// The last setup worked out: its key and answer.
static LAST: Mutex<Option<(String, Answer)>> = Mutex::new(None);

/// The setup whose workholding is drawn: the one in the open setup form (its fixtures as picked
/// there, once it has been made), else the picked setup, else the picked operation's.
fn shown_setup(app: &SolveApp) -> Option<Setup> {
    let w = app.manufacture.as_ref().filter(|w| w.is_on(&app.session.document_id))?;
    let mfg = &app.session.doc.manufacture;
    if let Some(Form::Setup(f)) = &w.form {
        let mut setup = mfg.setup(f.editing.as_deref()?)?.clone();
        let list = crate::manufacture_workholding::list_param(&app.session.doc, &f.workholding).ok()?;
        setup.workholding = serde_json::from_value::<Vec<FixtureUse>>(list).ok()?;
        return Some(setup);
    }
    match w.pick.as_ref()? {
        Pick::Setup(id) => mfg.setup(id).cloned(),
        Pick::Operation(op) => mfg.find_operation(op).and_then(|(si, _)| mfg.setups.get(si)).cloned(),
    }
}

/// The answer for `setup`, started on a thread when it is not known yet. `None` while it is
/// worked out.
fn answer(ctx: &egui::Context, setup: Setup, folder: String) -> Option<Arc<Result<ShownFixtures, String>>> {
    let key = serde_json::to_string(&(&setup.workholding, &setup.stock, &setup.wcs, &folder)).ok()?;
    let mut last = LAST.lock().ok()?;
    if let Some((k, a)) = last.as_ref()
        && *k == key
    {
        return match a {
            Answer::Working => None,
            Answer::Done(r) => Some(r.clone()),
        };
    }
    *last = Some((key.clone(), Answer::Working));
    drop(last);
    let work = move || {
        let dir = (!folder.is_empty()).then(|| PathBuf::from(&folder));
        shown_fixtures(&setup, dir.as_deref(), None, &|| false)
    };
    let store = move |r: Result<ShownFixtures, String>| {
        if let Ok(mut last) = LAST.lock()
            && last.as_ref().is_some_and(|(k, _)| *k == key)
        {
            *last = Some((key, Answer::Done(Arc::new(r))));
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new().name("fixture view".into()).spawn(move || {
            store(work());
            ctx.request_repaint();
        });
        if spawned.is_err()
            && let Ok(mut last) = LAST.lock()
        {
            *last = None;
        }
        None
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = ctx;
        store(work());
        None
    }
}

/// Draw the shown setup's workholding, and say in words what is not drawn: a fixture whose model
/// couldn't be read, a part drawing, or a placement that failed. An empty drawing never reads as
/// "no vise".
pub(crate) fn paint(app: &SolveApp, painter: &egui::Painter, proj: &Proj) {
    let Some(setup) = shown_setup(app) else { return };
    if setup.workholding.is_empty() {
        return;
    }
    let Some(shown) = answer(painter.ctx(), setup, library_folder(app)) else { return };
    let tokens = Tokens::get();
    let notes = match shown.as_ref() {
        Ok(shown) => {
            let stroke = Stroke::new(1.25, tokens.text_dim);
            for (_, line) in &shown.lines {
                let pts: Vec<Pos2> =
                    line.iter().filter_map(|p| proj.to_screen(solidcraft_kernel::api::Vec3::new(p[0], p[1], p[2]))).collect();
                if pts.len() == line.len() && pts.len() > 1 {
                    painter.add(egui::Shape::line(pts, stroke));
                }
            }
            notes(shown)
        }
        Err(e) => vec![format!("{} {e}", tr!("ui.cam.fix_view_failed"))],
    };
    if notes.is_empty() {
        return;
    }
    let font = egui::TextStyle::Small.resolve(&painter.ctx().global_style());
    painter.text(painter.clip_rect().left_bottom() + egui::vec2(8.0, -8.0), egui::Align2::LEFT_BOTTOM, notes.join("\n"), font, tokens.text_dim);
}

/// The lines that say what of `shown` is missing from the drawing, in words.
fn notes(shown: &ShownFixtures) -> Vec<String> {
    let mut out: Vec<String> = shown.unchecked.iter().map(|u| format!("{} {}: {}", tr!("ui.cam.fix_view_not_drawn"), u.fixture, u.reason)).collect();
    if shown.cut_short {
        out.push(tr!("ui.cam.fix_view_part").to_string());
    }
    out
}

#[cfg(test)]
#[path = "manufacture_fixture_view_tests.rs"]
mod tests;
