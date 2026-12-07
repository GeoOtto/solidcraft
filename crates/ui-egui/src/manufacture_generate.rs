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

/// A generate being made on a worker thread. Dropped (the window closed), it stops the worker.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) struct Generating {
    /// What the generate was asked with, for the window's note of what failed.
    params: Value,
    operations: Vec<String>,
    stop: Arc<AtomicBool>,
    /// The operation being made (index in `operations`) and how far it has got (0 to 1).
    at: Arc<Mutex<(usize, f64)>>,
    done: mpsc::Receiver<GenerateDone>,
}

impl Drop for Generating {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// What [`start`] did.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) enum Started {
    /// Being made on a worker: the window keeps it and calls [`tick`] each frame.
    Working(Generating),
    /// Made (or refused) at once, as the command answers.
    Done(Result<Value, String>),
}

/// Starts `cam.operation.generate` with `params` on a worker thread.
pub(crate) fn start(app: &mut SolveApp, ctx: &egui::Context, params: Value) -> Started {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use solidcraft_engine::cmd::manufacture_toolpath::begin_generate;
        let job = match begin_generate(&app.session, &params) {
            Ok(job) => job,
            Err(e) => return Started::Done(Err(e.to_string())),
        };
        let operations = job.operations().to_vec();
        let stop = Arc::new(AtomicBool::new(false));
        let at = Arc::new(Mutex::new((0, 0.0)));
        let (tx, rx) = mpsc::channel();
        let (worker_stop, worker_at, worker_ctx) = (stop.clone(), at.clone(), ctx.clone());
        let worker = std::thread::Builder::new().name("generate toolpaths".into()).spawn(move || {
            let progress = |i: usize, f: f64| {
                if let Ok(mut at) = worker_at.lock() {
                    *at = (i, f);
                }
                worker_ctx.request_repaint();
            };
            let done = job.run(&worker_stop, &progress);
            let _ = tx.send(done);
            worker_ctx.request_repaint();
        });
        if worker.is_ok() {
            return Started::Working(Generating { params, operations, stop, at, done: rx });
        }
    }
    let _ = ctx;
    Started::Done(app.run(crate::manufacture_toolpath_view::GENERATE_COMMAND, params))
}

/// Takes up a finished generate: what it was asked with, the command's answer, and the
/// operations a Stop left unmade. `None` while it is still being made. A worker lost without an
/// answer says so, rather than passing for a Stop.
pub(crate) fn tick(job: &mut Option<Generating>) -> Option<(Value, Result<Value, String>, Vec<String>)> {
    let g = job.as_ref()?;
    let done = match g.done.try_recv() {
        Ok(done) => (done.answer.map_err(|e| e.to_string()), done.stopped),
        Err(mpsc::TryRecvError::Empty) => return None,
        Err(mpsc::TryRecvError::Disconnected) => (Err(tr!("ui.cam.generate_lost").to_string()), Vec::new()),
    };
    let g = job.take()?;
    Some((g.params.clone(), done.0, done.1))
}

/// Whether a Generate is making `operation` (or will, in its turn): Simulate and Post leave
/// its setup alone meanwhile, rather than making the same toolpath again on the window's thread.
// Simulate and Post (#24) call it once both are in cam.
#[allow(dead_code)]
pub(crate) fn making(app: &SolveApp, operation: &str) -> bool {
    app.manufacture.as_ref().and_then(|w| w.generating.as_ref()).is_some_and(|job| job.operations.iter().any(|o| o == operation))
}

impl Generating {
    /// Asks the worker to stop; it does between pieces of work, keeping what it finished.
    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// Whether Stop was pressed.
    pub(crate) fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// The operation being made, its place (from 1) among how many, and how far it has got.
    pub(crate) fn now(&self) -> Option<(&str, usize, usize, f64)> {
        let (i, f) = self.at.lock().map(|a| *a).unwrap_or((0, 0.0));
        self.operations.get(i).map(|op| (op.as_str(), i + 1, self.operations.len(), f))
    }

    /// For an operation's row: how far it has got when it is being made, `Some(None)` while it
    /// waits its turn, `None` when this generate does not make it (or has made it).
    pub(crate) fn row(&self, operation: &str) -> Option<Option<f64>> {
        let (i, f) = self.at.lock().map(|a| *a).unwrap_or((0, 0.0));
        let k = self.operations.iter().position(|o| o == operation)?;
        match k.cmp(&i) {
            std::cmp::Ordering::Less => None,
            std::cmp::Ordering::Equal => Some(Some(f)),
            std::cmp::Ordering::Greater => Some(None),
        }
    }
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

    #[test]
    fn generate_is_made_beside_the_window_and_shows_when_done() {
        let mut h = Harness::new();
        let (setup, op) = faced(&mut h);
        let ctx = h.ctx.clone();
        let (params, answer, stopped) = finish(start(&mut h.app, &ctx, json!({"setup": setup})));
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
        let Started::Done(Err(e)) = start(&mut h.app, &ctx, json!({"operation": "nope"})) else { panic!("refused at once") };
        assert!(e.contains("nope"), "{e}");
        // Stopped before it starts: nothing made, the operation listed as not made yet.
        let Started::Working(job) = start(&mut h.app, &ctx, json!({"setup": setup})) else { panic!("a worker") };
        assert!(matches!(job.row(&op), Some(Some(_))));
        job.stop();
        assert!(job.stopping());
        let (_, answer, stopped) = finish(Started::Working(job));
        // The worker may have finished before Stop: either it is made or it is listed as stopped.
        let made = answer.unwrap()["generated"].as_array().map_or(0, Vec::len);
        assert_eq!(made + stopped.len(), 1);
    }

    #[test]
    fn a_worker_lost_without_an_answer_says_so_rather_than_passing_for_a_stop() {
        let (tx, rx) = mpsc::channel::<GenerateDone>();
        drop(tx);
        let job = Generating {
            params: json!({"setup": "s"}),
            operations: vec!["a".into()],
            stop: Arc::new(AtomicBool::new(false)),
            at: Arc::new(Mutex::new((0, 0.0))),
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
        let Started::Working(job) = start(&mut h.app, &ctx, json!({"setup": setup})) else { panic!("a worker") };
        assert!(!making(&h.app, &op));
        if let Some(w) = h.app.manufacture.as_mut() {
            w.generating = Some(job);
        }
        assert!(making(&h.app, &op) && !making(&h.app, "other"));
    }
}
