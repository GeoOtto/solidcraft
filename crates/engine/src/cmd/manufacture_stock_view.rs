//! The in-process stock after an operation, for the view to draw (George, 2026-12-05: "I'm not
//! seeing in process stock"; again 2026-12-07). The setups the stock comes from are cut in order
//! (cam-sim `process::run_ends`) with the operations' toolpaths, made or taken from the session's,
//! and the material left after the picked operation becomes a shaded mesh in design coordinates,
//! with lines at the material's own edges (cam-sim `picture`).
//!
//! Display only: it is the closest picture of the stock (cam-sim's `Centre` model), never used to
//! decide anything. It is slow on a real part, so the window runs [`StockViewJob::run`] on a
//! thread of its own, from a copy of the session that shares its toolpaths.

use std::borrow::Cow;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub use solidcraft_cam_sim::Struck;
use solidcraft_cam_sim::process::{self, InProcessStock, OperationRun, ProcessOptions, SetupRun};
use solidcraft_cam_sim::{Bite, DexelStock, Obstacle, PlayedStock, RoundWall, SimError, StockPicture, round_walls};
use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{Operation, OperationKind, Setup, Stock, Strategy, Tool, Toolpath};
use solidcraft_kernel::Body;

use super::manufacture_same_part::same_part;
use super::manufacture_stock_check::{ReadStock, read_notes, stock_shapes, stock_solid};
use super::manufacture_toolpath::{
    CurrentRun, Frame, current_cut, current_made, current_toolpath_in, is_probing, setup_of_stock, shown_stocks, tool_of_stock, toolpath_until,
};
use crate::Session;

/// The most triangles drawn for a stock; a finer stock is worked out again on a coarser grid.
pub const MAX_SHOWN_TRIANGLES: usize = 600_000;

/// About the most columns a stock is drawn finer on: twelve times the grid it is first shown on, so
/// that holes and the ends of cuts on a big plate come out clean (George, 2026-12-30: "the level of
/// detail on the in-process stock here is not fine enough").
const FINE_COLUMNS: f64 = 3.0e6;

/// The finest such a grid gets, mm (about .008 in).
const FINEST: f64 = 0.2;

/// A grid not this much finer than the one drawn isn't worth working the stock out again.
const WORTH_IT: f64 = 0.75;

/// The grid `stock`, drawn with `triangles` triangles in all its vises, can be drawn finer on, mm:
/// `None` when it is about as fine as it gets, or a plain block. Surfaces cut in 3D take triangles
/// by the square of it, flats and holes fewer, so what is drawn there stays under
/// [`MAX_SHOWN_TRIANGLES`]. Goes by counts alone, never by the clock: every computer draws the same.
pub(crate) fn finer_cell(stock: &DexelStock, triangles: usize) -> Option<f64> {
    const BLOCK: usize = 12;
    let (nx, ny) = stock.dims();
    let share = ((nx * ny) as f64 / FINE_COLUMNS).max(triangles as f64 / (0.85 * MAX_SHOWN_TRIANGLES as f64)).sqrt();
    let cell = (stock.cell() * share).max(FINEST);
    (triangles > BLOCK && cell < WORTH_IT * stock.cell()).then_some(cell)
}

/// How many stocks as large as the largest are in hand at once while one is worked out: the one being
/// cut, what it was before, and what its picture is made of.
const IN_HAND: f64 = 4.0;

/// A finer grid a stock on screen can be worked out on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Finer {
    /// The grid, mm.
    pub cell: f64,
    /// The memory that takes, bytes: every setup's stock up to it is kept meanwhile.
    pub bytes: u64,
}

impl Finer {
    /// `stock`, drawn with `triangles` triangles, on the grid [`finer_cell`] gives it; `kept` are the
    /// stocks worked out with it, the grid and the bytes of each.
    pub(crate) fn of(stock: &DexelStock, triangles: usize, kept: impl IntoIterator<Item = (f64, usize)>) -> Option<Finer> {
        let cell = finer_cell(stock, triangles)?;
        let there = |(was, bytes): (f64, usize)| bytes as f64 * (was / cell).powi(2);
        let own = there((stock.cell(), stock.bytes()));
        let (all, most) = kept.into_iter().map(there).fold((0.0, own), |(all, most), b| (all + b, most.max(b)));
        Some(Finer { cell, bytes: (all + IN_HAND * most) as u64 })
    }

    /// [`Finer::of`] a `picture` of `stock` drawn in so many `vises`.
    pub(crate) fn of_picture(
        stock: &DexelStock,
        picture: &StockPicture,
        vises: usize,
        kept: impl IntoIterator<Item = (f64, usize)>,
    ) -> Option<Finer> {
        Finer::of(stock, picture.triangles.len() * vises, kept)
    }

    /// Whether the computer has the memory for it now with some to spare: a stock that takes the
    /// last of it could close the program, and the one on screen does.
    #[must_use]
    pub fn has_room(&self) -> bool {
        super::manufacture_memory::room_for(self.bytes)
    }
}

