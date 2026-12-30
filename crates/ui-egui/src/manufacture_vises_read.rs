//! A setup's Save brings its new vises into the design, and the first time a real one takes seconds
//! to read. Save pressed before its picture is up waits here while it is read beside the window, and
//! then goes on by itself.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use serde_json::Value;
use solidcraft_engine::cmd::manufacture_fixture_from_file::{give_up, to_bring_in};
use solidcraft_engine::doc::manufacture::model::FixtureUse;

use crate::manufacture_window::{Checks, Then};
use crate::{SolveApp, ui_kit};

/// The read a Save waits for.
#[derive(Clone, Debug)]
pub(crate) struct Reading {
    done: Arc<AtomicBool>,
    /// When Save was pressed (egui's clock, s).
    from: f64,
    waits: Arc<Waits>,
}

/// The Save that waits. Where it goes before it went on (Cancel, another form), what was read for it
/// goes too.
#[derive(Debug, Default)]
struct Waits {
    went_on: AtomicBool,
}

impl Drop for Waits {
    fn drop(&mut self) {
        if !*self.went_on.get_mut() {
            give_up();
        }
    }
}

/// Says it is done when it goes, also where the read broke off.
struct Done(Arc<AtomicBool>, egui::Context);

impl Drop for Done {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
        self.1.request_repaint();
    }
}

/// How long a wait goes unsaid, s: one that is over at once would only flash.
const UNSAID_S: f64 = 0.25;

/// What a pressed Save waits for, over its button where "Ready to save" stands.
pub(crate) fn line(ctx: &egui::Context, reading: Option<&Reading>) -> Option<Checks> {
    let waited = ctx.input(|i| i.time) - reading?.from;
    if waited < UNSAID_S {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(UNSAID_S - waited.max(0.0)));
        return None;
    }
    Some(Checks { line: tr!("ui.cam.setup_reading_vises").to_string(), tone: ui_kit::StatusTone::Dim, then: Then::Nothing, cut_time: None })
}

/// Holds back a Save in `run` of the setup `editing` (`None`: a new one) while the vises it brings in
/// are read; `opens`: the one that is opened in Design after it. Whether the one that waited is to go on now.
pub(crate) fn hold(
    app: &SolveApp,
    ctx: &egui::Context,
    reading: &mut Option<Reading>,
    (editing, opens): (Option<&str>, Option<&str>),
    run: &mut Option<(&'static str, Value)>,
) -> bool {
    let saves = |run: &Option<(&'static str, Value)>| run.as_ref().is_some_and(|(id, _)| matches!(*id, "cam.setup.create" | "cam.setup.update"));
    if let Some(r) = reading {
        let done = r.done.load(Ordering::Acquire);
        if done {
            r.waits.went_on.store(true, Ordering::Release);
            *reading = None;
        } else if saves(run) {
            *run = None;
        }
        return done;
    }
    // The browser has no thread to give: the save reads them itself.
    if !saves(run) || !app.session.cam_fixture_files_beside {
        return false;
    }
    let uses = run.as_ref().and_then(|(_, p)| p.get("workholding")).and_then(|w| serde_json::from_value::<Vec<FixtureUse>>(w.clone()).ok());
    let Some(read) = to_bring_in(&app.session, editing, uses.as_deref(), opens) else { return false };
    let done = Arc::new(AtomicBool::new(false));
    let end = Done(done.clone(), ctx.clone());
    let waits = Arc::new(Waits::default());
    let asked: Weak<Waits> = Arc::downgrade(&waits);
    let started = crate::worker::spawn("fixture models", move || {
        let _end = end;
        read.run();
        if asked.strong_count() == 0 {
            give_up();
        }
    });
    if started.is_ok() {
        *reading = Some(Reading { done, from: ctx.input(|i| i.time), waits });
        *run = None;
    }
    false
}

#[cfg(test)]
#[path = "manufacture_vises_read_tests.rs"]
mod tests;
