//! Generate made off the window's thread: a long 3D toolpath must never leave the window stuck
//! (George's Fusion pain). The Manufacture window starts `cam.operation.generate` here with the
//! same parameters; a worker makes the toolpaths from a copy of the session, which shares the
//! session's toolpaths, so they show once made. The window shows which operation is being made
//! and how far it has got, with Stop. In the browser, or when no thread can start, the command
//! runs at once as before.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use serde_json::Value;
use solidcraft_engine::cmd::manufacture_toolpath::GenerateDone;

use crate::SolveApp;
use crate::manufacture_stopping::{Ends, Work};

/// How soon after a progress tick from a worker the window draws again: the bar moves ten times
/// a second at most.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) const PROGRESS_REPAINT: std::time::Duration = std::time::Duration::from_millis(100);

/// How long a stopped worker is waited for before the window lets it go. Most answer within this
/// and say what they finished; one in a long step (a big solve in the kernel) ends by itself later,
/// and its toolpaths, made or not, are looked up as ever.
const LET_GO: std::time::Duration = std::time::Duration::from_millis(500);

/// A generate being made on a worker thread. Dropped (the window closed), it stops the worker.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) struct Generating {
    /// What the generate was asked with, for the window's note of what failed.
    params: Value,
    operations: Vec<String>,
    /// Stop was pressed (or the window closed): every operation stops.
    stop: Arc<AtomicBool>,
    /// The worker's work, followed to its end after the window has let it go.
    work: Arc<Work>,
    /// The design it makes them in ([`solidcraft_engine::Session::uid`]).
    session: u64,
    /// A person pressed Stop, rather than an edit or another Generate.
    pressed: std::cell::Cell<bool>,
    /// That press not taken up by the window yet.
    just_pressed: std::cell::Cell<bool>,
    /// One stop for each operation (index as in `operations`): set for one deleted or changed
    /// while it is being made, so the work on it stops at once and the others go on.
    each: Arc<Vec<AtomicBool>>,
    /// Each operation as it was when the generate started (its saved form, as text), to see it
    /// deleted or changed; and the design's revision last looked at.
    started_as: Vec<Option<String>>,
    looked_at: Option<u64>,
    /// How far each operation has got (index as in `operations`): `None` until it starts, then 0
    /// to 1, and 1 once it is done. Several are made at once when they don't read one another.
    at: Arc<Mutex<Vec<Option<f64>>>>,
    /// When each operation started (index as in `operations`), for the seconds beside it.
    began: Arc<Mutex<Vec<Option<web_time::Instant>>>>,
    /// When it was asked for.
    asked: web_time::Instant,
    done: mpsc::Receiver<GenerateDone>,
}

impl Drop for Generating {
    fn drop(&mut self) {
        self.stop();
        // Not at its end yet: what it holds is free for the next Generate.
        if self.work.let_go() {
            solidcraft_engine::cmd::manufacture_toolpath::let_go_of(self.session, &self.operations);
        }
    }
}

/// Operation `id` as the design has it now, as text: `None` once it is deleted.
fn op_text(app: &SolveApp, id: &str) -> Option<String> {
    let mfg = &app.session.doc.manufacture;
    let (si, oi) = mfg.find_operation(id)?;
    serde_json::to_string(mfg.setups.get(si)?.operations.get(oi)?).ok()
}

/// What [`start`] did.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) enum Started {
    /// Being made on a worker: the window keeps it and calls [`tick`] each frame.
    Working(Generating),
    /// Made (or refused) at once, as the command answers.
    Done(Result<Value, String>),
}

/// Starts `cam.operation.generate` with `params` on a worker thread; `first` (the picked
/// operation) is made before the others.
pub(crate) fn start(app: &mut SolveApp, ctx: &egui::Context, params: Value, first: Option<&str>) -> Started {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use solidcraft_engine::cmd::manufacture_toolpath::begin_generate;
        let job = match begin_generate(&app.session, &params) {
            Ok(job) => job.first(first),
            Err(e) => return Started::Done(Err(e.to_string())),
        };
        if let Some(g) = spawn(app, job, params.clone(), ctx) {
            return Started::Working(g);
        }
    }
    let _ = (ctx, first);
    Started::Done(app.run(crate::manufacture_toolpath_view::GENERATE_COMMAND, params))
}

/// Starts making `ops` again on a worker thread, as live toolpath updates do after an edit, the
/// picked one (`first`) before the others.
/// `None` when nothing could start (none of them left, the browser, no thread).
pub(crate) fn start_operations(app: &SolveApp, ctx: &egui::Context, ops: &[String], first: Option<&str>) -> Option<Generating> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let job = solidcraft_engine::cmd::manufacture_toolpath::begin_generate_operations(&app.session, ops).ok()?.first(first);
        spawn(app, job, serde_json::json!({"operations": ops}), ctx)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (app, ctx, ops, first);
        None
    }
}

