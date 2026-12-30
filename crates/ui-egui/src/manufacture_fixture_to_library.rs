//! "Save to the library" on the card of a fixture a person changed in the design: as a new fixture, or
//! in place of the library's own once that is asked again. A real vise takes seconds to write, so it
//! is written beside the window. The row is then the library's new one, and the setup's Save brings
//! that in; until then the setup keeps the changed one.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use solidcraft_engine::cmd::manufacture_fixture_to_library::{Changed, Saved, changed, only_other_bodies};
use solidcraft_engine::doc::manufacture::model::FixtureDef;

use crate::SolveApp;
use crate::manufacture_fixture_build as build;
use crate::manufacture_workholding::{UseFields, WorkholdingFields, as_in_library, read_library};
use crate::ui_kit::{self, BackingTooltipExt as _};

/// What the card asks and says of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToLibrary {
    /// The row its name box is open on, by use id.
    open: Option<String>,
    name: String,
    /// "Replace" was pressed, and is asked again.
    replacing: bool,
    work: Option<Work>,
    /// What came of the last one, on the row it was for.
    said: Option<(String, Vec<Line>)>,
}

#[derive(Clone, Debug, PartialEq)]
enum Line {
    Note(String),
    Error(String),
}

/// One being written.
#[derive(Clone, Debug)]
struct Work {
    use_id: String,
    /// The component it was read from: a row that has another by the end is left as it is.
    component: u64,
    slot: Arc<Slot>,
}

impl PartialEq for Work {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.slot, &other.slot)
    }
}

#[derive(Default)]
struct Slot {
    done: AtomicBool,
    came: Mutex<Option<Result<Saved, String>>>,
}

impl std::fmt::Debug for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Slot").field("done", &self.done).finish_non_exhaustive()
    }
}

/// Says it is done when it goes, also where the writing broke off.
struct Done(Arc<Slot>, egui::Context);

impl Drop for Done {
    fn drop(&mut self) {
        self.0.done.store(true, Ordering::Release);
        self.1.request_repaint();
    }
}

/// What a card asks for: a new fixture of this name, or (`None`) in place of the library's.
pub(crate) type Ask = Option<String>;

/// The rows on the card of `u`, changed in the design; `in_library`: the library's one it was made from, as it is now.
pub(crate) fn rows(ui: &mut egui::Ui, state: &mut ToLibrary, u: &UseFields, in_library: Option<&FixtureDef>) -> Option<Ask> {
    let id = u.use_id();
    // Nothing is left unchecked by it, so it is no warning (Verify Vera, 2026-12-30).
    if in_library.is_some_and(|now| only_other_bodies(now, &u.def)) {
        ui_kit::text(ui, tr!("ui.cam.fix_library_other_file"), ui_kit::Text::Note("cam_fix_library_other_file"));
    }
    if state.work.as_ref().is_some_and(|w| w.use_id == id) {
        ui_kit::status_line(ui, tr!("ui.cam.fix_to_library_saving"), ui_kit::StatusTone::Dim);
        return None;
    }
    let idle = state.work.is_none();
    let button = ui_kit::icon_label_button(ui, tr!("ui.cam.fix_plate_keep"), "save", idle, false);
    crate::scenario::publish_target(&format!("cam:fix-to-library:{id}"), button.rect);
    if button.backing_on_hover_text(tr!("ui.cam.fix_to_library_tip")).clicked() {
        let shut = state.open.as_deref() == Some(id);
        *state = ToLibrary { open: (!shut).then(|| id.to_string()), name: u.def.name.clone(), ..ToLibrary::default() };
    }
    said(ui, state, id);
    if state.open.as_deref() != Some(id) {
        return None;
    }
    if state.replacing {
        ui_kit::text(ui, &tr!("ui.cam.fix_replace_ask", name = u.def.name.as_str()), ui_kit::Text::Note("cam_fix_replace_ask"));
        let yes = ui_kit::icon_label_button(ui, tr!("ui.cam.fix_replace_yes"), "save", idle, false).clicked();
        if ui_kit::icon_label_button(ui, tr!("ui.cam.fix_replace_no"), "undo", true, false).clicked() {
            state.replacing = false;
        }
        return yes.then_some(None);
    }
    ui_kit::text_row(ui, tr!("ui.cam.fix_plate_name"), &mut state.name, "");
    let mut ask = None;
    ui.horizontal_wrapped(|ui| {
        let named = !state.name.trim().is_empty();
        if ui_kit::icon_label_button(ui, tr!("ui.cam.fix_as_new"), "plus", idle && named, false).clicked() {
            ask = Some(Some(state.name.trim().to_string()));
        }
        if in_library.is_some() && ui_kit::icon_label_button(ui, tr!("ui.cam.fix_replace"), "library", idle, false).clicked() {
            (state.replacing, state.said) = (true, None);
        }
    });
    ask
}

