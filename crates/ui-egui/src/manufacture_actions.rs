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
//! one it checked. Each setup keeps its own last check, by what that check read of the design
//! ([`crate::manufacture_check_reads`]), so work on a later setup leaves it standing.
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
use std::sync::{Arc, Mutex, OnceLock, mpsc};

use serde_json::{Value, json};
use solidcraft_engine::cmd::manufacture_stock_view::Bites;
use solidcraft_engine::cmd::manufacture_output::OutputStep;
use solidcraft_engine::cmd::manufacture_toolpath::DisplayPath;
use solidcraft_engine::doc::manufacture_program::{LastPost, NcProgram};

use crate::manufacture_check_reads::Reads;
use crate::manufacture_playback_view::PlayMark;
use crate::manufacture_stopping::{Ends, Work};
use crate::ui_kit::BackingTooltipExt as _;
use crate::{SolveApp, manufacture_post_rest as post_rest, manufacture_post_where as post_where, tr, ui_kit};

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
    /// The setup whose check Simulate asked for, started once its playback is read.
    pub(crate) check_after: Option<String>,
    /// What is being made in the open designs.
    pub(crate) making: crate::manufacture_making::Making,
    /// A Simulate that waited for a toolpath which was then stopped: the setup and that toolpath.
    pub(crate) simulate_off: Option<(String, String)>,
    /// What the next post is for, and the short part name being typed.
    pub(crate) post_as: crate::manufacture_post_as::State,
    /// What the names in the Post menu and the program form go by.
    pub(crate) names: crate::manufacture_post_rest::Names,
    /// What a finished post wrote, until it is kept with its saved program.
    to_keep: Vec<ToKeep>,
    /// The posts a check's red lines were kept with after they were written: program, time, and
    /// whether the check left nothing out.
    found_kept: Vec<(String, String, bool)>,
    /// The saved program whose post `last` is, once it is kept.
    pub(crate) posted: Option<String>,
    /// The folder picked for the open program form.
    pub(crate) folder_picked: Option<String>,
    /// The post running into a machine's folder, as it was asked for.
    asked: Option<post_where::Asked>,
    /// The last one that wrote nothing, and why, until something is posted again.
    pub(crate) blocked: Option<(post_where::Asked, post_where::Why)>,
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
    /// The programs that went to the archive for it.
    archived: Value,
}

impl ToKeep {
    /// Of `answer` to a post of `program` (its id, and the design's); `None` when it wrote none.
    fn of(setup: &str, program: Option<&(String, String)>, answer: &Result<Value, String>) -> Option<Self> {
        let (document, program) = program.cloned()?;
        let answer = answer.as_ref().ok()?;
        let posted = answer.get("posted").filter(|p| !p.is_null())?.clone();
        let archived = answer.get("archived").cloned().unwrap_or_else(|| json!([]));
        Some(Self { document, setup: setup.to_string(), program, posted, toolpaths: answer["toolpaths"].clone(), archived })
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
    /// Preferences' "check every operation", as of this frame.
    pub(crate) every: bool,
    /// The next check waits for memory, and when (frame time) that was last looked at: on a
    /// computer low on it the check would take what the window and the toolpaths need.
    pub(crate) waits: Option<f64>,
    /// The view as last seen, and when (frame time) it last turned or something was typed or
    /// pressed.
    pub(crate) used: Option<(solidcraft_viewport::Camera, f64)>,
    /// The toolpath the running check is on, by its place in the setup, and the frame time it was
    /// first seen on it.
    pub(crate) on: Option<(usize, f64)>,
    /// Another setup was picked: the check goes on with the toolpath at this place only, no later
    /// than this frame time.
    pub(crate) last_one: Option<(usize, f64)>,
}

impl Check {
    /// Follows the toolpath the running check is on, and says whether it is only finishing that one
    /// since another setup was picked: its answer is kept, and minutes of looking aren't lost. The
    /// picked setup waits at most as long as that toolpath had taken by then.
    fn finishes_one(&mut self, setup: Option<&str>, time: f64) -> bool {
        let Some(started) = self.running.as_mut() else {
            (self.on, self.last_one) = (None, None);
            return false;
        };
        let at = match started.run.step.lock().as_deref() {
            Ok(Some(OutputStep::Part { done, .. })) => Some(*done),
            _ => None,
        };
        if self.on.map(|(k, _)| k) != at {
            self.on = at.map(|k| (k, time));
        }
        if setup.is_none() || Some(started.run.setup.as_str()) == setup {
            self.last_one = None;
        } else if !started.beside {
            // Nobody waits for it any more, so it also gives way as another setup's check does.
            (started.beside, self.asked) = (true, false);
            self.last_one = self.on.map(|(k, since)| (k, 2.0 * time - since));
        }
        self.last_one.is_some_and(|(k, until)| at == Some(k) && time <= until)
    }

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

    /// Whether `operation`'s toolpath is still the one `done` checked.
    fn holds_for(&self, done: &Checked, operation: &str) -> bool {
        matches!((path_of(&done.toolpaths, operation), self.path_now(operation)), (Some(x), Some(y)) if Arc::ptr_eq(x, y))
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

    /// Makes `done` the last check of its setup, which isn't the one shown.
    fn put_beside(&mut self, done: Checked) {
        self.others.retain(|d| d.setup != done.setup);
        match &mut self.done {
            Some(d) if d.setup == done.setup => *d = done,
            _ => self.others.push(done),
        }
    }

    /// Whether the check of the shown `setup`, as it is at `at`, leaves the computer to the other
    /// setups' checks: it is done or failed, or there is none to make. Not once it was stopped.
    fn shown_is_done(&self, setup: Option<&str>, has_operations: bool, at: Revision) -> bool {
        let Some(setup) = setup else { return true };
        !has_operations || !self.all_made || self.done.as_ref().is_some_and(|d| !d.stopped && is_current(d, setup, at, &self.now, self.every))
    }

    /// Takes out `setup`'s check as the one shown, its marks to be handed in again: the playback
    /// may hold another setup's.
    fn show(&mut self, setup: &str) {
        if self.done.as_ref().is_some_and(|d| d.setup == setup) {
            return;
        }
        if let Some(i) = self.others.iter().position(|d| d.setup == setup) {
            let mut done = self.others.swap_remove(i);
            if done.finished {
                done.marked_on = fingerprint(&self.now).wrapping_add(1);
            }
            self.put(done);
        }
    }
}

/// How often, s, a check waiting for memory looks again.
const MEMORY_LOOK_S: f64 = 1.0;

/// How long, s, a check nobody asked for stands still after the view turned or a key or the
/// pointer was pressed. The next frame that sees it sets it anew, and it ends by itself.
const HOLD_S: f64 = 0.5;

/// Until when a check in the background stands still.
type Hold = Arc<Mutex<Option<web_time::Instant>>>;

/// A background check that is running, and what it was started on.
pub(crate) struct Started {
    pub(crate) run: Running,
    pub(crate) revision: Revision,
    /// The setup's toolpaths when it started (those not made yet are made by the check).
    pub(crate) toolpaths: Toolpaths,
    /// Whether it checks every operation (Preferences).
    pub(crate) every: bool,
    /// It is of a setup that isn't the one shown.
    pub(crate) beside: bool,
}

/// A background check that ended: finished, stopped or failed.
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
    /// The shortest each toolpath's tool can stick out.
    pub(crate) stick_outs: Vec<crate::manufacture_stick_out::StickOut>,
    /// The moves something but the flutes surely met the stock on, by toolpath ([`bites_of`]).
    pub(crate) bites: Bites,
    /// Its marks for the playback's timeline.
    pub(crate) marks: Vec<PlayMark>,
    /// The fingerprint of the toolpaths the marks were last handed in on.
    pub(crate) marked_on: u64,
    /// What it could not check, for the tree's marks.
    pub(crate) left: LeftUnchecked,
    /// Whether it checked every operation (Preferences).
    pub(crate) every: bool,
    /// It ran to its end. One that was stopped or failed found nothing either way, and a post
    /// never takes it as checked (Verify Vera, 2026-12-22).
    pub(crate) finished: bool,
    /// Stop was pressed on it.
    pub(crate) stopped: bool,
    /// Only what a check still running has found so far (the stock's hits, while the part is
    /// checked). It never counts as a check of the design ([`is_current`]).
    pub(crate) so_far: bool,
}

/// What a check could not check: never shown as clear (Verify Vera on #575).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LeftUnchecked {
    /// Operations it could not wholly check (operation id, why).
    pub(crate) operations: Vec<(String, String)>,
    /// Why no operation is clear, when what was left is no one operation's (the check failed or
    /// was stopped, the stock, the setup's own findings).
    pub(crate) all: Option<String>,
    /// Those of `operations`' reasons the toolpaths say themselves.
    pub(crate) own: Vec<String>,
}

