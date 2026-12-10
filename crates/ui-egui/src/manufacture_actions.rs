//! The Simulate and Post buttons of a setup in the Manufacture window, and the line under them that
//! says what the last press did. Both are commands (`cam.simulate`, `cam.post`); this file only
//! builds their parameters and words their answers.
//!
//! Post files into the job's sheet folder (`cam.job`: the part's `G-Code` folder, each setup in its
//! `OP<n>` folder) when the design was opened for a job; otherwise it asks where to save the
//! program, which only a press here does (a command never opens a dialog).
//!
//! Both run beside the window (a worker thread with a copy of the session, `begin_output`): the
//! part and stock checks are slow on a real part, and the window must never wait on them. A Stop
//! writes nothing. Nothing else holds a post (George, 2026-12-08: "the programmer takes all
//! responsibility for what gets sent out"): what the checks find is listed in red above the line.
//! In the browser, or when no thread can start, the command runs at once.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use serde_json::{Value, json};
use solidcraft_engine::cmd::manufacture_output::OutputStep;

use crate::{SolveApp, tr, ui_kit};

/// What the last press of either button gave, for the setup it was pressed on, and the one
/// running now.
#[derive(Default)]
pub(crate) struct State {
    pub(crate) last: Option<Outcome>,
    pub(crate) running: Option<Running>,
    /// The setup whose check Simulate starts once its playback is read.
    pub(crate) check_after: Option<String>,
}

/// A Simulate or Post running beside the window. Dropped (the window closed), it stops.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) struct Running {
    pub(crate) setup: String,
    /// `cam.simulate` or `cam.post`.
    pub(crate) command: String,
    stop: Arc<AtomicBool>,
    done: mpsc::Receiver<Result<Value, String>>,
    /// What it is doing now, as the worker last said.
    step: Arc<Mutex<Option<OutputStep>>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Running {
    /// Asks it to stop; the checks it has not finished then hold a post.
    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// Whether Stop was pressed.
    pub(crate) fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// What it is doing now (None: not said yet).
    pub(crate) fn step(&self) -> Option<OutputStep> {
        self.step.lock().ok().and_then(|s| s.clone())
    }
}

/// `step` in words, for the line under a running Simulate or Post.
pub(crate) fn step_words(step: &OutputStep) -> String {
    match step {
        OutputStep::Toolpaths => tr!("manufacture.output.step_toolpaths").to_string(),
        OutputStep::Stock => tr!("manufacture.output.step_stock").to_string(),
        OutputStep::Part { done, of, operation } => {
            tr!("manufacture.output.step_part", operation = operation, number = &done.saturating_add(1).min(*of).to_string(), count = &of.to_string())
                .to_string()
        }
    }
}

/// Stop pressed on `r`. A simulation is let go at once: its worker ends by itself and writes
/// nothing, and the window says it stopped. A post is waited for, since only its answer says
/// whether anything was written; until then the line says which check it waits on.
pub(crate) fn stop_pressed(state: &mut State) {
    let Some(r) = state.running.as_ref() else { return };
    r.stop();
    if r.command == "cam.post" {
        return;
    }
    if let Some(r) = state.running.take() {
        state.last = Some(Outcome { tone: Tone::Warning, ..failed(&r.setup, tr!("manufacture.output.stopped").to_string()) });
    }
}

/// One press's answer, already in words.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Outcome {
    pub(crate) setup: String,
    pub(crate) text: String,
    pub(crate) tone: Tone,
    /// Where a tool meets the part or a fixture, deepest first, as the answer listed them.
    pub(crate) hits: Vec<Hit>,
    /// Post was stopped before it wrote anything.
    pub(crate) held: bool,
    /// The answer's red lines (hits, what was not checked, operations left out), shown above it.
    pub(crate) alerts: Vec<String>,
    /// The answer's other warnings, listed under it.
    pub(crate) notes: Vec<String>,
}

/// One place a tool meets the part or a fixture (`gouge`, `part_collision`, `fixture`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Hit {
    /// What happened, without the depth (the operation, the move and the words).
    pub(crate) what: String,
    /// How deep, mm.
    pub(crate) depth: Option<f64>,
    /// The tool tip in the setup's WCS, mm.
    pub(crate) at: Option<[f64; 3]>,
    /// The tool tip in the design, mm, to show it in the viewport.
    pub(crate) design_at: Option<[f64; 3]>,
}

/// The hits listed under the buttons; the rest are counted.
pub(crate) const SHOWN_HITS: usize = 5;

