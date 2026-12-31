//! The stock left after the operation picked in the Manufacture window, drawn see-through over
//! the model, from the model scene on the graphics card (George, 2026-12-07: "is in process stock not working
//! still?"). The engine works the stock out (`manufacture_stock_view`) on a thread of its own
//! from a copy of the session; a new pick or an edit starts it again and stops the old run.
//! Display only: nothing here measures or decides geometry.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use egui::{Color32, Stroke};
use solidcraft_engine::cmd::manufacture_stock_view::{
    Bites, STOPPED, ShownStock, StockToolpaths, Struck, WorkedOut, begin_stock_view, stock_toolpaths,
};
use solidcraft_engine::cmd::manufacture_toolpath::toolpaths_made;
use solidcraft_kernel::api::Vec3;
use solidcraft_theme::Tokens;
use solidcraft_viewport::vec::Vec3Ops;

use crate::SolveApp;
use crate::ui_kit::BackingTooltipExt as _;
use crate::viewport::Proj;

/// Triangles drawn in one frame at most; past it the stock is drawn by its edges alone.
const MAX_DRAWN_TRIANGLES: usize = 150_000;

/// How long a pick or an edit must stay put before the stock is worked out, so clicking down the
/// list or typing in a form doesn't start (and stop) a run each time.
const SETTLE_SECONDS: f64 = 0.5;

/// How far the view may turn before the see-through faces are sorted again (about 3 degrees):
/// the order back to front barely changes inside that, and sorting is the slow part.
const RESORT_COS: f64 = 0.9986;

/// What the stock is for: the session, its design's revision, the operation, and the toolpaths it
/// is cut with ([`StockToolpaths::key`]).
type Key = (u64, u64, String, u64);

/// What [`StockToolpaths`] were last asked for: the session, its design's revision, the
/// operation, and how many toolpaths had been made.
type Asked = (u64, u64, String, u64);

/// What has been asked and what has come back.
#[derive(Default)]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct State {
    /// The run in progress.
    running: Option<Running>,
    /// The last answer.
    done: Option<Done>,
    /// The pick waiting to settle, and when it was first seen.
    settling: Option<(Key, f64)>,
    /// The toolpaths there are for the stock, asked again only when something changed.
    toolpaths: Option<(Asked, StockToolpaths)>,
    /// Whether the last answer, made for another operation than the one picked now, is still that
    /// operation's stock: asked again only when something changed.
    earlier: Option<(Asked, bool)>,
    /// The stocks worked out before, newest last ([`State::keep`]): an edit takes only the ones cut
    /// with the edited toolpath, and the one before it is drawn meanwhile (George, 2026-12-31:
    /// "Shouldn't the in-process stock be saved for every operation?").
    kept: Vec<Kept>,
    /// What the picked setup's stock after its last toolpath is made from, asked again only when
    /// something changed ([`ahead`]).
    setup: Option<(Asked, StockToolpaths)>,
    /// The key of [`State::setup`] that nothing more is worked out ahead for: it failed, or there is no
    /// more room.
    far_enough: Option<u64>,
}

/// A stock worked out before.
struct Kept {
    /// The session and its design's revision.
    at: (u64, u64),
    /// What it was made from.
    from: StockToolpaths,
    /// Whether it is all of what was asked: one that isn't has a note naming what comes after it.
    whole: bool,
    stock: Arc<ShownStock>,
}

impl Kept {
    /// Whether it is the stock with every toolpath of `now` for the design as it is (`at`). An edit of
    /// something it isn't made from leaves it so, whatever its notes call things.
    fn is(&self, at: (u64, u64), now: &StockToolpaths) -> bool {
        self.whole
            && !now.missing
            && now.held_up_to(&self.from) == Some(now.count())
            && (self.at == at || (self.at.0 == at.0 && now.tells_all() && self.stock.notes.is_empty()))
    }
}

/// About the most triangles the kept stocks have together, some 100 MB.
const MOST_KEPT_TRIANGLES: usize = 1_500_000;

/// The faces of the stock last drawn, sorted back to front for one view direction, and the
/// mesh last painted for one exact view, so a still view costs nothing and a turning one
/// re-sorts only every few degrees.
#[derive(Default)]
struct Drawn {
    /// The stock these are for, by its triangles' address.
    stock: usize,
    /// The view direction the order was sorted for.
    eye: Option<Vec3>,
    /// The triangles toward the eye, back to front.
    order: Vec<u32>,
    /// The view, the colour and its alpha the mesh was painted for, and the mesh.
    painted: Option<(solidcraft_viewport::Mat4, egui::Rect, (Color32, u8), Arc<egui::Mesh>)>,
}

fn drawn_id() -> egui::Id {
    egui::Id::unique("manufacture_stock_view.drawn")
}

/// An answer, and what it was made for and from.
struct Done {
    key: Key,
    from: StockToolpaths,
    answer: Result<Arc<ShownStock>, String>,
    /// When it was first on screen; it is worked out finer a moment later ([`sharpen`]).
    seen: Option<f64>,
    /// Whether the finer one was tried and didn't come: this one stays.
    as_fine_as_it_gets: bool,
    /// As [`Kept::whole`].
    whole: bool,
    /// What the check has found that ran into it, as `marked` was worked out for.
    bites: Arc<Bites>,
    /// The answer with those out of it, drawn in its place: red where a holder hit, orange where a shank rubbed.
    marked: Option<Arc<ShownStock>>,
}

impl Done {
    fn new(key: Key, from: StockToolpaths, answer: Result<Arc<ShownStock>, String>) -> Done {
        Done { key, from, answer, seen: None, as_fine_as_it_gets: false, whole: false, bites: Arc::default(), marked: None }
    }
}

