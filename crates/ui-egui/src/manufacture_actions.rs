//! The Simulate and Post buttons of a setup in the Manufacture window, and the lines under them
//! that say what the checks found and what the last post did. Both are commands (`cam.simulate`,
//! `cam.post`); this file only builds their parameters and words their answers.
//!
//! Simulate opens the playback, where the tool is watched cutting (George, 2026-12-08: "simulate
//! is watching it"). The check itself (`cam.simulate`: the stock, part and fixture check) runs by
//! itself in the background: a moment after the design stops changing, on the setup shown, unless
//! its switch is off. What it finds is listed here, marked red on the playback's timeline, and
//! counted under each operation in the tree. An edit while it runs stops it; the next quiet moment
//! starts it again. It waits until every operation's toolpath is made, so it never makes one beside
//! Generate, and what it found in an operation holds only while that operation's toolpath is the
//! one it checked.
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

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use serde_json::{Value, json};
use solidcraft_engine::cmd::manufacture_fixture_files::fixture_files_of;
use solidcraft_engine::cmd::manufacture_output::OutputStep;
use solidcraft_engine::cmd::manufacture_toolpath::DisplayPath;
use solidcraft_engine::doc::manufacture_program::{LastPost, NcProgram};

use crate::manufacture_check_reads::Reads;
use crate::manufacture_playback_view::PlayMark;
use crate::{SolveApp, tr, ui_kit};

/// What the last press of either button gave, for the setup it was pressed on, and the one
/// running now.
#[derive(Default)]
pub(crate) struct State {
    pub(crate) last: Option<Outcome>,
    /// The open design (its session) `last` is of: opened again, its setups have the same ids.
    pub(crate) last_in: u64,
    pub(crate) running: Option<Running>,
    /// The check that runs in the background.
    pub(crate) check: Check,
    /// What is being made in the open designs.
    pub(crate) making: crate::manufacture_making::Making,
    /// A Simulate that waited for a toolpath which was then stopped: the setup and that toolpath.
    pub(crate) simulate_off: Option<(String, String)>,
    /// What the next post is for, and the short part name being typed.
    pub(crate) post_as: crate::manufacture_post_as::State,
    /// What a finished post wrote, until it is kept with its saved program.
    to_keep: Vec<ToKeep>,
    /// The posts a check's red lines were kept with after they were written: program, time, and
    /// whether the check left nothing out.
    found_kept: Vec<(String, String, bool)>,
    /// The saved program whose post `last` is, once it is kept.
    pub(crate) posted: Option<String>,
    /// The folder picked for the open program form.
    pub(crate) folder_picked: Option<String>,
}

/// What a post of a saved program wrote (`cam.post`'s `posted`).
#[derive(Clone, Debug)]
struct ToKeep {
    document: String,
    setup: String,
    program: String,
    posted: Value,
    /// The setup's toolpaths when it was posted.
    toolpaths: Value,
}

impl ToKeep {
    /// Of `answer` to a post of `program` (its id, and the design's); `None` when it wrote none.
    fn of(setup: &str, program: Option<&(String, String)>, answer: &Result<Value, String>) -> Option<Self> {
        let (document, program) = program.cloned()?;
        let answer = answer.as_ref().ok()?;
        let posted = answer.get("posted").filter(|p| !p.is_null())?.clone();
        Some(Self { document, setup: setup.to_string(), program, posted, toolpaths: answer["toolpaths"].clone() })
    }
}

/// A design as a check saw it: the session and its revision.
pub(crate) type Revision = (u64, u64);

/// How long the design must stay unchanged before the background check starts, seconds: typing a
/// value or dragging a height then starts one check, not one per keystroke.
pub(crate) const CHECK_AFTER: f64 = 1.0;

/// One operation's toolpath as the window holds it. Two are the same toolpath only when they are
/// the same allocation (`Arc::ptr_eq`), and a check keeps the ones it saw, so an address is never
/// reused for another while it is compared.
pub(crate) type Paths = Arc<Vec<DisplayPath>>;

/// The current toolpaths of a setup's operations: (operation id, toolpath).
pub(crate) type Toolpaths = Vec<(String, Paths)>;

/// The background check: the one running, the last one finished and when the design or its
/// toolpaths last changed.
#[derive(Default)]
pub(crate) struct Check {
    /// The switch is off: the check runs only when Simulate or Check now is pressed.
    pub(crate) off: bool,
    /// The check running now.
    pub(crate) running: Option<Started>,
    /// A person asked for that one (Simulate, Check now): it goes on with the switch off, and
    /// beside a toolpath being made.
    pub(crate) asked: bool,
    /// The last check that ended, of the setup shown when it is of one.
    pub(crate) done: Option<Checked>,
    /// The last check of each other setup: it holds while what it read is as it was, whichever
    /// setup is shown (George, 2026-12-25: saving OP60 took the green off all of OP50).
    pub(crate) others: Vec<Checked>,
    /// Since when what each setup's check reads has been as it is.
    pub(crate) reads: Reads,
    /// The design and its toolpaths last seen (revision, a fingerprint of the toolpaths), and the
    /// frame time they were first seen at.
    pub(crate) seen: Option<((Revision, u64), f64)>,
    /// The shown setup's current toolpaths, as of this frame.
    pub(crate) now: Toolpaths,
    /// The other setups' current toolpaths, as of this frame.
    pub(crate) rest: Vec<(String, Toolpaths)>,
    /// Every operation of the shown setup that is not suppressed has a current toolpath.
    pub(crate) all_made: bool,
    /// Preferences' "Check every operation for gouges", as of this frame: a check made with the
    /// other setting is not this one (Bench Ben on #481).
    pub(crate) every: bool,
    /// The number of the design's fixture files (`fixture_files_of`), as of this frame.
    pub(crate) files: u64,
    /// The next check waits for memory, and when (frame time) that was last looked at: on a
    /// computer low on it the check would take what the window and the toolpaths need.
    pub(crate) waits: Option<f64>,
}

impl Check {
    /// The current toolpath of `operation`, of whichever setup, as of this frame.
    fn path_now(&self, operation: &str) -> Option<&Paths> {
        path_of(&self.now, operation).or_else(|| self.rest.iter().find_map(|(_, list)| path_of(list, operation)))
    }

    /// The current toolpaths of `setup`, as of this frame.
    fn now_of(&self, setup: &str) -> &Toolpaths {
        self.rest.iter().find(|(id, _)| id == setup).map_or(&self.now, |(_, list)| list)
    }

    /// The last check of `setup`.
    fn last_of(&self, setup: &str) -> Option<&Checked> {
        self.all_done().find(|d| d.setup == setup)
    }

    /// The last check of each setup.
    fn all_done(&self) -> impl Iterator<Item = &Checked> {
        self.done.iter().chain(&self.others)
    }

    /// The last check that looked at `operation` with everything it reads as it is now.
    pub(crate) fn holding(&self, app: &SolveApp, operation: &str) -> Option<&Checked> {
        self.all_done().find(|d| {
            d.revision == revision(app, &d.setup)
                && d.every == self.every
                && d.files == self.files
                && matches!((path_of(&d.toolpaths, operation), self.path_now(operation)), (Some(x), Some(y)) if Arc::ptr_eq(x, y))
        })
    }

    /// Makes `done` the last check of its setup, keeping another setup's beside it.
    fn put(&mut self, done: Checked) {
        self.others.retain(|d| d.setup != done.setup);
        if let Some(before) = self.done.replace(done)
            && self.done.as_ref().is_some_and(|d| d.setup != before.setup)
        {
            self.others.push(before);
        }
    }