/// Runs `work` on half the cores: a finer picture of what is on screen already must not slow the
/// view down.
pub(crate) fn in_the_background<R>(work: impl FnOnce() -> R) -> R {
    solidcraft_cam_par::with_threads(solidcraft_cam_par::threads() / 2, work)
}

/// The stock after one operation, ready to draw.
#[derive(Clone, Debug, Default)]
pub struct ShownStock {
    /// The operation it is after, or the setup it is the start of.
    pub operation: String,
    /// The mesh's corners, design coordinates (mm).
    pub positions: Arc<[[f64; 3]]>,
    /// Three corners each, wound outward.
    pub triangles: Arc<[[u32; 3]]>,
    /// The direction each triangle's corners are shaded by, unit vectors.
    pub normals: Arc<[[[f32; 3]; 3]]>,
    /// The triangles left by something that ran into the stock without cutting it: a holder, the
    /// machine's spindle or a rapid, drawn red, or a rubbing shank, drawn orange. One for each
    /// triangle, or empty when there is none.
    pub struck: Arc<[Struck]>,
    /// The material's own edges as lines, design coordinates: never the steps of the grid.
    pub edges: Arc<[[[f64; 3]; 2]]>,
    /// The simulation's grid, mm: walls are within about this of where they are.
    pub cell: f64,
    /// The finer grid it can be worked out on once this one is on screen; `None` when it is as fine as
    /// it is drawn.
    pub finer: Option<Finer>,
    /// What it could not show, in words: an earlier operation with no toolpath, one the
    /// simulation could not follow. The stock then shows more material than there is.
    pub notes: Vec<String>,
}

/// Working out [`ShownStock`] for an operation, on any thread.
pub struct StockViewJob {
    session: Session,
    operation: String,
    bites: Arc<Bites>,
}

/// The moves of each operation that something but its tool's flutes met the stock on,
/// as a stock check found them.
pub type Bites = std::collections::BTreeMap<String, Met>;

/// Where one operation's tool met the stock with something but its flutes, each list in rising order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Met {
    pub moves: Vec<usize>,
    /// Those of them its shank was driven in on, not only rubbing: red as a holder's.
    pub driven: Vec<usize>,
}

/// Where the stock shown for `id` is taken: after an operation, by its setup's place and its own.
/// For a setup's id it is after all that setup cuts, so with no toolpath in it yet it is the
/// stock it starts from: its blank, or what the setup before it leaves.
fn place(mfg: &Manufacture, id: &str) -> Option<(usize, usize)> {
    mfg.find_operation(id).or_else(|| {
        let si = mfg.setups.iter().position(|su| su.id == id)?;
        Some((si, mfg.setups.get(si)?.operations.len()))
    })
}

/// The stock asked for and, when that was asked for too, the one its last toolpath was cut from.
#[derive(Clone, Debug)]
pub struct WorkedOut {
    pub stock: ShownStock,
    /// The stock before the last toolpath in `stock`: what is left to show when that one is edited.
    pub before: Option<ShownStock>,
    /// `stock` with the bites asked for ([`StockViewJob::with_bites`]) out of it, for the view alone:
    /// `None` where they leave it as it is.
    pub bitten: Option<ShownStock>,
    /// How many toolpaths were cut to get it: the others' cuts were at hand.
    pub cut: usize,
    /// The last operation cut from `stock`, if any.
    last: Option<String>,
}

impl WorkedOut {
    /// What `stock` and `before` were made from, asked with `from`: only up to the last operation
    /// that is cut from it, since one nothing could be made for leaves the stock as it was. `None`
    /// when that one's toolpath was made after `from` was asked.
    #[must_use]
    pub fn made_from(&self, from: &StockToolpaths) -> Option<(StockToolpaths, Option<StockToolpaths>)> {
        let last = self.last.as_deref();
        Some((from.at(last, false)?, last.and_then(|id| from.at(Some(id), true))))
    }
}

/// Starts the stock after `operation`, or for a setup by its id ([`place`]): refused at once when
/// there is neither.
///
/// # Errors
/// An operation or a setup that is not in the program, or an operation that is suppressed.
pub fn begin_stock_view(s: &Session, operation: &str) -> Result<StockViewJob, String> {
    let mfg = &s.doc.manufacture;
    let (si, oi) = place(mfg, operation).ok_or_else(|| format!("no operation {operation:?}"))?;
    if mfg.setups[si].operations.get(oi).is_some_and(|o| o.suppressed) {
        return Err("the toolpath is suppressed: it cuts nothing".into());
    }
    Ok(StockViewJob { session: s.scratch(), operation: operation.to_string(), bites: Arc::default() })
}

