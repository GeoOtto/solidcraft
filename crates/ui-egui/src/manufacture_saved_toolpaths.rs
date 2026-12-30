//! The toolpaths a job file keeps, taken in hand when the job opens with live updates off. With
//! them on, making what is missing takes them by itself.

use std::sync::mpsc;

use solidcraft_engine::cmd::manufacture_fixture_files::{fixture_files_changed, fixture_files_ready, fixture_folder_away};
use solidcraft_engine::cmd::manufacture_saved_toolpaths::begin_take_up;

use crate::SolveApp;

#[derive(Default)]
pub(crate) struct Taking {
    /// The design, the fixture folder and what its files held when they were last taken: once is
    /// enough, and again when a file that was out of reach is back.
    asked: Option<(u64, Option<String>, u64)>,
    going: Option<mpsc::Receiver<()>>,
}

impl Taking {
    /// Once a frame, with live updates off.
    pub(crate) fn tick(&mut self, app: &SolveApp, ctx: &egui::Context) {
        if self.going.as_ref().is_some_and(|g| g.try_recv() == Err(mpsc::TryRecvError::Empty)) {
            return;
        }
        self.going = None;
        let s = &app.session;
        // Whether they hold goes by the fixtures' files too.
        if fixture_folder_away(s) || !fixture_files_ready(s) {
            return;
        }
        let ask = (s.uid, s.cam_fixture_folder.clone(), fixture_files_changed());
        if self.asked.as_ref() == Some(&ask) {
            return;
        }
        self.asked = Some(ask);
        let Some(job) = begin_take_up(s) else { return };
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        let started = crate::worker::spawn("saved toolpaths", move || {
            job.run();
            let _ = tx.send(());
            wake.request_repaint();
        });
        if started.is_ok() {
            self.going = Some(rx);
        }
    }
}