    /// Takes out `setup`'s check as the one shown, its marks to be handed in again: the playback
    /// may hold another setup's.
    fn show(&mut self, setup: &str) {
        if self.done.as_ref().is_some_and(|d| d.setup == setup) {
            return;
        }
        if let Some(i) = self.others.iter().position(|d| d.setup == setup) {
            let mut done = self.others.swap_remove(i);
            done.marked_on.0 = fingerprint(&self.now).wrapping_add(1);
            self.put(done);
        }
    }
}

/// How often, s, a check waiting for memory looks again.
const MEMORY_LOOK_S: f64 = 1.0;

/// A background check that is running, and what it was started on.
pub(crate) struct Started {
    pub(crate) run: Running,
    pub(crate) revision: Revision,
    /// The setup's toolpaths when it started (those not made yet are made by the check).
    pub(crate) toolpaths: Toolpaths,
    /// Whether it checks every operation's flutes ([`Check::every`]).
    pub(crate) every: bool,
}

/// A finished background check.
#[derive(Clone, Debug)]
pub(crate) struct Checked {
    pub(crate) setup: String,
    /// The design it checked, by what it reads of it ([`revision`]).
    pub(crate) revision: Revision,
    /// The toolpaths it checked: what it found in an operation holds only while that operation's
    /// toolpath is still this one (Verify Vera: a toolpath can change with no edit to the design,
    /// when a tool or fixture library on the shared drive changes or a dropped toolpath is made
    /// again, and old marks would then land on new moves).
    pub(crate) toolpaths: Toolpaths,
    /// What it found, in words.
    pub(crate) outcome: Outcome,
    /// How many problems each operation has (operation id, count), for the tree.
    pub(crate) problems: Vec<(String, usize)>,
    /// Its marks for the playback's timeline.
    pub(crate) marks: Vec<PlayMark>,
    /// The fingerprint of the toolpaths the marks were last handed in on.
    pub(crate) marked_on: (u64, u64),
    /// Whether it checked every operation's flutes ([`Check::every`]).
    pub(crate) every: bool,
    /// The number of the fixture files it went by ([`Check::files`]): a vise file changed on the
    /// shared drive alone leaves the design and its toolpaths as they were.
    pub(crate) files: u64,
    /// Whether it ran to its end. One that was stopped or failed found nothing either way.
    pub(crate) finished: bool,
    /// How many things it could not check, each said in `outcome`.
    pub(crate) left: usize,
}

/// A Simulate or Post running beside the window. Dropped (the window closed), it stops.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) struct Running {
    pub(crate) setup: String,
    /// `cam.simulate` or `cam.post`.
    pub(crate) command: String,
    /// The saved program a post is of: its design's id and its own.
    program: Option<(String, String)>,
    stop: Arc<AtomicBool>,
    done: mpsc::Receiver<Result<Value, String>>,
    /// What it is doing now, as the worker last said.
    step: Arc<Mutex<Option<OutputStep>>>,
    /// The number of the fixture files it went by ([`files_gone_by`]), once it has ended.
    files: Arc<AtomicU64>,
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
    /// The answer's red lines: hits, what was not checked, operations left out.
    pub(crate) alerts: Vec<String>,
    /// The answer's other warnings.
    pub(crate) notes: Vec<String>,
}

/// One place a tool meets the part or a fixture (`gouge`, `part_collision`, `fixture`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Hit {
    /// What happened, without the depth (the operation, the move and the words).
    pub(crate) what: String,
    /// How deep, mm.
    pub(crate) depth: Option<f64>,
    /// The depth is to the nearest face of the part or fixture: the tool may be in deeper than
    /// that from the side it came in by.
    pub(crate) at_least: bool,
    /// The tool tip in the setup's WCS, mm.
    pub(crate) at: Option<[f64; 3]>,
    /// The tool tip in the design, mm, to show it in the viewport.
    pub(crate) design_at: Option<[f64; 3]>,
    /// It may be no hit at all: listed after every plain one.
    pub(crate) may_touch: bool,
    /// It is on a rapid: listed before every hit at feed.
    pub(crate) rapid: bool,
    /// Which toolpath and kind of hit, as the check's red lines count them: a red line stands for
    /// every hit of its own. Blank when the answer names no toolpath.
    pub(crate) sort: String,
}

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