/// What the stock after an operation is made from ([`stock_toolpaths`]).
#[derive(Clone, Debug, Default)]
pub struct StockToolpaths {
    /// Another number whenever the stock it starts from, or one of the toolpaths it is cut with,
    /// is made, changed or goes out of date.
    pub key: u64,
    /// Whether an operation that cuts has no current toolpath, so its cut would be missing.
    pub missing: bool,
    /// The key as it stands at the start and after each toolpath in turn, up to the first
    /// operation that has none.
    steps: Vec<u64>,
    /// The operation each step but the first is after.
    operations: Vec<String>,
    /// The bodies the setups' stocks are, with the shapes they have.
    bodies: Vec<Body>,
    /// Drawn in several vises, which the steps don't say the places of.
    several: bool,
}

impl StockToolpaths {
    /// Whether a stock made from `earlier` still stands: it starts from the same stock and every
    /// toolpath cut from it is still current and in its place. It may lack the cuts that come
    /// after those; it never shows one that is out of date.
    #[must_use]
    pub fn still_holds(&self, earlier: &StockToolpaths) -> bool {
        self.held_up_to(earlier).is_some()
    }

    /// Whether a toolpath cuts it, or is to: without one it is there in a moment.
    #[must_use]
    pub fn is_cut(&self) -> bool {
        self.missing || self.steps.len() > 1
    }

    /// How many toolpaths a stock made from `earlier` is cut with, when it still stands
    /// ([`StockToolpaths::still_holds`]): the more, the nearer it is to this one.
    #[must_use]
    pub fn held_up_to(&self, earlier: &StockToolpaths) -> Option<usize> {
        self.steps.iter().position(|k| *k == earlier.key).filter(|_| self.same_bodies(earlier))
    }

    /// How many toolpaths there are to cut it with.
    #[must_use]
    pub fn count(&self) -> usize {
        self.operations.len()
    }

    /// What the stock before the last toolpath there is was made from; `None` with no toolpath.
    #[must_use]
    pub fn before_last(&self) -> Option<StockToolpaths> {
        self.operations.len().checked_sub(1).and_then(|n| self.cut_with(n))
    }

    /// Whether the picture of a stock with exactly these toolpaths is the same after an edit of
    /// something else: it is, but where the places of several vises are read too.
    #[must_use]
    pub fn tells_all(&self) -> bool {
        !self.several
    }

    /// The operations with a toolpath, in the order they run.
    pub fn cut_by(&self) -> impl Iterator<Item = &str> {
        self.operations.iter().map(String::as_str)
    }

    /// What the stock after `operation` was made from, `None` when it has no toolpath here.
    #[must_use]
    pub fn after(&self, operation: &str) -> Option<StockToolpaths> {
        self.at(Some(operation), false)
    }

    /// What the stock after `operation` was made from, `before` it when that is asked for; before any
    /// when there is no operation.
    fn at(&self, operation: Option<&str>, before: bool) -> Option<StockToolpaths> {
        let Some(id) = operation else { return self.cut_with(0) };
        let i = self.operations.iter().position(|o| o == id)?;
        self.cut_with(if before { i } else { i + 1 })
    }

    /// The same with its first `toolpaths` toolpaths only.
    fn cut_with(&self, toolpaths: usize) -> Option<StockToolpaths> {
        let steps = self.steps.get(..=toolpaths)?.to_vec();
        let operations = self.operations.get(..toolpaths)?.to_vec();
        Some(StockToolpaths { key: *steps.last()?, missing: false, steps, operations, bodies: self.bodies.clone(), several: self.several })
    }

    fn same_bodies(&self, other: &StockToolpaths) -> bool {
        self.bodies.len() == other.bodies.len() && self.bodies.iter().zip(&other.bodies).all(|(a, b)| same_part(a, b))
    }
}

impl PartialEq for StockToolpaths {
    fn eq(&self, other: &StockToolpaths) -> bool {
        self.missing == other.missing && self.steps == other.steps && self.same_bodies(other)
    }
}

/// What the stock after `operation`, or for a setup by its id, is made from now: the stock its setup starts from, and the
/// toolpaths the session has of every live operation up to it and of the setups its stock comes
/// from. None is made. Each call checks the operations' keys, so ask it when the design's revision
/// or [`toolpaths_made`](super::manufacture_toolpath::toolpaths_made) changes, not every frame.
pub fn stock_toolpaths(s: &Session, operation: &str) -> StockToolpaths {
    let mfg = &s.doc.manufacture;
    let st = s.world_state().ok();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut out = StockToolpaths::default();
    s.uid.hash(&mut h);
    if let Some((si, oi)) = place(mfg, operation)
        && let Ok(chain) = chain(&mfg.setups, si)
    {
        let live = |k: usize| mfg.setups.get(k).into_iter().flat_map(move |su| cut_before(su, (k == si).then_some(oi)));
        // Every setup's own stock first: a change to one is a change to all that is cut from it.
        for su in chain.iter().filter_map(|k| mfg.setups.get(*k)) {
            setup_of_stock(su).hash(&mut h);
            out.several |= su.runs().len() > 1;
            out.bodies.extend(su.stock.bodies().iter().filter_map(|b| st.as_deref()?.body(b).map(|m| m.body.clone())));
        }
        out.steps.push(h.finish());
        for o in chain.iter().flat_map(|k| live(*k)).filter(|o| !cuts_nothing(o)) {
            let Some(cut) = current_cut(s, st.as_deref(), &o.id) else {
                out.missing = true;
                break;
            };
            (&o.id, cut, mfg.tool(&o.tool).and_then(tool_of_stock)).hash(&mut h);
            out.steps.push(h.finish());
            out.operations.push(o.id.clone());
        }
    }
    out.key = out.steps.last().copied().unwrap_or_default();
    out
}

