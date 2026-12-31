//! Simulation playback in the view: the tool moving along a setup's toolpaths over the stock as
//! cut so far. Its controls (play, steps, the
//! setup's time, speed) stand along the bottom of the view ([`bar`]); the viewport draws the stock
//! and the tool. The engine reads the setup (`manufacture_playback`) and cuts the
//! stock on threads of their own; the tool's place is asked every frame, the stock a few times
//! a second, so the tool moves smoothly and the stock follows.
//!
//! A picture, not a check: Simulate's report is the check. Nothing here measures or decides.
//! What Simulate found is handed in as marks ([`set_marks`]): each is drawn on the bar at
//! its move's moment and listed behind the bar's counts, and a click goes there.

use cad_geom::det::DetMath;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use egui::{Color32, Stroke};
use solidcraft_engine::cmd::manufacture_play_program::PlayedText;
use solidcraft_engine::cmd::manufacture_playback::{MachineAt, Player, PlayerOp, TailPiece, ToolOutline, begin_playback};
use solidcraft_engine::cmd::manufacture_stock_view::{STOPPED, ShownStock};
use solidcraft_engine::doc::manufacture::model::Primitive;
use solidcraft_kernel::api::Vec3;
use solidcraft_theme::Tokens;
use solidcraft_viewport::vec::Vec3Ops;

use crate::viewport::Proj;
use crate::{SolveApp, ui_kit};

#[path = "manufacture_playback_bar.rs"]
pub(crate) mod bar;
#[path = "manufacture_playback_scene.rs"]
pub(crate) mod scene;

/// Which toolpath lines are drawn while the playback is open (George, 2026-12-24: "my favorite
/// view to use is tail, where it only shows the toolpath behind where the tool's just been for a
/// little bit"). Kept in the preferences as its place in [`Lines::EVERY`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lines {
    /// The toolpaths picked in the list, whole, as without the playback.
    All,
    /// Only the stretch just behind the tool.
    Tail,
    Nothing,
}

impl Lines {
    const EVERY: [Lines; 3] = [Lines::All, Lines::Tail, Lines::Nothing];

    fn of(app: &SolveApp) -> Lines {
        Lines::EVERY.get(usize::from(app.preferences.cam_play_lines)).copied().unwrap_or(Lines::All)
    }
}

/// How far back the tail goes: what the tool did in the last this many seconds of watching, so it
/// reads the same at every speed, but never under or over so many diameters of the tool, nor
/// under this many mm.
const TAIL_WATCHED: f64 = 0.6;
const TAIL_DIAMETERS: [f64; 2] = [4.0, 40.0];
const TAIL_SHORTEST: f64 = 25.4;

/// The least and the most of the toolpath, mm, the tail of a tool of this shape shows.
fn tail_length(outline: &ToolOutline) -> [f64; 2] {
    let across = 2.0 * outline.flutes.iter().map(|p| p[1]).fold(0.0, f64::max);
    TAIL_DIAMETERS.map(|n| (n * across).max(TAIL_SHORTEST))
}

/// How many times faster than the machine the playback can run.
pub(crate) const SPEEDS: [f64; 9] = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0];

/// How long a whole setup takes at the speed first chosen for it, seconds.
const FIRST_RUN_SECONDS: f64 = 30.0;

/// The least time between two stocks asked for while playing, seconds.
const STOCK_EVERY: f64 = 0.1;

/// Sides of the tool drawn round its axis.
const TOOL_SIDES: usize = 24;

/// How many lines of the program are shown while it plays.
const LINES_SHOWN: usize = 5;

/// What the playback is of: the session, its design's revision and the setup.
type Key = (u64, u64, String);

/// The most marks listed; the rest are only on the bar.
const MARKS_LISTED: usize = 20;

/// One thing Simulate found: drawn on the bar at its move's moment and listed behind its counts. `red` for a gouge or a collision, else a warning.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PlayMark {
    /// The operation's id.
    pub operation: String,
    /// The move's index in the operation's toolpath; none for what is said of the whole operation
    /// or setup, which has no place on the bar.
    pub move_index: Option<usize>,
    /// Whether this is another place of the problem before it, so not counted again.
    pub again: bool,
    pub red: bool,
    /// What was found, in shop words.
    pub text: String,
}

/// The marks for a setup, and the design they were found on
/// ([`crate::manufacture_actions::revision`]): an edit of what the check read makes them out of
/// date and they are dropped.
struct Marks {
    setup: String,
    revision: (u64, u64),
    list: Vec<PlayMark>,
    /// Why some of it was not checked, each reason once: never read as clear.
    left: Vec<String>,
}

struct Building {
    key: Key,
    stop: Arc<AtomicBool>,
    #[cfg(not(target_arch = "wasm32"))]
    worker: crate::starting::Worker<Result<Player, String>>,
}

/// The setup being cut once through behind the playback, keeping copies of its stock
/// ([`Player::prepare`]).
struct Preparing {
    stop: Arc<AtomicBool>,
    #[cfg(not(target_arch = "wasm32"))]
    worker: crate::starting::Worker<Result<(), String>>,
}

struct Cutting {
    at: f64,
    /// The stock on screen, on a finer grid ([`sharpen`]).
    finer: bool,
    stop: Arc<AtomicBool>,
    #[cfg(not(target_arch = "wasm32"))]
    worker: crate::starting::Worker<Result<ShownStock, String>>,
}

