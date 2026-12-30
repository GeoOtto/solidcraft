//! The fixture library's files read beside the window. Which toolpaths are current depends on what
//! the vises' model files hold, and they are on the shop's shared folder: read on the window's
//! thread they made it stand still (2026-12-23). They are read again after each change to the
//! design, once and for every toolpath, and the view follows if one was found changed.

use std::sync::mpsc;

use solidcraft_engine::cmd::manufacture_fixture_files::{
    FixtureRead, FixtureReadDone, begin_read, begin_read_again, fixture_file_gone, fixture_files_changed, fixture_folder_away, fixtures_from_design,
    models_missing, take_read,
};

use solidcraft_engine::cmd::manufacture_fixture_solids::models_waiting;

use crate::SolveApp;

/// The read going on, and how often the files had changed when last looked.
#[derive(Default)]
pub(crate) struct FixtureFiles {
    reading: Option<mpsc::Receiver<FixtureReadDone>>,
    changed: u64,
    /// While the folder can't be reached: when to look for it again (egui's clock, s).
    look_again: Option<f64>,
    /// The read going on of the models the window waits for, and when it started (egui's clock, s).
    models: Option<mpsc::Receiver<()>>,
    models_from: Option<f64>,
    /// While one of those is missing: when to look for it again (egui's clock, s).
    missing_again: Option<f64>,
}

/// How often a folder that can't be reached is looked for, s.
const LOOK_AGAIN_S: f64 = 10.0;

/// The least time between two reads of the models the window waits for, s: with more of them than
/// are kept in memory each read lets another go.
const MODELS_APART_S: f64 = 1.0;

impl FixtureFiles {
    /// Once a frame: starts the read that is due, one at a time. Whether a file was found changed
    /// since the last frame, so the toolpaths that keep clear of it are looked at again.
    pub(crate) fn tick(&mut self, app: &mut SolveApp, ctx: &egui::Context) -> bool {
        match self.reading.as_ref().map(mpsc::Receiver::try_recv) {
            Some(Ok(done)) => {
                self.reading = None;
                take_read(&app.session, done);
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => self.reading = None,
            Some(Err(mpsc::TryRecvError::Empty)) | None => {}
        }
        // The browser has no thread to give: read where it is asked, as without a window.
        app.session.cam_fixture_files_beside = cfg!(not(target_arch = "wasm32"));
        if app.session.cam_fixture_files_beside
            && self.reading.is_none()
            && let Some(read) = begin_read(&app.session).or_else(|| self.due_again(app, ctx))
        {
            let (tx, rx) = mpsc::channel();
            let wake = ctx.clone();
            let started = crate::worker::spawn("fixture files", move || {
                let ahead = read.ahead();
                let _ = tx.send(read.run());
                wake.request_repaint();
                // The answer is sent: nothing waits for this but a toolpath that needs a model.
                ahead.run();
            });
            match started {
                Ok(()) => self.reading = Some(rx),
                Err(_) => app.session.cam_fixture_files_beside = false,
            }
        }
        self.read_models(app, ctx);
        let changed = fixture_files_changed();
        std::mem::replace(&mut self.changed, changed) != changed
    }

    /// Starts the read of the models something in the window waits for, one at a time.
    fn read_models(&mut self, app: &SolveApp, ctx: &egui::Context) {
        if self.models.as_ref().is_some_and(|m| m.try_recv() == Err(mpsc::TryRecvError::Empty)) || !app.session.cam_fixture_files_beside {
            return;
        }
        self.models = None;
        let now = ctx.input(|i| i.time);
        if let Some(from) = self.models_from.filter(|from| now < from + MODELS_APART_S) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(from + MODELS_APART_S - now));
            return;
        }
        self.models_from = None;
        let missing = models_missing(&app.session);
        let look = is_due(&mut self.missing_again, missing.is_some(), ctx);
        let Some(waiting) = models_waiting().or(missing.filter(|_| look)) else { return };
        let again = waiting.clone();
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        let started = crate::worker::spawn("fixture models", move || {
            waiting.run();
            let _ = tx.send(());
            wake.request_repaint();
        });
        self.models_from = Some(now);
        match started {
            Ok(()) => self.models = Some(rx),
            Err(_) => again.put_back(),
        }
    }

    /// The read that looks for a folder out of reach again, every [`LOOK_AGAIN_S`]: it coming back
    /// changes nothing in the design.
    fn due_again(&mut self, app: &SolveApp, ctx: &egui::Context) -> Option<FixtureRead> {
        let look = is_due(&mut self.look_again, fixture_folder_away(&app.session) || fixtures_from_design(&app.session), ctx);
        look.then(|| begin_read_again(&app.session)).flatten()
    }
}

/// Whether what is `away` is to be looked for now: every [`LOOK_AGAIN_S`], next `at` that time.
fn is_due(at: &mut Option<f64>, away: bool, ctx: &egui::Context) -> bool {
    if !away {
        *at = None;
        return false;
    }
    let now = ctx.input(|i| i.time);
    let when = *at.get_or_insert(now + LOOK_AGAIN_S);
    if now < when {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(when - now));
        return false;
    }
    *at = None;
    true
}

/// The line that says why live updates make nothing: the fixture folder can't be reached, or one of
/// its files is gone. `None` while all is there.
pub(crate) fn away_line(s: &solidcraft_engine::Session) -> Option<String> {
    fixture_folder_away(s).then(|| match fixture_file_gone(s) {
        Some(name) => tr!("ui.cam.fixture_file_gone", name = &name).to_string(),
        None => tr!("ui.cam.fixture_folder_away").to_string(),
    })
}

#[cfg(test)]
#[path = "manufacture_fixture_read_tests.rs"]
mod tests;