/// Where the stock after operation `oi` of setup `si` stops being known: the first live operation
/// that cuts and has no current toolpath, or that operation itself.
fn known_up_to(s: &Session, st: &solidcraft_doc::ModelState, si: usize, oi: usize) -> Result<(usize, usize), String> {
    let setups = &s.doc.manufacture.setups;
    for k in chain(setups, si)? {
        let Some(su) = setups.get(k) else { continue };
        let last = if k == si { oi + 1 } else { su.operations.len() };
        let first = su.operations.iter().take(last).position(|o| !o.suppressed && !cuts_nothing(o) && current_made(s, Some(st), &o.id).is_none());
        if let Some(i) = first {
            return Ok((k, i));
        }
    }
    Ok((si, oi))
}

/// Whether `op` takes nothing from the stock whatever its toolpath: a probe, or a Manual NC entry.
/// One not made yet, or out of date, leaves the stock as right as it was (Verify Vera, 2026-12-23).
fn cuts_nothing(op: &Operation) -> bool {
    is_probing(op)
        || matches!(op.kind, OperationKind::ThreeAxis(Strategy::ManualNc(_)) | OperationKind::Positional { strategy: Strategy::ManualNc(_), .. })
}

/// The live operations of `su`, up to and including `upto` when it is given.
fn cut_before(su: &Setup, upto: Option<usize>) -> impl Iterator<Item = &Operation> {
    let ops = upto.and_then(|oi| su.operations.get(..=oi)).unwrap_or(&su.operations);
    ops.iter().filter(|o| !o.suppressed)
}

/// What a stopped job answers.
pub const STOPPED: &str = "stopped";

impl StockViewJob {
    /// The operation it is for, or the setup.
    pub fn operation(&self) -> &str {
        &self.operation
    }

    /// The same, to show as well where the tools ran into the stock on the moves of `bites`
    /// ([`WorkedOut::bitten`]; George, 2026-12-31: "a little red divot where the holder was hitting").
    #[must_use]
    pub fn with_bites(self, bites: Arc<Bites>) -> StockViewJob {
        StockViewJob { bites, ..self }
    }

    /// Works it out; `stop` is asked between operations and inside the simulation.
    ///
    /// # Errors
    /// Stopped ([`STOPPED`]), a stock that cannot be made, or one with no material left.
    pub fn run(self, stop: &AtomicBool) -> Result<ShownStock, String> {
        self.on(None, false, stop).map(|w| w.stock)
    }

    /// The same, and with `before` the stock its last toolpath was cut from.
    ///
    /// # Errors
    /// As [`StockViewJob::run`].
    pub fn run_with(self, before: bool, stop: &AtomicBool) -> Result<WorkedOut, String> {
        self.on(None, before, stop)
    }

    /// As [`StockViewJob::run_with`], for a stock nobody waits for yet.
    ///
    /// # Errors
    /// As [`StockViewJob::run`].
    pub fn run_quietly(self, stop: &AtomicBool) -> Result<WorkedOut, String> {
        in_the_background(|| self.on(None, false, stop))
    }

    /// The same stock on the finer grid its first picture asks for ([`ShownStock::finer`]).
    ///
    /// # Errors
    /// As [`StockViewJob::run`], and a stock with too much detail to draw that fine: the first
    /// picture stays.
    pub fn run_finer(self, cell: f64, stop: &AtomicBool) -> Result<WorkedOut, String> {
        in_the_background(|| self.on(Some(cell), false, stop))
    }

