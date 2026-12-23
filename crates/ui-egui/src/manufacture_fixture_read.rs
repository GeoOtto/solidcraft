//! The fixture library's files read beside the window. Which toolpaths are current depends on what
//! the vises' model files hold, and they are on the shop's shared folder: read on the window's
//! thread they made it stand still (2026-12-23). They are read again after each change to the
//! design, once and for every toolpath, and the view follows if one was found changed.

use std::sync::mpsc;

use solidcraft_engine::cmd::manufacture_fixture_files::{FixtureReadDone, begin_read, fixture_files_changed, take_read};

use crate::SolveApp;

/// The read going on, and how often the files had changed when last looked.
#[derive(Default)]
pub(crate) struct FixtureFiles {
    reading: Option<mpsc::Receiver<FixtureReadDone>>,
    changed: u64,
}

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
            && let Some(read) = begin_read(&app.session)
        {
            let (tx, rx) = mpsc::channel();
            let wake = ctx.clone();
            let started = crate::worker::spawn("fixture files", move || {
                let _ = tx.send(read.run());
                wake.request_repaint();
            });
            match started {
                Ok(()) => self.reading = Some(rx),
                Err(_) => app.session.cam_fixture_files_beside = false,
            }
        }
        let changed = fixture_files_changed();
        std::mem::replace(&mut self.changed, changed) != changed
    }
}

#[cfg(test)]
#[path = "manufacture_fixture_read_tests.rs"]
mod tests;