/// The playback's state, kept with the egui context.
#[derive(Default)]
struct State {
    /// Whether the playback is open.
    on: bool,
    /// The setup Simulate asked for while toolpaths were still generating: read once they are
    /// done, so the playback and the generate don't each make the same toolpaths.
    waiting: Option<String>,
    /// When Simulate opened it (egui's clock, s): the wait before it plays is counted on screen.
    opened: f64,
    building: Option<Building>,
    player: Option<(Key, Arc<Player>)>,
    /// The cut behind the playback, while it runs.
    preparing: Option<Preparing>,
    /// Whether the player's cut behind it has been started (it runs once per player).
    prepare_started: bool,
    failed: Option<String>,
    /// Where the playback is, seconds of the setup's time.
    at: f64,
    playing: bool,
    /// The chosen entry of [`SPEEDS`].
    speed: usize,
    /// The frame time the playback was last moved on at.
    moved: Option<f64>,
    /// The stock drawn and the time it is for.
    stock: Option<(f64, Arc<ShownStock>)>,
    cutting: Option<Cutting>,
    /// The time whose stock could not be made, and why; the stock drawn is then an earlier one's.
    stuck: Option<(f64, String)>,
    /// The time the stock was last asked for on a finer grid.
    sharpened: Option<f64>,
    /// When the last stock was asked for.
    asked: f64,
    /// What Simulate found; none until it has looked. Kept when the playback closes.
    marks: Option<Marks>,
    /// The operation the playback starts at once it is read (Simulate on an operation's row).
    start_at: Option<String>,
    /// The one toolpath played (Simulate with one picked, or on its row): the bar runs from its
    /// start to its end, on the stock the ones before it leave. `None` plays the whole setup.
    only: Option<String>,
    /// With one toolpath played, how many problems the setup's others have, and whether any is red.
    others: Option<(usize, bool)>,
    /// Whether the machine is left out of the drawing (the bar's view button). Kept when the
    /// playback closes.
    hide_machine: bool,
    /// Whether the program's lines are left out while it is played. Kept as well.
    hide_program: bool,
    /// The machine as last placed: the playback's time it is for and the bodies. When a pose
    /// is refused, this stays (the last good place) and [`State::machine_refused`] says why.
    machine: Option<(f64, Arc<MachineAt>)>,
    /// The time a pose was refused at, and why; asked again only once the time moves on.
    machine_refused: Option<(f64, String)>,
    /// Whether the posted program is played, not the toolpaths.
    program: bool,
    /// The one picked by hand, if any. Kept when the playback closes.
    picked: Option<bool>,
    /// How a playback read again for [`State::program`] goes on.
    go_on: Option<GoOn>,
}

impl State {
    /// From when to when `player` plays, seconds of the setup's time: the one toolpath asked for
    /// ([`State::only`]), else all of it.
    fn span(&self, player: &Player) -> (f64, f64) {
        let one = self.only.as_ref().and_then(|id| player.visit_of(id));
        one.map_or((0.0, player.duration()), |o| (o.start, o.end))
    }

    /// The toolpath being cut: the one asked for all through it, its end too, where the next begins.
    fn operation<'a>(&self, player: &'a Player) -> Option<&'a PlayerOp> {
        let one = self.only.as_ref().and_then(|id| player.visit_of(id));
        one.or_else(|| player.operation(self.at))
    }

    /// The time the tool, its place and its program line are asked for at: a hair before the end of
    /// the one toolpath played, where `player` already answers for the next one.
    fn shown_at(&self, player: &Player) -> f64 {
        const HAIR: f64 = 1e-6;
        let (from, to) = self.span(player);
        if self.only.is_some() && self.at >= to && to < player.duration() { (to - HAIR).max(from) } else { self.at }
    }
}

/// What a playback read again keeps of the one before it.
struct GoOn {
    /// The operation it was on, and how far through it, from 0 to 1.
    at: Option<(String, f64)>,
    playing: bool,
    speed: usize,
}

type Shared = Arc<Mutex<State>>;

fn state(ctx: &egui::Context) -> Shared {
    ctx.data_mut(|d| d.get_temp_mut_or_insert_with(egui::Id::unique("manufacture_playback_view.state"), Shared::default).clone())
}

/// Whether the playback is open.
pub(crate) fn active(ctx: &egui::Context) -> bool {
    state(ctx).lock().is_ok_and(|st| st.on)
}

/// Whether the playback draws its own stock: once its first one is there.
pub(crate) fn draws_stock(ctx: &egui::Context) -> bool {
    state(ctx).lock().is_ok_and(|st| st.on && st.stock.is_some())
}

/// Whether the open playback draws its own lines, or none, in place of the whole toolpaths.
pub(crate) fn in_place_of_toolpaths(app: &SolveApp, ctx: &egui::Context) -> bool {
    Lines::of(app) != Lines::All && active(ctx)
}

/// The operations whose tail the open playback draws in place of the whole toolpaths: every one it
/// plays with its eye on. `None` while no tail is drawn.
pub(crate) fn tail_of(app: &SolveApp, ctx: &egui::Context) -> Option<Vec<String>> {
    if Lines::of(app) != Lines::Tail {
        return None;
    }
    let shared = state(ctx);
    let st = shared.lock().ok().filter(|st| st.on)?;
    let (_, player) = st.player.as_ref()?;
    let shown = |id: &&String| crate::manufacture_toolpath_view::op_shown(ctx, id);
    Some(player.operations().iter().map(|o| &o.id).filter(shown).cloned().collect())
}

/// The speed a setup of `duration` seconds first plays at: the slowest of [`SPEEDS`] that gets
/// through it in [`FIRST_RUN_SECONDS`].
pub(crate) fn first_speed(duration: f64) -> usize {
    SPEEDS.iter().position(|s| duration / s <= FIRST_RUN_SECONDS).unwrap_or(SPEEDS.len() - 1)
}

/// Seconds as minutes and seconds, "3:07".
pub(crate) fn clock(seconds: f64) -> String {
    let s = if seconds.is_finite() { seconds.max(0.0).round() as u64 } else { 0 };
    format!("{}:{:02}", s / 60, s % 60)
}

fn close(st: &mut State) {
    if let Some(b) = st.building.take() {
        b.stop.store(true, Ordering::Relaxed);
    }
    if let Some(c) = st.cutting.take() {
        c.stop.store(true, Ordering::Relaxed);
    }
    if let Some(p) = st.preparing.take() {
        p.stop.store(true, Ordering::Relaxed);
    }
    *st = State {
        speed: st.speed,
        marks: st.marks.take(),
        hide_machine: st.hide_machine,
        hide_program: st.hide_program,
        picked: st.picked,
        ..State::default()
    };
}