impl LeftUnchecked {
    /// Why anything was left, each reason once.
    fn reasons(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for why in self.all.iter().chain(self.operations.iter().map(|(_, why)| why)) {
            if !out.contains(why) {
                out.push(why.clone());
            }
        }
        out
    }
}

/// What `cam.simulate`'s answer (or its failure) left unchecked.
pub(crate) fn left_unchecked(answer: &Result<Value, String>) -> LeftUnchecked {
    let v = match answer {
        Ok(v) => v,
        Err(e) => return LeftUnchecked { all: Some(e.clone()), ..LeftUnchecked::default() },
    };
    let operations = v
        .get("unchecked_operations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|u| (text(u, "operation"), text(u, "why")))
        .filter(|(op, _)| !op.is_empty())
        .collect();
    let own = v
        .get("unchecked_operations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|u| u.get("own").and_then(Value::as_bool) == Some(true))
        .map(|u| text(u, "why"))
        .collect();
    let all = (v.get("unchecked_whole").and_then(Value::as_bool) != Some(false))
        .then(|| strings(v, "unchecked").join("; "))
        .map(|w| if w.is_empty() { tr!("ui.cam.check_not_yet").to_string() } else { w });
    LeftUnchecked { operations, all, own }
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
    /// What it has found so far ([`OutputStep::Found`]), until the window takes it.
    found: Arc<Mutex<Option<Value>>>,
    /// A post has begun writing its files ([`OutputStep::Writing`]).
    writing: Arc<AtomicBool>,
    /// Since when.
    writes_since: Arc<OnceLock<web_time::Instant>>,
    /// Until when it stands still, so the window has the computer.
    pub(crate) hold: Hold,
    /// The worker's work, followed to its end after the window has let it go.
    work: Arc<Work>,
}

/// Past this a folder a post writes into is slow to answer.
const WRITES_LONG: std::time::Duration = std::time::Duration::from_secs(4);

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.work.asked("told to stop");
        self.work.let_go();
    }
}

impl Running {
    /// Asks it to stop; the checks it has not finished then hold a post.
    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Whether a post had begun writing its files. Asked after [`Running::stop`]: `false` and it
    /// never will, as the worker says it is writing before it looks for a stop the last time.
    fn writing(&self) -> bool {
        self.writing.load(Ordering::SeqCst)
    }

    /// Whether it has been writing its files for longer than any folder in reach takes.
    fn writes_long(&self) -> bool {
        self.writes_since.get().is_some_and(|since| since.elapsed() > WRITES_LONG)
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
        OutputStep::Found(_) | OutputStep::Writing => String::new(),
    }
}

/// Stop pressed on what runs. It is let go at once: its worker ends by itself and writes nothing,
/// and the window says it stopped, however long the worker takes to hear it (George, 2026-12-24:
/// "Stop still doesn't work"). Only a post already writing its files is waited for, since then
/// its answer alone says what was written.
pub(crate) fn stop_pressed(state: &mut State) {
    let Some(r) = state.running.as_ref() else { return };
    r.work.asked("Stop pressed");
    r.stop();
    let post = r.command == "cam.post";
    if post && r.writing() {
        return;
    }
    if let Some(r) = state.running.take() {
        state.asked = None;
        state.last = Some(if post {
            // As the worker's own answer to a stop says it: nothing was written.
            posted(&r.setup, &json!({ "held": true }))
        } else {
            Outcome { tone: Tone::Warning, ..failed(&r.setup, tr!("manufacture.output.stopped").to_string()) }
        });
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
    /// Its yellow lines of a shank rubbing stock on a feed move.
    pub(crate) rubs: Vec<String>,
    /// The answer's other warnings, listed under it.
    pub(crate) notes: Vec<String>,
    /// What is as it always is or taken care of already: gray, under Details, in no count.
    pub(crate) details: Vec<String>,
    /// The posted program's time (a post only).
    pub(crate) time: Option<PostedTime>,
}

/// How long a posted program runs, as `cam.post` answered it. Never the whole time on the
/// machine, so it reads "at least", with what it does not count.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PostedTime {
    /// Seconds.
    pub(crate) total: f64,
    /// What `total` does not count, in the engine's plain words.
    pub(crate) leaves_out: Vec<String>,
    /// Each operation's (id, parts), in program order; empty when the program was not read back.
    pub(crate) operations: Vec<(String, TimeParts)>,
}

/// One operation's time, seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TimeParts {
    pub(crate) feed: f64,
    pub(crate) rapid: f64,
    pub(crate) rotary: f64,
    pub(crate) tool_change: f64,
    pub(crate) dwell: f64,
}

impl TimeParts {
    fn total(&self) -> f64 {
        self.feed + self.rapid + self.rotary + self.tool_change + self.dwell
    }
}

/// The time in `cam.post`'s answer, or `None` when it gives none.
fn posted_time(v: &Value) -> Option<PostedTime> {
    let seconds = |v: &Value, key: &str| v.get(key).and_then(Value::as_f64).filter(|t| t.is_finite() && *t >= 0.0);
    let total = seconds(v, "cycle_time")?;
    let operations = v.get("operation_times").and_then(Value::as_array).into_iter().flatten().map(|o| {
        let part = |key: &str| seconds(o, key).unwrap_or(0.0);
        let parts =
            TimeParts { feed: part("feed"), rapid: part("rapid"), rotary: part("rotary"), tool_change: part("tool_change"), dwell: part("dwell") };
        (text(o, "operation"), parts)
    });
    Some(PostedTime { total, leaves_out: strings(v, "cycle_time_leaves_out"), operations: operations.collect() })
}

/// One operation's time as a line: its whole time, then the parts that take any.
pub(crate) fn operation_time_line(name: &str, t: &TimeParts) -> String {
    let parts: Vec<String> = [
        (t.feed, tr!("manufacture.output.time_cutting")),
        (t.rapid, tr!("manufacture.output.time_rapids")),
        (t.rotary, tr!("manufacture.output.time_table")),
        (t.tool_change, tr!("manufacture.output.time_tool_change")),
        (t.dwell, tr!("manufacture.output.time_dwell")),
    ]
    .iter()
    .filter(|(s, _)| *s >= 0.5)
    .map(|(s, what)| format!("{what} {}", clock(*s)))
    .collect();
    let line = format!("{name}: {}", cut_clock(t.total()));
    if parts.len() < 2 { line } else { format!("{line} ({})", parts.join(", ")) }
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
    /// The shank rubbing stock on a feed move: yellow, where every other hit is red.
    pub(crate) rub: bool,
    /// Which toolpath and kind of hit, as the check's red lines count them: a red line stands for
    /// every hit of its own. Blank when the answer names no toolpath.
    pub(crate) sort: String,
}

/// What `cam.simulate` calls the shank rubbing stock on a feed move.
const SHANK_RUBS: &str = "shank_rubs_stock";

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
                        | SHANK_RUBS
                        | "shank_hits_stock"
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
            let rapid = i.get("rapid").and_then(Value::as_bool).unwrap_or(false);
            let operation = text(i, "operation");
            let rub = i.get("kind").and_then(Value::as_str) == Some(SHANK_RUBS);
            Hit {
                rub,
                what,
                depth,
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
    let of_kind = |rub: bool| move |i: &&Value| (i.get("kind").and_then(Value::as_str) == Some(SHANK_RUBS)) == rub;
    let count = |rub: bool| v.get("issues").and_then(Value::as_array).map_or(0, |all| all.iter().filter(of_kind(rub)).count());
    let (issues, rubs) = (count(false), count(true));
    let time = match v.get("cycle_time").and_then(Value::as_f64) {
        Some(t) => cut_clock(t),
        None => format!("{} {}", cut_clock(v.get("feed_time").and_then(Value::as_f64).unwrap_or(0.0)), tr!("manufacture.output.at_feed")),
    };
    let checked = v.get("checked").and_then(Value::as_bool).unwrap_or(false);
    // How many problems it found stands on the button beside this line, which opens their list.
    let mut words = tr!("manufacture.output.simulated", time = &time);
    // What the part and fixture check could not check: never a clean line (Bench Ben's review).
    let unchecked = strings(v, "unchecked");
    let alerts = strings(v, "alerts");
    let tone = if issues > 0 || !alerts.is_empty() {
        Tone::Error
    } else if checked && unchecked.is_empty() && rubs == 0 {
        Tone::Done
    } else {
        Tone::Warning
    };
    if !checked && let Some(w) = first_warning(v) {
        words = format!("{words} {w}.");
    }
    // The red lines say what was not checked; the notes keep only what they don't.
    let notes = unchecked.into_iter().filter(|u| !alerts.contains(u)).collect();
    Outcome {
        setup: setup.into(),
        text: words,
        tone,
        hits: hits_of(v.get("issues")),
        held: false,
        alerts,
        rubs: strings(v, "rubs"),
        notes,
        details: Vec::new(),
        time: None,
    }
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
    hits.sort_by(|a, b| a.rub.cmp(&b.rub).then(a.may_touch.cmp(&b.may_touch)).then(b.rapid.cmp(&a.rapid)).then(depth(b).total_cmp(&depth(a))));
    let (rubs, warnings) = (strings(v, "rubs"), strings(v, "warnings"));
    let details = strings(v, "details");
    let alerts = strings(v, "alerts");
    if v.get("held").and_then(Value::as_bool).unwrap_or(false) {
        // Stopped: nothing written.
        let text = tr!("manufacture.output.post_stopped").to_string();
        return Outcome { setup: setup.into(), text, tone: Tone::Error, held: true, hits, alerts, rubs, notes: warnings, details, time: None };
    }
    let (text, tone) = match v.get("program").and_then(Value::as_str) {
        Some(program) => (
            tr!("manufacture.output.posted", program = program, sheet = &sheet),
            if hits.iter().any(|h| !h.rub) || !alerts.is_empty() {
                Tone::Error
            } else if warnings.is_empty() && rubs.is_empty() {
                Tone::Done
            } else {
                Tone::Warning
            },
        ),
        None => (tr!("manufacture.output.sheet_only", sheet = &sheet), Tone::Warning),
    };
    Outcome { setup: setup.into(), text, tone, hits, held: false, alerts, rubs, notes: warnings, details, time: posted_time(v) }
}