/// The part, fixture and stock hits in a list of issues, in the order given.
pub(crate) fn hits_of(issues: Option<&Value>) -> Vec<Hit> {
    let Some(list) = issues.and_then(Value::as_array) else {
        return Vec::new();
    };
    list.iter()
        .filter(|i| {
            matches!(
                i.get("kind").and_then(Value::as_str),
                Some(
                    "gouge"
                        | "part_collision"
                        | "fixture"
                        | "drills_into_fixture"
                        | "rapid_into_stock"
                        | "holder_hits_stock"
                        | "spindle_hits_stock"
                        | "plunges_into_stock"
                )
            )
        })
        .map(|i| {
            let message = text(i, "message");
            let depth = i.get("depth").and_then(Value::as_f64).filter(|d| d.is_finite());
            // The engine's message ends with the depth, which the line here writes itself.
            let what = match message.rsplit_once(", ") {
                Some((head, tail)) if depth.is_some() && tail.ends_with(" deep") => head.to_string(),
                _ => message,
            };
            // One that only touches says so itself, in place of a depth that reads as none.
            let touches = what.ends_with("touching") || what.ends_with("maybe deeper");
            let rapid = i.get("rapid").and_then(Value::as_bool).unwrap_or(false);
            let operation = text(i, "operation");
            Hit {
                what,
                depth: depth.filter(|_| !touches),
                at_least: i.get("at_least").and_then(Value::as_bool).unwrap_or(false),
                at: point(i.get("at")),
                design_at: point(i.get("design_at")),
                may_touch: i.get("may_touch").and_then(Value::as_bool).unwrap_or(false),
                rapid,
                sort: if operation.is_empty() { String::new() } else { format!("{operation} {} {rapid}", text(i, "kind")) },
            }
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

/// [`clock`] for how long a toolpath cuts: one that takes less than half a second says so, never
/// "0:00", which reads as cutting nothing.
pub(crate) fn cut_clock(seconds: f64) -> String {
    if seconds > 0.0 && seconds < 0.5 { "<0:01".into() } else { clock(seconds) }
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
        Some(t) => cut_clock(t),
        None => format!("{} {}", cut_clock(v.get("feed_time").and_then(Value::as_f64).unwrap_or(0.0)), tr!("manufacture.output.at_feed")),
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
    let mut notes: Vec<String> = unchecked.into_iter().filter(|u| !alerts.contains(u)).collect();
    // The time is never shown as the whole time.
    let leaves_out = strings(v, "cycle_time_leaves_out");
    if !leaves_out.is_empty() {
        notes.insert(0, tr!("manufacture.output.time_leaves_out", list = &leaves_out.join(", ")));
    }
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
    // Only the first few are shown: the worst of both, and what may touch after every plain hit.
    let depth = |h: &Hit| h.depth.unwrap_or(f64::INFINITY);
    hits.sort_by(|a, b| a.may_touch.cmp(&b.may_touch).then(b.rapid.cmp(&a.rapid)).then(depth(b).total_cmp(&depth(a))));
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
    ext_for(app, setup, None)
}

/// [`program_ext`] of a saved program, which can be for another machine than its setup.
pub(crate) fn ext_of(app: &SolveApp, program: &NcProgram) -> &'static str {
    ext_for(app, &program.setup, program.machine.as_deref())
}

fn ext_for(app: &SolveApp, setup: &str, machine: Option<&str>) -> &'static str {
    let m = &app.session.doc.manufacture;
    let machine = machine.or_else(|| m.setup(setup).and_then(|s| s.machine.as_deref()));
    let post = machine.and_then(|id| m.machines.iter().find(|x| x.id == id)).map(|x| x.post.as_str());
    if post == Some("mazak-smooth") { "eia" } else { "nc" }
}

/// One hit as a line: what, how deep and where, in the design's unit. A hit with no depth (a
/// "may touch" in stock no cut has reached, whose figure is a length along the move and is in its
/// words) and one that only touches (its words say so) are said without one.
pub(crate) fn hit_line(hit: &Hit, unit: &str) -> String {
    use solidcraft_engine::doc::display_units::format_length;
    let at = hit.at.map_or_else(
        || "–".to_string(),
        |[x, y, z]| format!("X{} Y{} Z{}", format_length(x, unit, 4), format_length(y, unit, 4), format_length(z, unit, 4)),
    );
    match hit.depth {
        Some(d) if hit.at_least => tr!("manufacture.output.hit_at_least", what = &hit.what, depth = &format_length(d, unit, 4), at = &at).to_string(),
        Some(d) => tr!("manufacture.output.hit", what = &hit.what, depth = &format_length(d, unit, 4), at = &at).to_string(),
        None => tr!("manufacture.output.hit_at", what = &hit.what, at = &at).to_string(),
    }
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

/// Starts `command` with `params` beside the window. `Ok(None)`: no thread can start here (the
/// browser), so the caller runs it at once.
fn spawn(app: &SolveApp, setup: &str, command: &str, params: &Value) -> Result<Option<Running>, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use solidcraft_engine::cmd::manufacture_output::begin_output;
        let job = begin_output(&app.session, command, params).map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let worker_stop = stop.clone();
        let step = Arc::new(Mutex::new(None));
        let worker_step = step.clone();
        let (files, uid) = (Arc::new(AtomicU64::new(0)), app.session.uid);
        let worker_files = files.clone();
        let name = if command == "cam.post" { "post program" } else { "simulate setup" };
        let worker = std::thread::Builder::new().name(name.into()).spawn(move || {
            let looked = std::cell::Cell::new(None);
            let said = |s: OutputStep| {
                if looked.get().is_none() && s != OutputStep::Toolpaths {
                    looked.set(Some(fixture_files_of(uid)));
                }
                if let Ok(mut now) = worker_step.lock() {
                    *now = Some(s);
                }
            };
            let answer = job.run(&worker_stop, &said).map_err(|e| e.to_string());
            worker_files.store(files_gone_by(looked.get(), fixture_files_of(uid)), Ordering::Release);
            let _ = tx.send(answer);
        });
        if worker.is_ok() {
            let program = program_of(app, params);
            return Ok(Some(Running { setup: setup.into(), command: command.into(), program, stop, done: rx, step, files }));
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (app, setup, command, params);
    Ok(None)
}

/// The number of the fixture files a check went by: `end`, after it, when they were the same as it
/// began to look (`looked`). Changed in between, it went by neither, and the number is one that no
/// files have.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn files_gone_by(looked: Option<u64>, end: u64) -> u64 {
    if looked.is_none_or(|l| l == end) { end } else { u64::MAX }
}

/// The saved program `params` are a post of: the shown design's id and the program's.
fn program_of(app: &SolveApp, params: &Value) -> Option<(String, String)> {
    Some((app.session.document_id.clone(), params["program"].as_str()?.to_string()))
}

/// Takes the answer to a post for the program it is of.
fn post_answered(state: &mut State, setup: &str, program: Option<&(String, String)>, answer: &Result<Value, String>) {
    if let Some((_, id)) = program {
        crate::manufacture_post_as::answered(&mut state.post_as, id, answer);
    }
    state.to_keep.extend(ToKeep::of(setup, program, answer));
}

/// Starts `command` with `params` beside the window; in the browser, or when no thread can
/// start, runs it at once.
fn launch(app: &mut SolveApp, setup: &str, command: &str, params: Value) {
    if app.manufacture_actions.running.is_some() {
        return;
    }
    if app.manufacture_actions.last_in != app.session.uid {
        (app.manufacture_actions.last, app.manufacture_actions.last_in) = (None, app.session.uid);
    }
    match spawn(app, setup, command, &params) {
        Ok(Some(r)) => app.manufacture_actions.running = Some(r),
        Ok(None) => {
            let program = program_of(app, &params);
            let answer = app.run(command, params);
            if command == "cam.post" {
                post_answered(&mut app.manufacture_actions, setup, program.as_ref(), &answer);
            }
            app.manufacture_actions.last = Some(outcome_of(setup, command, answer));
        }
        Err(e) => app.manufacture_actions.last = Some(failed(setup, e)),
    }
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
        if r.command == "cam.post" {
            post_answered(state, &r.setup, r.program.as_ref(), &answer);
        }
        state.last = Some(outcome_of(&r.setup, &r.command, answer));
    }
}

/// The playback marks for `cam.simulate`'s answer: each issue at a move, red for a gouge or a
/// collision with the part or a fixture, else a warning.
pub(crate) fn marks_of(v: &Value) -> Vec<PlayMark> {
    let Some(list) = v.get("issues").and_then(Value::as_array) else {
        return Vec::new();
    };
    // A folded line (the stock check's "may touch" lines, one per operation) marks every move
    // it stands for: its own and `also_at`'s.
    list.iter()
        .flat_map(|i| {
            let red = matches!(
                i.get("kind").and_then(Value::as_str),
                Some("gouge" | "part_collision" | "fixture" | "drills_into_fixture" | "plunges_into_stock")
            );
            let also = i.get("also_at").and_then(Value::as_array).into_iter().flatten();
            i.get("move_index").into_iter().chain(also).filter_map(|m| usize::try_from(m.as_u64()?).ok()).map(move |move_index| PlayMark {
                operation: text(i, "operation"),
                move_index,
                red,
                text: text(i, "message"),
            })
        })
        .collect()
}

/// How many issues each operation has in `cam.simulate`'s answer, in the order first met.
pub(crate) fn problems_of(v: &Value) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for i in v.get("issues").and_then(Value::as_array).into_iter().flatten() {
        let op = text(i, "operation");
        // What the toolpath's own making found is in its row's count already.
        if op.is_empty() || i.get("kind").and_then(Value::as_str) == Some("drills_into_fixture") {
            continue;
        }
        match out.iter_mut().find(|(o, _)| *o == op) {
            Some((_, n)) => *n = n.saturating_add(1),
            None => out.push((op, 1)),
        }
    }
    out
}

/// The toolpath of `operation` in `list`.
fn path_of<'a>(list: &'a Toolpaths, operation: &str) -> Option<&'a Paths> {
    list.iter().find(|(o, _)| o == operation).map(|(_, p)| p)
}

/// Whether `operation` has the same toolpath in both lists.
pub(crate) fn same_toolpath(a: &Toolpaths, b: &Toolpaths, operation: &str) -> bool {
    matches!((path_of(a, operation), path_of(b, operation)), (Some(x), Some(y)) if Arc::ptr_eq(x, y))
}