/// Hands the playback what Simulate found in `setup`, and why any of it was `left` unchecked,
/// replacing what it had. With nothing left, an empty list says Simulate looked and found nothing.
/// The marks hold until what the check read of the design changes or new ones come.
pub(crate) fn set_marks(app: &SolveApp, ctx: &egui::Context, setup: &str, marks: Vec<PlayMark>, left: Vec<String>) {
    let revision = crate::manufacture_actions::revision(app, setup);
    if let Ok(mut st) = state(ctx).lock() {
        st.marks = Some(Marks { setup: setup.to_string(), revision, list: marks, left });
    }
    ctx.request_repaint();
}

/// The marks that hold for the playback of `setup` on the design at `revision`; marks found on
/// another revision are dropped.
fn marks_for<'a>(st: &'a mut State, setup: &str, revision: (u64, u64)) -> Option<&'a Marks> {
    if st.marks.as_ref().is_some_and(|m| m.revision != revision) {
        st.marks = None;
    }
    st.marks.as_ref().filter(|m| m.setup == setup)
}

/// Of a setup's marks, those shown while only toolpath `only` is played (its own and what is said of
/// the whole setup), and how many problems the other toolpaths have and whether any is red.
fn marks_of(list: &[PlayMark], only: Option<&str>) -> (Vec<PlayMark>, Option<(usize, bool)>) {
    let Some(id) = only else { return (list.to_vec(), None) };
    let (own, others): (Vec<_>, Vec<_>) = list.iter().cloned().partition(|m| m.operation == id || m.operation.is_empty());
    let count = others.iter().filter(|m| !m.again).count();
    (own, Some((count, others.iter().any(|m| m.red))))
}

/// What the playback says Simulate found, and whether each line is red. `on_bar`: any of `marks` has a
/// moment on the bar. `others`: with one toolpath played, what the rest of the setup has ([`marks_of`]).
fn found_lines(marks: &[PlayMark], left: &[String], on_bar: bool, others: Option<(usize, bool)>) -> Vec<(String, bool)> {
    // Counted as the toolpath's row and its list count them: a problem met at many moves is one.
    let count = marks.iter().filter(|m| !m.again).count().to_string();
    let found = match (marks, left) {
        ([], []) if others.is_some() => Some((tr!("ui.cam.playback_found_none_one").to_string(), false)),
        ([], []) => Some((tr!("ui.cam.playback_found_none").to_string(), false)),
        ([], _) => None,
        _ if on_bar && others.is_some() => Some((tr!("ui.cam.playback_found_one", count = &count).to_string(), marks.iter().any(|m| m.red))),
        _ if on_bar => Some((tr!("ui.cam.playback_found", count = &count).to_string(), marks.iter().any(|m| m.red))),
        _ => Some((tr!("ui.cam.warnings.problems", count = &count).to_string(), marks.iter().any(|m| m.red))),
    };
    let others = others.filter(|(n, _)| *n > 0).map(|(n, red)| (tr!("ui.cam.playback_found_others", count = &n.to_string()).to_string(), red));
    found.into_iter().chain(others).chain(left.iter().map(|why| (tr!("ui.cam.check_left", why = why).to_string(), true))).collect()
}

/// The operation the open playback is cutting, lit in the panel's list.
pub(crate) fn cutting(ctx: &egui::Context) -> Option<String> {
    let shared = state(ctx);
    let st = shared.lock().ok().filter(|st| st.on)?;
    let (_, player) = st.player.as_ref()?;
    st.operation(player).map(|o| o.id.clone())
}

/// The program line played now, for tests; `None` when the toolpaths are.
#[cfg(test)]
pub(crate) fn played_line(ctx: &egui::Context) -> Option<usize> {
    let shared = state(ctx);
    let st = shared.lock().ok()?;
    let (_, player) = st.player.as_ref()?;
    Some(player.line(st.shown_at(player))?.line)
}

/// Whether the switch stands on G-code, for tests.
#[cfg(test)]
pub(crate) fn plays_program(ctx: &egui::Context) -> bool {
    state(ctx).lock().is_ok_and(|st| st.program)
}

/// The speed picked, for tests.
#[cfg(test)]
pub(crate) fn speed_picked(ctx: &egui::Context) -> f64 {
    state(ctx).lock().map_or(0.0, |st| SPEEDS[st.speed])
}

/// Opens the playback of `setup` and starts reading it; it goes on as `go_on` says, else from the start.
fn open(app: &SolveApp, ctx: &egui::Context, st: &mut State, setup: &str, go_on: Option<GoOn>) {
    close(st);
    st.on = true;
    st.go_on = go_on;
    let key = (app.session.uid, app.session.work_revision(), setup.to_string());
    let job = match begin_playback(&app.session, setup) {
        Ok(job) => {
            // Unless picked: the G-code with a Haas, the toolpaths with no machine or one whose
            // programs can't be read back.
            st.program = st.picked.unwrap_or_else(|| job.has_program());
            if st.program { job.from_program() } else { job }
        }
        Err(e) => {
            st.failed = Some(e);
            return;
        }
    };
    let flag = Arc::new(AtomicBool::new(false));
    #[cfg(not(target_arch = "wasm32"))]
    {
        let f = flag.clone();
        // Read without cutting, so it plays at once; the cut follows behind (`start_preparing`).
        match crate::starting::Worker::spawn("cam-playback", ctx.clone(), move || job.open(&f)) {
            Ok(worker) => st.building = Some(Building { key, stop: flag, worker }),
            Err(e) => st.failed = Some(e.to_string()),
        }
    }
    // The browser has no threads: the setup is read in place.
    #[cfg(target_arch = "wasm32")]
    {
        let _ = ctx;
        match job.build(&flag) {
            Ok(p) => ready(st, key, p),
            Err(e) => st.failed = Some(e),
        }
    }
}