/// `operations`' own names, for the app's log.
pub(crate) fn names(app: &SolveApp, operations: &[String]) -> String {
    let mfg = &app.session.doc.manufacture;
    let name = |id: &String| {
        let op = mfg.find_operation(id).and_then(|(si, oi)| mfg.setups.get(si)?.operations.get(oi));
        op.map_or_else(|| "the open form's".to_string(), |o| o.name.clone())
    };
    operations.iter().map(name).collect::<Vec<_>>().join(", ")
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn spawn(
    app: &SolveApp,
    job: solidcraft_engine::cmd::manufacture_toolpath::GenerateJob,
    params: Value,
    ctx: &egui::Context,
) -> Option<Generating> {
    let operations = job.operations().to_vec();
    let started_as = operations.iter().map(|o| op_text(app, o)).collect();
    let stop = Arc::new(AtomicBool::new(false));
    let each: Arc<Vec<AtomicBool>> = Arc::new(operations.iter().map(|_| AtomicBool::new(false)).collect());
    let at = Arc::new(Mutex::new(vec![None::<f64>; operations.len()]));
    let began = Arc::new(Mutex::new(vec![None; operations.len()]));
    let work = Work::new(format!("Generate of {} toolpath(s): {}", operations.len(), names(app, &operations)));
    let ends = Ends::of(&work);
    let (tx, rx) = mpsc::channel();
    let held = work.clone();
    let (worker_each, worker_at, worker_began, worker_ctx) = (each.clone(), at.clone(), began.clone(), ctx.clone());
    std::thread::Builder::new()
        .name("generate toolpaths".into())
        .spawn(move || {
            let progress = |i: usize, f: f64| {
                if let Ok(mut began) = worker_began.lock()
                    && let Some(slot) = began.get_mut(i)
                {
                    slot.get_or_insert_with(web_time::Instant::now);
                }
                if let Ok(mut at) = worker_at.lock()
                    && let Some(slot) = at.get_mut(i)
                {
                    // Never back: a piece reported late from another thread can't undo progress.
                    *slot = Some(slot.map_or(f, |was: f64| was.max(f)));
                }
                // The bar moves ten times a second at most: a repaint for every tick kept the window
                // drawing flat out the whole time a toolpath was made.
                worker_ctx.request_repaint_after(PROGRESS_REPAINT);
            };
            // Counted from now, a wait for memory too.
            progress(0, 0.0);
            let _turn = Turn::take(&WORKING, &worker_each, &held);
            let done = job.run_each(&worker_each, &progress);
            drop(ends);
            let _ = tx.send(done);
            worker_ctx.request_repaint();
        })
        .ok()?;
    Some(Generating {
        params,
        operations,
        stop,
        work,
        session: app.session.uid,
        pressed: Default::default(),
        just_pressed: Default::default(),
        each,
        started_as,
        looked_at: Some(app.session.doc_revision()),
        at,
        began,
        asked: web_time::Instant::now(),
        done: rx,
    })
}

/// Workers making toolpaths, each by its operations' stops.
#[cfg(not(target_arch = "wasm32"))]
type Workers = Mutex<Vec<Arc<Vec<AtomicBool>>>>;

/// Those of this program now.
#[cfg(not(target_arch = "wasm32"))]
static WORKING: Workers = Mutex::new(Vec::new());

/// Whether a new worker waits, `stopped` workers told to stop being still at it. It starts beside
/// one, which may be minutes from hearing its stop; of more, each edit under live updates would
/// leave another behind, with its memory. With memory short (`low`) it waits for that one too (a
/// value changed in an open form, 2026-12-23: two 3D toolpaths' memory at once).
#[cfg(not(target_arch = "wasm32"))]
fn held_up(stopped: usize, low: impl FnOnce() -> bool) -> bool {
    stopped > 1 || stopped == 1 && low()
}

/// A worker's place among the others (first), until dropped.
#[cfg(not(target_arch = "wasm32"))]
struct Turn<'a>(&'a Workers, Arc<Vec<AtomicBool>>);

#[cfg(not(target_arch = "wasm32"))]
fn all_stopped(flags: &[AtomicBool]) -> bool {
    flags.iter().all(|f| f.load(Ordering::Relaxed))
}