    /// The stock on cam-sim's own grid, coarser if that has too much detail to draw, or on `finer`.
    fn on(&self, finer: Option<f64>, with_before: bool, stop: &AtomicBool) -> Result<WorkedOut, String> {
        let cancel = || stop.load(Ordering::Relaxed);
        let s = &self.session;
        let st = s.world_state().map_err(|e| e.to_string())?;
        let mfg = &s.doc.manufacture;
        let (si, oi) = place(mfg, &self.operation).ok_or_else(|| format!("no operation {:?}", self.operation))?;
        // Only what is made already: the display never makes a toolpath, least of all one whose
        // Generate the person has just stopped. It ends at the first operation without a current
        // one: what comes after would be cut from a stock that is no longer there (George,
        // 2026-12-23: "it should not show the old in process stock").
        let (at, upto) = known_up_to(s, &st, si, oi)?;
        let gathered = gather(s, &st, at, Some(upto), Toolpaths::Kept, &cancel)?;
        let mut notes = gathered.notes.clone();
        if (at, upto) != (si, oi) {
            notes.push("The toolpaths after it are not cut from the in-process stock until it has one".into());
        }
        let (runs, bodies, made) = (gathered.runs(), gathered.bodies(), gathered.made(mfg));
        let shapes: Vec<(String, Body)> = runs.iter().flat_map(|r| stock_shapes(&st, &r.setup.stock)).collect();
        let last_of = |runs: &[SetupRun<'_>]| runs.iter().flat_map(|r| &r.operations).next_back().map(|o| o.toolpath.operation.clone());
        let last = last_of(&runs);
        // All but the last toolpath of the setup asked for, when it has one.
        let mut fewer = gathered.runs();
        let fewer = (with_before && fewer.last_mut().is_some_and(|r| r.operations.pop().is_some())).then_some(fewer);
        let setup = mfg.setups.get(at).ok_or("the setup is not in the program")?;
        let mut cell = finer;
        // A stock too fine to draw is worked out again on a grid twice as coarse, twice at most.
        for _ in 0..if finer.is_some() { 1 } else { 3 } {
            // Drawn with the dovetail's undercut; the stock the run worked with is untouched.
            let picture = |runs: &[SetupRun<'_>], stock: &InProcessStock| {
                let round = round_walls(runs, &stock.frame, ProcessOptions::default().sim.chord_tol);
                drawn(gathered.tenon(), stock).dexels.round_picture(MAX_SHOWN_TRIANGLES, &round).map(|p| p.moved(&stock.frame))
            };
            // The run ends with the operation asked for, so its stock is the last setup's end.
            let (begun, done, cut) = shown_stocks(s, &setup.id, &made, &shapes, &bodies, (cell, finer.is_some()), &cancel)?;
            let before = begun.as_ref().zip(fewer.as_ref()).and_then(|(e, f)| {
                let stock = e.after_setup(&setup.id)?;
                let mut these = notes.clone();
                these.extend(run_notes(mfg, e));
                let left = last_of(f).unwrap_or_else(|| setup.id.clone());
                let shown = in_every_vise(s, at, shown(&left, picture(f, stock).ok()?, stock.dexels.cell(), these));
                Some(ShownStock { finer: Finer::of(&stock.dexels, shown.triangles.len(), kept_grids(e)), ..shown })
            });
            if !done.complete || cancel() {
                return Err(STOPPED.into());
            }
            let mut these = notes.clone();
            these.extend(run_notes(mfg, &done));
            // The picked operation itself may have been left out (no toolpath yet): the stock is
            // then the one after the last operation before it that cut, or the uncut stock.
            let stock = done.after_setup(&setup.id).ok_or_else(|| {
                let why = done.not_run.iter().find(|n| n.setup == setup.id).map_or("", |n| n.why.as_str());
                if why.is_empty() {
                    "this setup's in-process stock could not be worked out".to_string()
                } else {
                    format!("this setup's in-process stock could not be worked out: {why}")
                }
            })?;
            let used = stock.dexels.cell();
            match picture(&runs, stock) {
                Ok(picture) => {
                    let shown = in_every_vise(s, at, shown(&self.operation, picture, used, these));
                    let finer = if finer.is_none() { Finer::of(&stock.dexels, shown.triangles.len(), kept_grids(&done)) } else { None };
                    let shown = ShownStock { finer, ..shown };
                    let bitten = self.bitten(&runs, stock, gathered.tenon(), &cancel).map(|p| ShownStock {
                        finer: shown.finer,
                        ..in_every_vise(s, at, ShownStock { notes: Vec::new(), ..p })
                    });
                    if cancel() {
                        return Err(STOPPED.into());
                    }
                    return Ok(WorkedOut { stock: shown, before, bitten, cut, last });
                }
                Err(SimError::TooMuchWork(_)) => cell = Some(used * 2.0),
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("the in-process stock has too much detail to draw".into())
    }

    /// `stock`, what `runs` leave, with the bites asked for out of it and what left each face. `None`
    /// with none, and where it has too much detail to draw: the stock itself is shown then.
    fn bitten(&self, runs: &[SetupRun<'_>], stock: &InProcessStock, tenon: Option<DrawnTenon>, cancel: &dyn Fn() -> bool) -> Option<ShownStock> {
        if self.bites.is_empty() {
            return None;
        }
        let mfg = &self.session.doc.manufacture;
        let all: Vec<usize> = (0..mfg.setups.len()).collect();
        let spindles = super::manufacture_stock_check::spindles(mfg, &all);
        let mut bites: Vec<Bite<'_>> = Vec::new();
        for r in runs {
            for o in &r.operations {
                if let Some(Met { moves, driven }) = self.bites.get(&o.toolpath.operation).filter(|m| !m.moves.is_empty()) {
                    bites.push(Bite { toolpath: o.toolpath, tool: o.tool, setup: r.setup, spindle: spindles.get(&r.setup.id), moves, driven });
                }
            }
        }
        let played = solidcraft_cam_sim::bitten(stock, &bites, &ProcessOptions::default(), cancel)?;
        let round = round_walls(runs, &stock.frame, ProcessOptions::default().sim.chord_tol);
        played_picture(&self.operation, (&played, &round), tenon, (1, MAX_SHOWN_TRIANGLES), |_, _| None).ok()
    }
}

/// A stock and what ran into it drawn from every `by`th column, in at most `most` triangles, with
/// what left each of them.
pub(crate) fn played_picture(
    operation: &str,
    (played, round): (&PlayedStock, &[RoundWall]),
    tenon: Option<DrawnTenon>,
    (by, most): (usize, usize),
    finer: impl FnOnce(&DexelStock, &StockPicture) -> Option<Finer>,
) -> Result<ShownStock, SimError> {
    fn thinned(s: &DexelStock, by: usize) -> Cow<'_, DexelStock> {
        if by > 1 { Cow::Owned(s.thinned(by)) } else { Cow::Borrowed(s) }
    }
    let (stock, drawn) = (&played.stock, drawn(tenon, &played.stock));
    let dexels = thinned(&drawn.dexels, by);
    let picture = dexels.round_picture(most, round)?;
    let rubbed = played.rubbed.as_ref().map(|r| thinned(r, by));
    let struck = played.untouched.as_ref().map(|u| picture.struck(&thinned(&stock.dexels, by), &thinned(u, by), rubbed.as_deref()));
    let finer = finer(&dexels, &picture);
    Ok(ShownStock { struck: struck.unwrap_or_default().into(), finer, ..shown(operation, picture.moved(&drawn.frame), dexels.cell(), Vec::new()) })
}

/// The grid and the bytes of each setup's stock a run keeps ([`Finer::of`]).
fn kept_grids(done: &process::ProcessEnds) -> impl Iterator<Item = (f64, usize)> + '_ {
    done.setups.iter().map(|e| (e.end.dexels.cell(), e.end.dexels.bytes()))
}

/// Two shown stocks as one.
pub(crate) fn joined(mut all: ShownStock, more: &ShownStock) -> ShownStock {
    let base = u32::try_from(all.positions.len()).unwrap_or(u32::MAX);
    let positions: Vec<[f64; 3]> = all.positions.iter().chain(more.positions.iter()).copied().collect();
    let triangles: Vec<[u32; 3]> = all.triangles.iter().copied().chain(more.triangles.iter().map(|t| t.map(|k| k.saturating_add(base)))).collect();
    let normals: Vec<[[f32; 3]; 3]> = all.normals.iter().chain(more.normals.iter()).copied().collect();
    let edges: Vec<[[f64; 3]; 2]> = all.edges.iter().chain(more.edges.iter()).copied().collect();
    if !(all.struck.is_empty() && more.struck.is_empty()) {
        let of = |one: &ShownStock| (0..one.triangles.len()).map(|k| one.struck.get(k).copied().unwrap_or_default()).collect::<Vec<_>>();
        all.struck = [of(&all), of(more)].concat().into();
    }
    all.positions = positions.into();
    all.triangles = triangles.into();
    all.normals = normals.into();
    all.edges = edges.into();
    all
}

/// A shown stock moved rigidly from frame `from` to frame `to` (design coordinates): what is at
/// a point of `from` is put at the same point of `to`.
pub(crate) fn moved_stock(one: &ShownStock, from: &Frame, to: &Frame) -> ShownStock {
    let moved = |p: [f64; 3]| to.point_out(from.point_in(p));
    let positions: Vec<[f64; 3]> = one.positions.iter().map(|p| moved(*p)).collect();
    let edges: Vec<[[f64; 3]; 2]> = one.edges.iter().map(|e| e.map(moved)).collect();
    let turned = |n: [f32; 3]| to.dir_out(from.dir_in(n.map(f64::from))).map(|v| v as f32);
    let normals: Vec<[[f32; 3]; 3]> = one.normals.iter().map(|t| t.map(turned)).collect();
    ShownStock { positions: positions.into(), normals: normals.into(), edges: edges.into(), ..one.clone() }
}

/// The stock in every vise setup `si` cuts a copy in (several parts per run): the
/// holding vise's stock, and each copy at the same point of its own program, moved into its
/// vise. A vise left out of the runs is not drawn; one that cannot be placed is said.
fn in_every_vise(s: &Session, si: usize, one: ShownStock) -> ShownStock {
    let mfg = &s.doc.manufacture;
    let Some(setup) = mfg.setups.get(si) else { return one };
    let setup = solidcraft_doc::manufacture::setup_for_readers(&mfg.setups, &super::manufacture_stock_joint::follow(s, setup));
    if setup.runs().len() < 2 {
        return one;
    }
    let Ok(wcs) = Frame::of_wcs(&setup.wcs) else { return one };
    let runs = super::manufacture_runs::Runs::of(s, &setup, &mut Vec::new());
    let mut out = one.clone();
    out.notes.extend(runs.unplaced().iter().map(|n| format!("the copy in {n} is not shown: its vise could not be placed")));
    for (_, _, m) in runs.placed().skip(1) {
        let to = Frame { origin: wcs.point_out(m.origin), x: wcs.dir_out(m.x), y: wcs.dir_out(m.y), z: wcs.dir_out(m.z) };
        out = joined(out, &moved_stock(&one, &wcs, &to));
    }
    out
}

/// What a run of the stock could not do, in shop words: operations it could not simulate, moves
/// it could not follow (left out, so their cuts are not in the stock), and setups whose stock could
/// not be made. Nothing a run leaves out may pass without a word (George's go-through rule: the
/// stock is still shown, and the programmer is told what it lacks).
pub(crate) fn run_notes(mfg: &Manufacture, done: &process::ProcessEnds) -> Vec<String> {
    let op_name = |id: &str| mfg.find_operation(id).map_or(id.to_string(), |(a, b)| mfg.setups[a].operations[b].name.clone());
    let mut out = Vec::new();
    for n in &done.not_run {
        let name = mfg.setup(&n.setup).map_or(n.setup.clone(), |su| su.name.clone());
        out.push(format!("setup '{name}' could not be simulated, so none of its cuts are in the in-process stock ({})", n.why));
    }
    for ss in &done.setups {
        for op in &ss.operations {
            match &op.report {
                // A probe cuts nothing, so the stock lacks nothing of it.
                Err(_) if mfg.find_operation(&op.operation).is_some_and(|(a, b)| is_probing(&mfg.setups[a].operations[b])) => {}
                Err(_) => out.push(format!(
                    "'{}' could not be followed to its end, so the in-process stock shows only part of its cut",
                    op_name(&op.operation)
                )),
                Ok(r) => {
                    if let Some(first) = r.left_out.first() {
                        let n = first.move_index + 1;
                        let what = match r.left_out.len() - 1 {
                            0 => format!("move {n} could not be followed and is not cut"),
                            more => format!("move {n} and {more} more could not be followed and are not cut"),
                        };
                        out.push(format!("'{}': {what} ({})", op_name(&op.operation), first.why));
                    }
                }
            }
        }
    }
    out
}

/// The setups a stock comes from with their operations' toolpaths and tools, and the solids of
/// the bodies their stocks name: what cam-sim needs to cut them in order.
pub(crate) struct Gathered<'a> {
    made: Vec<(&'a Setup, Vec<(Arc<Toolpath>, &'a Tool)>)>,
    solids: Vec<ReadStock>,
    /// The operations left out, each named in shop words.
    pub(crate) notes: Vec<String>,
}