/// Reads the setup again to play the program it posts, or its toolpaths, from the same place on.
fn play_program(app: &SolveApp, ctx: &egui::Context, st: &mut State, program: bool) {
    let Some((key, player)) = st.player.clone() else { return };
    let at = player.operation(st.at).map(|o| {
        let long = o.end - o.start;
        (o.id.clone(), if long > 0.0 { ((st.at - o.start) / long).clamp(0.0, 1.0) } else { 0.0 })
    });
    let go_on = GoOn { at, playing: st.playing, speed: st.speed };
    st.picked = Some(program);
    let only = st.only.take();
    open(app, ctx, st, &key.2, Some(go_on));
    st.only = only;
    st.opened = ctx.input(|i| i.time);
}

/// The lines of a program round the one being run (from 1), that one marked with an arrow: what
/// the control's screen shows. Always [`LINES_SHOWN`] rows, one longer than `wide` characters cut
/// short, so what is under them holds still.
pub(crate) fn lines_round(run: Option<(&PlayedText, usize)>, wide: usize) -> String {
    let rows = (0..LINES_SHOWN).map(|k| {
        let (program, line) = run.filter(|(_, line)| *line > 0)?;
        let at = line.checked_add(k)?.checked_sub(LINES_SHOWN / 2)?;
        let row = format!("{} {}", if at == line { '>' } else { ' ' }, program.row(at)?);
        Some(if row.chars().count() > wide { row.chars().take(wide.saturating_sub(1)).chain(['…']).collect() } else { row })
    });
    rows.map(Option::unwrap_or_default).collect::<Vec<_>>().join("\n")
}

fn ready(st: &mut State, key: Key, player: Player) {
    let (from, to) = st.span(&player);
    st.speed = first_speed(to - from);
    st.at = st.start_at.take().and_then(|op| player.time_of(&op, 0)).unwrap_or(from);
    st.playing = true;
    if let Some(GoOn { at, playing, speed }) = st.go_on.take() {
        (st.playing, st.speed) = (playing, speed);
        if let Some((operation, part)) = at
            && let Some(o) = player.operations().iter().find(|o| o.id == operation)
        {
            st.at = o.start + (o.end - o.start) * part;
        }
    }
    st.moved = None;
    st.machine = None;
    st.machine_refused = None;
    st.prepare_started = false;
    st.player = Some((key, Arc::new(player)));
}

/// Starts the cut behind a player that has just been read: once per player, on a thread of its
/// own. The browser's player was cut through while it was read.
#[cfg(not(target_arch = "wasm32"))]
fn start_preparing(ctx: &egui::Context, st: &mut State) {
    let Some((_, player)) = st.player.clone() else { return };
    if st.prepare_started {
        return;
    }
    st.prepare_started = true;
    let flag = Arc::new(AtomicBool::new(false));
    let f = flag.clone();
    match crate::starting::Worker::spawn("cam-playback-prepare", ctx.clone(), move || player.prepare(&f)) {
        Ok(worker) => st.preparing = Some(Preparing { stop: flag, worker }),
        Err(e) => st.failed = Some(e.to_string()),
    }
}

#[cfg(target_arch = "wasm32")]
fn start_preparing(_: &egui::Context, st: &mut State) {
    st.prepare_started = true;
}