#[cfg(not(target_arch = "wasm32"))]
impl<'a> Turn<'a> {
    /// Joins `workers`, once those stopped before it are few enough ([`held_up`]).
    fn take(workers: &'a Workers, mine: &Arc<Vec<AtomicBool>>, work: &Work) -> Self {
        while !all_stopped(mine)
            && held_up(workers.lock().map_or(0, |w| w.iter().filter(|o| all_stopped(o)).count()), solidcraft_engine::cmd::manufacture_memory::low)
        {
            work.hold(true);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        work.hold(false);
        if let Ok(mut w) = workers.lock() {
            w.push(mine.clone());
        }
        Turn(workers, mine.clone())
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Turn<'_> {
    fn drop(&mut self) {
        if let Ok(mut w) = self.0.lock() {
            w.retain(|o| !Arc::ptr_eq(o, &self.1));
        }
    }
}

/// Takes up a finished generate: what it was asked with, the command's answer, and the
/// operations a Stop left unmade. `None` while it is still being made. A worker lost without an
/// answer says so, rather than passing for a Stop. One that hasn't heard a Stop within
/// [`LET_GO`] is let go (George, 2026-12-24: "Stop still doesn't work").
pub(crate) fn tick(job: &mut Option<Generating>) -> Option<(Value, Result<Value, String>, Vec<String>)> {
    let g = job.as_ref()?;
    let done = match g.done.try_recv() {
        Ok(done) => (done.answer.map_err(|e| e.to_string()), done.stopped),
        Err(mpsc::TryRecvError::Empty) if g.work.since_asked().is_some_and(|s| s >= LET_GO.as_secs_f64()) => (Ok(Value::Null), g.unmade()),
        Err(mpsc::TryRecvError::Empty) => return None,
        Err(mpsc::TryRecvError::Disconnected) => (Err(tr!("ui.cam.generate_lost").to_string()), Vec::new()),
    };
    let g = job.take()?;
    // One stopped because it was deleted or changed is not "left unmade" by a Stop.
    let stopped = done.1.into_iter().filter(|o| !g.cancelled(o)).collect();
    Some((g.params.clone(), done.0, stopped))
}

/// What was being made when the panel last took its window out to draw it ([`take_window`]).
#[derive(Default)]
pub(crate) struct MakingNow {
    operations: Vec<String>,
    any: bool,
}

impl MakingNow {
    fn of(w: &crate::manufacture_window::ManufactureWindow) -> Self {
        let operations = w.generating.as_ref().map(|job| job.operations.clone()).unwrap_or_default();
        MakingNow { operations, any: w.generating.is_some() || w.live.generating() }
    }
}

/// Takes the Manufacture window out for its panel to draw. What is being made is noted first: the
/// buttons and the background check ask for it while the window is out.
pub(crate) fn take_window(app: &mut SolveApp) -> Option<crate::manufacture_window::ManufactureWindow> {
    let w = app.manufacture.take()?;
    app.manufacture_actions.making = MakingNow::of(&w);
    Some(w)
}

/// Whether a Generate is making `operation` (or will, in its turn): Simulate and Post leave
/// its setup alone meanwhile, rather than making the same toolpath again on the window's thread.
pub(crate) fn making(app: &SolveApp, operation: &str) -> bool {
    let operations = match &app.manufacture {
        Some(w) => w.generating.as_ref().map(|job| job.operations.as_slice()).unwrap_or_default(),
        None => app.manufacture_actions.making.operations.as_slice(),
    };
    operations.iter().any(|o| o == operation)
}

/// Whether a Generate is making any operation of `setup`: Simulate waits for it, Post and the
/// background check don't start meanwhile.
pub(crate) fn making_setup(app: &SolveApp, setup: &str) -> bool {
    app.session.doc.manufacture.setup(setup).is_some_and(|s| s.operations.iter().any(|o| making(app, &o.id)))
}

/// Whether any toolpath is being made now, a Generate's or the open form's.
pub(crate) fn making_any(app: &SolveApp) -> bool {
    app.manufacture.as_ref().map_or(app.manufacture_actions.making.any, |w| w.generating.is_some() || w.live.generating())
}

impl Generating {
    /// As while `operations` are being made, each `at` of the way, without making them; it ends
    /// when the sender is dropped.
    #[cfg(test)]
    pub(crate) fn pretend(operations: &[&str], at: f64) -> (mpsc::Sender<GenerateDone>, Self) {
        let (tx, done) = mpsc::channel();
        let g = Generating {
            params: Value::Null,
            operations: operations.iter().map(|o| o.to_string()).collect(),
            stop: Arc::default(),
            work: Work::new("a pretended Generate".into()),
            session: 0,
            pressed: Default::default(),
            just_pressed: Default::default(),
            each: Arc::new(operations.iter().map(|_| AtomicBool::new(false)).collect()),
            started_as: vec![None; operations.len()],
            looked_at: None,
            at: Arc::new(Mutex::new(vec![Some(at); operations.len()])),
            began: Arc::default(),
            asked: web_time::Instant::now(),
            done,
        };
        (tx, g)
    }

    /// The operations not made yet, by what the worker last said.
    fn unmade(&self) -> Vec<String> {
        let at = self.at.lock().map(|a| a.clone()).unwrap_or_default();
        let made = |i: usize| at.get(i).copied().flatten().is_some_and(|f| f >= 1.0);
        self.operations.iter().enumerate().filter(|&(i, _)| !made(i)).map(|(_, o)| o.clone()).collect()
    }

    /// Stop pressed by a person: nothing is made again until something changes.
    pub(crate) fn press_stop(&self) {
        self.pressed.set(true);
        self.just_pressed.set(true);
        self.work.asked("Stop pressed");
        self.stop();
    }

    /// A person's Stop, once: what waited behind this is then not started either.
    pub(crate) fn take_press(&self) -> bool {
        self.just_pressed.take()
    }

    /// Whether a person pressed Stop.
    pub(crate) fn pressed(&self) -> bool {
        self.pressed.get()
    }

    /// Asks the worker to stop; it does between pieces of work, keeping what it finished.
    pub(crate) fn stop(&self) {
        self.work.asked("told to stop");
        self.stop.store(true, Ordering::Relaxed);
        for f in self.each.iter() {
            f.store(true, Ordering::Relaxed);
        }
    }

    /// Stops at once the work on any operation deleted or changed since the generate started
    /// (George, 2026-12-09: deleting one while it generated didn't stop it). What is made from
    /// old values is never shown as current anyway; this frees the cores. Looks only when the
    /// design's revision moved.
    pub(crate) fn stop_changed(&mut self, app: &SolveApp) {
        let revision = app.session.doc_revision();
        if self.looked_at == Some(revision) {
            return;
        }
        self.looked_at = Some(revision);
        for (i, op) in self.operations.iter().enumerate() {
            if self.started_as.get(i).cloned().flatten() != op_text(app, op)
                && let Some(f) = self.each.get(i)
            {
                f.store(true, Ordering::Relaxed);
                // Counted as done in the progress line: it is no longer being made.
                if let Ok(mut at) = self.at.lock()
                    && let Some(slot) = at.get_mut(i)
                {
                    *slot = Some(1.0);
                }
            }
        }
    }

    /// Whether the work on `operation` was stopped because it was deleted or changed.
    fn cancelled(&self, operation: &str) -> bool {
        !self.stopping()
            && self.operations.iter().position(|o| o == operation).and_then(|i| self.each.get(i)).is_some_and(|f| f.load(Ordering::Relaxed))
    }

    /// What the worker made, once it is done: `Some(None)` for a worker lost without an answer.
    pub(crate) fn finished(&self) -> Option<Option<GenerateDone>> {
        match self.done.try_recv() {
            Ok(done) => Some(Some(done)),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(None),
        }
    }

    /// The flag its Stop sets, to look at after it is dropped.
    #[cfg(test)]
    pub(crate) fn stop_flag(&self) -> Arc<AtomicBool> {
        self.stop.clone()
    }

    /// The first operation it makes.
    pub(crate) fn operation(&self) -> Option<&str> {
        self.operations.first().map(String::as_str)
    }

    /// How long ago it was asked for, s.
    pub(crate) fn elapsed(&self) -> f64 {
        self.asked.elapsed().as_secs_f64()
    }

    /// An open form's one toolpath, going on as the saved operation `id`: its row says how far it
    /// has got, and a later change of the operation stops it.
    pub(crate) fn saved_as(mut self, app: &SolveApp, id: &str) -> Self {
        self.operations = vec![id.to_string()];
        self.started_as = vec![op_text(app, id)];
        self.looked_at = Some(app.session.doc_revision());
        self.params = serde_json::json!({"operation": id});
        self
    }

    /// Whether Stop was pressed.
    pub(crate) fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Whether it hasn't begun, waiting for work stopped before it to end.
    pub(crate) fn held(&self) -> bool {
        self.work.held()
    }

    /// Where the generate is now ([`Now`]).
    pub(crate) fn now(&self) -> Now<'_> {
        let at = self.at.lock().map(|a| a.clone()).unwrap_or_default();
        now_of(&self.operations, &at)
    }

    /// How long `operation` has been made for, s; none until it starts.
    pub(crate) fn seconds(&self, operation: &str) -> Option<f64> {
        let k = self.operations.iter().position(|o| o == operation)?;
        self.began.lock().ok()?.get(k).copied().flatten().map(|t| t.elapsed().as_secs_f64())
    }

    /// Stops the work on `operation` alone: its open form has newer values than it is made from.
    pub(crate) fn drop_operation(&self, operation: &str) {
        let Some(k) = self.operations.iter().position(|o| o == operation) else { return };
        if let Some(f) = self.each.get(k) {
            f.store(true, Ordering::Relaxed);
        }
        if let Ok(mut at) = self.at.lock()
            && let Some(slot) = at.get_mut(k)
        {
            *slot = Some(1.0);
        }
    }

    /// For an operation's row: how far it has got while it is being made, `Some(None)` while it
    /// waits its turn, `None` when this generate does not make it (or has made it).
    pub(crate) fn row(&self, operation: &str) -> Option<Option<f64>> {
        let k = self.operations.iter().position(|o| o == operation)?;
        if self.cancelled(operation) {
            return None;
        }
        let f = self.at.lock().ok().and_then(|a| a.get(k).copied()).flatten();
        match f {
            None => Some(None),
            Some(f) if f >= 1.0 => None,
            Some(f) => Some(Some(f)),
        }
    }
}

/// Where a generate is: the operations being made now, how many are done, of how many, and how
/// far the whole generate has got (each operation counting the same).
pub(crate) struct Now<'a> {
    pub(crate) working: Vec<&'a str>,
    pub(crate) done: usize,
    pub(crate) count: usize,
    pub(crate) fraction: f64,
}

