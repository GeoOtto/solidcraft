//! The fixture library's files read beside the window. Which toolpaths are current depends on what
//! the vises' model files hold, and they are on the shop's shared folder: read on the window's
//! thread they made it stand still (2026-12-23). They are read again after each change to the
//! design, once and for every toolpath, and the view follows if one was found changed.

use std::sync::mpsc;

use solidcraft_engine::cmd::manufacture_fixture_files::{begin_read, fixture_files_changed};

use crate::SolveApp;

/// The read going on, and how often the files had changed when last looked.
#[derive(Default)]
pub(crate) struct FixtureFiles {
    reading: Option<mpsc::Receiver<()>>,
    changed: u64,
}

impl FixtureFiles {
    /// Once a frame: starts the read that is due, one at a time. Whether a file was found changed
    /// since the last frame, so the toolpaths that keep clear of it are looked at again.
    pub(crate) fn tick(&mut self, app: &mut SolveApp, ctx: &egui::Context) -> bool {
        if self.reading.as_ref().is_some_and(|r| !matches!(r.try_recv(), Err(mpsc::TryRecvError::Empty))) {
            self.reading = None;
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
                read.run();
                let _ = tx.send(());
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