/// Takes the reader's and the cutter's answers when they have them.
#[cfg(not(target_arch = "wasm32"))]
fn poll(st: &mut State) {
    use crate::starting::Poll;
    if let Some(b) = st.building.as_ref() {
        let answer = match b.worker.poll() {
            Poll::Running => None,
            Poll::Done(a) => Some(a),
            Poll::Failed => Some(Err(tr!("ui.cam.stock_crashed").to_string())),
        };
        // Taken only once there is an answer: a tuple would take the reader on the first frame
        // while it still works, and the playback would wait on "Getting ready" for good (Bill's
        // test on the big plate, 2026-12-10).
        if let Some(answer) = answer
            && let Some(b) = st.building.take()
        {
            match answer {
                Ok(p) => ready(st, b.key, p),
                // Stopped by Close or a newer open: nothing to say. Never otherwise: a reader that
                // answers "stopped" unasked must not leave "Getting ready" up for good.
                Err(e) if e == STOPPED && b.stop.load(Ordering::Relaxed) => {}
                Err(e) => st.failed = Some(e),
            }
        }
    }
    if let Some(p) = st.preparing.as_ref() {
        let answer = match p.worker.poll() {
            Poll::Running => None,
            Poll::Done(a) => Some(a),
            Poll::Failed => Some(Err(tr!("ui.cam.stock_crashed").to_string())),
        };
        if let Some(answer) = answer
            && let Some(p) = st.preparing.take()
        {
            match answer {
                // The grid may have been made coarser: the stock drawn is asked for again (and
                // stays drawn until the new one comes).
                Ok(()) => {
                    if let Some((at, _)) = st.stock.as_mut() {
                        *at = f64::NAN;
                    }
                }
                Err(e) if e == STOPPED && p.stop.load(Ordering::Relaxed) => {}
                Err(e) => st.failed = Some(e),
            }
        }
    }
    if let Some(c) = st.cutting.as_ref() {
        let answer = match c.worker.poll() {
            Poll::Running => None,
            Poll::Done(a) => Some(a),
            Poll::Failed => Some(Err(tr!("ui.cam.stock_crashed").to_string())),
        };
        if let Some(answer) = answer
            && let Some(c) = st.cutting.take()
            && !c.stop.load(Ordering::Relaxed)
            // One with too much detail to draw that fine leaves the one on screen.
            && !(c.finer && answer.is_err())
        {
            stock_in(st, c.at, answer);
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn poll(_: &mut State) {
    let _ = STOPPED;
}

/// Takes up the stock made for `at`, or why there is none: the picture must not stand still while
/// the tool goes on with nothing said.
fn stock_in(st: &mut State, at: f64, answer: Result<ShownStock, String>) {
    match answer {
        Ok(stock) => (st.stock, st.stuck) = (Some((at, Arc::new(stock))), None),
        Err(why) => st.stuck = Some((at, why)),
    }
}

/// Whether the stock at the playback's time is in, or was asked for and could not be made.
fn tried(st: &State) -> bool {
    st.stock.as_ref().is_some_and(|(t, _)| *t == st.at) || st.stuck.as_ref().is_some_and(|(t, _)| *t == st.at)
}

/// Asks for the stock at the playback's time when the one drawn is for another time, one at a
/// time and no more often than [`STOCK_EVERY`] while playing.
fn ask_stock(ctx: &egui::Context, st: &mut State, now: f64) {
    let Some((_, player)) = st.player.clone() else { return };
    #[cfg(not(target_arch = "wasm32"))]
    sharpen(ctx, st, &player, now);
    if st.cutting.is_some() || tried(st) {
        return;
    }
    if st.playing && now - st.asked < STOCK_EVERY {
        return;
    }
    st.asked = now;
    let (at, flag) = (st.at, Arc::new(AtomicBool::new(false)));
    #[cfg(not(target_arch = "wasm32"))]
    {
        let f = flag.clone();
        match crate::starting::Worker::spawn("cam-playback-stock", ctx.clone(), move || player.stock(at, &f)) {
            Ok(worker) => st.cutting = Some(Cutting { at, finer: false, stop: flag, worker }),
            Err(e) => stock_in(st, at, Err(e.to_string())),
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = ctx;
        let answer = player.stock(at, &flag);
        stock_in(st, at, answer);
    }
}

/// How long a playback stands still before its stock is worked out finer, seconds.
#[cfg(not(target_arch = "wasm32"))]
const REST_SECONDS: f64 = 0.5;

/// Works the stock on screen out again on the finer grid it asks for ([`ShownStock::finer`]) once
/// the playback stands still, and gives that up as soon as it goes on: a finer one takes too long
/// to come many times a second (George, 2026-12-30: "the level of detail on the in-process stock
/// here is not fine enough").
#[cfg(not(target_arch = "wasm32"))]
fn sharpen(ctx: &egui::Context, st: &mut State, player: &Arc<Player>, now: f64) {
    let at = st.at;
    if st.cutting.as_ref().is_some_and(|c| c.finer && (st.playing || c.at != at)) {
        st.cutting.take().iter().for_each(|c| c.stop.store(true, Ordering::Relaxed));
        st.sharpened = None;
    }
    if st.playing || st.cutting.is_some() || st.preparing.is_some() || st.sharpened == Some(at) {
        return;
    }
    let Some(finer) = st.stock.as_ref().filter(|(t, _)| *t == at).and_then(|(_, s)| s.finer) else { return };
    if now - st.asked < REST_SECONDS {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(REST_SECONDS));
        return;
    }
    st.sharpened = Some(at);
    if !cfg!(test) && !finer.has_room() {
        player.drop_finer();
        return;
    }
    let (flag, player) = (Arc::new(AtomicBool::new(false)), player.clone());
    let f = flag.clone();
    if let Ok(worker) = crate::starting::Worker::spawn("cam-playback-stock", ctx.clone(), move || player.finer_stock(at, finer.cell, &f)) {
        st.cutting = Some(Cutting { at, finer: true, stop: flag, worker });
    }
}

/// Whether the tool still stands at the start because no stock has been cut yet. Everything before
/// the toolpath played has to be cut for the first one; a tool that went on meanwhile, at up to 500
/// times the machine's speed, was through a tilted pocket before any stock was drawn (George,
/// 2026-12-29: "The stock disappeared entirely until another tool at the setup orientation came
/// up"). A stock that can't be made holds nothing up: the bar says why.
fn waits_for_stock(st: &State) -> bool {
    st.playing && st.stock.is_none() && st.stuck.is_none()
}

/// Moves the playback on by the frame's time and keeps its stock coming. A design that has
/// changed since the setup was read closes the playback: what it shows is no longer the job.
fn tick(app: &SolveApp, ctx: &egui::Context, st: &mut State) {
    poll(st);
    let current = (app.session.uid, app.session.work_revision());
    let stale = |k: &Key| (k.0, k.1) != current;
    if st.building.as_ref().is_some_and(|b| stale(&b.key)) || st.player.as_ref().is_some_and(|(k, _)| stale(k)) {
        close(st);
        return;
    }
    let now = ctx.input(|i| i.time);
    let Some((_, end)) = st.player.as_ref().map(|(_, p)| st.span(p)) else { return };
    if waits_for_stock(st) {
        st.moved = None;
    } else if st.playing {
        let dt = st.moved.map_or(0.0, |m| (now - m).clamp(0.0, 0.25));
        st.at = (st.at + dt * SPEEDS.get(st.speed).copied().unwrap_or(1.0)).min(end);
        st.moved = Some(now);
        if st.at >= end {
            st.playing = false;
        }
        ctx.request_repaint();
    } else {
        st.moved = None;
    }
    start_preparing(ctx, st);
    place_machine(st);
    ask_stock(ctx, st, now);
    if st.cutting.is_some() || st.preparing.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }
}

/// Opens the playback of `setup` and plays it as soon as it is read: what Simulate does
/// (George, 2026-12-08: one Simulate button, "watch the playback"; the check runs behind it),
/// only `operation` when one is given and has moves to play, on the stock the ones before it leave.
pub(crate) fn start(ctx: &egui::Context, setup: &str, operation: Option<&str>) {
    let shared = state(ctx);
    if let Ok(mut st) = shared.lock() {
        close(&mut st);
        st.on = true;
        st.waiting = Some(setup.to_string());
        st.start_at = operation.map(str::to_string);
        st.only = operation.map(str::to_string);
        st.opened = ctx.input(|i| i.time);
    }
}

/// Closes the playback: the toolpaths and the stock show as before it opened.
pub(crate) fn exit(ctx: &egui::Context) {
    if let Ok(mut st) = state(ctx).lock() {
        close(&mut st);
    }
}

/// Where the playback is, in words, for tests: open, waiting, reading, playing, failed.
#[cfg(test)]
pub(crate) fn phase(ctx: &egui::Context) -> String {
    state(ctx).lock().map_or_else(
        |_| "lock".into(),
        |st| match (st.on, &st.waiting, st.building.is_some(), st.player.is_some(), &st.failed) {
            (false, ..) => "closed".into(),
            (_, _, _, _, Some(why)) => format!("failed: {why}"),
            (_, _, _, true, _) => "playing".into(),
            (_, Some(_), ..) => "waiting".into(),
            (_, _, true, ..) => "reading".into(),
            _ => "getting ready with nothing running".into(),
        },
    )
}

/// Whether the gouge and collision check Simulate starts may run now: once the playback is
/// open (or failed, or closed). Run together with the old whole-setup read, the check took every
/// core and the playback sat on "Getting ready" for minutes (Bill's test on the big plate, 2026-12-10).
/// The playback now opens without cutting and cuts its stock copies behind the first picture, so
/// the check (on half the cores) need not wait for that cut: on the inch plate, both are done in
/// 3.5 s side by side against 4.5-6.2 s one after the other, with frames as quick meanwhile.
pub(crate) fn check_may_start(ctx: &egui::Context) -> bool {
    state(ctx).lock().is_ok_and(|st| !st.on || st.failed.is_some() || (st.waiting.is_none() && st.building.is_none()))
}

/// Places the setup's machine at the playback's time (cheap: once a frame). A pose the machine
/// cannot take keeps the last good place and says why (Verify Vera, #474), so a refused pose
/// is never drawn as if it were placed.
fn place_machine(st: &mut State) {
    let Some((_, player)) = st.player.clone() else { return };
    // Placed already, or refused already, at this time: paused, nothing to ask again (Ben, #488).
    if st.machine.as_ref().is_some_and(|(at, _)| *at == st.at) {
        st.machine_refused = None;
        return;
    }
    if st.machine_refused.as_ref().is_some_and(|(at, _)| *at == st.at) {
        return;
    }
    let previous = st.machine.as_ref().map(|(_, m)| m.joints.clone());
    match player.machine(st.shown_at(&player), previous.as_deref()) {
        None => {
            st.machine = None;
            st.machine_refused = None;
        }
        Some(Ok(m)) => {
            st.machine = Some((st.at, Arc::new(m)));
            st.machine_refused = None;
        }
        Some(Err(why)) => st.machine_refused = Some((st.at, why)),
    }
}

/// What one of the five controls does to a playback from `from` to `to`; `step` is the player's
/// (the time one move on or back from a time).
fn press(st: &mut State, control: ui_kit::HistoryTransport, (from, to): (f64, f64), step: impl Fn(f64, bool) -> f64) {
    use ui_kit::HistoryTransport as T;
    match control {
        T::Play => {
            // Play at the end starts again from the beginning.
            if !st.playing && st.at >= to {
                st.at = from;
            }
            st.playing = !st.playing;
            return;
        }
        T::First => st.at = from,
        T::Back => st.at = step(st.at, false).max(from),
        T::Forward => st.at = step(st.at, true).min(to),
        T::Last => st.at = to,
    }
    // A step is looked at standing still.
    st.playing = false;
}

/// Where the operations lie along the setup's time, as parts of the whole from 0 to 1: each
/// played operation's start and end, and each skipped one's place. Times that are no number or
/// outside the setup are brought in.
pub(crate) fn lanes(duration: f64, played: &[(f64, f64)], skipped: &[f64]) -> (Vec<(f32, f32)>, Vec<f32>) {
    let part = |t: f64| part_of(duration, t);
    (played.iter().map(|&(a, b)| (part(a), part(b).max(part(a)))).collect(), skipped.iter().map(|&t| part(t)).collect())
}

/// Where a time lies along a setup `duration` seconds long, from 0 to 1; a time that is no
/// number lies at the start, one outside the setup at its nearer end.
fn part_of(duration: f64, t: f64) -> f32 {
    let f = if duration.is_finite() && duration > 0.0 && t.is_finite() { (t / duration).clamp(0.0, 1.0) } else { 0.0 };
    f as f32
}

/// Where Simulate's marks lie along the setup, from 0 to 1, for the marks found in the playback
/// (`None` stays `None`: that move is not played, so it has no place on the bar).
pub(crate) fn mark_places(duration: f64, found: &[Option<f64>]) -> Vec<Option<f32>> {
    found.iter().map(|t| t.map(|t| part_of(duration, t))).collect()
}

fn shade(c: Color32, by: f32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied((f32::from(c.r()) * by) as u8, (f32::from(c.g()) * by) as u8, (f32::from(c.b()) * by) as u8, alpha)
}

/// Two unit vectors square to `axis` and to each other.
pub(crate) fn across(axis: Vec3) -> (Vec3, Vec3) {
    let pick = if axis.x.abs() < 0.9 { Vec3::new(1.0, 0.0, 0.0) } else { Vec3::new(0.0, 1.0, 0.0) };
    let u = axis.cross(pick);
    let l = u.len();
    let u = if l > 0.0 { u * (1.0 / l) } else { Vec3::new(1.0, 0.0, 0.0) };
    (u, axis.cross(u))
}

/// Draws one part of the tool: its profile turned about the axis, as flat strips shaded by how
/// squarely they face the eye, the far side first.
fn paint_part(painter: &egui::Painter, proj: &Proj, tip: Vec3, axis: Vec3, eye: Vec3, profile: &[[f64; 2]], colour: Color32) {
    let (u, w) = across(axis);
    let ring = |p: [f64; 2], k: usize| {
        let a = std::f64::consts::TAU * k as f64 / TOOL_SIDES as f64;
        tip + axis * p[0] + (u * a.det_cos() + w * a.det_sin()) * p[1]
    };
    let mut strips: Vec<(f64, [Vec3; 4], f32)> = Vec::new();
    for pair in profile.windows(2) {
        let [p, q] = [pair[0], pair[1]];
        for k in 0..TOOL_SIDES {
            let quad = [ring(p, k), ring(p, k + 1), ring(q, k + 1), ring(q, k)];
            let mid = (quad[0] + quad[1] + quad[2] + quad[3]) * 0.25;
            let n = (quad[1] - quad[0]).cross(quad[3] - quad[0]);
            let n = if n.len() > 0.0 { n } else { (quad[2] - quad[1]).cross(quad[0] - quad[1]) };
            let l = n.len();
            let facing = if l > 0.0 { (n.dot(eye) / l).abs() as f32 } else { 0.0 };
            strips.push((mid.dot(eye), quad, facing));
        }
    }
    strips.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut mesh = egui::Mesh::default();
    for (_, quad, facing) in strips {
        let pts: Vec<egui::Pos2> = quad.iter().filter_map(|p| proj.to_screen(*p)).collect();
        let [a, b, c, d] = pts[..] else { continue };
        let base = mesh.vertices.len() as u32;
        for p in [a, b, c, d] {
            mesh.colored_vertex(p, shade(colour, 0.45 + 0.55 * facing, 235));
        }
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base, base + 2, base + 3);
    }
    painter.add(egui::Shape::mesh(mesh));
}

fn paint_tool(painter: &egui::Painter, proj: &Proj, tip: Vec3, axis: Vec3, outline: &ToolOutline) {
    let t = Tokens::get();
    let (_, eye) = proj.ray(proj.rect.center());
    // The parts stack along the axis: the one farthest from the eye is drawn first.
    let mut parts = [(&outline.flutes, t.warning), (&outline.shank, t.text), (&outline.holder, t.border)];
    if axis.dot(eye) < 0.0 {
        parts.reverse();
    }
    for (profile, colour) in parts {
        paint_part(painter, proj, tip, axis, eye, profile, colour);
    }
    // The tool's centre line, so its tip reads on a busy stock.
    if let (Some(a), Some(b)) = (proj.to_screen(tip), proj.to_screen(tip + axis * outline.flutes.last().map_or(0.0, |p| p[0]))) {
        painter.line_segment([a, b], Stroke::new(1.0, t.text));
    }
}

/// Sides of a round machine body drawn round its axis.
const BODY_SIDES: usize = 32;

/// The faces of one of the machine's shapes, placed in the design, as quads (a cap is a fan of
/// quads to its centre).
fn shape_quads(shape: &Primitive, place: &dyn Fn([f64; 3]) -> Vec3) -> Vec<[Vec3; 4]> {
    match *shape {
        Primitive::Box { min, max } => {
            let c = |i: usize| {
                place([if i & 1 == 0 { min[0] } else { max[0] }, if i & 2 == 0 { min[1] } else { max[1] }, if i & 4 == 0 { min[2] } else { max[2] }])
            };
            [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]].iter().map(|f| f.map(c)).collect()
        }
        Primitive::Cylinder { base, axis, radius, height } => round_quads(base, axis, radius, radius, height, place),
        Primitive::Frustum { base, axis, r0, r1, height } => round_quads(base, axis, r0, r1, height, place),
    }
}