fn now_of<'a>(operations: &'a [String], at: &[Option<f64>]) -> Now<'a> {
    let f = |i: usize| at.get(i).copied().flatten();
    let working = operations.iter().enumerate().filter(|(i, _)| f(*i).is_some_and(|f| f < 1.0)).map(|(_, o)| o.as_str()).collect();
    let done = (0..operations.len()).filter(|i| f(*i).is_some_and(|f| f >= 1.0)).count();
    let count = operations.len();
    let sum: f64 = (0..count).filter_map(f).map(|f| f.clamp(0.0, 1.0)).sum();
    Now { working, done, count, fraction: if count == 0 { 0.0 } else { sum / count as f64 } }
}

/// The progress line for `now`: the one operation being made by name, or how many are being made
/// at once. `name` gives an operation's name from its id.
pub(crate) fn progress_text(now: &Now<'_>, name: impl Fn(&str) -> String) -> String {
    let percent = percent(now.fraction);
    match now.working.as_slice() {
        [one] => tr!(
            "ui.cam.generating",
            operation = &name(one),
            at = &(now.done + 1).min(now.count).to_string(),
            count = &now.count.to_string(),
            percent = &percent
        )
        .to_string(),
        working => tr!(
            "ui.cam.generating_many",
            working = &working.len().to_string(),
            done = &now.done.to_string(),
            count = &now.count.to_string(),
            percent = &percent
        )
        .to_string(),
    }
}

/// `line`, saying so while the computer is low on memory and the work goes slower for it.
pub(crate) fn with_memory(line: String, slowed: bool) -> String {
    if slowed { format!("{line} · {}", tr!("ui.cam.generating_low_memory")) } else { line }
}

/// `line` with how long the work has taken so far, counting in whole seconds: "Generating: 12% ·
/// 1 min 5 s". Asks for the repaint that moves it on, so it counts through a step that reports
/// nothing (George, 2026-12-23: nearly two minutes with no sign that it was working).
pub(crate) fn with_seconds(ctx: &egui::Context, line: &str, seconds: Option<f64>) -> String {
    let Some(s) = seconds else { return line.to_string() };
    ctx.request_repaint_after(std::time::Duration::from_millis(500));
    let whole = s.max(0.0).floor();
    let time = if whole < 60.0 { format!("{whole} s") } else { crate::manufacture_toolpath_view::time_text(whole) };
    format!("{line} · {time}")
}