/// Whether both lists hold the same operations with the same toolpaths.
pub(crate) fn same_toolpaths(a: &Toolpaths, b: &Toolpaths) -> bool {
    a.len() == b.len() && a.iter().all(|(o, _)| same_toolpath(a, b, o))
}

/// A number that changes when any toolpath in `list` does (to notice a change, never to decide
/// whether one is the same: [`same_toolpaths`] does that).
pub(crate) fn fingerprint(list: &Toolpaths) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (o, p) in list {
        o.hash(&mut h);
        (Arc::as_ptr(p) as usize).hash(&mut h);
    }
    h.finish()
}

/// The toolpaths a check's findings hold for: those it ended with, less any operation whose
/// toolpath was made again while it ran (it may have checked the old one). One that had none at
/// the start was made by the check itself.
pub(crate) fn checked_toolpaths(start: &Toolpaths, end: &Toolpaths) -> Toolpaths {
    end.iter().filter(|(o, p)| path_of(start, o).is_none_or(|q| Arc::ptr_eq(p, q))).cloned().collect()
}

/// The marks that still hold: those of operations whose toolpath is still the one checked.
pub(crate) fn marks_holding(marks: &[PlayMark], checked: &Toolpaths, now: &Toolpaths) -> Vec<PlayMark> {
    marks.iter().filter(|m| same_toolpath(checked, now, &m.operation)).cloned().collect()
}

/// What `done` has to show on the playback, `now` being the toolpaths there are. An empty list says
/// they were looked through and nothing was found, so it is given only for a check that ran to its
/// end on every one of them; `None`: not checked, or not with the fixture files as they are now
/// (`files`, [`Check::files`]).
fn marks_now(done: &Checked, now: &Toolpaths, files: u64) -> Option<Vec<PlayMark>> {
    if done.files != files {
        return None;
    }
    let marks = marks_holding(&done.marks, &done.toolpaths, now);
    (done.finished && (!marks.is_empty() || same_toolpaths(&done.toolpaths, now))).then_some(marks)
}

/// Whether `done` is a check of `setup` as it is now: the same design and the same toolpaths.
///
/// What `cam.simulate` reads besides the toolpaths is all in the design, so the revision since when
/// that is as it is ([`Reads`]) covers it: the machine, the tools and their holders, the stock (a stock body is a design body)
/// and the setup's zero. The fixture models and the library file are read from the library folder,
/// so `files` tells whether they are the ones it went by ([`fixture_files_of`]; Verify Vera, on
/// #339 and #333).
///
/// `every` is the Preferences switch now: a check made with the other setting answered another
/// question (with it on, the flutes of operations made against the part are checked too).
pub(crate) fn is_current(done: &Checked, setup: &str, at: Revision, now: &Toolpaths, every: bool, files: u64) -> bool {
    done.setup == setup && done.revision == at && done.every == every && done.files == files && same_toolpaths(&done.toolpaths, now)
}

/// Whether the background check should start on `setup` now: the switch on, the setup has
/// something to cut and all its toolpaths are made (so it never makes them beside Generate),
/// nothing running, this design and these toolpaths not checked yet, and neither has changed for
/// [`CHECK_AFTER`].
pub(crate) fn should_start(check: &Check, setup: Option<&str>, has_operations: bool, at: Revision, time: f64) -> bool {
    let Some(setup) = setup else { return false };
    let seen = (at, fingerprint(&check.now));
    !check.off
        && has_operations
        && check.all_made
        && check.running.is_none()
        && !check.done.as_ref().is_some_and(|d| is_current(d, setup, at, &check.now, check.every, check.files))
        && check.seen.is_some_and(|(s, t)| s == seen && time - t >= CHECK_AFTER)
}

/// The design as a check of `setup` reads it now: another revision once any of that changed, and
/// the same one over a change to anything else, such as a later setup.
pub(crate) fn revision(app: &SolveApp, setup: &str) -> Revision {
    app.manufacture_actions.check.reads.of(&app.session, setup)
}

/// Every setup's current toolpaths: those of `setup`, and each other one's.
fn all_toolpaths(app: &SolveApp, setup: Option<&str>) -> (Toolpaths, Vec<(String, Toolpaths)>) {
    use solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths;
    let mut own = Toolpaths::new();
    let others = app.session.doc.manufacture.setups.iter().map(|s| s.id.as_str()).filter(|id| Some(*id) != setup);
    let mut rest: Vec<(String, Toolpaths)> = others.map(|id| (id.to_string(), Toolpaths::new())).collect();
    for t in shown_toolpaths(&app.session) {
        if Some(t.setup.as_str()) == setup {
            own.push((t.operation, t.paths));
        } else if let Some((_, list)) = rest.iter_mut().find(|(id, _)| *id == t.setup) {
            list.push((t.operation, t.paths));
        }
    }
    (own, rest)
}

/// Whether every operation of `setup` that is not suppressed has a toolpath in `now`.
fn all_have_one(app: &SolveApp, setup: &str, now: &Toolpaths) -> bool {
    let found = app.session.doc.manufacture.setup(setup);
    found.is_some_and(|s| s.operations.iter().filter(|o| !o.suppressed).all(|o| path_of(now, &o.id).is_some()))
}

/// A check of `setup` ended with `answer`: it becomes the last check when the design is still the
/// one it checked, and its marks go on the playback's timeline.
#[allow(clippy::too_many_arguments)]
fn checked(
    app: &mut SolveApp,
    ctx: &egui::Context,
    setup: &str,
    at: Revision,
    start: &Toolpaths,
    every: bool,
    files: u64,
    answer: Result<Value, String>,
) {
    if at != revision(app, setup) {
        // What it reads changed while it ran: its findings are of another design.
        return;
    }
    let (end, _) = all_toolpaths(app, Some(setup));
    let toolpaths = checked_toolpaths(start, &end);
    let finished = answer.is_ok();
    let left = answer.as_ref().map_or(0, |v| strings(v, "unchecked").len());
    let (marks, problems) = match &answer {
        Ok(v) => {
            let holds = |op: &str| path_of(&toolpaths, op).is_some();
            let marks: Vec<PlayMark> = marks_of(v).into_iter().filter(|m| holds(&m.operation)).collect();
            (marks, problems_of(v).into_iter().filter(|(op, _)| holds(op)).collect())
        }
        Err(_) => (Vec::new(), Vec::new()),
    };
    let outcome = outcome_of(setup, "cam.simulate", answer);
    let files_now = fixture_files_of(at.0);
    let marked_on = (fingerprint(&end), files_now);
    let done = Checked { setup: setup.into(), revision: at, toolpaths, outcome, problems, marks, marked_on, every, files, finished, left };
    let marks = marks_now(&done, &end, files_now);
    app.manufacture_actions.check.put(done);
    crate::manufacture_playback_view::set_marks(app, ctx, setup, marks);
}

/// Starts the check of `setup` on the design as it is now (Simulate, Check now, or the quiet
/// moment after an edit). In the browser it runs at once. A person asked for it, unless the
/// caller then says not ([`Check::asked`]).
pub(crate) fn check_now(app: &mut SolveApp, ctx: &egui::Context, setup: &str) {
    app.manufacture_actions.check.reads.look(&app.session);
    let at = revision(app, setup);
    let (toolpaths, _) = all_toolpaths(app, Some(setup));
    let every = app.preferences.cam_check_every_operation;
    let params = output_params(app, setup);
    app.manufacture_actions.check.running = None;
    app.manufacture_actions.check.asked = true;
    match spawn(app, setup, "cam.simulate", &params) {
        Ok(Some(run)) => app.manufacture_actions.check.running = Some(Started { run, revision: at, toolpaths, every }),
        Ok(None) => {
            let answer = app.run("cam.simulate", params);
            checked(app, ctx, setup, at, &toolpaths, every, fixture_files_of(at.0), answer);
        }
        Err(e) => checked(app, ctx, setup, at, &toolpaths, every, fixture_files_of(at.0), Err(e)),
    }
}