fn round_quads(base: [f64; 3], axis: [f64; 3], r0: f64, r1: f64, height: f64, place: &dyn Fn([f64; 3]) -> Vec3) -> Vec<[Vec3; 4]> {
    let (b, a) = (Vec3::new(base[0], base[1], base[2]), Vec3::new(axis[0], axis[1], axis[2]));
    if a.len() < 1e-12 || !height.is_finite() {
        return Vec::new();
    }
    let a = a * (1.0 / a.len());
    let (u, w) = across(a);
    let at = |h: f64, r: f64, k: usize| {
        let t = std::f64::consts::TAU * k as f64 / BODY_SIDES as f64;
        let p = b + a * h + (u * t.det_cos() + w * t.det_sin()) * r;
        place([p.x, p.y, p.z])
    };
    let (bottom, top) = (
        place([b.x, b.y, b.z]),
        place({
            let p = b + a * height;
            [p.x, p.y, p.z]
        }),
    );
    let mut out = Vec::with_capacity(BODY_SIDES * 3);
    for k in 0..BODY_SIDES {
        out.push([at(0.0, r0, k), at(0.0, r0, k + 1), at(height, r1, k + 1), at(height, r1, k)]);
        out.push([bottom, at(0.0, r0, k + 1), at(0.0, r0, k), bottom]);
        out.push([top, at(height, r1, k), at(height, r1, k + 1), top]);
    }
    out
}