impl Done {
    /// As [`Kept::is`], for the one on screen.
    fn stands(&self, at: (u64, u64), now: &StockToolpaths) -> bool {
        self.answer
            .as_ref()
            .is_ok_and(|stock| Kept { at: (self.key.0, self.key.1), from: self.from.clone(), whole: self.whole, stock: stock.clone() }.is(at, now))
    }
}

fn short_of_memory() -> bool {
    !cfg!(test) && solidcraft_engine::cmd::manufacture_memory::low()
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct Running {
    key: Key,
    from: StockToolpaths,
    /// The stock on screen, on a finer grid: nobody waits for it, so nothing says it is coming.
    finer: bool,
    /// For a toolpath below the picked one ([`ahead`]).
    ahead: bool,
    /// What ran into it that is asked to be shown ([`mark`]).
    bites: Arc<Bites>,
    stop: Arc<AtomicBool>,
    #[cfg(not(target_arch = "wasm32"))]
    worker: crate::starting::Worker<Result<WorkedOut, String>>,
}

type Shared = Arc<Mutex<State>>;

fn state_id() -> egui::Id {
    egui::Id::unique("manufacture_stock_view.state")
}

fn target_id() -> egui::Id {
    egui::Id::unique("manufacture_stock_view.target")
}

/// The operation the stock is shown after: the picked one, else the last of the picked setup, else
/// of the program's last setup. A setup's own id while it has none: the stock it starts from.
fn target(ctx: &egui::Context) -> Option<String> {
    ctx.data(|d| d.get_temp::<Option<String>>(target_id())).flatten()
}

fn hidden_id() -> egui::Id {
    egui::Id::unique("manufacture_stock_view.hidden")
}

fn state(ctx: &egui::Context) -> Shared {
    ctx.data_mut(|d| d.get_temp_mut_or_insert_with(state_id(), Shared::default).clone())
}

/// Whether the stock after the picked operation is shown (on until unticked).
pub(crate) fn shown(ctx: &egui::Context) -> bool {
    !ctx.data(|d| d.get_temp::<bool>(hidden_id()).unwrap_or(false))
}

pub(crate) fn set_shown(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| {
        d.insert_temp(hidden_id(), !on);
    });
}

fn stop(r: &Running) {
    r.stop.store(true, Ordering::Relaxed);
}

/// Keeps the stock in step with the pick and the design: called each frame the Manufacture window
/// is drawn, after it has set the picked operation. After an edit the stock drawn is the one up to
/// the edited toolpath, until the new ones are made (George, 2026-12-23). `generating` is whether a
/// Generate is being made: a stock that still holds waits for all of its toolpaths, not worked out
/// again at each one. It never makes one itself, so an operation whose Generate is stopped stays
/// without (Bill, 2026-12-23).
pub(crate) fn tick(app: &SolveApp, ctx: &egui::Context, after: Option<String>, generating: bool) {
    ctx.data_mut(|d| d.insert_temp(target_id(), after));
    let shared = state(ctx);
    let Ok(mut st) = shared.lock() else { return };
    let Some(op) = target(ctx).filter(|_| shown(ctx)) else {
        if let Some(r) = st.running.take() {
            stop(&r);
        }
        return;
    };
    let (uid, revision) = (app.session.uid, app.session.work_revision());
    let asked = (uid, revision, op.clone(), toolpaths_made());
    let toolpaths = match &st.toolpaths {
        Some((a, t)) if *a == asked => t.clone(),
        _ => {
            let t = stock_toolpaths(&app.session, &op);
            st.toolpaths = Some((asked, t.clone()));
            t
        }
    };
    let earlier = st.done.as_ref().filter(|d| d.key.2 != op && d.answer.is_ok()).map(|d| (d.key.2.clone(), d.from.clone()));
    if let Some((of, from)) = earlier {
        let asked = (uid, revision, of, toolpaths_made());
        if st.earlier.as_ref().is_none_or(|(a, _)| *a != asked) {
            let holds = stock_toolpaths(&app.session, &asked.2).still_holds(&from);
            st.earlier = Some((asked, holds));
        }
    }
    let key: Key = (uid, revision, op, toolpaths.key);
    // A feed, a note or a name changed: the stock on screen is still the whole one.
    if let Some(d) = st.done.as_mut().filter(|d| d.key != key && d.key.2 == key.2 && d.stands((uid, revision), &toolpaths)) {
        d.key = key.clone();
    }
    if st.done.as_ref().is_some_and(|d| d.key == key) {
        st.settling = None;
        #[cfg(not(target_arch = "wasm32"))]
        if !mark(app, ctx, &mut st, generating) && !ahead(app, ctx, &mut st, generating) {
            sharpen(app, ctx, &mut st, generating);
        }
        return;
    }
    // Worked out before, and nothing it is made from has changed: it is there at once.
    if let Some((from, stock)) = st.kept.iter().find(|k| k.is((uid, revision), &toolpaths)).map(|k| (k.from.clone(), k.stock.clone())) {
        st.running.take().iter().for_each(stop);
        st.settling = None;
        let stock = if stock.operation == key.2 { stock } else { Arc::new(ShownStock { operation: key.2.clone(), ..(*stock).clone() }) };
        st.done = Some(Done { whole: true, ..Done::new(key, from, Ok(stock)) });
        ctx.request_repaint();
        return;
    }
    // While the missing toolpaths are being made, a stock that still holds is enough: the whole
    // one is asked for when they are there.
    let waits = generating && toolpaths.missing;
    let enough = |k: &Key, from: &StockToolpaths| *k == key || (waits && k.2 == key.2 && toolpaths.still_holds(from));
    if let Some(r) = st.running.as_mut().filter(|r| enough(&r.key, &r.from)) {
        // Picked while it was being worked out ahead.
        r.ahead = false;
        st.settling = None;
        poll(&mut st);
        return;
    }
    if let Some(r) = st.running.take() {
        stop(&r);
    }
    if st.done.as_ref().is_some_and(|d| d.answer.is_ok() && enough(&d.key, &d.from))
        || (waits && st.kept.iter().any(|k| toolpaths.held_up_to(&k.from).is_some_and(|n| n == toolpaths.count())))
    {
        st.settling = None;
        return;
    }
    // Wait for the pick or the edit to settle before starting a run.
    let now = ctx.input(|i| i.time);
    let since = match &st.settling {
        Some((k, t)) if *k == key => now - t,
        _ => {
            st.settling = Some((key.clone(), now));
            0.0
        }
    };
    // The stock of a setup just saved has nothing to cut: it is there at once.
    if since < SETTLE_SECONDS && toolpaths.is_cut() {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(SETTLE_SECONDS - since));
        return;
    }
    st.settling = None;
    let job = match begin_stock_view(&app.session, &key.2) {
        Ok(job) => job,
        Err(e) => {
            st.done = Some(Done::new(key, toolpaths, Err(e)));
            return;
        }
    };
    let flag = Arc::new(AtomicBool::new(false));
    let before = toolpaths.before_last().is_some_and(|b| !st.kept.iter().any(|k| b.held_up_to(&k.from) == Some(b.count())));
    #[cfg(not(target_arch = "wasm32"))]
    {
        let f = flag.clone();
        match crate::starting::Worker::spawn("cam-stock-view", ctx.clone(), move || job.run_with(before, &f)) {
            Ok(worker) => st.running = Some(Running { key, from: toolpaths, finer: false, ahead: false, bites: Arc::default(), stop: flag, worker }),
            Err(e) => st.done = Some(Done::new(key, toolpaths, Err(e.to_string()))),
        }
    }
    // The browser has no threads: the stock is worked out in place.
    #[cfg(target_arch = "wasm32")]
    {
        let answer = job.run_with(before, &flag);
        st.answered(key, toolpaths, (false, false), Arc::default(), answer);
    }
}