/// The background check, once a frame: takes up a finished one, stops one whose design or setup
/// is no longer the one shown, takes back the marks of an operation whose toolpath changed, and
/// starts a check after a quiet moment.
pub(crate) fn check_tick(app: &mut SolveApp, ctx: &egui::Context, setup: Option<&str>, has_operations: bool) {
    let making = crate::manufacture_making::making_any(app);
    app.manufacture_actions.check.reads.look(&app.session);
    let at = setup.map_or_else(|| app.manufacture_actions.check.reads.whole(&app.session), |id| revision(app, id));
    let time = ctx.input(|i| i.time);
    let (now, rest) = all_toolpaths(app, setup);
    let all_made = setup.is_some_and(|id| all_have_one(app, id, &now));
    let program = app.session.doc.manufacture.clone();
    let every = app.preferences.cam_check_every_operation;
    let c = &mut app.manufacture_actions.check;
    c.every = every;
    c.files = fixture_files_of(at.0);
    let seen = (at, fingerprint(&now));
    if c.seen.map(|(s, _)| s) != Some(seen) {
        c.seen = Some((seen, time));
    }
    (c.now, c.rest) = (now, rest);
    c.all_made = all_made;
    if let Some(id) = setup {
        c.show(id);
    }
    // A setup that is gone, and the moves of a check that no longer holds, are let go.
    c.others.retain(|d| program.setup(&d.setup).is_some() && d.revision == c.reads.of(&app.session, &d.setup));
    let mut finished = None;
    if let Some(started) = c.running.as_ref() {
        let r = &started.run;
        match r.done.try_recv() {
            Ok(answer) => finished = Some(answer),
            Err(mpsc::TryRecvError::Disconnected) => finished = Some(Err(tr!("manufacture.output.lost").to_string())),
            // Dropping it stops its worker. A toolpath being made has the computer to itself: on a
            // small PC the check of the one before it made it take three times as long (ShopPC-01,
            // 2026-12-23). The check starts again once it is made.
            Err(mpsc::TryRecvError::Empty)
                if started.revision != at || Some(r.setup.as_str()) != setup || started.every != c.every || (!c.asked && (c.off || making)) =>
            {
                c.running = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }
    if let Some(answer) = finished
        && let Some(started) = app.manufacture_actions.check.running.take()
    {
        let files = started.run.files.load(Ordering::Acquire);
        checked(app, ctx, &started.run.setup, started.revision, &started.toolpaths, started.every, files, answer);
    }
    // A toolpath made again with no edit to the design (a library on the shared drive changed):
    // that operation's marks are taken off the timeline until the next check. A fixture file found
    // changed takes all of them off.
    let c = &mut app.manufacture_actions.check;
    let shown = (fingerprint(&c.now), c.files);
    let mut remark = None;
    if let Some(d) = c.done.as_mut()
        && Some(d.setup.as_str()) == setup
        && d.revision == at
        && d.marked_on != shown
    {
        d.marked_on = shown;
        remark = Some((d.setup.clone(), marks_now(d, &c.now, c.files)));
    }
    if let Some((id, marks)) = remark {
        crate::manufacture_playback_view::set_marks(app, ctx, &id, marks);
    }
    let c = &mut app.manufacture_actions.check;
    let due = setup.is_some() && !making && should_start(c, setup, has_operations, at, time);
    if !due {
        c.waits = None;
    } else if c.waits.is_none_or(|t| time - t >= MEMORY_LOOK_S) {
        c.waits = solidcraft_engine::cmd::manufacture_memory::low().then_some(time);
    }
    if c.waits.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(MEMORY_LOOK_S));
        return;
    }
    let c = &app.manufacture_actions.check;
    if let Some(id) = setup
        && due
    {
        check_now(app, ctx, id);
        app.manufacture_actions.check.asked = false;
    } else if !c.off && c.all_made && c.running.is_none() && has_operations {
        // Asked again once the quiet moment is over, so the check starts without a mouse move.
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(CHECK_AFTER));
    }
}

/// Stop pressed on the background check: it ends, and starts again only after the next change,
/// or when Simulate is pressed.
pub(crate) fn check_stopped(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(started) = app.manufacture_actions.check.running.take() else { return };
    let setup = started.run.setup.clone();
    let at = revision(app, &setup);
    let c = &mut app.manufacture_actions.check;
    // With "Check in the background" off, a change starts no check.
    let text = if c.off { tr!("manufacture.output.check_stopped_for_good") } else { tr!("manufacture.output.check_stopped") };
    let outcome = Outcome { tone: Tone::Warning, ..failed(&setup, text.to_string()) };
    let toolpaths = c.now.clone();
    let marked_on = (fingerprint(&toolpaths), c.files);
    let (every, files) = (started.every, c.files);
    let id = setup.clone();
    c.put(Checked {
        setup,
        revision: at,
        toolpaths,
        outcome,
        problems: Vec::new(),
        marks: Vec::new(),
        marked_on,
        every,
        files,
        finished: false,
        left: 0,
    });
    crate::manufacture_playback_view::set_marks(app, ctx, &id, None);
}

/// How many problems the last background check found in `operation`, while the design and that
/// operation's toolpath are still the ones it checked.
pub(crate) fn operation_problems(app: &SolveApp, operation: &str) -> usize {
    let c = &app.manufacture_actions.check;
    c.holding(app, operation).and_then(|d| d.problems.iter().find(|(o, _)| o == operation)).map_or(0, |(_, n)| *n)
}

/// Whether the background check is looking at `operation` as it is now.
pub(crate) fn operation_checking(app: &SolveApp, operation: &str) -> bool {
    let c = &app.manufacture_actions.check;
    c.running.as_ref().is_some_and(|r| {
        r.revision == revision(app, &r.run.setup)
            && r.every == c.every
            && app.session.doc.manufacture.setup(&r.run.setup).is_some_and(|s| s.operations.iter().any(|o| o.id == operation))
            && c.path_now(operation).is_some_and(|now| path_of(&r.toolpaths, operation).is_none_or(|at_start| Arc::ptr_eq(now, at_start)))
    })
}

/// Whether the last check looked at `operation` as it is now and found nothing, with nothing of the
/// setup left unchecked: what couldn't be looked at isn't tied to one toolpath, so while there is
/// any of it none of them reads as clear.
pub(crate) fn operation_clear(app: &SolveApp, operation: &str) -> bool {
    app.manufacture_actions
        .check
        .holding(app, operation)
        .is_some_and(|d| d.finished && d.left == 0 && d.outcome.tone != Tone::Warning && !d.problems.iter().any(|(o, _)| o == operation))
}

/// Whether the design was opened for a job with a folder to file into.
fn has_sheet_folder(app: &SolveApp) -> bool {
    app.session.cam_job.sheet_folder.is_some()
}

/// Whether `setup` can be posted now: it has a toolpath, none of them is being made, and nothing
/// else runs.
pub(crate) fn can_post(app: &SolveApp, setup: &str) -> bool {
    has_operations(app, setup) && app.manufacture_actions.running.is_none() && !crate::manufacture_making::making_setup(app, setup)
}