/// The warnings listed under the buttons; the rest are counted.
pub(crate) const SHOWN_NOTES: usize = 3;

/// The red lines listed above the answer; the rest are counted.
pub(crate) const SHOWN_ALERTS: usize = 8;

/// Half the size of the box the view frames around a hit, mm.
const HIT_VIEW_HALF: f64 = 15.0;

fn point(v: Option<&Value>) -> Option<[f64; 3]> {
    let a = v?.as_array()?;
    let mut p = [0.0; 3];
    if a.len() != 3 {
        return None;
    }
    for (slot, x) in p.iter_mut().zip(a) {
        *slot = x.as_f64().filter(|x| x.is_finite())?;
    }
    Some(p)
}

/// The part and fixture hits in a list of issues, in the order given.
pub(crate) fn hits_of(issues: Option<&Value>) -> Vec<Hit> {
    let Some(list) = issues.and_then(Value::as_array) else {
        return Vec::new();
    };
    list.iter()
        .filter(|i| {
            matches!(i.get("kind").and_then(Value::as_str), Some("gouge" | "part_collision" | "fixture" | "rapid_into_stock" | "holder_hits_stock"))
        })
        .map(|i| {
            let message = text(i, "message");
            let depth = i.get("depth").and_then(Value::as_f64).filter(|d| d.is_finite());
            // The engine's message ends with the depth in mm; the line here shows it in the design's unit.
            let what = match message.rsplit_once(", ") {
                Some((head, tail)) if depth.is_some() && tail.ends_with(" mm deep") => head.to_string(),
                _ => message,
            };
            Hit { what, depth, at: point(i.get("at")), design_at: point(i.get("design_at")) }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    Done,
    Warning,
    Error,
}

/// A time in seconds as `m:ss` (or `h:mm:ss`), the way a cycle time is read at the machine.
pub(crate) fn clock(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "–".into();
    }
    let total = seconds.round() as u64;
    let (h, m, s) = (total / 3600, (total / 60) % 60, total % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn first_warning(v: &Value) -> Option<String> {
    v.get("warnings").and_then(Value::as_array).and_then(|w| w.first()).and_then(Value::as_str).map(str::to_string)
}

/// The words for `cam.simulate`'s answer.
pub(crate) fn simulated(setup: &str, v: &Value) -> Outcome {
    let issues = v.get("issues").and_then(Value::as_array).map_or(0, Vec::len);
    let time = match v.get("cycle_time").and_then(Value::as_f64) {
        Some(t) => clock(t),
        None => format!("{} {}", clock(v.get("feed_time").and_then(Value::as_f64).unwrap_or(0.0)), tr!("manufacture.output.at_feed")),
    };
    let checked = v.get("checked").and_then(Value::as_bool).unwrap_or(false);
    let mut words = if issues == 0 {
        tr!("manufacture.output.simulated", time = &time)
    } else {
        tr!("manufacture.output.simulated_issues", time = &time, issues = &issues.to_string())
    };
    // What the part and fixture check could not check: never a clean line (Bench Ben's review).
    let unchecked = strings(v, "unchecked");
    let alerts = strings(v, "alerts");
    let tone = if issues > 0 || !alerts.is_empty() {
        Tone::Error
    } else if checked && unchecked.is_empty() {
        Tone::Done
    } else {
        Tone::Warning
    };
    if !checked && let Some(w) = first_warning(v) {
        words = format!("{words} {w}.");
    }
    // The red lines say what was not checked; the notes keep only what they don't.
    let notes = unchecked.into_iter().filter(|u| !alerts.contains(u)).collect();
    Outcome { setup: setup.into(), text: words, tone, hits: hits_of(v.get("issues")), held: false, alerts, notes }
}

fn strings(v: &Value, key: &str) -> Vec<String> {
    v.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

/// The words for `cam.post`'s answer.
pub(crate) fn posted(setup: &str, v: &Value) -> Outcome {
    let sheet = text(v, "sheet");
    let mut hits = hits_of(v.get("part_hits"));
    hits.extend(hits_of(v.get("stock_hits")));
    let warnings = strings(v, "warnings");
    let alerts = strings(v, "alerts");
    if v.get("held").and_then(Value::as_bool).unwrap_or(false) {
        // Stopped: nothing written.
        let text = tr!("manufacture.output.post_stopped").to_string();
        return Outcome { setup: setup.into(), text, tone: Tone::Error, held: true, hits, alerts, notes: warnings };
    }
    let (text, tone) = match v.get("program").and_then(Value::as_str) {
        Some(program) => (
            tr!("manufacture.output.posted", program = program, sheet = &sheet),
            if !hits.is_empty() || !alerts.is_empty() {
                Tone::Error
            } else if warnings.is_empty() {
                Tone::Done
            } else {
                Tone::Warning
            },
        ),
        None => (tr!("manufacture.output.sheet_only", sheet = &sheet), Tone::Warning),
    };
    Outcome { setup: setup.into(), text, tone, hits, held: false, alerts, notes: warnings }
}

fn failed(setup: &str, error: String) -> Outcome {
    Outcome { setup: setup.into(), text: error, tone: Tone::Error, hits: Vec::new(), held: false, alerts: Vec::new(), notes: Vec::new() }
}

/// The ending a program for `setup`'s machine is saved with: the shop standard (ProShop issue
/// #14) files Mazak programs as `.eia` and Haas programs as `.nc`, as `cam.post` names them.
pub(crate) fn program_ext(app: &SolveApp, setup: &str) -> &'static str {
    let m = &app.session.doc.manufacture;
    let post = m.setup(setup).and_then(|s| s.machine.as_deref()).and_then(|id| m.machines.iter().find(|x| x.id == id)).map(|x| x.post.as_str());
    if post == Some("mazak-smooth") { "eia" } else { "nc" }
}

/// One hit as a line: what, how deep and where, in the design's unit.
pub(crate) fn hit_line(hit: &Hit, unit: &str) -> String {
    use solidcraft_engine::doc::display_units::format_length;
    let depth = hit.depth.map_or_else(|| "–".to_string(), |d| format_length(d, unit, 4));
    let at = hit.at.map_or_else(
        || "–".to_string(),
        |[x, y, z]| format!("X{} Y{} Z{}", format_length(x, unit, 4), format_length(y, unit, 4), format_length(z, unit, 4)),
    );
    tr!("manufacture.output.hit", what = &hit.what, depth = &depth, at = &at).to_string()
}

/// The box the view frames to show a hit.
pub(crate) fn hit_view(at: [f64; 3]) -> solidcraft_engine::geom::Aabb3 {
    use solidcraft_engine::geom::Aabb3;
    use solidcraft_kernel::api::record::Vec3;
    let [x, y, z] = at;
    let h = HIT_VIEW_HALF;
    Aabb3 { min: Vec3::new(x - h, y - h, z - h), max: Vec3::new(x + h, y + h, z + h) }
}

/// The words for a finished run of `command`.
fn outcome_of(setup: &str, command: &str, answer: Result<Value, String>) -> Outcome {
    match answer {
        Ok(v) if command == "cam.post" => posted(setup, &v),
        Ok(v) => simulated(setup, &v),
        Err(e) => failed(setup, e),
    }
}

/// Starts `command` with `params` beside the window; in the browser, or when no thread can
/// start, runs it at once.
fn launch(app: &mut SolveApp, setup: &str, command: &str, params: Value) {
    if app.manufacture_actions.running.is_some() {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        use solidcraft_engine::cmd::manufacture_output::begin_output;
        let job = match begin_output(&app.session, command, &params) {
            Ok(job) => job,
            Err(e) => {
                app.manufacture_actions.last = Some(failed(setup, e.to_string()));
                return;
            }
        };
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let worker_stop = stop.clone();
        let step = Arc::new(Mutex::new(None));
        let worker_step = step.clone();
        let name = if command == "cam.post" { "post program" } else { "simulate setup" };
        let worker = std::thread::Builder::new().name(name.into()).spawn(move || {
            let said = |s: OutputStep| {
                if let Ok(mut now) = worker_step.lock() {
                    *now = Some(s);
                }
            };
            let _ = tx.send(job.run(&worker_stop, &said).map_err(|e| e.to_string()));
        });
        if worker.is_ok() {
            app.manufacture_actions.running = Some(Running { setup: setup.into(), command: command.into(), stop, done: rx, step });
            return;
        }
    }
    let answer = app.run(command, params);
    app.manufacture_actions.last = Some(outcome_of(setup, command, answer));
}

/// Takes up a finished run: its words become the last answer. A worker lost without an answer
/// says so.
pub(crate) fn tick(state: &mut State) {
    let Some(r) = state.running.as_ref() else { return };
    let answer = match r.done.try_recv() {
        Ok(answer) => answer,
        Err(mpsc::TryRecvError::Empty) => return,
        Err(mpsc::TryRecvError::Disconnected) => Err(tr!("manufacture.output.lost").to_string()),
    };
    if let Some(r) = state.running.take() {
        state.last = Some(outcome_of(&r.setup, &r.command, answer));
    }
}

/// Runs `cam.simulate` on `setup` beside the window.
pub(crate) fn simulate(app: &mut SolveApp, setup: &str) {
    let every = app.preferences.cam_check_every_operation;
    launch(app, setup, "cam.simulate", json!({ "setup": setup, "check_every_operation": every }));
}

/// Whether the design was opened for a job with a folder to file into.
fn has_sheet_folder(app: &SolveApp) -> bool {
    app.session.cam_job.sheet_folder.is_some()
}

/// Runs `cam.post` on `setup`: into the job's folder, or where the person saves it.
pub(crate) fn post(app: &mut SolveApp, setup: &str, setup_name: &str) {
    if has_sheet_folder(app) {
        post_to(app, setup, None);
        return;
    }
    let setup = setup.to_string();
    let name: String = setup_name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '-' } else { c }).collect();
    let name = if name.trim().is_empty() { "program".to_string() } else { name.trim().to_string() };
    let ext = program_ext(app, &setup);
    app.pick_save(&format!("{name}.{ext}"), &[ext, "txt"], move |app, path| {
        if let Some(path) = path {
            post_to(app, &setup, Some(path));
        }
    });
}

/// Runs `cam.post`: it always writes the program (unless stopped) and lists what the checks
/// found in red.
fn post_to(app: &mut SolveApp, setup: &str, path: Option<String>) {
    let mut params = json!({ "setup": setup, "check_every_operation": app.preferences.cam_check_every_operation });
    if let Some(path) = &path {
        params["path"] = json!(path);
    }
    launch(app, setup, "cam.post", params);
}

/// The line under a running Simulate or Post, seen from `setup`'s buttons: what it does and the
/// step it is on.
pub(crate) fn running_words(r: &Running, setup: &str) -> String {
    let step = r.step();
    if r.setup != setup {
        return tr!("manufacture.output.busy_elsewhere").to_string();
    }
    if r.stopping() {
        return match step {
            Some(OutputStep::Part { operation, .. }) => tr!("manufacture.output.stopping_after", operation = &operation).to_string(),
            _ => tr!("manufacture.output.stopping").to_string(),
        };
    }
    let doing = if r.command == "cam.post" { tr!("manufacture.output.posting") } else { tr!("manufacture.output.simulating") };
    match step {
        Some(s) => format!("{doing} {}", step_words(&s)),
        None => doing.to_string(),
    }
}

/// Where the frame time a run was first shown at is kept.
fn since_id() -> egui::Id {
    egui::Id::unique("sc_cam_output_since")
}

/// Draws the two buttons for `setup` and the last answer for it under them. With no setup picked
/// (several setups, none chosen) the buttons are greyed and say to pick one, and a Simulate or
/// Post already running still shows its line and Stop.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, setup: Option<&str>) {
    let found = setup.and_then(|id| app.session.doc.manufacture.setup(id));
    let setup_name = found.map(|s| s.name.clone()).unwrap_or_default();
    let has_operations = found.is_some_and(|s| s.operations.iter().any(|o| !o.suppressed));
    tick(&mut app.manufacture_actions);
    // Simulate's check starts once the playback is read, so the playback isn't starved of cores.
    if app.manufacture_actions.running.is_none()
        && crate::manufacture_playback_view::check_may_start(ui.ctx())
        && let Some(id) = app.manufacture_actions.check_after.take()
    {
        simulate(app, &id);
    }
    let busy = app.manufacture_actions.running.is_some() || app.manufacture_actions.check_after.is_some();
    let pick_first = setup.is_none().then(|| tr!("manufacture.output.pick_setup"));
    ui.horizontal(|ui| {
        // One Simulate (George, 2026-12-08): the playback opens and plays at once, and the gouge
        // and collision check runs behind it, its findings coming in under the buttons. While a
        // check is still running, Simulate only plays again.
        let mut simulate_button = ui_kit::button(ui, tr!("manufacture.output.simulate"), ui_kit::Button::Enabled(has_operations));
        crate::scenario::publish_target("cam:simulate", simulate_button.rect);
        if let Some(why) = &pick_first {
            simulate_button = simulate_button.on_disabled_hover_text(why.to_string());
        }
        if let Some(id) = setup
            && simulate_button.clicked()
        {
            crate::manufacture_playback_view::start(ui.ctx(), id);
            if !busy {
                app.manufacture_actions.check_after = Some(id.to_string());
            }
        }
        let mut post_button = ui_kit::button(ui, tr!("manufacture.output.post"), ui_kit::Button::Enabled(has_operations && !busy));
        if let Some(why) = &pick_first {
            post_button = post_button.on_disabled_hover_text(why.to_string());
        }
        if let Some(id) = setup
            && post_button.clicked()
        {
            post(app, id, &setup_name);
        }
    });
    if let Some(r) = app.manufacture_actions.running.as_ref() {
        // Asked again while it runs, so the answer shows as soon as it comes.
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        // With nothing picked the line speaks for the setup that is running.
        let words = running_words(r, setup.unwrap_or(&r.setup));
        // How long it has run, counted from the first frame that showed it.
        let now = ui.input(|i| i.time);
        let since = ui.data_mut(|d| *d.get_temp_mut_or(since_id(), now));
        // Stop first, on a line of its own: beside a long line in a narrow docked panel it was
        // pushed out of sight, and a check that runs long then looked like a lock-up.
        let mut stop = false;
        ui.horizontal(|ui| {
            if !r.stopping() {
                stop = ui_kit::button(ui, tr!("manufacture.output.stop"), ui_kit::Button::Small).clicked();
            }
            ui_kit::status_line(ui, &clock(now - since), ui_kit::StatusTone::Dim);
        });
        ui_kit::status_line(ui, &words, ui_kit::StatusTone::Dim);
        if stop {
            stop_pressed(&mut app.manufacture_actions);
        }
        return;
    }
    ui.data_mut(|d| d.remove::<f64>(since_id()));
    let Some(setup) = setup else {
        ui_kit::status_line(ui, tr!("manufacture.output.pick_setup"), ui_kit::StatusTone::Dim);
        return;
    };
    if !has_operations {
        ui_kit::status_line(ui, tr!("manufacture.output.nothing_to_cut"), ui_kit::StatusTone::Dim);
        return;
    }
    if let Some(job) = app.session.cam_job.title() {
        ui_kit::status_line(ui, &tr!("manufacture.output.files_for", job = &job), ui_kit::StatusTone::Dim);
    }
    let Some(last) = app.manufacture_actions.last.as_ref().filter(|o| o.setup == setup) else {
        return;
    };
    let tone = match last.tone {
        Tone::Done => ui_kit::StatusTone::Dim,
        Tone::Warning => ui_kit::StatusTone::Warning,
        Tone::Error => ui_kit::StatusTone::Error,
    };
    let words = last.text.clone();
    let hits: Vec<Hit> = last.hits.iter().take(SHOWN_HITS).cloned().collect();
    let more = last.hits.len().saturating_sub(SHOWN_HITS);
    let alerts: Vec<String> = last.alerts.iter().take(SHOWN_ALERTS).cloned().collect();
    let more_alerts = last.alerts.len().saturating_sub(SHOWN_ALERTS);
    let notes: Vec<String> = last.notes.iter().take(SHOWN_NOTES).cloned().collect();
    let more_notes = last.notes.len().saturating_sub(SHOWN_NOTES);
    let note_tone = ui_kit::StatusTone::Warning;
    // What once held a post, in red at the top (George, 2026-12-08).
    for alert in &alerts {
        ui_kit::status_line(ui, alert, ui_kit::StatusTone::Error);
    }
    if more_alerts > 0 {
        ui_kit::status_line(ui, &tr!("manufacture.output.more_notes", count = &more_alerts.to_string()), ui_kit::StatusTone::Error);
    }
    ui_kit::status_line(ui, &words, tone);
    for note in &notes {
        ui_kit::status_line(ui, note, note_tone);
    }
    if more_notes > 0 {
        ui_kit::status_line(ui, &tr!("manufacture.output.more_notes", count = &more_notes.to_string()), note_tone);
    }
    let unit = crate::length_input::unit(&app.session.doc).to_string();
    for hit in &hits {
        ui.horizontal(|ui| {
            if let Some(at) = hit.design_at
                && ui_kit::button(ui, tr!("manufacture.output.show_hit"), ui_kit::Button::Small).clicked()
            {
                app.frame_bounds(hit_view(at));
            }
            ui_kit::status_line(ui, &hit_line(hit, &unit), ui_kit::StatusTone::Error);
        });
    }
    if more > 0 {
        ui_kit::status_line(ui, &tr!("manufacture.output.more_hits", count = &more.to_string()), ui_kit::StatusTone::Error);
    }
}

#[cfg(test)]
#[path = "manufacture_actions_tests.rs"]
mod tests;