fn failed(setup: &str, error: String) -> Outcome {
    let text = crate::manufacture_window::shop_error(&error).to_string();
    Outcome {
        setup: setup.into(),
        text,
        tone: Tone::Error,
        hits: Vec::new(),
        held: false,
        alerts: Vec::new(),
        rubs: Vec::new(),
        notes: Vec::new(),
        details: Vec::new(),
        time: None,
    }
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
    match hit.depth.filter(|d| *d >= solidcraft_engine::cmd::manufacture_output::ONLY_TOUCHES) {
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
/// `quiet`: the check in the background, on half the cores (`OutputJob::run_quietly`).
fn spawn(app: &SolveApp, setup: &str, command: &str, params: &Value, quiet: bool) -> Result<Option<Running>, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use solidcraft_engine::cmd::manufacture_output::begin_output;
        let job = begin_output(&app.session, command, params).map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let what = match (command, quiet) {
            ("cam.post", _) => "Post",
            (_, true) => "The check in the background",
            _ => "Simulate",
        };
        let name = app.session.doc.manufacture.setup(setup).map_or(setup, |s| s.name.as_str());
        let work = Work::new(format!("{what} of setup {name}"));
        let ends = Ends::of(&work);
        let (tx, rx) = mpsc::channel();
        let worker_stop = stop.clone();
        let step = Arc::new(Mutex::new(None));
        let worker_step = step.clone();
        let found = Arc::new(Mutex::new(None));
        let worker_found = found.clone();
        let writing = Arc::new(AtomicBool::new(false));
        let worker_writing = writing.clone();
        let writes_since = Arc::new(OnceLock::new());
        let worker_since = writes_since.clone();
        let hold = Hold::default();
        let worker_hold = hold.clone();
        let name = if command == "cam.post" { "post program" } else { "simulate setup" };
        let worker = std::thread::Builder::new().name(name.into()).spawn(move || {
            let said = |s: OutputStep| {
                if let OutputStep::Found(so_far) = s {
                    if let Ok(mut found) = worker_found.lock() {
                        *found = Some(*so_far);
                    }
                    return;
                }
                if s == OutputStep::Writing {
                    let _ = worker_since.set(web_time::Instant::now());
                    worker_writing.store(true, Ordering::SeqCst);
                }
                if let Ok(mut now) = worker_step.lock() {
                    *now = Some(s);
                }
            };
            let held = || worker_hold.lock().is_ok_and(|h| h.is_some_and(|until| web_time::Instant::now() < until));
            let answer = if quiet { job.run_quietly(&worker_stop, &held, &said) } else { job.run(&worker_stop, &said) };
            // Ended before it answers: the window that takes the answer has nothing to follow.
            drop(ends);
            let _ = tx.send(answer.map_err(|e| e.to_string()));
        });
        if worker.is_ok() {
            let program = program_of(app, params);
            return Ok(Some(Running {
                setup: setup.into(),
                command: command.into(),
                program,
                stop,
                done: rx,
                step,
                found,
                writing,
                writes_since,
                hold,
                work,
            }));
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (app, setup, command, params, quiet);
    Ok(None)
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
    state.blocked = state.asked.take().and_then(|asked| Some((asked, post_where::blocked(answer)?)));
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
    match spawn(app, setup, command, &params, false) {
        Ok(Some(r)) => app.manufacture_actions.running = Some(r),
        Ok(None) => {
            let program = program_of(app, &params);
            let answer = app.run(command, params);
            if command == "cam.post" {
                post_answered(&mut app.manufacture_actions, setup, program.as_ref(), &answer);
            }
            // What a person settles has its own box in place of the answer's line.
            let blocked = command == "cam.post" && app.manufacture_actions.blocked.is_some();
            app.manufacture_actions.last = (!blocked).then(|| outcome_of(setup, command, answer));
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
        let blocked = r.command == "cam.post" && state.blocked.is_some();
        state.last = (!blocked).then(|| outcome_of(&r.setup, &r.command, answer));
    }
}

/// The playback marks for `cam.simulate`'s answer: each issue at its moves, or once with no move
/// when it names none; red for a gouge or a collision with the part or a fixture, else a warning.
pub(crate) fn marks_of(v: &Value) -> Vec<PlayMark> {
    let Some(list) = v.get("issues").and_then(Value::as_array) else {
        return Vec::new();
    };
    // A folded line (the stock check's "may touch" lines, one per operation) marks every move
    // it stands for: its own and `also_at`'s.
    list.iter()
        .flat_map(|i| {
            let kind = i.get("kind").and_then(Value::as_str);
            let may = i.get("may_touch").and_then(Value::as_bool).unwrap_or(false);
            // What is sure to go into the stock and more than rub is as red here as in the list.
            let red = matches!(kind, Some("gouge" | "part_collision" | "fixture" | "drills_into_fixture" | "plunges_into_stock"))
                || (!may && matches!(kind, Some("rapid_into_stock" | "holder_hits_stock" | "shank_hits_stock" | "spindle_hits_stock")));
            let also = i.get("also_at").and_then(Value::as_array).into_iter().flatten();
            let moves = i.get("move_index").into_iter().chain(also).filter_map(|m| usize::try_from(m.as_u64()?).ok());
            let mut places: Vec<Option<usize>> = moves.map(Some).collect();
            if places.is_empty() {
                places.push(None);
            }
            places.into_iter().enumerate().map(move |(k, move_index)| PlayMark {
                operation: text(i, "operation"),
                move_index,
                again: k > 0,
                red,
                text: text(i, "message"),
            })
        })
        .collect()
}

/// The moves the holder, the shank, the machine's spindle or a rapid surely met the stock on in
/// `cam.simulate`'s answer. One that only may touch leaves no mark on the stock.
pub(crate) fn bites_of(v: &Value) -> Bites {
    let mut out = Bites::new();
    for i in v.get("issues").and_then(Value::as_array).into_iter().flatten() {
        let kind = i.get("kind").and_then(Value::as_str).unwrap_or_default();
        let hit = matches!(kind, "rapid_into_stock" | "holder_hits_stock" | "spindle_hits_stock" | "shank_rubs_stock" | "shank_hits_stock");
        if !hit || i.get("may_touch").and_then(Value::as_bool).unwrap_or(false) {
            continue;
        }
        let also = i.get("also_at").and_then(Value::as_array).into_iter().flatten();
        let moves = i.get("move_index").into_iter().chain(also).filter_map(|m| usize::try_from(m.as_u64()?).ok());
        let moves: Vec<usize> = moves.collect();
        let met = out.entry(text(i, "operation")).or_default();
        if kind == "shank_hits_stock" {
            met.driven.extend_from_slice(&moves);
        }
        met.moves.extend(moves);
    }
    out.retain(|_, met| {
        for moves in [&mut met.moves, &mut met.driven] {
            moves.sort_unstable();
            moves.dedup();
        }
        !met.moves.is_empty()
    });
    out
}

/// What the checks found that ran into the stock on `operations` ([`bites_of`]), of each check that
/// still holds: also what one still running has found so far.
pub(crate) fn bites<'a>(app: &SolveApp, operations: impl Iterator<Item = &'a str>) -> Bites {
    let c = &app.manufacture_actions.check;
    let every = app.preferences.cam_check_every_operation;
    let holds = |d: &&Checked| !d.bites.is_empty() && still_holds(d, &d.setup, revision(app, &d.setup), c.now_of(&d.setup), every);
    let found: Vec<&Checked> = c.all_done().filter(holds).collect();
    if found.is_empty() {
        return Bites::new();
    }
    operations.filter_map(|op| found.iter().find_map(|d| d.bites.get_key_value(op)).map(|(op, moves)| (op.clone(), moves.clone()))).collect()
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
        // Yellow, and no problem: its row says it apart ([`OpCheck::Rubs`]).
        if i.get("kind").and_then(Value::as_str) == Some(SHANK_RUBS) {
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

/// The marks that still hold: those of operations whose toolpath is still the one checked, and
/// what was found of the whole setup, no one operation's, until the next check.
pub(crate) fn marks_holding(marks: &[PlayMark], checked: &Toolpaths, now: &Toolpaths) -> Vec<PlayMark> {
    marks.iter().filter(|m| m.operation.is_empty() || same_toolpath(checked, now, &m.operation)).cloned().collect()
}

/// Whether `done` is a check of `setup` as it is now: the same design and the same toolpaths.
///
/// What `cam.simulate` reads besides the toolpaths is all in the design, so the revision since when
/// that is as it is ([`Reads`]) covers it: the machine, the tools and their holders, the stock (a stock body is a design body)
/// and the setup's zero. The library fixtures are read from the library folder: the folder
/// setting, the library file and each model file are in every toolpath's key in a setup with
/// workholding (`fixture_keepout_key`), so a changed or restored model, or another folder, makes
/// the toolpaths again, and new toolpaths are never [`same_toolpaths`] as the ones checked. Verify
/// Vera (#339, #333) asked for each model's content hash, never size and modified time: that key
/// reads size and time, which is owed before the cam PR.
/// `every`: Preferences' "check every operation"; a check that left some out is not current once
/// it is on.
pub(crate) fn is_current(done: &Checked, setup: &str, at: Revision, now: &Toolpaths, every: bool) -> bool {
    !done.so_far && still_holds(done, setup, at, now, every)
}

/// Whether what `done` found, all of it or so far, is of `setup` as it is now.
fn still_holds(done: &Checked, setup: &str, at: Revision, now: &Toolpaths, every: bool) -> bool {
    done.setup == setup && done.revision == at && (done.every || !every) && same_toolpaths(&done.toolpaths, now)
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
        && !check.done.as_ref().is_some_and(|d| is_current(d, setup, at, &check.now, check.every))
        && check.seen.is_some_and(|(s, t)| s == seen && time - t >= CHECK_AFTER)
}

/// The first setup but the shown one whose check is still to be made, with all its toolpaths made:
/// checked beside the shown one, every setup's rows tell how it is and not only those once shown.
fn next_beside(app: &SolveApp, shown: Option<&str>) -> Option<String> {
    let c = &app.manufacture_actions.check;
    let to_check = |id: &str| {
        let now = c.now_of(id);
        has_operations(app, id) && all_have_one(app, id, now) && !c.last_of(id).is_some_and(|d| is_current(d, id, revision(app, id), now, c.every))
    };
    app.session.doc.manufacture.setups.iter().map(|s| s.id.as_str()).find(|id| Some(*id) != shown && to_check(id)).map(String::from)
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
/// one it checked, and its marks go on the playback's timeline. `start`: the toolpaths it started
/// on, whether it checked every operation, and whether its setup isn't the one shown.
fn checked(app: &mut SolveApp, ctx: &egui::Context, setup: &str, at: Revision, start: (&Toolpaths, bool, bool), answer: Result<Value, String>) {
    let (start, every, beside) = start;
    if at != revision(app, setup) {
        // What it reads changed while it ran: its findings are of another design.
        return;
    }
    let (end, _) = all_toolpaths(app, Some(setup));
    let toolpaths = checked_toolpaths(start, &end);
    let ok = answer.is_ok();
    let (marks, problems) = match &answer {
        Ok(v) => {
            let holds = |op: &str| path_of(&toolpaths, op).is_some();
            let marks: Vec<PlayMark> = marks_of(v).into_iter().filter(|m| m.operation.is_empty() || holds(&m.operation)).collect();
            (marks, problems_of(v).into_iter().filter(|(op, _)| holds(op)).collect())
        }
        Err(_) => (Vec::new(), Vec::new()),
    };
    let stick_outs = answer.as_ref().map(crate::manufacture_stick_out::read).unwrap_or_default();
    let bites = answer.as_ref().map(bites_of).unwrap_or_default();
    let left = left_unchecked(&answer);
    let reasons = left.reasons();
    let outcome = outcome_of(setup, "cam.simulate", answer);
    let marked_on = fingerprint(&end);
    let done = Checked {
        setup: setup.into(),
        revision: at,
        toolpaths,
        outcome,
        problems,
        stick_outs,
        bites,
        marks: marks.clone(),
        marked_on,
        left,
        every,
        finished: ok,
        stopped: false,
        so_far: false,
    };
    if beside {
        // The playback keeps the marks of the setup shown.
        app.manufacture_actions.check.put_beside(done);
        return;
    }
    app.manufacture_actions.check.put(done);
    // A check that failed found nothing either way: the playback keeps saying "Not checked".
    if ok {
        crate::manufacture_playback_view::set_marks(app, ctx, setup, marks, reasons);
    }
}

/// What the check running now has found so far goes on the rows, in the list and on the playback's
/// timeline at once; it stays "being checked" until its answer takes this one's place.
fn checked_so_far(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(started) = app.manufacture_actions.check.running.as_ref() else { return };
    let Some(found) = started.run.found.lock().ok().and_then(|mut f| f.take()) else { return };
    let (setup, at, start) = (started.run.setup.clone(), started.revision, started.toolpaths.clone());
    let (every, beside) = (started.every, started.beside);
    if at != revision(app, &setup) {
        return;
    }
    checked(app, ctx, &setup, at, (&start, every, beside), Ok(found));
    let left = LeftUnchecked { all: Some(tr!("ui.cam.check_running").to_string()), ..LeftUnchecked::default() };
    left_so_far(app, ctx, &setup, left, true);
}

/// Says why what the last check of `setup` found is not all there is to find: in the tree and on the
/// playback. `so_far`: its check is still running.
fn left_so_far(app: &mut SolveApp, ctx: &egui::Context, setup: &str, left: LeftUnchecked, so_far: bool) {
    let c = &mut app.manufacture_actions.check;
    if let Some(d) = c.others.iter_mut().find(|d| d.setup == setup) {
        (d.left, d.finished, d.stopped, d.so_far) = (left, false, !so_far, so_far);
        return;
    }
    let Some(d) = c.done.as_mut() else { return };
    let (marks, reasons) = (d.marks.clone(), left.reasons());
    (d.left, d.finished, d.stopped, d.so_far) = (left, false, !so_far, so_far);
    crate::manufacture_playback_view::set_marks(app, ctx, setup, marks, reasons);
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
    match spawn(app, setup, "cam.simulate", &params, true) {
        Ok(Some(run)) => {
            let c = &mut app.manufacture_actions.check;
            (c.on, c.last_one) = (None, None);
            c.running = Some(Started { run, revision: at, toolpaths, every, beside: false });
        }
        Ok(None) => {
            let answer = app.run("cam.simulate", params);
            checked(app, ctx, setup, at, (&toolpaths, every, false), answer);
        }
        Err(e) => checked(app, ctx, setup, at, (&toolpaths, every, false), Err(e)),
    }
}

/// The background check, once a frame: takes up a finished one, stops one whose design or setup
/// is no longer the one shown, takes back the marks of an operation whose toolpath changed, and
/// starts a check after a quiet moment.
pub(crate) fn check_tick(app: &mut SolveApp, ctx: &egui::Context, setup: Option<&str>, has_operations: bool) {
    app.manufacture_actions.check.reads.look(&app.session);
    let at = setup.map_or_else(|| app.manufacture_actions.check.reads.whole(&app.session), |id| revision(app, id));
    let time = ctx.input(|i| i.time);
    let (now, rest) = all_toolpaths(app, setup);
    let all_made = setup.is_some_and(|id| all_have_one(app, id, &now));
    let program = app.session.doc.manufacture.clone();
    let every = app.preferences.cam_check_every_operation;
    let making = crate::manufacture_making::making_any(app);
    // A post running, or the playback being read: a person waits for it, with all of the computer.
    let waited_for = app.manufacture_actions.running.is_some() || !crate::manufacture_playback_view::check_may_start(ctx);
    let pressed = ctx.input(|i| i.pointer.any_down() || i.events.iter().any(|e| matches!(e, egui::Event::Key { .. } | egui::Event::Text(_))));
    let view = app.cam;
    let c = &mut app.manufacture_actions.check;
    if pressed || c.used.is_none_or(|(was, _)| was != view) {
        c.used = Some((view, time));
        if !c.asked
            && !waited_for
            && let Some(started) = &c.running
            && let Ok(mut hold) = started.run.hold.lock()
        {
            *hold = Some(web_time::Instant::now() + std::time::Duration::from_secs_f64(HOLD_S));
        }
    }
    c.every = every;
    let seen = (at, fingerprint(&now));
    if c.seen.map(|(s, _)| s) != Some(seen) {
        c.seen = Some((seen, time));
    }
    (c.now, c.rest) = (now, rest);
    c.all_made = all_made;
    if let Some(id) = setup {
        c.show(id);
    }
    // A setup that is gone, and the moves of a check that no longer holds, are let go; how many
    // problems it found stays, for the rows ([`problems_before`]).
    c.others.retain(|d| program.setup(&d.setup).is_some());
    for d in &mut c.others {
        if d.revision != c.reads.of(&app.session, &d.setup) {
            (d.toolpaths, d.marks) = (Vec::new(), Vec::new());
        }
    }
    let shown_is_done = c.shown_is_done(setup, has_operations, at);
    let mut finished = None;
    let finishes_one = c.finishes_one(setup, time);
    if let Some(started) = c.running.as_mut() {
        started.beside &= Some(started.run.setup.as_str()) != setup;
        let r = &started.run;
        // Another setup's gives way to the shown one's, once done with the toolpath it was on when
        // that one was picked.
        let gone = if started.beside {
            waited_for || !(shown_is_done || finishes_one) || started.revision != c.reads.of(&app.session, &r.setup)
        } else {
            started.revision != at || Some(r.setup.as_str()) != setup
        };
        match r.done.try_recv() {
            Ok(answer) => finished = Some(answer),
            Err(mpsc::TryRecvError::Disconnected) => finished = Some(Err(tr!("manufacture.output.lost").to_string())),
            // Dropping it stops its worker. A toolpath being made has the computer to itself: on a
            // small PC the check of the one before it made it take three times as long (ShopPC-01,
            // 2026-12-23). The check starts again once it is made.
            Err(mpsc::TryRecvError::Empty) if gone || (every && !started.every) || (!c.asked && (c.off || making)) => {
                c.running = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }
    if let Some(answer) = finished
        && let Some(started) = app.manufacture_actions.check.running.take()
    {
        checked(app, ctx, &started.run.setup, started.revision, (&started.toolpaths, started.every, started.beside), answer);
    }
    checked_so_far(app, ctx);
    // A toolpath made again with no edit to the design (a library on the shared drive changed):
    // that operation's marks are taken off the timeline until the next check.
    let c = &mut app.manufacture_actions.check;
    let shown = fingerprint(&c.now);
    let mut remark = None;
    if let Some(d) = c.done.as_mut()
        && Some(d.setup.as_str()) == setup
        && d.revision == at
        && d.marked_on != shown
    {
        d.marked_on = shown;
        let mut left = d.left.reasons();
        if !same_toolpaths(&d.toolpaths, &c.now) && left.is_empty() {
            left.push(tr!("ui.cam.check_not_yet").to_string());
        }
        remark = Some((d.setup.clone(), marks_holding(&d.marks, &d.toolpaths, &c.now), left));
    }
    if let Some((id, marks, left)) = remark {
        crate::manufacture_playback_view::set_marks(app, ctx, &id, marks, left);
    }
    // The check Simulate asked for: once the playback is read, unless the setup is no longer
    // the one shown.
    if let Some(id) = app.manufacture_actions.check_after.clone()
        && crate::manufacture_playback_view::check_may_start(ctx)
    {
        app.manufacture_actions.check_after = None;
        if Some(id.as_str()) == setup && app.manufacture_actions.check.running.as_ref().is_none_or(|r| r.beside) {
            check_now(app, ctx, &id);
            return;
        }
    }
    let c = &mut app.manufacture_actions.check;
    let due = setup.is_some() && !making && should_start(c, setup, has_operations, at, time);
    // In the browser a check holds up the window, so there only the shown setup's is made.
    let free = !cfg!(target_arch = "wasm32") && !c.off && !making && !waited_for && c.running.is_none() && shown_is_done;
    let still = [c.seen.map(|(_, t)| t), c.used.map(|(_, t)| t)].iter().flatten().all(|t| time - t >= CHECK_AFTER);
    let beside = if free { next_beside(app, setup) } else { None };
    let c = &mut app.manufacture_actions.check;
    if !due && beside.is_none() {
        c.waits = None;
    } else if c.waits.is_none_or(|t| time - t >= MEMORY_LOOK_S) {
        // A test doesn't hang on how much memory the computer it runs on has left.
        let low = !cfg!(test) && solidcraft_engine::cmd::manufacture_memory::low();
        c.waits = low.then_some(time);
    }
    if c.waits.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(MEMORY_LOOK_S));
        return;
    }
    let c = &app.manufacture_actions.check;
    if let Some(id) = setup
        && due
        // Not while the playback is still being read: run together, the check took every core
        // and the playback sat on "Getting ready" for minutes (Bill's test on the big plate, 2026-12-10).
        && crate::manufacture_playback_view::check_may_start(ctx)
    {
        log::info!("the check in the background started by itself: the design and its toolpaths have been still for {CHECK_AFTER} s");
        check_now(app, ctx, id);
        app.manufacture_actions.check.asked = false;
    } else if let Some(id) = beside {
        if still {
            log::info!("the check in the background goes on with a setup that isn't the one shown");
            check_now(app, ctx, &id);
            let c = &mut app.manufacture_actions.check;
            c.asked = false;
            if let Some(started) = c.running.as_mut() {
                started.beside = true;
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(CHECK_AFTER));
    } else if c.running.as_ref().is_some_and(|r| r.beside) {
        // Its rows have no line that asks for this, as the shown one's has.
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    } else if !c.off && c.all_made && c.running.is_none() && has_operations {
        // Asked again once the quiet moment is over, so the check starts without a mouse move.
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(CHECK_AFTER));
    }
}

/// Stop pressed on the background check: it ends, and starts again only after the next change. What
/// it had found by then stays.
pub(crate) fn check_stopped(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(started) = app.manufacture_actions.check.running.take() else { return };
    started.run.work.asked("Stop pressed");
    let (setup, every) = (started.run.setup.clone(), started.every);
    let at = revision(app, &setup);
    let c = &mut app.manufacture_actions.check;
    // With "Check in the background" off, a change starts no check.
    let text = if c.off { tr!("manufacture.output.check_stopped_for_good") } else { tr!("manufacture.output.check_stopped") };
    let outcome = Outcome { tone: Tone::Warning, ..failed(&setup, text.to_string()) };
    let toolpaths = c.now.clone();
    let marked_on = fingerprint(&toolpaths);
    let left = LeftUnchecked { all: Some(outcome.text.clone()), ..LeftUnchecked::default() };
    if let Some(d) = c.done.as_mut().filter(|d| d.so_far && still_holds(d, &setup, at, &toolpaths, every)) {
        d.outcome.text = outcome.text;
        left_so_far(app, ctx, &setup, left, false);
        return;
    }
    c.put(Checked {
        setup,
        revision: at,
        toolpaths,
        outcome,
        problems: Vec::new(),
        stick_outs: Vec::new(),
        bites: Bites::new(),
        marks: Vec::new(),
        marked_on,
        left,
        every,
        finished: false,
        stopped: true,
        so_far: false,
    });
}

/// The check of `setup` run here and now, its answer taken in as the background's is.
#[cfg(test)]
pub(crate) fn check_here(app: &mut SolveApp, ctx: &egui::Context, setup: &str) {
    app.run("cam.operation.generate", json!({ "setup": setup })).expect("the toolpaths are made");
    let (now, rest) = all_toolpaths(app, Some(setup));
    (app.manufacture_actions.check.now, app.manufacture_actions.check.rest) = (now.clone(), rest);
    let answer = app.run("cam.simulate", json!({ "setup": setup }));
    let at = revision(app, setup);
    checked(app, ctx, setup, at, (&now, false, false), answer);
}

/// Where the background check stands on one operation, for its mark in the tree (George,
/// 2026-12-08: the check runs in the background all the time, with a status mark per operation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OpCheck {
    /// Not checked as it is now (changed since, its setup not shown since, or the check is off).
    NotChecked,
    /// Checked as it is now, but not wholly: why.
    Unchecked(String),
    /// Being checked now.
    Checking,
    /// Checked as it is now: nothing found.
    Clear,
    /// Checked as it is now: nothing found but the shank rubbing stock on a feed move.
    Rubs,
    /// Checked as it is now: this many problems.
    Problems(usize),
}

/// The background check's mark for `operation`: what the last check found in it while the design
/// and its toolpath are still the ones checked, else whether the check running now covers it.
pub(crate) fn operation_check(app: &SolveApp, operation: &str) -> OpCheck {
    let c = &app.manufacture_actions.check;
    let holds = |d: &&Checked| (d.every || !c.every) && c.holds_for(d, operation) && d.revision == revision(app, &d.setup);
    if let Some(d) = c.all_done().find(holds) {
        let n = d.problems.iter().find(|(o, _)| o == operation).map_or(0, |(_, n)| *n);
        if n > 0 {
            return OpCheck::Problems(n);
        }
        if d.so_far {
            return if c.running.is_some() { OpCheck::Checking } else { OpCheck::NotChecked };
        }
        // Green means checked, not just nothing found (Verify Vera on #575): a check that was
        // stopped or could not run, or that left this operation (or something of no one
        // operation's) unchecked, clears nothing.
        if let Some(why) = &d.left.all {
            return OpCheck::Unchecked(why.clone());
        }
        let why: Vec<&str> = d.left.operations.iter().filter(|(o, _)| o == operation).map(|(_, w)| w.as_str()).collect();
        if !why.is_empty() {
            return OpCheck::Unchecked(why.join("; "));
        }
        let own = format!("{operation} {SHANK_RUBS} ");
        return if d.outcome.hits.iter().any(|h| h.rub && h.sort.starts_with(&own)) { OpCheck::Rubs } else { OpCheck::Clear };
    }
    if check_covers(app, operation) { OpCheck::Checking } else { OpCheck::NotChecked }
}

/// Whether a person waits for a post or a check of their own; the background check nobody waits for.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn person_waits(app: &SolveApp) -> bool {
    app.manufacture_actions.running.is_some()
}

/// Whether the check running now covers `operation` as it is now, whatever it has found so far.
fn check_covers(app: &SolveApp, operation: &str) -> bool {
    let c = &app.manufacture_actions.check;
    c.running.as_ref().is_some_and(|r| {
        r.revision == revision(app, &r.run.setup)
            && c.path_now(operation).is_some_and(|p| path_of(&r.toolpaths, operation).is_none_or(|q| Arc::ptr_eq(p, q)))
    })
}

/// How many problems the last background check found in `operation`, while the design and that
/// operation's toolpath are still the ones it checked.
pub(crate) fn operation_problems(app: &SolveApp, operation: &str) -> usize {
    let c = &app.manufacture_actions.check;
    c.all_done()
        .find(|d| c.holds_for(d, operation) && d.revision == revision(app, &d.setup))
        .and_then(|d| d.problems.iter().find(|(o, _)| o == operation))
        .map_or(0, |(_, n)| *n)
}

/// What the last background check says of `operation`'s stick-out, while the design and that
/// operation's toolpath are still the ones it checked. Nothing while it still runs: the fixtures are
/// looked at last.
pub(crate) fn stick_out<'a>(app: &'a SolveApp, operation: &str) -> Option<&'a crate::manufacture_stick_out::StickOut> {
    let c = &app.manufacture_actions.check;
    let done = c.all_done().find(|d| d.finished && !d.so_far && c.holds_for(d, operation) && d.revision == revision(app, &d.setup))?;
    done.stick_outs.iter().find(|s| s.operation == operation)
}

/// Whether [`stick_out`] has yet to tell of `operation`: its toolpath is being made or checked now.
pub(crate) fn stick_out_coming(app: &SolveApp, operation: &str) -> bool {
    crate::manufacture_making::making(app, operation) || check_covers(app, operation)
}

/// How many problems the check before the last change found in `operation`, until a check tells how
/// it is now: its line keeps its place, faded, so the rows under it don't jump up and back down on
/// every Save. Never the count of now ([`operation_problems`]); 0 with the check off, as no new
/// answer is coming.
pub(crate) fn problems_before(app: &SolveApp, operation: &str) -> usize {
    if !matches!(operation_check(app, operation), OpCheck::Checking | OpCheck::NotChecked) {
        return 0;
    }
    let c = &app.manufacture_actions.check;
    c.all_done()
        .filter(|d| !c.off && d.revision.0 == app.session.uid)
        .find_map(|d| d.problems.iter().find(|(o, _)| o == operation))
        .map_or(0, |(_, n)| *n)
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
    post_program_as(app, program, only_now, None);
}

/// [`post_program`] into `machine`'s folder as asked there; `None`: where its own ticks say.
pub(crate) fn post_program_as(app: &mut SolveApp, program: &str, only_now: Option<&'static str>, machine: Option<post_where::ToMachine>) {
    let Some(p) = crate::manufacture_nc_program::find(app, program).filter(|p| can_post(app, &p.setup)).cloned() else { return };
    if has_sheet_folder(app) || p.folder.is_some() {
        let its_own = || {
            let (id, name) = post_where::machine_of(app, &p.setup, p.machine.as_deref())?;
            let to = post_where::to_machine(app, &p, post_where::choice_of(app, &p, only_now));
            Some(post_where::ToMachine { machine: name, folder: post_where::folder_of(app, &id).filter(|_| to)?, ..Default::default() })
        };
        let machine = machine.or_else(its_own);
        post_to(app, &p, None, only_now, machine);
        return;
    }
    // A try is named by what is in its folder, so that is what it asks for.
    if p.try_as.is_some() {
        let known = post_where::folder_known(app, &p);
        let into = move |app: &mut SolveApp, folder: &str| match app.run("cam.program.update", json!({ "program": p.id, "folder": folder })) {
            Ok(_) => post_program_as(app, &p.id, only_now, machine),
            Err(e) => app.set_status(e, true),
        };
        match known {
            Some(folder) => into(app, &folder.to_string_lossy()),
            None => app.pick_folder("", move |app, path| {
                if let Some(folder) = path {
                    into(app, &folder);
                }
            }),
        }
        return;
    }
    let ext = ext_of(app, &p);
    if let Some(path) = same_file(&p, ext, app.session.path.as_deref()) {
        post_to(app, &p, Some((path, true)), None, None);
        return;
    }
    let name = post_where::save_as(app, &p, ext);
    app.pick_save(&name, &[ext, "txt"], move |app, path| {
        let Some(path) = path else { return };
        match post_where::posted_there(app, &p, &path) {
            Some(why) => {
                let state = &mut app.manufacture_actions;
                (state.last, state.last_in, state.blocked) = (None, app.session.uid, Some(why));
            }
            None => post_to(app, &p, Some((path, false)), None, None),
        }
    });
}

/// Posts `program` over the file `path`, which a person said may be written over: the program there
/// goes to the archive first.
pub(crate) fn post_over(app: &mut SolveApp, program: &str, path: String) {
    let Some(p) = crate::manufacture_nc_program::find(app, program).filter(|p| can_post(app, &p.setup)).cloned() else { return };
    post_to(app, &p, Some((path, true)), None, None);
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

/// Runs `cam.post`: it always writes the program (unless stopped) and lists what the checks
/// found in red.
///
/// It never waits on the part and stock checks (George, 2026-12-22: "why cant i post without
/// checking the stock"): what the background check found on these same toolpaths goes on the
/// program's sheet, and with no such check the post says in red that they were not checked. `path`:
/// the file, and whether the program there goes to the archive first (nobody was asked about it).
/// `machine`: the machine's folder it goes to, beside the part's when that is ticked too.
fn post_to(
    app: &mut SolveApp,
    program: &NcProgram,
    path: Option<(String, bool)>,
    only_now: Option<&'static str>,
    machine: Option<post_where::ToMachine>,
) {
    let mut params = output_params(app, &program.setup);
    (params["program"], params["skip_checks"]) = (json!(program.id), json!(true));
    if let Some([found, rubs]) = found_for_post(app, &program.setup) {
        (params["found"], params["rubs"]) = (json!(found), json!(rubs));
    }
    if let Some((path, keep_earlier)) = &path {
        (params["path"], params["keep_earlier"]) = (json!(path), json!(keep_earlier));
    } else {
        let choice = post_where::choice_of(app, program, only_now);
        crate::manufacture_post_as::add_to(app, &program.id, only_now, &mut params);
        if let Some(to) = &machine {
            (params["machine_folder"], params["replace"]) = (json!(to.folder), json!(to.replace));
            params["part_too"] = json!(program.goes_to(post_where::is_final(choice)).part());
            if let Some(number) = to.number {
                params["try_number"] = json!(number);
            }
        }
    }
    let asked = machine.map(|to| post_where::Asked { setup: program.setup.clone(), program: program.id.clone(), only_now, to });
    (app.manufacture_actions.posted, app.manufacture_actions.blocked, app.manufacture_actions.asked) = (None, None, asked);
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
    app.manufacture_actions.names.forget();
    for p in kept {
        if crate::manufacture_nc_program::find(app, &p.program).is_none() {
            continue;
        }
        match app.run(
            "cam.program.posted",
            json!({ "setup": p.setup, "program": p.program, "posted": p.posted, "toolpaths": p.toolpaths, "archived": p.archived }),
        ) {
            Ok(_) => app.manufacture_actions.posted = Some(p.program),
            Err(e) => log::warn!("what was posted is not kept with its program: {e}"),
        }
    }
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

/// The red lines the background check found on `setup` as it is now, and its yellow ones of the shank,
/// or `None` when no check that ran to its end holds for its current design and toolpaths (one stopped or failed says nothing).
pub(crate) fn found_for_post(app: &SolveApp, setup: &str) -> Option<[Vec<String>; 2]> {
    let at = revision(app, setup);
    let c = &app.manufacture_actions.check;
    let every = app.preferences.cam_check_every_operation;
    c.last_of(setup)
        .filter(|d| d.finished && is_current(d, setup, at, c.now_of(setup), every))
        .map(|d| [d.outcome.alerts.clone(), d.outcome.rubs.clone()])
}

/// Keeps what the background check found on a setup with each of its programs that was posted before
/// a check had looked, so its row counts the red lines as if Post had waited. One changed since its
/// post is left as it is: the check was of other toolpaths than the file has. With a check that left
/// something out the program still says it was not checked, beside what was found. Done once for a
/// post and each of the two, so that Undo can take it back. It waits while something can be redone:
/// nobody asked for this change, and it would take their Redo away.
fn keep_found(app: &mut SolveApp) {
    if !app.session.redo.is_empty() {
        return;
    }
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
    let whole = app.manufacture_actions.check.last_of(setup).is_some_and(|d| d.left.reasons().is_empty());
    let done = &app.manufacture_actions.found_kept;
    let is_waiting = |p: &NcProgram, l: &LastPost| l.unchecked && !done.iter().any(|(id, at, all)| *id == p.id && *at == l.at && *all == whole);
    let waiting = |p: &&NcProgram| p.setup == setup && p.last_post.as_ref().is_some_and(|l| is_waiting(p, l));
    if !app.session.doc.manufacture.nc_programs.iter().any(|p| waiting(&p)) {
        return;
    }
    let Some([found, _]) = found_for_post(app, setup) else { return };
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
    // A machine's folder that hangs is not heard from: said, or the post looks stuck, Stop pressed or not.
    if r.writes_long() {
        return tr!("ui.cam.nc.still_writing").to_string();
    }
    if r.stopping() {
        return match step {
            Some(OutputStep::Part { operation, .. }) => tr!("manufacture.output.stopping_after", operation = &operation).to_string(),
            _ => tr!("manufacture.output.stopping").to_string(),
        };
    }
    let doing = if r.command == "cam.post" { tr!("manufacture.output.posting") } else { tr!("manufacture.output.simulating") };
    match step {
        Some(OutputStep::Found(_) | OutputStep::Writing) | None => doing.to_string(),
        Some(s) => format!("{doing} {}", step_words(&s)),
    }
}

/// Where the frame time a run was first shown at is kept.
fn since_id() -> egui::Id {
    egui::Id::unique("sc_cam_output_since")
}

/// Draws the two buttons for `setup`; [`show`] draws the lines that go with them. Simulate plays
/// only `one`, the toolpath picked when it is a single one. With no setup
/// picked (several setups, none chosen) the buttons are greyed and say to pick one. Post posts the
/// setup's saved program again: the `picked` one when it is the setup's, else the first that has
/// something to post; with toolpaths made since, it asks which in a menu. Given back is the form Post opens in place of that, and what it says
/// ([`first_asked`](crate::manufacture_nc_program::first_asked)).
pub(crate) fn buttons(
    app: &mut SolveApp,
    ui: &mut egui::Ui,
    setup: Option<&str>,
    one: Option<&str>,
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
        // While a simulation is open the same button is the way out of it (George, 2026-12-24),
        // whatever is picked by then. It is as wide either way, so Post beside it stays put.
        let (simulate_words, exit_words) = (tr!("manufacture.output.simulate"), tr!("ui.cam.playback_exit"));
        let wide = |words: &str, icon: &str| ui_kit::icon_label_width(ui, words, Some(icon), false);
        let width = wide(simulate_words, "cam_simulate").max(wide(exit_words, "close"));
        if crate::manufacture_playback_view::active(ui.ctx()) {
            let exit = ui_kit::icon_label_button_at_least(ui, exit_words, "close", true, width).backing_on_hover_text(tr!("help.cam.playback_close"));
            crate::scenario::publish_target("cam:simulate-exit", exit.rect);
            if exit.clicked() {
                crate::manufacture_playback_view::exit(ui.ctx());
            }
        } else {
            let mut simulate_button = ui_kit::icon_label_button_at_least(ui, simulate_words, "cam_simulate", has_operations, width)
                .backing_on_hover_text(tr!("manufacture.output.simulate_hover").to_string());
            crate::scenario::publish_target("cam:simulate", simulate_button.rect);
            if let Some(why) = &pick_first {
                simulate_button = simulate_button.on_disabled_hover_text(why.to_string());
            }
            if let Some(id) = setup
                && simulate_button.clicked()
            {
                simulate_from(app, ui.ctx(), id, one);
            }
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
        let id = setup?;
        let press = post_rest::press(app, id);
        let listed = press == post_rest::Press::Asks && (post_button.clicked() || ui_kit::Menu::response_is_open(&post_button));
        let items = if listed { post_rest::menu(app, ui.ctx(), id, picked) } else { Vec::new() };
        match ui_kit::Menu::button_items(&post_button, &items).map(|item| item.id).as_deref() {
            Some("cam:post_rest") => return post_rest::post(app, id, &post_rest::Part::Rest),
            Some("cam:post_whole") => return post_rest::post(app, id, &post_rest::Part::Whole),
            Some("cam:post_again") => {
                post_program(app, picked?, None);
                return None;
            }
            _ => {}
        }
        if !post_button.clicked() || press == post_rest::Press::Asks {
            return None;
        }
        if press == post_rest::Press::Whole && picked.is_none() {
            return post_rest::post(app, id, &post_rest::Part::Whole);
        }
        let program = crate::manufacture_nc_program::to_post(app, id, picked);
        let asked = crate::manufacture_nc_program::first_asked(app, id, program.as_deref(), picked, None);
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
        // How long it has run, counted from the first frame that showed it (Simulate: from the
        // press).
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
    // A check waiting for its playback keeps the time Simulate was pressed.
    if app.manufacture_actions.check_after.is_none() {
        ui.data_mut(|d| d.remove::<f64>(since_id()));
    }
    let Some(setup) = setup else {
        ui_kit::status_line(ui, tr!("manufacture.output.pick_setup"), ui_kit::StatusTone::Dim);
        return;
    };
    if !has_operations {
        ui_kit::status_line(ui, tr!("manufacture.output.nothing_to_cut"), ui_kit::StatusTone::Dim);
        return;
    }
    if crate::manufacture_making::simulate_waits(app, setup) {
        ui_kit::status_line(ui, tr!("ui.cam.playback_waiting_generate"), ui_kit::StatusTone::Dim);
    }
    if let Some((_, op)) = app.manufacture_actions.simulate_off.as_ref().filter(|(id, _)| id == setup)
        && crate::manufacture_making::stopped(app, op)
    {
        let name = crate::manufacture_generate::names(app, std::slice::from_ref(op));
        ui_kit::status_line(ui, &tr!("ui.cam.simulate_off", operation = &name), ui_kit::StatusTone::Warning);
    }
    crate::manufacture_post_as::show(app, ui, setup);
    post_where::show_blocked(app, ui, setup);
    // One line for each answer and one for all the problems: the list itself is in a pop-up. A
    // long one here ran off the panel and hid everything under it (George, 2026-12-22 and 23).
    check_lines(app, ui, setup);
    let last = last_of(app, setup);
    // The saved program shown: the picked one, else the one just posted. Its row says when it was
    // posted and under what name, so a line with its path is not needed too.
    let posted = app.manufacture_actions.posted.as_deref().filter(|_| last.is_some());
    if let Some(id) = picked.or(posted) {
        crate::manufacture_nc_program::detail(app, ui, id, posted == Some(id) && last.is_some_and(|l| l.time.is_some()));
    }
    if let Some(last) = last {
        if posted.is_none() {
            answer_line(ui, last);
        }
        // The posted program's times and the job it is filed for fold to a line.
        let summary = last.time.as_ref().map(|t| clock(t.total)).unwrap_or_default();
        if last.time.is_some() && crate::manufacture_rows::fold(ui, "cam_post_times", None, tr!("ui.cam.post_times"), &summary, false) {
            if let Some(job) = app.session.cam_job.title() {
                ui_kit::status_line(ui, &tr!("manufacture.output.files_for", job = &job), ui_kit::StatusTone::Dim);
            }
            if let Some(time) = &last.time {
                time_lines(app, ui, setup, time);
            }
        }
    }
    found_line(app, ui, setup);
}

/// The line that counts what the check and the last post found in `setup`; a press lists it.
pub(crate) fn found_line(app: &SolveApp, ui: &mut egui::Ui, setup: &str) {
    let found = found_counts(app, setup);
    crate::manufacture_warnings::summary_line(app, ui, crate::manufacture_warnings::Of::Output(setup.to_string()), found);
}

/// Simulate pressed on `setup`: the playback opens, and the check starts now when this design
/// has not been checked and none is running (the switch off, or pressed before the quiet moment).
/// With `operation` (that one is picked, or its right-click menu) only it is played; the check
/// covers the whole setup, as the operations before it shape its stock.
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
    // Opened through `start`: it plays as soon as it is read.
    crate::manufacture_playback_view::start(ctx, setup, operation);
    let at = revision(app, setup);
    let c = &app.manufacture_actions.check;
    let every = app.preferences.cam_check_every_operation;
    // One that was stopped or failed is not done: it starts again.
    let checked = c.last_of(setup).is_some_and(|d| d.finished && is_current(d, setup, at, c.now_of(setup), every));
    let running = c.running.as_ref().is_some_and(|r| r.run.setup == setup && r.revision == at);
    if !checked && !running {
        // Started by `check_tick` once the playback is read, even with the switch off.
        app.manufacture_actions.check_after = Some(setup.to_string());
        // The check's clock counts from the press, not from when the check starts behind the
        // playback (Sid, 2026-12-10).
        let now = ctx.input(|i| i.time);
        ctx.data_mut(|d| d.insert_temp(since_id(), now));
    }
}

/// What the last press of either button gave for `setup` of the shown design.
fn last_of<'a>(app: &'a SolveApp, setup: &str) -> Option<&'a Outcome> {
    let state = &app.manufacture_actions;
    state.last.as_ref().filter(|o| state.last_in == app.session.uid && o.setup == setup)
}

/// The background check's lines for `setup` (its switch is under the panel's view button): running (with Stop), what it found,
/// or that it waits for the next quiet moment.
fn check_lines(app: &mut SolveApp, ui: &mut egui::Ui, setup: &str) {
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

/// A posted program's time: one total, what it does not count, and each operation's behind a fold.
fn time_lines(app: &SolveApp, ui: &mut egui::Ui, setup: &str, time: &PostedTime) {
    ui_kit::status_line(ui, &tr!("manufacture.output.at_least", time = &clock(time.total)), ui_kit::StatusTone::Dim);
    if !time.leaves_out.is_empty() {
        ui_kit::status_line(ui, &tr!("manufacture.output.time_leaves_out", list = &time.leaves_out.join(", ")), ui_kit::StatusTone::Dim);
    }
    if time.operations.is_empty() {
        return;
    }
    let found = app.session.doc.manufacture.setup(setup);
    ui_kit::section(ui, "cam_output_times", tr!("manufacture.output.time_by_operation"), false, |ui| {
        for (id, parts) in &time.operations {
            // An operation deleted since the post keeps its line.
            let name = found
                .and_then(|s| s.operations.iter().find(|o| o.id == *id))
                .map_or_else(|| tr!("manufacture.output.deleted_operation").to_string(), |o| o.name.clone());
            ui_kit::status_line(ui, &operation_time_line(&name, parts), ui_kit::StatusTone::Dim);
        }
    });
}

/// What the background check found in `setup`, while it holds for the design and toolpaths as
/// they are now.
fn checked_now<'a>(app: &'a SolveApp, setup: &str) -> Option<&'a Outcome> {
    let c = &app.manufacture_actions.check;
    if c.running.as_ref().is_some_and(|r| r.run.setup == setup) {
        return None;
    }
    c.last_of(setup)
        .filter(|d| is_current(d, setup, revision(app, setup), c.now_of(setup), app.preferences.cam_check_every_operation))
        .map(|d| &d.outcome)
}