/// Works the stock on screen out again with what the check found that ran into it out of it (George,
/// 2026-12-31: "I want where it's cut out to be red"), each time that is found, changed or gone:
/// quietly, as [`ahead`]. With nothing found it costs nothing. Whether it is at it.
#[cfg(not(target_arch = "wasm32"))]
fn mark(app: &SolveApp, ctx: &egui::Context, st: &mut State, generating: bool) -> bool {
    let Some(d) = st.done.as_mut().filter(|d| d.answer.is_ok()) else { return false };
    let bites = crate::manufacture_actions::bites(app, d.from.cut_by());
    if *d.bites == bites {
        return false;
    }
    // What was marked is of toolpaths or a check that has changed.
    d.marked = None;
    let busy = generating || crate::manufacture_playback_view::active(ctx) || crate::manufacture_actions::person_waits(app);
    if bites.is_empty() {
        d.bites = Arc::default();
        return false;
    }
    if st.running.as_ref().is_some_and(|r| r.finer || r.ahead) && (busy || st.running.as_ref().is_some_and(|r| *r.bites != bites)) {
        st.running.take().iter().for_each(stop);
        // The finer one is worked out again, with them.
        (d.seen, d.as_fine_as_it_gets) = (None, false);
    }
    if st.running.is_some() {
        poll(st);
        return true;
    }
    if busy || short_of_memory() {
        return false;
    }
    let Ok(job) = begin_stock_view(&app.session, &d.key.2) else { return false };
    let (bites, flag) = (Arc::new(bites), Arc::new(AtomicBool::new(false)));
    let (job, f, cell) = (job.with_bites(bites.clone()), flag.clone(), d.answer.as_ref().ok().filter(|s| s.finer.is_none()).map(|s| s.cell));
    let work = move || match cell {
        Some(cell) => job.run_finer(cell, &f),
        None => job.run_quietly(&f),
    };
    let Ok(worker) = crate::starting::Worker::spawn("cam-stock-view", ctx.clone(), work) else { return false };
    st.running = Some(Running { key: d.key.clone(), from: d.from.clone(), finer: true, ahead: false, bites, stop: flag, worker });
    true
}

/// Works out the stocks after the toolpaths below the picked one, one after another to the setup's last, once
/// the picked one's is on screen: after an edit they are all there without each being picked first
/// (George, 2026-12-31). Quietly, and not while a Generate, Simulate or anything the person waits
/// for runs. Whether it is at it.
#[cfg(not(target_arch = "wasm32"))]
fn ahead(app: &SolveApp, ctx: &egui::Context, st: &mut State, generating: bool) -> bool {
    let busy = generating || crate::manufacture_playback_view::active(ctx) || crate::manufacture_actions::person_waits(app);
    let Some((uid, revision, op)) = st.done.as_ref().filter(|d| d.answer.is_ok()).map(|d| (d.key.0, d.key.1, d.key.2.clone())) else {
        return false;
    };
    let Some(setup) = app.session.doc.manufacture.find_operation(&op).and_then(|(k, _)| app.session.doc.manufacture.setups.get(k)) else {
        return false;
    };
    let asked = (uid, revision, setup.id.clone(), toolpaths_made());
    if st.setup.as_ref().is_none_or(|(a, _)| *a != asked) {
        st.setup = Some((asked, stock_toolpaths(&app.session, &setup.id)));
    }
    if st.running.as_ref().is_some_and(|r| r.ahead) {
        let still = |r: &Running| !busy && st.setup.as_ref().is_some_and(|(_, all)| r.key.1 == revision && all.still_holds(&r.from));
        if st.running.as_ref().is_some_and(still) {
            poll(st);
            return true;
        }
        st.running.take().iter().for_each(stop);
    }
    let Some((_, all)) = st.setup.as_ref().filter(|(_, all)| !busy && st.running.is_none() && st.far_enough != Some(all.key)) else {
        return false;
    };
    let below = setup.operations.iter().skip_while(|o| o.id != op).skip(1).filter(|o| all.cut_by().any(|id| id == o.id));
    let next = below.filter_map(|o| Some((o.id.clone(), all.after(&o.id)?))).find(|(_, from)| !st.kept.iter().any(|k| k.is((uid, revision), from)));
    let Some((next, from)) = next else { return false };
    // The ones there are would be let go of for it.
    if !st.has_room() {
        st.far_enough = Some(all.key);
        return false;
    }
    let Ok(job) = begin_stock_view(&app.session, &next) else { return false };
    let flag = Arc::new(AtomicBool::new(false));
    let f = flag.clone();
    let Ok(worker) = crate::starting::Worker::spawn("cam-stock-view", ctx.clone(), move || job.run_quietly(&f)) else { return false };
    st.running = Some(Running { key: (uid, revision, next, from.key), from, finer: false, ahead: true, bites: Arc::default(), stop: flag, worker });
    true
}

