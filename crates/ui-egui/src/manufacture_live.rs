//! Toolpaths made while an operation's form is open (George, 2026-12-09: "If the toolpath
//! generation is fast enough, it should generate while you have the operation open. Not when
//! saved."). A short pause after the last change to the form, its unsaved operation is made off
//! the window's thread and drawn in place of the saved one; a new change stops that work and
//! starts again from the form's newest values. Nothing is written to the design: OK saves the
//! operation as usual, and the toolpath made for it is then already its own. The form never
//! waits: a slow operation keeps its last toolpath drawn, faded, with how far the new one has got.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use solidcraft_engine::cmd::manufacture_toolpath::{GenerateDone, ShownToolpath};
use solidcraft_engine::doc::manufacture::model::Operation;

use crate::SolveApp;

/// How long the form must stay unchanged before its toolpath is made, s: typing "0.25" starts
/// one, not three.
pub(crate) const PAUSE_S: f64 = 0.3;

/// The open form's toolpath: what it was made from, the one drawn, and the one being made.
#[derive(Default)]
pub(crate) struct Live {
    /// The form's operation as last seen (with the design's revision, as text, to compare), its
    /// setup and itself, and when it last changed (egui's clock, s).
    seen: Option<(String, String, Operation, f64)>,
    /// The toolpath drawn for the form, and whether it was made from the form as it is now.
    shown: Option<(ShownToolpath, bool)>,
    /// Being made, for the `seen` text it was started on.
    job: Option<DraftJob>,
    /// Why the form as it is now could not be made (its `seen` text, the reason): not tried again
    /// until the form or the design changes.
    failed: Option<(String, String)>,
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct DraftJob {
    for_seen: String,
    stop: Arc<AtomicBool>,
    at: Arc<Mutex<f64>>,
    done: mpsc::Receiver<GenerateDone>,
}

impl Drop for DraftJob {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Live {
    /// The toolpath to draw for the open form's operation, and whether it matches the form now
    /// (drawn faded when not).
    pub(crate) fn shown(&self) -> Option<(&ShownToolpath, bool)> {
        self.shown.as_ref().map(|(t, current)| (t, *current))
    }

    /// The line under the form: how far its toolpath has got while it is made, or why it could
    /// not be. `None` while there is nothing to say.
    pub(crate) fn status(&self) -> Option<(String, bool)> {
        if let Some(job) = &self.job {
            let f = job.at.lock().map(|f| *f).unwrap_or(0.0);
            return Some((tr!("ui.cam.generating_draft", percent = &crate::manufacture_generate::percent(f)).to_string(), false));
        }
        let (seen, why) = self.failed.as_ref()?;
        (self.seen.as_ref().map(|s| &s.0) == Some(seen)).then(|| (tr!("ui.cam.draft_not_generated", why = why).to_string(), true))
    }

    /// Forgets the form (closed, or live toolpaths switched off), stopping any work on it.
    pub(crate) fn clear(&mut self) {
        *self = Live::default();
    }
}

/// One frame of the open form's toolpath: `draft` is the form's unsaved operation and its setup
/// (`None` while a value doesn't read), `now` egui's clock. Starts, stops and takes up the work,
/// and asks for a repaint when the pause ends.
pub(crate) fn tick(app: &SolveApp, ctx: &egui::Context, live: &mut Live, draft: Option<(String, Operation)>, now: f64, generating: bool) {
    // Take up finished work first: a finished draft is shown at once if the form still matches.
    if let Some(job) = &live.job
        && let Some(done) = match job.done.try_recv() {
            Ok(done) => Some(Some(done)),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(None),
        }
    {
        let for_seen = job.for_seen.clone();
        live.job = None;
        match done {
            Some(done) if done.stopped.is_empty() => {
                if let Err(e) = done.answer {
                    live.failed = Some((for_seen, crate::manufacture_window::shop_error(&e.to_string()).to_string()));
                }
            }
            Some(_) => {}
            None => live.failed = Some((for_seen, tr!("ui.cam.generate_lost").to_string())),
        }
    }
    // A value that doesn't read keeps the last toolpath, faded.
    let Some((setup, op)) = draft else {
        if let Some((_, current)) = &mut live.shown {
            *current = false;
        }
        return;
    };
    let text = serde_json::to_string(&(&setup, &op, app.session.doc_revision())).unwrap_or_default();
    if live.seen.as_ref().map(|s| &s.0) != Some(&text) {
        live.seen = Some((text.clone(), setup, op, now));
        if let Some((_, current)) = &mut live.shown {
            *current = false;
        }
        // Work on older values is of no use now.
        if live.job.as_ref().is_some_and(|j| j.for_seen != text) {
            live.job = None;
        }
    }
    let Some((seen, setup, op, since)) = live.seen.clone() else { return };
    if live.shown.as_ref().is_some_and(|(_, current)| *current) || live.job.is_some() {
        return;
    }
    let wait = PAUSE_S - (now - since);
    if wait > 0.0 {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
        return;
    }
    // Made already (or saved unchanged): shown without making it again.
    if let Some(t) = solidcraft_engine::cmd::manufacture_toolpath::shown_draft(&app.session, &setup, &op) {
        live.shown = Some((t, true));
        live.failed = None;
        return;
    }
    // Not tried again until something changes; and a Generate in hand goes first.
    if live.failed.as_ref().is_some_and(|(f, _)| *f == seen) || generating {
        return;
    }
    live.failed = None;
    live.job = start(app, ctx, &setup, &op, seen);
}

/// Makes `op` (in `setup`) on a worker thread. `None` in the browser, or when no thread starts:
/// the form then waits for OK and Generate, as before.
fn start(app: &SolveApp, ctx: &egui::Context, setup: &str, op: &Operation, for_seen: String) -> Option<DraftJob> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let job = solidcraft_engine::cmd::manufacture_toolpath::begin_generate_draft(&app.session, setup, op).ok()?;
        let stop = Arc::new(AtomicBool::new(false));
        let at = Arc::new(Mutex::new(0.0_f64));
        let (tx, rx) = mpsc::channel();
        let (worker_stop, worker_at, worker_ctx) = (stop.clone(), at.clone(), ctx.clone());
        std::thread::Builder::new()
            .name("generate open operation".into())
            .spawn(move || {
                let progress = |_: usize, f: f64| {
                    if let Ok(mut at) = worker_at.lock() {
                        *at = f.max(*at);
                    }
                    worker_ctx.request_repaint();
                };
                let done = job.run(&worker_stop, &progress);
                let _ = tx.send(done);
                worker_ctx.request_repaint();
            })
            .ok()?;
        Some(DraftJob { for_seen, stop, at, done: rx })
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (app, ctx, setup, op, for_seen);
        None
    }
}

#[cfg(test)]
#[path = "manufacture_live_tests.rs"]
mod tests;