/// An answer in one line: the cycle time, the program written, or why it failed.
fn answer_line(ui: &mut egui::Ui, answer: &Outcome) {
    ui_kit::status_line(ui, &answer.text, answer_tone(answer));
}

/// The color of an answer's line: dim when it went well or the list under it says what is wrong.
fn answer_tone(answer: &Outcome) -> ui_kit::StatusTone {
    let red = !answer.alerts.is_empty() || !answer.hits.is_empty() || !answer.rubs.is_empty();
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
    /// The yellow lines of a shank rubbing stock, each with its worst rub.
    rubs: Vec<(&'a str, Option<&'a Hit>)>,
    /// The other hits.
    hits: Vec<&'a Hit>,
    notes: &'a [String],
    details: &'a [String],
}

impl<'a> Found<'a> {
    /// What `o` found, less the red lines and hits `shown` already says.
    fn new(o: &'a Outcome, shown: Option<&Outcome>) -> Self {
        let mut hits: Vec<&Hit> = o.hits.iter().filter(|h| shown.is_none_or(|s| !s.hits.contains(h))).collect();
        let mut with_worst = |lines: &'a [String], said: &[String]| -> Vec<(&'a str, Option<&'a Hit>)> {
            let new = lines.iter().filter(|l| !said.contains(l));
            new.map(|line| {
                let worst = hits.iter().position(|h| !h.what.is_empty() && line.starts_with(h.what.as_str())).map(|i| hits.remove(i));
                (line.as_str(), worst)
            })
            .collect()
        };
        let alerts = with_worst(&o.alerts, shown.map_or(&[], |s| &s.alerts));
        let rubs = with_worst(&o.rubs, shown.map_or(&[], |s| &s.rubs));
        Self { alerts, rubs, hits, notes: &o.notes, details: &o.details }
    }

    fn counts(&self) -> crate::manufacture_warnings::Counts {
        let rubs = self.rubs.len() + self.hits.iter().filter(|h| h.rub).count();
        let red = self.alerts.len() + self.hits.iter().filter(|h| !h.rub).count();
        crate::manufacture_warnings::Counts { red, other: rubs + self.notes.len(), quiet: self.details.len() }
    }

    fn lines(&self, unit: &str) -> Vec<crate::manufacture_warnings::Line> {
        use crate::manufacture_warnings::Line;
        // The other hits a red line counts go under it, not on a second line that says the same.
        let sort = |h: &Hit| h.sort.clone();
        let line = |(a, h): &(&str, Option<&Hit>), red: bool| {
            let line = Line::of_toolpath((*a).to_string(), h.and_then(|h| h.depth), h.and_then(|h| h.design_at));
            Line { red, ..line }.leading(h.map(sort).unwrap_or_default())
        };
        let alerts = self.alerts.iter().map(|a| line(a, true)).chain(self.rubs.iter().map(|r| line(r, false)));
        let hits = self.hits.iter().map(|h| Line { red: !h.rub, ..Line::of_toolpath(hit_line(h, unit), h.depth, h.design_at) }.under(sort(h)));
        let details = self.details.iter().map(|n| Line { quiet: true, ..Line::words(n, false) });
        alerts.chain(hits).chain(self.notes.iter().map(|n| Line::words(n, false))).chain(details).collect()
    }
}