fn has_operations(app: &SolveApp, setup: &str) -> bool {
    app.session.doc.manufacture.setup(setup).is_some_and(|s| s.operations.iter().any(|o| !o.suppressed))
}

/// Posts saved program `program` again with its own choices, or this once as `only_now`: into its
/// folder or the job's, else over its last file, or the first time where the person saves it.
pub(crate) fn post_program(app: &mut SolveApp, program: &str, only_now: Option<&'static str>) {
    let Some(p) = crate::manufacture_nc_program::find(app, program).filter(|p| can_post(app, &p.setup)).cloned() else { return };
    if has_sheet_folder(app) || p.folder.is_some() {
        post_to(app, &p, None, only_now);
        return;
    }
    let ext = ext_of(app, &p);
    if let Some(path) = same_file(&p, ext, app.session.path.as_deref()) {
        post_to(app, &p, Some((path, true)), None);
        return;
    }
    let setup_name = || app.session.doc.manufacture.setup(&p.setup).map(|s| s.name.clone());
    let name = p.name.clone().or_else(setup_name).unwrap_or_default();
    let name: String = name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '-' } else { c }).collect();
    let name = if name.trim().is_empty() { "program".to_string() } else { name.trim().to_string() };
    app.pick_save(&format!("{name}.{ext}"), &[ext, "txt"], move |app, path| {
        if let Some(path) = path {
            post_to(app, &p, Some((path, false)), None);
        }
    });
}

/// The file `p` was last posted to, while it still goes there: a name typed since, or another
/// machine's kind of file, asks where to save it and never writes over that one. So does a last
/// post that was a try or proven, or one from another design file than `design`: a design saved on
/// as another part still has the first part's programs.
pub(crate) fn same_file(p: &NcProgram, ext: &str, design: Option<&str>) -> Option<String> {
    let last = p.last_post.as_ref().filter(|l| !l.keep && l.design.as_deref() == design)?;
    let file = last.files.first()?;
    let name = file.rsplit(['/', '\\']).next().unwrap_or(file);
    let (stem, kind) = name.rsplit_once('.').unwrap_or((name, ""));
    let kept = p.name.as_deref().is_none_or(|typed| typed == last.name || typed == stem);
    (kept && [ext, "txt"].iter().any(|e| kind.eq_ignore_ascii_case(e))).then(|| file.clone())
}

/// What Simulate and Post are both told: the setup, and what Preferences says of the check and of
/// dimensions in both units (the switch the model's own dimensions use).
fn output_params(app: &SolveApp, setup: &str) -> Value {
    json!({
        "setup": setup,
        "check_every_operation": app.preferences.cam_check_every_operation,
        "dual_units": app.preferences.dimension_dual_units
    })
}

/// The red lines the background check found on `setup` as it is now, or `None` when no check that
/// ran to its end holds for its current design and toolpaths (one stopped or failed says nothing).
pub(crate) fn found_for_post(app: &SolveApp, setup: &str) -> Option<Vec<String>> {
    let at = revision(app, setup);
    let c = &app.manufacture_actions.check;
    let every = app.preferences.cam_check_every_operation;
    let files = fixture_files_of(at.0);
    c.last_of(setup).filter(|d| d.finished && is_current(d, setup, at, c.now_of(setup), every, files)).map(|d| d.outcome.alerts.clone())
}

/// Runs `cam.post`, which never waits on the part and stock checks: what the background check
/// found on these same toolpaths goes on the program's sheet, and with no such check the post says
/// in red that they were not checked.
///
/// `path`: the file, and whether the program there goes to the archive first (nobody was asked
/// about it).
fn post_to(app: &mut SolveApp, program: &NcProgram, path: Option<(String, bool)>, only_now: Option<&'static str>) {
    let mut params = output_params(app, &program.setup);
    (params["program"], params["skip_checks"]) = (json!(program.id), json!(true));
    if let Some(found) = found_for_post(app, &program.setup) {
        params["found"] = json!(found);
    }
    if let Some((path, keep_earlier)) = &path {
        (params["path"], params["keep_earlier"]) = (json!(path), json!(keep_earlier));
    } else {
        crate::manufacture_post_as::add_to(app, &program.id, only_now, &mut params);
    }
    app.manufacture_actions.posted = None;
    launch(app, &program.setup, "cam.post", params);
}

/// Keeps what each post since the last look wrote with its saved program, in the design it was
/// posted from. One deleted while it was posted stays deleted.
fn keep_posted(app: &mut SolveApp) {
    if app.manufacture_actions.to_keep.is_empty() {
        return;
    }
    let here = app.session.document_id.clone();
    let (kept, others) = std::mem::take(&mut app.manufacture_actions.to_keep).into_iter().partition::<Vec<_>, _>(|p| p.document == here);
    app.manufacture_actions.to_keep = others;
    for p in kept {
        if crate::manufacture_nc_program::find(app, &p.program).is_none() {
            continue;
        }
        match app.run("cam.program.posted", json!({ "setup": p.setup, "program": p.program, "posted": p.posted, "toolpaths": p.toolpaths })) {
            Ok(_) => app.manufacture_actions.posted = Some(p.program),
            Err(e) => log::warn!("what was posted is not kept with its program: {e}"),
        }
    }
}

/// Keeps what the background check found on a setup with each of its programs that was posted before
/// a check had looked, so its row counts the red lines as if Post had waited. One changed since its
/// post is left as it is: the check was of other toolpaths than the file has. With a check that left
/// something out the program still says it was not checked, beside what was found. Done once for a
/// post and each of the two, so that Undo can take it back.
fn keep_found(app: &mut SolveApp) {
    let mut setups: Vec<String> = Vec::new();
    for p in app.session.doc.manufacture.nc_programs.iter().filter(|p| p.last_post.as_ref().is_some_and(|l| l.unchecked)) {
        if !setups.contains(&p.setup) {
            setups.push(p.setup.clone());
        }
    }
    for setup in &setups {
        keep_found_of(app, setup);
    }
}