/// A dovetail tenon to show on a drawn stock: the box it is on and its sizes, in the frame of
/// the first setup of the chain (the frame the stock keeps through the setups after it).
///
/// DISPLAY ONLY. The simulated stock keeps the wedges beside a tenon as material on purpose
/// (the safe side for every check); this takes them out of the copy that is turned into the
/// picture, and of nothing else.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DrawnTenon {
    min: [f64; 3],
    max: [f64; 3],
    tenon: solidcraft_doc::manufacture::model::Tenon,
}

impl DrawnTenon {
    /// The stock to draw for `stock`: the same, with the tenon's undercut showing.
    pub(crate) fn draw(&self, stock: &InProcessStock) -> InProcessStock {
        InProcessStock { dexels: stock.dexels.drawn_with_tenon(self.min, self.max, &self.tenon), frame: stock.frame }
    }
}

/// The stock to draw for `stock`, with `tenon`'s undercut when there is one.
pub(crate) fn drawn(tenon: Option<DrawnTenon>, stock: &InProcessStock) -> Cow<'_, InProcessStock> {
    match tenon {
        Some(t) => Cow::Owned(t.draw(stock)),
        None => Cow::Borrowed(stock),
    }
}

impl Gathered<'_> {
    /// The dovetail tenon on the blank the chain starts from, to show on the drawn stock.
    pub(crate) fn tenon(&self) -> Option<DrawnTenon> {
        match &self.made.first()?.0.stock {
            Stock::Box { min, max, tenon: Some(tenon) } => Some(DrawnTenon { min: *min, max: *max, tenon: *tenon }),
            _ => None,
        }
    }

    /// The same as [`shown_stocks`] asks them, each setup by its place in `mfg`.
    fn made<'b>(&'b self, mfg: &Manufacture) -> Vec<(usize, Vec<CurrentRun<'b>>)> {
        let of = |setup: &Setup| mfg.setups.iter().position(|su| su.id == setup.id);
        let run = |(t, tool): &'b (Arc<Toolpath>, &Tool)| (t.clone(), *tool, t.operation.as_str());
        self.made.iter().filter_map(|(setup, ops)| Some((of(setup)?, ops.iter().map(run).collect()))).collect()
    }

    /// The setups in the order they run, the last one the setup asked for.
    pub(crate) fn runs(&self) -> Vec<SetupRun<'_>> {
        self.made
            .iter()
            .map(|(setup, ops)| SetupRun { setup, operations: ops.iter().map(|(t, tool)| OperationRun { toolpath: t, tool }).collect() })
            .collect()
    }

    /// The solids of the stock bodies, by body.
    pub(crate) fn bodies(&self) -> Vec<(&str, &(dyn Obstacle + Sync))> {
        self.solids.iter().map(|r| (r.name.as_str(), &*r.solid as &(dyn Obstacle + Sync))).collect()
    }
}