/// Everything the background check and the last Post found in `setup`, each thing once: a post
/// that carried the check's lines says them once. A check still running gives what it has so far.
fn found<'a>(app: &'a SolveApp, setup: &str) -> [Found<'a>; 2] {
    let c = &app.manufacture_actions.check;
    let every = app.preferences.cam_check_every_operation;
    let so_far = || c.last_of(setup).filter(|d| d.so_far && still_holds(d, setup, revision(app, setup), c.now_of(setup), every)).map(|d| &d.outcome);
    let checked = checked_now(app, setup).or_else(so_far);
    let last = last_of(app, setup);
    [checked.map(|o| Found::new(o, None)), last.map(|o| Found::new(o, checked))].map(Option::unwrap_or_default)
}

/// The lines of the list of `setup`.
pub(crate) fn found_lines(app: &SolveApp, setup: &str) -> Vec<crate::manufacture_warnings::Line> {
    let unit = crate::length_input::unit(&app.session.doc);
    found(app, setup).iter().flat_map(|f| f.lines(unit)).collect()
}

/// What the check now holding for `setup` says of its toolpaths that they say themselves.
pub(crate) fn said_themselves<'a>(app: &'a SolveApp, setup: &str) -> &'a [String] {
    let c = &app.manufacture_actions.check;
    if checked_now(app, setup).is_none() {
        return &[];
    }
    c.last_of(setup).map_or(&[], |d| d.left.own.as_slice())
}

/// How many lines [`found_lines`] gives.
fn found_counts(app: &SolveApp, setup: &str) -> crate::manufacture_warnings::Counts {
    let [a, b] = found(app, setup).map(|f| f.counts());
    crate::manufacture_warnings::Counts { red: a.red + b.red, other: a.other + b.other, quiet: a.quiet + b.quiet }
}

#[cfg(test)]
#[path = "manufacture_actions_tests.rs"]
pub(crate) mod tests;