fn keep_found_of(app: &mut SolveApp, setup: &str) {
    use solidcraft_engine::cmd::manufacture_nc_program::{ProgramState, program_rows};
    use solidcraft_engine::cmd::manufacture_output::NOT_CHECKED_AT_POST;
    let whole = app.manufacture_actions.check.last_of(setup).is_some_and(|d| d.left == 0);
    let done = &app.manufacture_actions.found_kept;
    let is_waiting = |p: &NcProgram, l: &LastPost| l.unchecked && !done.iter().any(|(id, at, all)| *id == p.id && *at == l.at && *all == whole);
    let waiting = |p: &&NcProgram| p.setup == setup && p.last_post.as_ref().is_some_and(|l| is_waiting(p, l));
    if !app.session.doc.manufacture.nc_programs.iter().any(|p| waiting(&p)) {
        return;
    }
    let Some(found) = found_for_post(app, setup) else { return };
    let rows = program_rows(&app.session);
    let as_posted = |p: &&NcProgram| rows.iter().any(|r| r.id == p.id && r.state == ProgramState::Posted);
    let programs = app.session.doc.manufacture.nc_programs.iter().filter(waiting).filter(as_posted);
    let looked_at: Vec<_> = programs.filter_map(|p| Some((p.id.clone(), p.last_post.clone()?))).collect();
    for (id, mut last) in looked_at {
        let own = std::mem::take(&mut last.alerts).into_iter().filter(|a| !(whole && a == NOT_CHECKED_AT_POST) && !found.contains(a));
        last.alerts = found.iter().cloned().chain(own).collect();
        last.unchecked = !whole;
        app.manufacture_actions.found_kept.push((id.clone(), last.at.clone(), whole));
        if let Err(e) = app.run("cam.program.posted", json!({ "setup": setup, "program": id, "posted": last })) {
            log::warn!("what the check found is not kept with the posted program: {e}");
        }
    }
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

/// Draws the two buttons for `setup`; [`show`] draws the lines that go with them. With no setup
/// picked (several setups, none chosen) the buttons are grayed and say to pick one. Post posts the
/// setup's saved program again: the `picked` one when it is the setup's, else the first that has
/// something to post. Given back is the form Post opens in place of that, and what it says
/// ([`first_asked`](crate::manufacture_nc_program::first_asked)).
pub(crate) fn buttons(
    app: &mut SolveApp,
    ui: &mut egui::Ui,
    setup: Option<&str>,
    picked: Option<&str>,
) -> Option<(crate::manufacture_nc_program::ProgramForm, Option<String>)> {
    let has_operations = setup.is_some_and(|id| has_operations(app, id));
    tick(&mut app.manufacture_actions);
    keep_posted(app);
    check_tick(app, ui.ctx(), setup, has_operations);
    keep_found(app);
    let busy = app.manufacture_actions.running.is_some();
    let making = setup.is_some_and(|id| crate::manufacture_making::making_setup(app, id));
    let pick_first = setup.is_none().then(|| tr!("manufacture.output.pick_setup"));
    ui.horizontal(|ui| {
        let mut simulate_button = ui_kit::icon_label_button(ui, tr!("manufacture.output.simulate"), "cam_simulate", has_operations, false)
            .on_hover_text(tr!("manufacture.output.simulate_hover").to_string());
        crate::scenario::publish_target("cam:simulate", simulate_button.rect);
        if let Some(why) = &pick_first {
            simulate_button = simulate_button.on_disabled_hover_text(why.to_string());
        }
        if let Some(id) = setup
            && simulate_button.clicked()
        {
            simulate(app, ui.ctx(), id);
        }
        let mut post_button = ui_kit::icon_label_button(ui, tr!("manufacture.output.post"), "cam_post", has_operations && !busy && !making, false);
        if let Some(why) = &pick_first {
            post_button = post_button.on_disabled_hover_text(why.to_string());
        } else if making {
            // Posting now would make the toolpaths a second time on the window's thread.
            post_button = post_button.on_disabled_hover_text(tr!("ui.cam.post_waits_generate").to_string());
        }
        crate::scenario::publish_target("cam:post", post_button.rect);
        let post_button = crate::manufacture_out_of_date::on_post(app, ui, post_button);
        let id = setup.filter(|_| post_button.clicked())?;
        let program = crate::manufacture_nc_program::to_post(app, id, picked);
        let asked = crate::manufacture_nc_program::first_asked(app, id, program.as_deref(), picked);
        if let Some(program) = program.filter(|_| asked.is_none()) {
            post_program(app, &program, None);
        }
        asked
    })
    .inner
}

/// Draws what goes under [`buttons`]: a running Simulate or Post with its Stop (also with no
/// setup picked), what the background check found on `setup`, and the last post's answer.
/// `picked` is the saved program picked in the list.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, setup: Option<&str>, picked: Option<&str>) {
    let has_operations = setup.is_some_and(|id| has_operations(app, id));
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
    if crate::manufacture_making::simulate_waits(app, setup) {
        ui_kit::status_line(ui, tr!("ui.cam.simulate_waits_generate"), ui_kit::StatusTone::Dim);
    }
    if let Some((_, op)) = app.manufacture_actions.simulate_off.as_ref().filter(|(id, _)| id == setup)
        && crate::manufacture_making::stopped(app, op)
    {
        let name = crate::manufacture_generate::names(app, std::slice::from_ref(op));
        ui_kit::status_line(ui, &tr!("ui.cam.simulate_off", operation = &name), ui_kit::StatusTone::Warning);
    }
    crate::manufacture_post_as::show(app, ui, setup);
    if let Some(job) = app.session.cam_job.title() {
        ui_kit::status_line(ui, &tr!("manufacture.output.files_for", job = &job), ui_kit::StatusTone::Dim);
    }
    // One line for each answer and one for all the problems: the list itself is in a pop-up. A
    // long one here ran off the panel and hid everything under it (George, 2026-12-22 and 23).
    check_lines(app, ui, setup);
    let last = last_of(app, setup);
    // The saved program shown: the picked one, else the one just posted. Its row says when it was
    // posted and under what name, so a line with its path is not needed too.
    let posted = app.manufacture_actions.posted.as_deref().filter(|_| last.is_some());
    if let Some(id) = picked.or(posted) {
        crate::manufacture_nc_program::detail(app, ui, id);
    }
    if let Some(last) = last.filter(|_| posted.is_none()) {
        answer_line(ui, last);
    }
    found_line(app, ui, setup);
}

/// The last answer, when it is of `setup` in the design shown.
fn last_of<'a>(app: &'a SolveApp, setup: &str) -> Option<&'a Outcome> {
    let state = &app.manufacture_actions;
    state.last.as_ref().filter(|o| o.setup == setup && state.last_in == app.session.uid)
}

/// The line that counts what the check and the last post found in `setup`; a press lists it.
pub(crate) fn found_line(app: &SolveApp, ui: &mut egui::Ui, setup: &str) {
    let found = found_counts(app, setup);
    crate::manufacture_warnings::summary_line(app, ui, crate::manufacture_warnings::Of::Output(setup.to_string()), found);
}

/// Simulate pressed on `setup`: the playback opens, and the check starts now when this design
/// has not been checked and none is running (the switch off, or pressed before the quiet moment).
pub(crate) fn simulate(app: &mut SolveApp, ctx: &egui::Context, setup: &str) {
    simulate_from(app, ctx, setup, None);
}

/// [`simulate`], the playback starting at `operation` (Simulate on an operation's right-click
/// menu); the check covers the whole setup, as the operations before it shape its stock.
pub(crate) fn simulate_from(app: &mut SolveApp, ctx: &egui::Context, setup: &str, operation: Option<&str>) {
    app.manufacture_actions.simulate_off = None;
    // While Generate makes its toolpaths, it waits: reading the setup now would make the same
    // toolpaths a second time (Ben, #460).
    if !crate::manufacture_making::simulate_after(app, setup, operation) {
        play_from(app, ctx, setup, operation);
    }
}

/// Opens the playback of `setup` at `operation`, and its check beside it.
pub(crate) fn play_from(app: &mut SolveApp, ctx: &egui::Context, setup: &str, operation: Option<&str>) {
    crate::manufacture_playback_view::open_at(app, ctx, setup, operation);
    app.manufacture_actions.check.reads.look(&app.session);
    let at = revision(app, setup);
    let c = &app.manufacture_actions.check;
    let every = app.preferences.cam_check_every_operation;
    let checked = c.last_of(setup).is_some_and(|d| d.finished && is_current(d, setup, at, c.now_of(setup), every, fixture_files_of(at.0)));
    let running = c.running.as_ref().is_some_and(|r| r.run.setup == setup && r.revision == at && r.every == every);
    if !checked && !running {
        check_now(app, ctx, setup);
    }
}