/// What came of the last one for the row `id`.
pub(crate) fn said(ui: &mut egui::Ui, state: &ToLibrary, id: &str) {
    for line in state.said.iter().filter(|(of, _)| of == id).flat_map(|(_, lines)| lines) {
        match line {
            Line::Note(text) => ui_kit::text(ui, text, ui_kit::Text::Note("cam_fix_to_library_said")),
            Line::Error(text) => ui_kit::text(ui, text, ui_kit::Text::Error("cam_fix_to_library_error")),
        };
    }
}

/// Starts writing the fixture on row `id` as it was asked for.
pub(crate) fn start(app: &SolveApp, ctx: &egui::Context, f: &mut WorkholdingFields, id: &str, ask: Ask) {
    let Some(component) = f.uses.iter().find(|u| u.use_id() == id).and_then(|u| u.piece.as_ref()).map(|p| p.component) else { return };
    f.to_library.said = None;
    match read(app, &f.folder, component) {
        Ok(it) => {
            let slot = Arc::new(Slot::default());
            let end = Done(slot.clone(), ctx.clone());
            let write = move || {
                let came = it.save(ask.as_deref()).map_err(|e| e.to_string());
                *end.0.came.lock().unwrap_or_else(PoisonError::into_inner) = Some(came);
            };
            // The browser has no thread to give.
            if app.session.cam_fixture_files_beside {
                // One that gets no thread drops the work, and with it `Done`: it is said below.
                drop(crate::worker::spawn("fixture to library", write));
            } else {
                write();
            }
            f.to_library.work = Some(Work { use_id: id.to_string(), component, slot });
        }
        Err(why) => f.to_library.said = Some((id.to_string(), vec![no(&why)])),
    }
}

fn no(why: &str) -> Line {
    Line::Error(crate::manufacture_window::shop_error(why).to_string())
}

/// The changed fixture in `component`, as the saved setup that has it reads it.
fn read(app: &SolveApp, folder: &str, component: u64) -> Result<Changed, String> {
    let has = |u: &solidcraft_engine::doc::manufacture::model::FixtureUse| u.piece.as_ref().is_some_and(|p| p.component == component);
    let setup = app.session.doc.manufacture.setups.iter().find_map(|s| s.workholding.iter().find(|u| has(u)).map(|u| (&s.id, u.use_id())));
    let (setup, id) = setup.ok_or_else(|| tr!("ui.cam.fix_to_library_unsaved").to_string())?;
    changed(&app.session, folder, setup, id)
}

/// Takes what was written, once it is: the library read again, and the row its new one.
pub(crate) fn finish(app: &mut SolveApp, f: &mut WorkholdingFields) {
    let Some(work) = f.to_library.work.take_if(|w| w.slot.done.load(Ordering::Acquire)) else { return };
    let came = work.slot.came.lock().unwrap_or_else(PoisonError::into_inner).take();
    let saved = match came.unwrap_or_else(|| Err(tr!("ui.cam.fix_to_library_stopped").to_string())) {
        Ok(saved) => saved,
        Err(why) => {
            f.to_library.said = Some((work.use_id, vec![no(&why)]));
            return;
        }
    };
    let folder = f.folder.clone();
    read_library(app, f, &folder);
    let mut lines = vec![Line::Note(tr!("ui.cam.fix_to_library_done", name = saved.def.name.as_str()).to_string())];
    if saved.bottom_gone || !saved.points_gone.is_empty() {
        lines.push(Line::Note(tr!("ui.cam.fix_to_library_lost").to_string()));
    }
    if saved.made_from_older {
        lines.push(Line::Note(tr!("ui.cam.fix_to_library_older").to_string()));
    }
    let row = f.uses.iter_mut().find(|u| u.use_id() == work.use_id && u.piece.as_ref().is_some_and(|p| p.component == work.component));
    if let Some(u) = row {
        // A fixture's first use goes by the fixture's own id, which a new one hasn't.
        u.id.clone_from(&work.use_id);
        if !saved.replaced {
            u.def.configs.clone_from(&saved.def.configs);
        }
        let were = as_in_library(u, &saved.def);
        build::keep_on(f, &work.use_id, &were);
    }
    f.to_library = ToLibrary { said: Some((work.use_id, lines)), ..ToLibrary::default() };
}