/// A fraction as a whole percentage, for the progress text.
pub(crate) fn percent(f: f64) -> String {
    format!("{:.0}", (f.clamp(0.0, 1.0) * 100.0).floor())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::scenario::Harness;

    /// A 40 x 30 box with a face operation, not yet made: the setup's id and the operation's.
    fn faced(h: &mut Harness) -> (String, String) {
        h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
        let tool = json!({
            "id": "T1", "number": 1, "length_offset": 1, "diameter_offset": 1,
            "kind": "flat_end_mill", "description": "10 mm", "vendor": null, "product_id": null,
            "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
            "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0,
            "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null,
            "presets": []
        });
        h.app.run("cam.tools.add", json!({"tools": [tool]})).unwrap();
        let setup = h.app.run("cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0}})).unwrap()["setup"]
            .as_str()
            .unwrap()
            .to_string();
        let passes = json!({"top": 21.0, "bottom": 20.0, "stepdown": 1.0, "stepover": 7.0, "radial_stock_to_leave": 0.0,
            "axial_stock_to_leave": 0.0, "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
        let op = h
            .app
            .run(
                "cam.operation.create",
                json!({"setup": setup, "tool": "T1", "kind": {"kind": "three_axis", "strategy": "face", "passes": passes}, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
            )
            .unwrap()["operation"]
            .as_str()
            .unwrap()
            .to_string();
        (setup, op)
    }

    /// Ticked until the worker answers.
    fn finish(job: Started) -> (Value, Result<Value, String>, Vec<String>) {
        let Started::Working(job) = job else { panic!("a worker thread should start") };
        let mut job = Some(job);
        for _ in 0..60_000 {
            if let Some(done) = tick(&mut job) {
                return done;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("the generate never finished");
    }

    /// A `cam.operation.generate` sent over the control channel runs on a copy beside the window
    /// (P-4142: one tilted rest roughing held the window 37 minutes and could not be cancelled);
    /// what it made is the window's, and a Cancel stops it before anything more is made.
    #[test]
    fn a_control_generate_runs_beside_the_window_and_a_cancel_stops_it() {
        let mut h = Harness::new();
        let (_, op) = faced(&mut h);
        h.app.home.open = false;
        h.app.apply_off_thread = Some(std::time::Duration::ZERO);
        let (req, reply) =
            crate::control::ControlRequest::new("engine.execute", json!({"command": "cam.operation.generate", "params": {"operation": op}}));
        assert!(req.ticket.take());
        let ctx = h.ctx.clone();
        assert!(h.app.offload_control_into(&ctx, req, crate::control_job::JobTarget::App).is_none(), "it runs beside the window");
        let mut answer = None;
        for _ in 0..6000 {
            h.app.poll_control_jobs(&ctx);
            if let Ok(v) = reply.try_recv() {
                answer = Some(v);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let answer = answer.expect("answered");
        assert_eq!(answer["result"]["generated"][0]["operation"], op.as_str(), "{answer}");
        assert_eq!(h.app.run("cam.operation.generate", json!({"operation": op})).unwrap()["generated"][0]["reused"], true, "the window has it");

        // Cancelled: the command stops between pieces of work and makes nothing.
        let mut h = Harness::new();
        let (_, op) = faced(&mut h);
        let progress = std::sync::Arc::new(solidcraft_engine::doc::progress::Progress::default());
        progress.cancel();
        let session = &mut h.app.session;
        let answer = solidcraft_engine::doc::progress::watch(progress, || session.execute("cam.operation.generate", &json!({"operation": op})));
        let Err(e) = answer else { panic!("a stopped generate is no success: {answer:?}") };
        assert!(e.to_string().contains("cancelled"), "{e}");
        assert!(solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths(&h.app.session).is_empty(), "nothing made");

        // Stopped part way, the reply says it was stopped and names what it left, by name; the
        // toolpaths made before the stop are kept (Verify Vera).
        let name = h.app.session.doc.manufacture.setups[0].operations[0].name.clone();
        let note = solidcraft_engine::cmd::manufacture_toolpath::stopped_note(&h.app.session, std::slice::from_ref(&op));
        assert!(note.ends_with(&format!("not generated: {name}")), "{note}");
        let (req, _reply) =
            crate::control::ControlRequest::new("engine.execute", json!({"command": "cam.operation.generate", "params": {"operation": op}}));
        let worker = json!({"ok": false, "error": format!("cam.operation.generate: stopped: {note}")});
        assert_eq!(crate::control_job::generate_stop_note(&req, Some(&worker)).as_deref(), Some(note.as_str()));
        let (other, _reply) = crate::control::ControlRequest::new("engine.execute", json!({"command": "inspect.measure", "params": {}}));
        assert_eq!(crate::control_job::generate_stop_note(&other, Some(&worker)), None, "only a Generate's");
    }

    /// A batch that starts with Generate (alone or after other readings) has it made on a copy
    /// beside the window, as the batch's readings are; the window's run of the batch then takes
    /// that answer.
    #[test]
    fn a_batch_starting_with_generate_makes_it_beside_the_window() {
        let mut h = Harness::new();
        let (_, op) = faced(&mut h);
        h.app.home.open = false;
        h.app.apply_off_thread = Some(std::time::Duration::ZERO);
        h.app.preferences.agent_off_thread = true;
        let batch = json!({"commands": [
            {"command": "cam.operation.generate", "params": {"operation": op}},
            {"command": "cam.program", "params": {}}
        ]});
        let (req, reply) = crate::control::ControlRequest::new("engine.batch", batch);
        assert!(req.ticket.take());
        let ctx = h.ctx.clone();
        assert!(h.app.offload_control_into(&ctx, req, crate::control_job::JobTarget::App).is_none(), "the batch waits for its copy");
        let mut answer = None;
        for _ in 0..6000 {
            h.app.poll_control_jobs(&ctx);
            if let Ok(v) = reply.try_recv() {
                answer = Some(v);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let answer = answer.expect("answered");
        assert_eq!(answer["ok"], true, "{answer}");
        assert!(answer.to_string().contains(op.as_str()), "{answer}");
        assert_eq!(h.app.run("cam.operation.generate", json!({"operation": op})).unwrap()["generated"][0]["reused"], true, "the window has it");
    }

    /// Generate picked from the right-click menu is made on the window's worker, never on the
    /// window's thread.
    #[test]
    fn generate_from_the_menu_is_made_on_the_worker() {
        let mut h = Harness::new();
        let (setup, op) = faced(&mut h);
        // No MANUFACTURE window yet: Generate opens it and is still made on its worker.
        h.app.manufacture = None;
        assert!(crate::manufacture_window::queue_generate(&mut h.app, &json!({"setup": setup})));
        h.frame();
        assert!(h.app.manufacture.as_ref().is_some_and(|w| w.queued_generate.is_none()), "taken up");
        let mut made = false;
        for _ in 0..6000 {
            h.frame();
            if h.app.manufacture.as_ref().is_some_and(|w| w.generating.is_none())
                && !solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths(&h.app.session).is_empty()
            {
                made = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(made, "the worker made {op}");
    }

    /// With the in-process stock shown, an operation with no toolpath stays without: the stock is
    /// drawn uncut and says so (Bill, 2026-12-23: a stopped toolpath came out of the stock display
    /// 30 seconds later). Once Generate makes it, the stock is cut with it.
    #[test]
    fn the_shown_stock_makes_no_toolpath_and_follows_generate() {
        let mut h = Harness::new();
        let (setup, op) = faced(&mut h);
        // Opens the panel; the Generate itself is taken back, as after Stop: nothing being made,
        // nor waiting to be.
        assert!(crate::manufacture_window::queue_generate(&mut h.app, &json!({"setup": setup})));
        if let Some(w) = h.app.manufacture.as_mut() {
            w.live_on = false;
            w.queued_generate = None;
        }
        let until = |h: &mut Harness, done: &dyn Fn(&Harness) -> bool| {
            for _ in 0..3000 {
                h.frame();
                if done(h) {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            false
        };
        let says_uncut = |h: &Harness| crate::manufacture_stock_view::status(&h.ctx).is_some_and(|s| s.contains("has no toolpath yet"));
        assert!(until(&mut h, &says_uncut), "the stock is shown, uncut: {:?}", crate::manufacture_stock_view::status(&h.ctx));
        assert!(solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths(&h.app.session).is_empty(), "the stock made {op}");
        assert!(crate::manufacture_window::queue_generate(&mut h.app, &json!({"setup": setup})));
        assert!(until(&mut h, &|h| crate::manufacture_stock_view::status(&h.ctx).is_none()), "the stock follows the toolpath");
        assert_eq!(solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths(&h.app.session).len(), 1);
    }

    /// George, 2026-12-23: "when the setup stock is edited or a toolpath above it is edited it
    /// should not show the old in process stock": it is gone from the view in the next frame, and
    /// back once the new one is worked out. An open setup form draws its own stock alone.
    #[test]
    fn an_edited_blank_or_toolpath_takes_the_old_stock_out_of_the_view() {
        use crate::manufacture_stock_view as stock;
        let mut h = Harness::new();
        let (setup, op) = faced(&mut h);
        assert!(crate::manufacture_window::queue_generate(&mut h.app, &json!({"setup": setup})));
        if let Some(w) = h.app.manufacture.as_mut() {
            w.live_on = false;
        }
        // The stock drawn, by its address; none is 0.
        let drawn = |h: &Harness| stock::still(&h.app, &h.ctx).map_or(0, |s| std::sync::Arc::as_ptr(&s) as usize);
        let settled = |h: &mut Harness, cut: bool| {
            for _ in 0..3000 {
                h.frame();
                let busy = h.app.manufacture.as_ref().is_some_and(|w| w.generating.is_some() || w.queued_generate.is_some());
                let says = stock::status(&h.ctx);
                if !busy && drawn(h) != 0 && says.is_none() == cut && says.as_deref() != Some(tr!("ui.cam.stock_working")) {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            false
        };
        assert!(settled(&mut h, true), "cut: {:?}", stock::status(&h.ctx));
        // The blank is edited: the old stock is gone at once, then the new blank is drawn, uncut.
        h.app.run("cam.setup.update", json!({"setup": setup, "stock_around": {"side": 6.0, "top": 1.0}})).unwrap();
        h.frame();
        assert_eq!(drawn(&h), 0, "the old stock stayed");
        assert!(settled(&mut h, false), "the new blank: {:?}", stock::status(&h.ctx));
        // The toolpath is made again: the blank stays until it is cut. Then the toolpath is edited.
        assert!(crate::manufacture_window::queue_generate(&mut h.app, &json!({"setup": setup})));
        assert!(settled(&mut h, true), "cut again: {:?}", stock::status(&h.ctx));
        h.app.run("cam.operation.update", json!({"operation": op, "cutting_feed": 900.0})).unwrap();
        h.frame();
        assert_eq!(drawn(&h), 0, "the edited toolpath's cut stayed");
        // An edit that changes neither leaves the stock where it is.
        assert!(settled(&mut h, false));
        let before = drawn(&h);
        h.app
            .run("solid.box", json!({"length": 5, "width": 5, "height": 5, "corner": [200, 0, 0], "operation": "new", "body_name": "Other"}))
            .unwrap();
        h.frame();
        assert_eq!(drawn(&h), before);
    }

    #[test]
    fn generate_is_made_beside_the_window_and_shows_when_done() {
        let mut h = Harness::new();
        let (setup, op) = faced(&mut h);
        let ctx = h.ctx.clone();
        let (params, answer, stopped) = finish(start(&mut h.app, &ctx, json!({"setup": setup}), None));
        assert_eq!(params["setup"], setup.as_str());
        assert!(stopped.is_empty());
        let answer = answer.unwrap();
        assert_eq!(answer["generated"][0]["operation"], op.as_str(), "{answer}");
        // The window's session shows what the worker made, and the command now reuses it.
        let shown = solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths(&h.app.session);
        assert_eq!(shown.len(), 1);
        assert_eq!(h.app.run("cam.operation.generate", json!({"operation": op})).unwrap()["generated"][0]["reused"], true);
    }

    #[test]
    fn a_refused_generate_answers_at_once_and_a_stopped_one_lists_what_it_left() {
        let mut h = Harness::new();
        let (setup, op) = faced(&mut h);
        let ctx = h.ctx.clone();
        let Started::Done(Err(e)) = start(&mut h.app, &ctx, json!({"operation": "nope"}), None) else { panic!("refused at once") };
        assert!(e.contains("nope"), "{e}");
        // Stopped before it starts: nothing made, the operation listed as not made yet.
        let Started::Working(job) = start(&mut h.app, &ctx, json!({"setup": setup}), None) else { panic!("a worker") };
        assert!(job.row(&op).is_none_or(|f| f.is_none_or(|f| (0.0..1.0).contains(&f))));
        assert!(job.row("not in this generate").is_none());
        assert!(job.seconds("not in this generate").is_none());
        job.stop();
        assert!(job.stopping());
        let (_, answer, stopped) = finish(Started::Working(job));
        // The worker may have finished before Stop: either it is made or it is listed as stopped.
        let made = answer.unwrap()["generated"].as_array().map_or(0, Vec::len);
        assert_eq!(made + stopped.len(), 1);
    }

    #[test]
    fn a_new_worker_starts_beside_one_stopped_worker_and_waits_for_more() {
        assert!(!held_up(0, || true) && !held_up(1, || false));
        assert!(held_up(1, || true), "memory short");
        assert!(held_up(2, || false) && held_up(5, || false));
    }

    #[test]
    fn a_worker_held_up_by_stopped_ones_says_it_waits_and_starts_once_they_end() {
        let workers: Workers = Mutex::new((0..2).map(|_| Arc::new(vec![AtomicBool::new(true)])).collect());
        let work = Work::new("a test's work".into());
        let mine = Arc::new(vec![AtomicBool::new(false)]);
        std::thread::scope(|s| {
            let worker = s.spawn(|| drop(Turn::take(&workers, &mine, &work)));
            let began = std::time::Instant::now();
            while !work.held() {
                assert!(began.elapsed().as_secs() < 10 && !worker.is_finished(), "it must wait, and say so");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            workers.lock().unwrap().clear();
        });
        assert!(!work.held(), "started");
    }

    #[test]
    fn a_worker_that_does_not_hear_a_stop_is_let_go_within_a_second() {
        // One toolpath made, one at 40% in a step that never looks up.
        let (tx, g) = Generating::pretend(&["a", "b"], 0.4);
        g.at.lock().unwrap()[0] = Some(1.0);
        let mut job = Some(g);
        assert!(tick(&mut job).is_none(), "not asked to stop: waited for");
        job.as_ref().unwrap().press_stop();
        let began = web_time::Instant::now();
        let (_, answer, stopped) = loop {
            if let Some(done) = tick(&mut job) {
                break done;
            }
            assert!(began.elapsed().as_secs_f64() < 0.9, "still held");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert!(job.is_none() && answer.is_ok());
        assert_eq!(stopped, ["b"], "the one finished before it is not listed");
        drop(tx);
    }

    #[test]
    fn a_generate_that_cannot_make_its_operation_ends_at_once_and_leaves_no_progress_showing() {
        let mut h = Harness::new();
        let (setup, _) = faced(&mut h);
        let passes = json!({"top": 21.0, "bottom": 20.0, "stepdown": 1.0, "stepover": 7.0, "radial_stock_to_leave": 0.0,
            "axial_stock_to_leave": 0.0, "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
        let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": ["Part::no such edge"], "passes": passes, "side": "outside"});
        let bad = h
            .app
            .run(
                "cam.operation.create",
                json!({"setup": setup, "tool": "T1", "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
            )
            .unwrap()["operation"]
            .as_str()
            .unwrap()
            .to_string();
        crate::manufacture_window::open(&mut h.app);
        let ctx = h.ctx.clone();
        let Started::Working(job) = start(&mut h.app, &ctx, json!({"operation": bad}), None) else { panic!("a worker") };
        let mut job = Some(job);
        let mut done = None;
        for _ in 0..60_000 {
            // Once the operation has failed it shows as done, never stuck part way.
            if let Some(g) = &job
                && g.now().done == 1
            {
                assert!(g.row(&bad).is_none() && g.now().working.is_empty());
            }
            if let Some(d) = tick(&mut job) {
                done = Some(d);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let (_, answer, stopped) = done.expect("the generate ended");
        // Generate never refuses (George, 2026-12-08): the operation is answered with an empty
        // toolpath whose finding says why.
        let answer = answer.expect("answered");
        assert_eq!(answer["generated"][0]["findings"][0]["kind"], json!("not_made"), "{answer}");
        assert!(stopped.is_empty());
        // Taken up: nothing left being generated, so no progress line or Stop.
        assert!(job.is_none());
    }

    #[test]
    fn an_operation_deleted_or_changed_while_it_generates_is_stopped_alone() {
        let mut h = Harness::new();
        let (_, op) = faced(&mut h);
        let other = "elsewhere".to_string();
        let (_tx, rx) = mpsc::channel::<GenerateDone>();
        let mut job = Generating {
            work: Work::new("a test's".into()),
            session: 0,
            pressed: Default::default(),
            just_pressed: Default::default(),
            params: json!({"operation": op}),
            operations: vec![op.clone(), other.clone()],
            stop: Arc::new(AtomicBool::new(false)),
            each: Arc::new(vec![AtomicBool::new(false), AtomicBool::new(false)]),
            started_as: vec![op_text(&h.app, &op), None],
            looked_at: Some(h.app.session.doc_revision()),
            at: Arc::new(Mutex::new(vec![Some(0.4), Some(0.2)])),
            began: Arc::default(),
            asked: web_time::Instant::now(),
            done: rx,
        };
        // Nothing changed: nothing stops.
        job.stop_changed(&h.app);
        assert!(!job.each[0].load(Ordering::Relaxed) && !job.each[1].load(Ordering::Relaxed));
        assert_eq!(job.row(&op), Some(Some(0.4)));
        // Changed: its work stops, the other's goes on, and its row no longer says generating.
        h.app.run("cam.operation.update", json!({"operation": op, "cutting_feed": 1234.0})).unwrap();
        job.stop_changed(&h.app);
        assert!(job.each[0].load(Ordering::Relaxed));
        assert!(!job.each[1].load(Ordering::Relaxed));
        assert!(job.cancelled(&op) && !job.cancelled(&other));
        assert_eq!(job.row(&op), None);
        assert!(!job.stopping(), "not a Stop: the rest goes on");
        // Deleted: the same.
        let (_tx2, rx2) = mpsc::channel::<GenerateDone>();
        let mut job = Generating {
            work: Work::new("a test's".into()),
            session: 0,
            pressed: Default::default(),
            just_pressed: Default::default(),
            params: json!({"operation": op}),
            operations: vec![op.clone(), other.clone()],
            stop: Arc::new(AtomicBool::new(false)),
            each: Arc::new(vec![AtomicBool::new(false), AtomicBool::new(false)]),
            started_as: vec![op_text(&h.app, &op), None],
            looked_at: None,
            at: Arc::new(Mutex::new(vec![Some(0.4), Some(0.2)])),
            began: Arc::default(),
            asked: web_time::Instant::now(),
            done: rx2,
        };
        h.app.run("cam.operation.delete", json!({"operation": op})).unwrap();
        job.stop_changed(&h.app);
        assert!(job.each[0].load(Ordering::Relaxed));
        // Stop stops them all.
        job.stop();
        assert!(job.each.iter().all(|f| f.load(Ordering::Relaxed)) && job.stopping());
    }

    #[test]
    fn a_worker_lost_without_an_answer_says_so_rather_than_passing_for_a_stop() {
        let (tx, rx) = mpsc::channel::<GenerateDone>();
        drop(tx);
        let job = Generating {
            work: Work::new("a test's".into()),
            session: 0,
            pressed: Default::default(),
            just_pressed: Default::default(),
            params: json!({"setup": "s"}),
            operations: vec!["a".into()],
            stop: Arc::new(AtomicBool::new(false)),
            each: Arc::new(vec![AtomicBool::new(false)]),
            started_as: vec![None],
            looked_at: None,
            at: Arc::new(Mutex::new(vec![None])),
            began: Arc::default(),
            asked: web_time::Instant::now(),
            done: rx,
        };
        let (_, answer, stopped) = tick(&mut Some(job)).expect("taken up");
        assert_eq!(answer, Err(tr!("ui.cam.generate_lost").to_string()));
        assert!(stopped.is_empty());
    }

    #[test]
    fn simulate_and_post_can_tell_what_a_generate_is_making() {
        let mut h = Harness::new();
        let (setup, op) = faced(&mut h);
        crate::manufacture_window::open(&mut h.app);
        let ctx = h.ctx.clone();
        let Started::Working(job) = start(&mut h.app, &ctx, json!({"setup": setup}), None) else { panic!("a worker") };
        assert!(!making(&h.app, &op));
        if let Some(w) = h.app.manufacture.as_mut() {
            w.generating = Some(job);
        }
        assert!(making(&h.app, &op) && !making(&h.app, "other"));
        assert!(making_setup(&h.app, &setup) && !making_setup(&h.app, "other"));
        // Simulate pressed meanwhile waits: no playback read and no check started, so nothing
        // makes the same toolpath a second time.
        crate::manufacture_actions::simulate_from(&mut h.app, &ctx, &setup, None);
        assert_eq!(h.app.manufacture_actions.simulate_after, Some((setup.clone(), None)));
        assert_eq!(crate::manufacture_playback_view::phase(&ctx), "closed");
        assert!(h.app.manufacture_actions.check.running.is_none());
        // Once Generate is done, the waiting Simulate opens the playback.
        if let Some(w) = h.app.manufacture.as_mut() {
            w.generating = None;
        }
        crate::manufacture_actions::check_tick(&mut h.app, &ctx, Some(&setup), true);
        assert!(h.app.manufacture_actions.simulate_after.is_none());
        assert_ne!(crate::manufacture_playback_view::phase(&ctx), "closed");
    }

    /// The panel draws Simulate, Post and the check with its window taken out: the check still
    /// sees that a toolpath is being made and leaves it the computer.
    #[test]
    fn the_check_drawn_in_the_panel_waits_for_a_toolpath_being_made() {
        let mut h = Harness::new();
        let (_, op) = faced(&mut h);
        h.app.run("cam.operation.generate", json!({"operation": op})).unwrap();
        crate::manufacture_window::open(&mut h.app);
        let (_made, job) = Generating::pretend(&[&op], 0.5);
        h.app.manufacture.as_mut().unwrap().generating = Some(job);
        h.frames_at_rest(3.0, 0.1);
        assert!(h.app.manufacture.as_ref().is_some_and(|w| w.generating.is_some()), "still being made");
        let c = &h.app.manufacture_actions.check;
        assert!(c.running.is_none() && c.done.is_none(), "the check started beside it");
        h.app.manufacture.as_mut().unwrap().generating = None;
        for _ in 0..6000 {
            h.frames_at_rest(0.1, 0.1);
            if h.app.manufacture_actions.check.done.is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("no check after it");
    }

    /// An open form stopped a Generate's work on its operation, then live updates were switched
    /// off: the toolpath the Generate was asked for is made all the same.
    #[test]
    fn a_toolpath_an_open_form_took_over_is_still_made_with_live_updates_off() {
        let mut h = Harness::new();
        let (setup, op) = faced(&mut h);
        assert!(crate::manufacture_window::queue_generate(&mut h.app, &json!({"setup": setup})));
        if let Some(w) = h.app.manufacture.as_mut() {
            w.live_on = false;
            w.queued_generate = None;
            w.live.took_over = Some(op.clone());
        }
        let mut made = false;
        for _ in 0..3000 {
            h.frame();
            made = solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths(&h.app.session).iter().any(|t| t.operation == op);
            if made {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(made, "asked again");
        // With another Generate waiting for the one being made, it is kept until that one is off.
        let (tx, job) = Generating::pretend(&["other"], 0.1);
        if let Some(w) = h.app.manufacture.as_mut() {
            w.generating = Some(job);
            w.queued_generate = Some(json!({"setup": setup}));
            w.live.took_over = Some(op.clone());
        }
        h.frames(2);
        let kept = |h: &Harness| h.app.manufacture.as_ref().and_then(|w| w.live.took_over.clone());
        assert_eq!(kept(&h).as_deref(), Some(op.as_str()));
        drop(tx);
        for _ in 0..3000 {
            h.frame();
            if kept(&h).is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("never asked again");
    }

    /// The row says it is generating, with the seconds counting, from the moment the work starts:
    /// before the strategy has reported anything, never "Waiting to generate" (George, 2026-12-23).
    #[test]
    fn a_started_toolpath_counts_its_seconds_before_it_reports_progress() {
        let mut h = Harness::new();
        let (_, op) = faced(&mut h);
        let job = solidcraft_engine::cmd::manufacture_toolpath::begin_generate(&h.app.session, &json!({"operation": op})).unwrap();
        let told = Mutex::new(Vec::new());
        job.run_each(&[AtomicBool::new(false)], &|i, f| told.lock().unwrap().push((i, f)));
        assert_eq!(told.lock().unwrap().first(), Some(&(0, 0.0)), "told at the start");
        assert_eq!(with_seconds(&h.ctx, "Generating: 0%", Some(0.4)), "Generating: 0% · 0 s");
        assert_eq!(with_seconds(&h.ctx, "Generating: 9%", Some(59.99)), "Generating: 9% · 59 s");
        assert_eq!(with_seconds(&h.ctx, "Generating: 9%", Some(111.2)), "Generating: 9% · 1 min 51 s");
        assert_eq!(with_seconds(&h.ctx, "Waiting", None), "Waiting");
        // Why it is slower, while it is.
        assert_eq!(with_memory("Generating: 9%".into(), false), "Generating: 9%");
        assert_eq!(with_memory("Generating: 9%".into(), true), "Generating: 9% · slower, this PC is low on memory");
    }

    #[test]
    fn the_progress_line_names_the_one_operation_or_counts_those_made_at_once() {
        let ops: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        let name = |o: &str| format!("op {o}");
        // Nothing started: no one working, nothing done.
        let now = now_of(&ops, &[None, None, None, None]);
        assert!(now.working.is_empty() && now.done == 0 && now.fraction == 0.0);
        // One at a time: it is named, with its place.
        let now = now_of(&ops, &[Some(1.0), Some(0.5), None, None]);
        assert_eq!(now.working, ["b"]);
        assert_eq!(
            progress_text(&now, name),
            tr!("ui.cam.generating", operation = "op b", at = "2", count = "4", percent = &percent(1.5 / 4.0)).to_string()
        );
        // Three at once, one done: counted, the whole generate's share done.
        let now = now_of(&ops, &[Some(1.0), Some(0.5), Some(0.25), Some(0.25)]);
        assert_eq!(now.working, ["b", "c", "d"]);
        assert_eq!(now.done, 1);
        assert!((now.fraction - 0.5).abs() < 1e-12);
        assert_eq!(progress_text(&now, name), tr!("ui.cam.generating_many", working = "3", done = "1", count = "4", percent = "50").to_string());
    }
}