/// The background check's switch and its lines for `setup`: running (with Stop), what it found,
/// or that it waits for the next quiet moment.
fn check_lines(app: &mut SolveApp, ui: &mut egui::Ui, setup: &str) {
    let mut on = !app.manufacture_actions.check.off;
    if ui_kit::checkbox(ui, tr!("manufacture.output.check_background"), &mut on)
        .on_hover_text(tr!("manufacture.output.check_background_hover").to_string())
        .changed()
    {
        app.manufacture_actions.check.off = !on;
    }
    let c = &app.manufacture_actions.check;
    if let Some(r) = c.running.as_ref().map(|r| &r.run).filter(|r| r.setup == setup) {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        let words = match r.step() {
            Some(s) => format!("{} {}", tr!("manufacture.output.checking"), step_words(&s)),
            None => tr!("manufacture.output.checking").to_string(),
        };
        let mut stop = false;
        ui.horizontal(|ui| {
            stop = ui_kit::button(ui, tr!("manufacture.output.stop"), ui_kit::Button::Small).clicked();
            ui_kit::status_line(ui, &words, ui_kit::StatusTone::Dim);
        });
        if stop {
            check_stopped(app, ui.ctx());
        }
        return;
    }
    if let Some(done) = checked_now(app, setup) {
        answer_line(ui, done);
        return;
    }
    let (off, all_made, waits) = (c.off, c.all_made, c.waits.is_some());
    let mut now = false;
    ui.horizontal(|ui| {
        if off {
            now = ui_kit::button(ui, tr!("manufacture.output.check_now"), ui_kit::Button::Small).clicked();
            ui_kit::status_line(ui, tr!("manufacture.output.check_off"), ui_kit::StatusTone::Dim);
        } else if waits {
            now = ui_kit::button(ui, tr!("manufacture.output.check_now"), ui_kit::Button::Small).clicked();
            ui_kit::status_line(ui, tr!("ui.cam.check_low_memory"), ui_kit::StatusTone::Dim);
        } else if !all_made {
            ui_kit::status_line(ui, tr!("manufacture.output.check_waiting"), ui_kit::StatusTone::Dim);
        } else {
            ui_kit::status_line(ui, tr!("manufacture.output.check_soon"), ui_kit::StatusTone::Dim);
        }
    });
    if now {
        check_now(app, ui.ctx(), setup);
    }
}

/// How many things the last check of `setup` could not check, while it holds for the design and
/// toolpaths as they are now: "no gouges" beside the bar is then only of what it could.
pub(crate) fn left_unchecked(app: &SolveApp, setup: &str) -> usize {
    let c = &app.manufacture_actions.check;
    c.last_of(setup).filter(|d| d.finished && is_current(d, setup, revision(app, setup), c.now_of(setup), c.every, c.files)).map_or(0, |d| d.left)
}

/// What the background check found in `setup`, while it holds for the design and toolpaths as
/// they are now.
fn checked_now<'a>(app: &'a SolveApp, setup: &str) -> Option<&'a Outcome> {
    let c = &app.manufacture_actions.check;
    if c.running.as_ref().is_some_and(|r| r.run.setup == setup) {
        return None;
    }
    c.last_of(setup).filter(|d| is_current(d, setup, revision(app, setup), c.now_of(setup), c.every, c.files)).map(|d| &d.outcome)
}

/// An answer in one line: the cycle time, the program written, or why it failed.
fn answer_line(ui: &mut egui::Ui, answer: &Outcome) {
    ui_kit::status_line(ui, &answer.text, answer_tone(answer));
}

/// The color of an answer's line: dim when it went well or the list under it says what is wrong.
fn answer_tone(answer: &Outcome) -> ui_kit::StatusTone {
    let red = !answer.alerts.is_empty() || !answer.hits.is_empty();
    match answer.tone {
        Tone::Error if !red => ui_kit::StatusTone::Error,
        Tone::Warning if !red && answer.notes.is_empty() => ui_kit::StatusTone::Warning,
        _ => ui_kit::StatusTone::Dim,
    }
}

/// What an answer found, for the list: borrowed, as the panel counts it on every frame.
#[derive(Default)]
struct Found<'a> {
    /// Each red line with the hit it stands in for: an operation's red line is its worst hit
    /// with the count of the others.
    alerts: Vec<(&'a str, Option<&'a Hit>)>,
    /// The other hits.
    hits: Vec<&'a Hit>,
    notes: &'a [String],
}

impl<'a> Found<'a> {
    /// What `o` found, less the red lines and hits `shown` already says.
    fn new(o: &'a Outcome, shown: Option<&Outcome>) -> Self {
        // Looked up by its words: a thousand hits each against a thousand took over 1 ms a frame.
        let mut said: std::collections::HashMap<&str, Vec<&Hit>> = std::collections::HashMap::new();
        for h in shown.iter().flat_map(|s| &s.hits) {
            said.entry(h.what.as_str()).or_default().push(h);
        }
        let mut hits: Vec<&Hit> = o.hits.iter().filter(|h| said.get(h.what.as_str()).is_none_or(|same| !same.contains(h))).collect();
        let alerts = o
            .alerts
            .iter()
            .filter(|a| shown.is_none_or(|s| !s.alerts.contains(a)))
            .map(|alert| {
                let worst = hits.iter().position(|h| !h.what.is_empty() && alert.starts_with(h.what.as_str())).map(|i| hits.remove(i));
                (alert.as_str(), worst)
            })
            .collect();
        Self { alerts, hits, notes: &o.notes }
    }

    fn counts(&self) -> crate::manufacture_warnings::Counts {
        crate::manufacture_warnings::Counts { red: self.alerts.len() + self.hits.len(), other: self.notes.len() }
    }

    fn lines(&self, unit: &str) -> Vec<crate::manufacture_warnings::Line> {
        use crate::manufacture_warnings::Line;
        // The other hits a red line counts go under it, not on a second line that says the same.
        let sort = |h: &Hit| h.sort.clone();
        let alerts = self.alerts.iter().map(|(a, h)| {
            Line::of_toolpath((*a).to_string(), h.and_then(|h| h.depth), h.and_then(|h| h.design_at)).leading(h.map(sort).unwrap_or_default())
        });
        let hits = self.hits.iter().map(|h| Line::of_toolpath(hit_line(h, unit), h.depth, h.design_at).under(sort(h)));
        alerts.chain(hits).chain(self.notes.iter().map(|n| Line::words(n, false))).collect()
    }
}

/// Everything the background check and the last Post found in `setup`, each thing once: a post
/// that carried the check's lines says them once.
fn found<'a>(app: &'a SolveApp, setup: &str) -> [Found<'a>; 2] {
    let checked = checked_now(app, setup);
    let last = last_of(app, setup);
    [checked.map(|o| Found::new(o, None)), last.map(|o| Found::new(o, checked))].map(Option::unwrap_or_default)
}

/// The lines of the list of `setup`.
pub(crate) fn found_lines(app: &SolveApp, setup: &str) -> Vec<crate::manufacture_warnings::Line> {
    let unit = crate::length_input::unit(&app.session.doc);
    found(app, setup).iter().flat_map(|f| f.lines(unit)).collect()
}

/// How many lines [`found_lines`] gives.
fn found_counts(app: &SolveApp, setup: &str) -> crate::manufacture_warnings::Counts {
    let [a, b] = found(app, setup).map(|f| f.counts());
    crate::manufacture_warnings::Counts { red: a.red + b.red, other: a.other + b.other }
}

#[cfg(test)]
#[path = "manufacture_actions_tests.rs"]
pub(crate) mod tests;