/// Works the stock on screen out again on the finer grid it asks for ([`ShownStock::finer`]), once it
/// has stood a moment and nothing else needs the computer: it is there as soon as ever, then its
/// holes and the ends of its cuts come out clean (George, 2026-12-30).
#[cfg(not(target_arch = "wasm32"))]
fn sharpen(app: &SolveApp, ctx: &egui::Context, st: &mut State, generating: bool) {
    let busy = generating || crate::manufacture_playback_view::active(ctx) || crate::manufacture_actions::person_waits(app);
    if st.running.as_ref().is_some_and(|r| busy || !r.finer) {
        st.running.take().iter().for_each(stop);
        // Tried again once there is time for it.
        if let Some(d) = st.done.as_mut() {
            (d.seen, d.as_fine_as_it_gets) = (None, false);
        }
    }
    if st.running.is_some() {
        poll(st);
        return;
    }
    let Some(d) = st.done.as_mut().filter(|d| !busy && !d.as_fine_as_it_gets) else { return };
    let Some(finer) = d.answer.as_ref().ok().and_then(|s| s.finer) else { return };
    let now = ctx.input(|i| i.time);
    let since = now - *d.seen.get_or_insert(now);
    if since < SETTLE_SECONDS {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(SETTLE_SECONDS - since));
        return;
    }
    d.as_fine_as_it_gets = true;
    if !cfg!(test) && !finer.has_room() {
        return;
    }
    let Ok(job) = begin_stock_view(&app.session, &d.key.2) else { return };
    let (bites, flag) = (d.bites.clone(), Arc::new(AtomicBool::new(false)));
    let (job, f) = (job.with_bites(bites.clone()), flag.clone());
    if let Ok(worker) = crate::starting::Worker::spawn("cam-stock-view", ctx.clone(), move || job.run_finer(finer.cell, &f)) {
        st.running = Some(Running { key: d.key.clone(), from: d.from.clone(), finer: true, ahead: false, bites, stop: flag, worker });
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn poll(st: &mut State) {
    use crate::starting::Poll;
    let Some(r) = st.running.as_ref() else { return };
    let answer = match r.worker.poll() {
        Poll::Running => return,
        Poll::Done(a) => a,
        Poll::Failed => Err(tr!("ui.cam.stock_crashed").to_string()),
    };
    if let Some(r) = st.running.take() {
        // A stopped run's answer is for a pick that is gone.
        if r.ahead && answer.is_err() {
            st.far_enough = st.setup.as_ref().map(|(_, all)| all.key);
        } else if r.finer && answer.is_err() {
            // The one on screen stays, and isn't asked for the same again.
            if let Some(d) = st.done.as_mut() {
                d.bites = r.bites;
            }
        } else if !matches!(&answer, Err(e) if e == STOPPED) {
            st.answered(r.key, r.from, (r.finer, r.ahead), r.bites, answer);
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn poll(_: &mut State) {}

/// What to say under the tick box: working, what could not be shown, or why there is none.
pub(crate) fn status(ctx: &egui::Context) -> Option<String> {
    if !shown(ctx) {
        return None;
    }
    let shared = state(ctx);
    let st = shared.lock().ok()?;
    let picked = target(ctx)?;
    // One with nothing to cut is there in a moment: a line for it would only come and go.
    if st.working_on(&picked) && st.toolpaths.as_ref().is_none_or(|(_, t)| t.is_cut()) {
        return Some(tr!("ui.cam.stock_working").to_string());
    }
    match st.holding(&picked)? {
        Ok(s) if !s.notes.is_empty() => Some(s.notes.join("\n")),
        Ok(_) => None,
        Err(e) => Some(tr!("ui.cam.stock_failed", why = e).to_string()),
    }
}

impl State {
    /// Takes in the answer to a run for `key`, `asked` with those toolpaths.
    fn answered(&mut self, key: Key, asked: StockToolpaths, (finer, ahead): (bool, bool), bites: Arc<Bites>, answer: Result<WorkedOut, String>) {
        let worked = match answer {
            Ok(worked) => worked,
            Err(e) => {
                self.done = Some(Done::new(key, asked, Err(e)));
                return;
            }
        };
        let made_from = worked.made_from(&asked);
        let stock = Arc::new(worked.stock);
        let marked = worked.bitten.map(Arc::new);
        // One cut with a toolpath made meanwhile is only drawn until the next is there.
        let Some((from, before)) = made_from else {
            if !ahead {
                self.done = Some(Done::new(key, asked, Ok(stock)));
            }
            return;
        };
        let whole = !asked.missing && from.count() == asked.count();
        // A finer one is far bigger, and is worked out again for the pick it is of.
        if !finer {
            let at = (key.0, key.1);
            if let Some((from, stock)) = before.zip(worked.before) {
                self.keep(Kept { at, from, whole, stock: Arc::new(stock) });
            }
            self.keep(Kept { at, from: from.clone(), whole, stock: stock.clone() });
        }
        if !ahead {
            self.done = Some(Done { whole, bites, marked, ..Done::new(key, from, Ok(stock)) });
        }
    }

    /// Keeps a stock, and lets go of the oldest past [`MOST_KEPT_TRIANGLES`]; of all but the newest
    /// and the one before it when the computer is short of memory.
    fn keep(&mut self, one: Kept) {
        self.kept.retain(|k| k.from.key != one.from.key);
        self.kept.push(one);
        let low = short_of_memory();
        while self.kept.len() > 2 && (low || self.triangles() > MOST_KEPT_TRIANGLES) {
            self.kept.remove(0);
        }
    }

    fn triangles(&self) -> usize {
        self.kept.iter().map(|k| k.stock.triangles.len()).sum()
    }

    /// Whether another as big as the biggest can be kept without letting go of one.
    #[cfg(not(target_arch = "wasm32"))]
    fn has_room(&self) -> bool {
        let biggest = self.kept.iter().map(|k| k.stock.triangles.len()).max().unwrap_or(0);
        !short_of_memory() && self.triangles() + biggest <= MOST_KEPT_TRIANGLES
    }

    /// Of the kept stocks that still hold for `operation`, the one cut with the most toolpaths; none
    /// for a setup in several vises, whose copies may stand elsewhere since.
    fn kept_up_to(&self, operation: &str) -> Option<&Arc<ShownStock>> {
        let (_, now) = self.toolpaths.as_ref().filter(|(asked, now)| asked.2 == operation && now.tells_all())?;
        let held = self.kept.iter().filter_map(|k| now.held_up_to(&k.from).map(|n| (n, &k.stock)));
        held.max_by_key(|(n, _)| *n).map(|(_, stock)| stock)
    }

    /// The last answer for `operation`, unless the design has changed under it: a stock that
    /// starts from an edited blank or holds the cut of an edited toolpath is never shown.
    fn holding(&self, operation: &str) -> Option<&Result<Arc<ShownStock>, String>> {
        let d = self.done.as_ref().filter(|d| d.key.2 == operation)?;
        let (_, now) = self.toolpaths.as_ref().filter(|(asked, _)| asked.2 == operation)?;
        now.still_holds(&d.from).then_some(&d.answer)
    }

    /// Whether the stock after `operation` is being worked out, or about to be.
    fn working_on(&self, operation: &str) -> bool {
        self.running.as_ref().is_some_and(|r| !r.finer && r.key.2 == operation) || self.settling.as_ref().is_some_and(|(k, _)| k.2 == operation)
    }

    /// The stock drawn until the one after `operation` is there: the last one worked out, when only
    /// the pick has changed since. Taken away at once it left the part bare for seconds at every
    /// pick (George, 2026-12-29: "The stock disappeared entirely"). One an edit has put out of date
    /// is never kept.
    fn until_ready(&self, operation: &str) -> Option<&Arc<ShownStock>> {
        let d = self.done.as_ref().filter(|_| self.working_on(operation))?;
        let (asked, holds) = self.earlier.as_ref()?;
        d.answer.as_ref().ok().filter(|_| *holds && asked.2 == d.key.2)
    }
}

/// The stock to draw: the last one worked out for the picked operation, while it still holds, and
/// until there is one the stock drawn before ([`State::until_ready`]) or, after an edit, the one up to
/// the edited toolpath ([`State::kept_up_to`]).
fn current(ctx: &egui::Context) -> Option<Arc<ShownStock>> {
    if !shown(ctx) {
        return None;
    }
    let picked = target(ctx)?;
    let shared = state(ctx);
    let st = shared.lock().ok()?;
    match st.holding(&picked) {
        Some(answer) => st.done.as_ref().and_then(|d| d.marked.clone()).or_else(|| answer.as_ref().ok().cloned()),
        None => st.until_ready(&picked).or_else(|| st.kept_up_to(&picked)).cloned(),
    }
}

fn v(a: [f64; 3]) -> Vec3 {
    Vec3::new(a[0], a[1], a[2])
}

/// The stock's opacity at the start, percent: light enough that a toolpath under it still reads.
pub(crate) const DEFAULT_OPACITY: u8 = 20;

/// The least the slider gives, so the stock never disappears without its box being unticked.
const LEAST_OPACITY: u8 = 5;

/// Above this, percent, the stock is a solid to look at: what is in front of it hides it, and it
/// hides what is behind it. Below, it is a tint over everything.
const TINT_MOST: u8 = 50;

/// How solid the stock left and the stock in Simulate are drawn, percent (100 opaque), kept in
/// Preferences (George, 2026-12-29: "Ability to change the opacity of the in-process stock just
/// like the fixture").
pub(crate) fn opacity(app: &SolveApp) -> u8 {
    app.preferences.cam_stock_opacity.clamp(LEAST_OPACITY, 100)
}

/// How solid one face is at `opacity` percent.
fn face_alpha(opacity: u8) -> u8 {
    u8::try_from(u32::from(opacity.min(100)) * 255 / 100).unwrap_or(u8::MAX)
}

/// How solid a face is drawn that something ran into the stock left: it is what to look at.
const STRUCK_ALPHA: u8 = 190;

/// The color of face `i` of `stock`, and how solid it is drawn: red where a holder, the machine's
/// spindle or a rapid went through material (George, 2026-12-24), orange where a shank rubbed it
/// (2026-12-31: "it doesn't usually ruin a part").
fn face_color(stock: &ShownStock, i: usize, color: Color32, t: &Tokens, alpha: u8) -> [u8; 4] {
    let struck = |c: Color32| (c, STRUCK_ALPHA.max(alpha));
    let (color, alpha) = match stock.struck.get(i).copied().unwrap_or_default() {
        Struck::Hit => struck(t.error),
        Struck::Rubbed => struck(t.cam_stock_rubbed),
        Struck::No => (color, alpha),
    };
    let [r, g, b, _] = color.to_array();
    [r, g, b, alpha]
}

/// The see-through faces toward the eye as one mesh: the last one when the view hasn't moved, else projected
/// again in the kept order, sorted afresh only once the view has turned past [`RESORT_COS`].
fn faces_mesh(drawn: &mut Drawn, stock: &ShownStock, proj: &Proj, eye: Vec3, accent: Color32, alpha: u8) -> Arc<egui::Mesh> {
    let id = stock.triangles.as_ptr() as usize;
    if drawn.stock != id {
        *drawn = Drawn { stock: id, ..Drawn::default() };
    }
    if let Some((vp, rect, painted_in, mesh)) = &drawn.painted
        && *vp == proj.vp
        && *rect == proj.rect
        && *painted_in == (accent, alpha)
    {
        return mesh.clone();
    }
    let point = |k: u32| v(stock.positions.get(k as usize).copied().unwrap_or_default());
    if drawn.eye.is_none_or(|e| e.dot(eye) < RESORT_COS) {
        let mut faces: Vec<(f64, u32)> = Vec::with_capacity(stock.triangles.len());
        for (i, tri) in stock.triangles.iter().enumerate() {
            let [a, b, c] = tri.map(point);
            // Only the faces toward the eye (wound outward, so their normal points back at it):
            // one see-through layer over the toolpaths, never a stack of them (Bill, 12-19).
            if (b - a).cross(c - a).dot(eye) >= 0.0 {
                continue;
            }
            let depth = ((a + b + c) * (1.0 / 3.0)).dot(eye);
            faces.push((depth, i as u32));
        }
        faces.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap_or(std::cmp::Ordering::Equal));
        drawn.order = faces.into_iter().map(|(_, i)| i).collect();
        drawn.eye = Some(eye);
    }
    let mut mesh = egui::Mesh::default();
    let tokens = Tokens::get();
    for &i in &drawn.order {
        let Some(tri) = stock.triangles.get(i as usize) else { continue };
        let [a, b, c] = tri.map(point);
        let (Some(pa), Some(pb), Some(pc)) = (proj.to_screen(a), proj.to_screen(b), proj.to_screen(c)) else { continue };
        let normals = stock.normals.get(i as usize).copied().unwrap_or_default();
        let base = mesh.vertices.len() as u32;
        let [r, g, b, alpha] = face_color(stock, i as usize, accent, &tokens, alpha);
        for (p, n) in [pa, pb, pc].into_iter().zip(normals) {
            // Shaded by how squarely the material's surface there faces the eye.
            let facing = -(f64::from(n[0]) * eye.x + f64::from(n[1]) * eye.y + f64::from(n[2]) * eye.z);
            let shade = 0.55 + 0.45 * facing.clamp(0.0, 1.0) as f32;
            let part = |c: u8| (f32::from(c) * shade) as u8;
            mesh.colored_vertex(p, Color32::from_rgba_unmultiplied(part(r), part(g), part(b), alpha));
        }
        mesh.add_triangle(base, base + 1, base + 2);
    }
    let mesh = Arc::new(mesh);
    drawn.painted = Some((proj.vp, proj.rect, (accent, alpha), mesh.clone()));
    mesh
}

/// The width of the stock's edges, points.
pub(crate) const EDGE_WIDTH: f32 = 1.2;

/// What the model scene draws of the stock, kept on the graphics card while the camera moves.
/// Before 2026-12-23 every face toward the eye and every crease was projected and made again on
/// the processor in each frame of an orbit, pan or zoom (George: "showing in process stock
/// noticeably slows down the 3d nav").
struct ScenePlan {
    /// The design the plan was made for.
    document: String,
    /// Changes whenever anything drawn changes; part of the model scene's key.
    key: u64,
    /// Kept, so that no other stock can take its address while the key is by it.
    stock: Arc<ShownStock>,
    colour: Color32,
    /// Percent.
    opacity: u8,
    /// Physical pixels per egui point (the card's line widths are in pixels).
    ppp: f32,
}

thread_local! {
    /// The window thread's plan: the frame that prepares it builds the model scene on it.
    static SCENE_PLAN: std::cell::RefCell<Option<ScenePlan>> = const { std::cell::RefCell::new(None) };
    /// The last [`uncut`] stock: the session, its design's revision and the bodies it is of.
    static UNCUT: std::cell::RefCell<Option<(UncutKey, Arc<ShownStock>)>> = const { std::cell::RefCell::new(None) };
}

/// What an [`uncut`] stock is of: the session, its design's revision and the bodies.
type UncutKey = (u64, u64, Vec<String>);

/// Whether the stock is drawn solid, hiding what is behind it, and not as a tint.
pub(crate) fn drawn_solid(app: &SolveApp) -> bool {
    opacity(app) > TINT_MOST
}

/// The still stock to draw now: none with the Manufacture window closed, while the playback draws
/// its own stock, as cut so far, or while an open setup form draws the stock being typed in. It
/// stays until the playback's first one is there, so the view is never without.
pub(crate) fn still(app: &SolveApp, ctx: &egui::Context) -> Option<Arc<ShownStock>> {
    app.manufacture.as_ref().filter(|w| w.is_on(&app.session.document_id))?;
    if crate::manufacture_playback_view::draws_stock(ctx) || crate::manufacture_setup::draws_stock(app) {
        return None;
    }
    if target(ctx).is_some() { current(ctx) } else { uncut(app, ctx) }
}

/// The body a setup with no toolpath yet has for its stock, as a stock: the design's body itself
/// is not drawn then ([`crate::manufacture_stock::left_to_the_stock`]). The picked setup's, else
/// the program's last one's.
fn uncut(app: &SolveApp, ctx: &egui::Context) -> Option<Arc<ShownStock>> {
    use crate::manufacture_window::Pick;
    let left = crate::manufacture_stock::left_to_the_stock(app);
    if left.is_empty() || !shown(ctx) {
        return None;
    }
    let setups = &app.session.doc.manufacture.setups;
    let setup = match app.manufacture.as_ref().and_then(crate::manufacture_window::worked_on) {
        Some(Pick::Setup(id)) => setups.iter().find(|s| s.id == *id),
        // A toolpath with no path yet.
        Some(Pick::Operation(id)) => setups.iter().find(|s| s.operations.iter().any(|o| o.id == *id)),
        None => setups.last(),
    }?;
    let mut bodies = setup.stock.bodies();
    bodies.retain(|b| left.contains(b));
    if bodies.is_empty() {
        return None;
    }
    let key = (app.session.uid, app.session.work_revision(), bodies);
    if let Some(kept) = UNCUT.with_borrow(|u| u.as_ref().filter(|(k, _)| *k == key).map(|(_, stock)| stock.clone())) {
        return Some(kept);
    }
    let st = crate::open_meshing::shown_world(app);
    let (mut positions, mut triangles, mut normals, mut edges) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for b in key.2.iter().filter_map(|name| st.body(name)) {
        let m = b.mesh();
        let from = u32::try_from(positions.len()).ok()?;
        positions.extend(m.positions.iter().map(|p| [p.x, p.y, p.z]));
        for t in m.triangle_indices() {
            triangles.push(t.map(|k| k + from));
            normals.push(t.map(|k| m.normals.get(k as usize).map_or([0.0; 3], |n| n.to_f32())));
        }
        for (_, line) in m.edges.iter().enumerate().filter(|(i, _)| m.shaded_edge_visible(*i)) {
            edges.extend(line.windows(2).filter_map(|w| match w {
                [a, b] => Some([[a.x, a.y, a.z], [b.x, b.y, b.z]]),
                _ => None,
            }));
        }
    }
    if triangles.is_empty() {
        return None;
    }
    let stock = Arc::new(ShownStock {
        operation: String::new(),
        positions: positions.into(),
        triangles: triangles.into(),
        normals: normals.into(),
        struck: Arc::default(),
        edges: edges.into(),
        cell: 0.0,
        finer: None,
        notes: Vec::new(),
    });
    // While a design just opened is still being read, some of its bodies may not be there yet.
    if !crate::open_meshing::framing(app) {
        UNCUT.set(Some((key, stock.clone())));
    }
    Some(stock)
}

/// Works out which stock this frame's model scene draws ([`add_to_scene`]); call it before the
/// model scene's key is taken.
pub(crate) fn prepare(app: &SolveApp, ctx: &egui::Context) {
    use std::hash::{Hash, Hasher};
    let plan = still(app, ctx).map(|stock| {
        let (colour, ppp) = (crate::prefs::cam_stock_colour(&app.preferences), ctx.pixels_per_point());
        let opacity = opacity(app);
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (Arc::as_ptr(&stock) as usize, colour, opacity, ppp.to_bits()).hash(&mut h);
        ScenePlan { document: app.session.document_id.clone(), key: h.finish(), stock, colour, opacity, ppp }
    });
    SCENE_PLAN.set(plan);
}

/// What [`add_to_scene`] draws, as one number, for the model scene's key.
pub(crate) fn scene_key(app: &SolveApp) -> u64 {
    SCENE_PLAN.with_borrow(|plan| plan.as_ref().filter(|p| p.document == app.session.document_id).map_or(0, |p| p.key))
}

/// The stock into the model scene: its faces toward the eye see-through over everything, and its
/// edges as lines ([`prepare`] says which stock).
pub(crate) fn add_to_scene(app: &SolveApp, sc: &mut crate::gpu::GpuScene) {
    SCENE_PLAN.with_borrow(|plan| {
        if let Some(p) = plan.as_ref().filter(|p| p.document == app.session.document_id) {
            scene_stock(sc, &p.stock, (p.colour, p.opacity), EDGE_WIDTH * p.ppp);
        }
    });
}

/// A stock into a scene: its faces in a colour, so many percent solid
/// ([`GpuScene::skin`](crate::gpu::GpuScene)), and its edges `width` pixels wide. The part hides the
/// edges behind it: every cut has some, and drawn through the part they covered it (George,
/// 2026-12-30), or shows them faint where the toolpaths' lines are
/// ([`GpuScene::skin_lines`](crate::gpu::GpuScene)). A section cuts all of it.
pub(crate) fn scene_stock(sc: &mut crate::gpu::GpuScene, stock: &ShownStock, (colour, opacity): (Color32, u8), width: f32) {
    let alpha = face_alpha(opacity);
    sc.skin_solid = opacity > TINT_MOST;
    let point = |k: u32| v(stock.positions.get(k as usize).copied().unwrap_or_default());
    let tokens = Tokens::get();
    // What ran into it last: a section's cut face takes the color of the first there.
    let left_by = |i: usize| stock.struck.get(i).copied().unwrap_or_default();
    let faces = |by| stock.triangles.iter().zip(stock.normals.iter()).enumerate().filter(move |(i, _)| left_by(*i) == by);
    for (i, (tri, normals)) in [Struck::No, Struck::Rubbed, Struck::Hit].into_iter().flat_map(faces) {
        let face = sc.color(face_color(stock, i, colour, &tokens, alpha));
        for (p, n) in tri.map(point).into_iter().zip(normals) {
            sc.skin_tri(p.to_f32(), *n, face);
        }
    }
    let edge = sc.color(crate::viewport::c4(colour));
    for [a, b] in stock.edges.iter() {
        sc.skin_line(v(*a).to_f32(), v(*b).to_f32(), edge, width);
    }
}

/// The slider that sets how solid the stock is, and the fixtures' Solid / See-through button for it, in the view's corner beside the fixtures' own
/// (`taken` is what stands there already): while a stock left after a toolpath, or one being cut in
/// Simulate, is drawn.
pub(crate) fn opacity_row(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, taken: &[egui::Rect]) {
    use crate::ui_kit;
    let played = crate::manufacture_playback_view::draws_stock(ui.ctx());
    if !played && still(app, ui.ctx()).is_none() {
        return;
    }
    let height = Tokens::get().control_height;
    let mut covers = crate::shell::covered_rects(app);
    covers.extend(app.viewport.layout.as_ref().map(|l| l.navigation));
    covers.extend(taken);
    let row = crate::manufacture_fixture_view::row_spot(painter.clip_rect(), &covers, egui::vec2(296.0, height));
    let mark = egui::Rect::from_center_size(row.left_center() + egui::vec2(12.0, 0.0), egui::vec2(18.0, 18.0));
    crate::icons::paint_icon(painter, mark, "cam_stock", 1.0);
    let place = egui::UiBuilder::new()
        .id_salt("cam_stock_opacity")
        .max_rect(egui::Rect::from_min_size(row.left_top() + egui::vec2(32.0, 0.0), egui::vec2(160.0, height)))
        .layout(egui::Layout::left_to_right(egui::Align::Center));
    let look = ui_kit::Slider { step: Some(1.0), format: |v| format!("{v:.0}%"), integer: true, ..Default::default() };
    let mut opacity = opacity(app);
    let moved = ui
        .scope_builder(place, |ui| ui_kit::slider(ui, &mut opacity, LEAST_OPACITY..=100, look))
        .inner
        .backing_on_hover_text(tr!("ui.cam.stock_opacity"));
    crate::scenario::publish_target("cam:stock-opacity", moved.rect);
    if moved.changed() {
        app.preferences.cam_stock_opacity = opacity;
        if opacity < 100 {
            app.preferences.cam_stock_see_through = opacity;
        }
        ui.ctx().request_repaint();
    }
    let button = egui::Rect::from_min_size(row.left_top() + egui::vec2(200.0, 0.0), egui::vec2(96.0, height));
    let label = if solid(app) { tr!("ui.cam.fix_view_see_through") } else { tr!("ui.cam.fix_view_solid") };
    let pressed =
        ui_kit::button_at(ui, "cam_stock_solid", button, label, ui_kit::Button::Normal).backing_on_hover_text(tr!("ui.cam.stock_solid_tip"));
    crate::scenario::publish_target("cam:stock-solid-view", pressed.rect);
    if pressed.clicked() {
        turn_solid(app, ui.ctx());
    }
}

/// Whether the stock is drawn fully solid.
fn solid(app: &SolveApp) -> bool {
    opacity(app) >= 100
}

/// One press between a solid stock and the see-through it was last at, as the fixtures' button does
/// (George, 2026-12-31: "I would like a see-through solid button, just like we have for the fixture").
fn turn_solid(app: &mut SolveApp, ctx: &egui::Context) {
    let back = app.preferences.cam_stock_see_through.clamp(LEAST_OPACITY, 99);
    app.preferences.cam_stock_opacity = if solid(app) { back } else { 100 };
    ctx.request_repaint();
}

/// That same button as an icon, beside the In-process stock box: the look a press gives.
pub(crate) fn solid_icon(app: &mut SolveApp, ui: &mut egui::Ui) {
    let side = crate::ui_kit::row_height();
    let (at, _) = ui.allocate_exact_size(egui::Vec2::splat(side), egui::Sense::hover());
    let icon = if solid(app) { "style_translucent" } else { "style_shaded" };
    let button = crate::ui_kit::icon_button_at(ui, at, icon, tr!("ui.cam.stock_solid_tip"));
    crate::scenario::publish_target("cam:stock-solid", button.rect);
    if button.clicked() {
        turn_solid(app, ui.ctx());
    }
}

/// Draws the stock where there is no graphics card to ([`add_to_scene`]), as in tests.
pub(crate) fn paint(app: &SolveApp, painter: &egui::Painter, proj: &Proj) {
    if app.viewport.gpu.is_some() {
        return;
    }
    let Some(stock) = still(app, painter.ctx()) else { return };
    paint_stock(painter, proj, &stock, (crate::prefs::cam_stock_colour(&app.preferences), opacity(app)));
}

/// Draws a stock in a colour, so many percent solid, its faces shaded by how squarely they face the eye,
/// back to front, and its edges as lines.
pub(crate) fn paint_stock(painter: &egui::Painter, proj: &Proj, stock: &ShownStock, (colour, opacity): (Color32, u8)) {
    let (_, eye) = proj.ray(proj.rect.center());
    if stock.triangles.len() <= MAX_DRAWN_TRIANGLES {
        let ctx = painter.ctx();
        let drawn = ctx.data_mut(|d| d.get_temp_mut_or_insert_with(drawn_id(), || Arc::new(Mutex::new(Drawn::default()))).clone());
        if let Ok(mut drawn) = drawn.lock() {
            let mesh = faces_mesh(&mut drawn, stock, proj, eye, colour, face_alpha(opacity));
            painter.add(egui::Shape::mesh(mesh));
        }
    }
    let edge = Stroke::new(EDGE_WIDTH, colour);
    for [a, b] in stock.edges.iter() {
        if let (Some(a), Some(b)) = (proj.to_screen(v(*a)), proj.to_screen(v(*b))) {
            painter.line_segment([a, b], edge);
        }
    }
}

#[cfg(test)]
#[path = "manufacture_stock_view_tests.rs"]
mod tests;