/// The faces of the machine's bodies where they are now, each with its unit normal (none: zero).
fn machine_faces(machine: &MachineAt) -> Vec<([Vec3; 4], Vec3)> {
    let mut faces = Vec::new();
    for body in &machine.bodies {
        let r = body.pose.rotation;
        let o = body.pose.origin;
        let place = |p: [f64; 3]| {
            Vec3::new(
                r[0][0] * p[0] + r[0][1] * p[1] + r[0][2] * p[2] + o[0],
                r[1][0] * p[0] + r[1][1] * p[1] + r[1][2] * p[2] + o[1],
                r[2][0] * p[0] + r[2][1] * p[1] + r[2][2] * p[2] + o[2],
            )
        };
        for shape in &body.shapes {
            for quad in shape_quads(shape, &place) {
                let n = (quad[1] - quad[0]).cross(quad[3] - quad[0]);
                let n = if n.len() > 0.0 { n } else { (quad[2] - quad[1]).cross(quad[0] - quad[1]) };
                let l = n.len();
                faces.push((quad, if l > 0.0 { n * (1.0 / l) } else { Vec3::ZERO }));
            }
        }
    }
    faces
}

/// Draws the machine's bodies see-through, shaded by how squarely each face meets the eye, the
/// far faces first, so the part, the stock and the tool still read through it.
fn paint_machine(painter: &egui::Painter, proj: &Proj, machine: &MachineAt) {
    let t = Tokens::get();
    let (_, eye) = proj.ray(proj.rect.center());
    let mut faces: Vec<(f64, [Vec3; 4], f32)> = machine_faces(machine)
        .into_iter()
        .map(|(quad, n)| (((quad[0] + quad[1] + quad[2] + quad[3]) * 0.25).dot(eye), quad, n.dot(eye).abs() as f32))
        .collect();
    faces.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut mesh = egui::Mesh::default();
    for (_, quad, facing) in faces {
        let pts: Vec<egui::Pos2> = quad.iter().filter_map(|p| proj.to_screen(*p)).collect();
        let [a, b, c, d] = pts[..] else { continue };
        let base = mesh.vertices.len() as u32;
        for p in [a, b, c, d] {
            mesh.colored_vertex(p, shade(t.text_dim, 0.5 + 0.5 * facing, scene::MACHINE_ALPHA));
        }
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base, base + 2, base + 3);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// What an open playback shows now: the tool, the machine and the stock as cut so far.
fn shown(app: &SolveApp, ctx: &egui::Context) -> Option<scene::Shown> {
    app.manufacture.as_ref().filter(|w| w.is_on(&app.session.document_id))?;
    let shared = state(ctx);
    let (stock, player, at, machine, speed) = {
        let st = shared.lock().ok().filter(|st| st.on)?;
        let (_, player) = st.player.clone()?;
        let machine = if st.hide_machine { None } else { st.machine.as_ref().map(|(_, m)| m.clone()) };
        let at = st.shown_at(&player);
        (st.stock.as_ref().map(|(_, s)| s.clone()), player, at, machine, SPEEDS.get(st.speed).copied().unwrap_or(1.0))
    };
    let outline = player.tool(at);
    let tail = match (&outline, player.operation(at)) {
        (Some(outline), Some(op)) if Lines::of(app) == Lines::Tail && crate::manufacture_toolpath_view::op_shown(ctx, &op.id) => {
            let [least, most] = tail_length(outline);
            let colour = crate::manufacture_toolpath_view::colours_now(app);
            let line = |p: TailPiece| scene::Line {
                colour: colour(p.role, p.feed),
                dashed: p.rapid,
                points: p.points.into_iter().map(Into::into).collect(),
            };
            player.tail(at, TAIL_WATCHED * speed, least, most).into_iter().map(line).collect()
        }
        _ => Vec::new(),
    };
    let tool = player.pose(at).zip(outline).map(|(at, outline)| {
        let (tip, axis) = (at.pose.tip, at.pose.axis);
        scene::Tool { tip: Vec3::new(tip.x, tip.y, tip.z), axis: Vec3::new(axis.x, axis.y, axis.z), outline }
    });
    Some(scene::Shown { tool, machine, stock, tail })
}

/// Where an open playback is (s): while it changes, the view is drawn as while the camera moves.
pub(crate) fn at(ctx: &egui::Context) -> Option<f64> {
    state(ctx).lock().ok().filter(|st| st.on).map(|st| st.at)
}

/// The stock an open playback draws now, as cut so far.
pub(crate) fn stock(app: &SolveApp, ctx: &egui::Context) -> Option<Arc<ShownStock>> {
    shown(app, ctx)?.stock
}

/// The layer that draws an open playback on the graphics card, beside the model, or the picked
/// toolpath's tool while none is open.
pub(crate) fn layer(app: &mut SolveApp, ctx: &egui::Context) -> Option<crate::gpu::PlayLayer> {
    let alone = |tool| scene::Shown { tool: Some(tool), machine: None, stock: None, tail: Vec::new() };
    let Some(shown) = shown(app, ctx).or_else(|| crate::manufacture_tool_shown::shown(app, ctx).map(alone)) else {
        app.viewport.play = scene::PlayScenes::default();
        return None;
    };
    let look = (crate::prefs::cam_stock_colour(&app.preferences), crate::manufacture_stock_view::opacity(app));
    Some(app.viewport.play.layer(shown, look, crate::manufacture_toolpath_view::lines_behind(app), ctx.pixels_per_point()))
}

/// Draws the played stock and the tool where there is no graphics card to ([`layer`]), as in
/// tests: with no depth there, the tool is drawn over the rest.
pub(crate) fn paint(app: &SolveApp, painter: &egui::Painter, proj: &Proj) {
    if app.viewport.gpu.is_some() {
        return;
    }
    let Some(scene::Shown { tool, machine, stock, tail }) = shown(app, painter.ctx()) else { return };
    // The machine first, behind the rest: the part, the stock and the tool read through it.
    if let Some(machine) = machine {
        paint_machine(painter, proj, &machine);
    }
    if let Some(stock) = stock {
        let look = (crate::prefs::cam_stock_colour(&app.preferences), crate::manufacture_stock_view::opacity(app));
        crate::manufacture_stock_view::paint_stock(painter, proj, &stock, look);
    }
    for line in tail {
        let points: Vec<egui::Pos2> = line.points.iter().filter_map(|p| proj.to_screen(*p)).collect();
        let stroke = Stroke::new(scene::TAIL_WIDTH, line.colour);
        if line.dashed {
            let [on, off] = crate::manufacture_toolpath_view::RAPID_DASH;
            painter.extend(egui::Shape::dashed_line(&points, stroke, on, off));
        } else {
            painter.add(egui::Shape::line(points, stroke));
        }
    }
    if let Some(tool) = tool {
        paint_tool(painter, proj, tool.tip, tool.axis, &tool.outline);
    }
}

#[cfg(test)]
#[path = "manufacture_playback_view_tests.rs"]
mod tests;