/// Where [`gather`] gets an operation's toolpath.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Toolpaths<'a> {
    /// The session's, made now when it has no current one, until this is set.
    Made(&'a AtomicBool),
    /// The session's current ones only: an operation without one is named in the notes.
    Kept,
}

/// Gathers setup `si` and the setups its stock comes from: every live operation of the earlier
/// ones, and of `si` up to and including operation `upto` (all of them when `None`), with the
/// toolpaths `toolpaths` says. An operation with no tool or no toolpath is left out and named in
/// the notes. `cancel` is asked before each operation.
///
/// # Errors
/// Stopped ([`STOPPED`]), a stock chain that is broken, or a stock body that is gone.
pub(crate) fn gather<'a>(
    s: &'a Session,
    st: &solidcraft_doc::ModelState,
    si: usize,
    upto: Option<usize>,
    toolpaths: Toolpaths<'_>,
    cancel: &dyn Fn() -> bool,
) -> Result<Gathered<'a>, String> {
    let mfg = &s.doc.manufacture;
    let chain = chain(&mfg.setups, si)?;
    let mut notes = Vec::new();
    let mut made: Vec<(&Setup, Vec<(Arc<Toolpath>, &Tool)>)> = Vec::new();
    for &k in &chain {
        let Some(su) = mfg.setups.get(k) else { continue };
        let mut runs = Vec::new();
        for o in cut_before(su, upto.filter(|_| k == si)) {
            if cancel() {
                return Err(STOPPED.into());
            }
            // The display has no use for one that cuts nothing, made or not.
            if matches!(toolpaths, Toolpaths::Kept) && cuts_nothing(o) {
                continue;
            }
            let Some(tool) = mfg.tool(&o.tool) else {
                notes.push(format!("'{}' has no tool in the job's tool list, so the in-process stock is shown without its cut", o.name));
                continue;
            };
            // An operation nothing could be made for has an empty toolpath saying why
            // (`FindingKind::NotMade`): it cuts nothing, so it is named like one with none.
            let found = match toolpaths {
                Toolpaths::Made(stop) => toolpath_until(s, st, &o.id, stop).ok().map(|(t, _, _)| t),
                Toolpaths::Kept => current_toolpath_in(s, st, &o.id),
            };
            // Stopped while it was being made: that is no toolpath it cannot have.
            if found.is_none() && cancel() {
                return Err(STOPPED.into());
            }
            let made =
                found.filter(|t| !t.findings.iter().any(|f| matches!(f.kind, solidcraft_doc::manufacture::model::FindingKind::NotMade { .. })));
            match made {
                Some(t) => runs.push((t, tool)),
                // Why it has none is on the operation's own row; here it is said in shop words.
                None => notes.push(format!("'{}' has no toolpath yet, so the in-process stock is shown without its cut", o.name)),
            }
        }
        made.push((su, runs));
    }
    let mut solids = Vec::new();
    for &k in &chain {
        if let Some(su) = mfg.setups.get(k) {
            solids.extend(stock_solid(st, &su.stock)?);
        }
    }
    notes.extend(read_notes(&solids));
    Ok(Gathered { made, solids, notes })
}

/// The setups the stock of setup `si` comes from, earliest first.
fn chain(setups: &[Setup], si: usize) -> Result<Vec<usize>, String> {
    let mut out = vec![si];
    let mut at = si;
    while let Stock::FromSetup { setup, .. } = &setups[at].stock {
        at =
            setups.iter().position(|s| s.id == *setup).ok_or_else(|| format!("the stock comes from setup {setup:?}, which is not in the program"))?;
        if out.contains(&at) {
            return Err("the setups' stocks come round in a loop".into());
        }
        out.push(at);
    }
    out.reverse();
    Ok(out)
}

pub(crate) fn shown(operation: &str, p: StockPicture, cell: f64, notes: Vec<String>) -> ShownStock {
    ShownStock {
        operation: operation.to_string(),
        positions: p.positions.into(),
        triangles: p.triangles.into(),
        normals: p.normals.into(),
        struck: Arc::default(),
        edges: p.lines.into(),
        cell,
        finer: None,
        notes,
    }
}

#[cfg(test)]
#[path = "manufacture_stock_view_tests.rs"]
pub(crate) mod tests;
