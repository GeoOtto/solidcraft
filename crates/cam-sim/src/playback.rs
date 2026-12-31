//! Playback: one setup's toolpaths as motion in time, and the stock as it stands at any moment
//! of it. For a picture only (the tool moving over the stock it has cut so far): nothing here
//! checks anything, and a clean playback is not a passed simulation.
//!
//! The clock is a display clock: a feed span takes its length over its feed, a rapid its length
//! over the rapid rate, and dwells and tool changes take no time. The stock is cut with the tool
//! as it is ([`StockModel::Centre`](crate::StockModel)), span by span in order, so the stock at
//! the end is the one [`process::run`](crate::process::run) leaves after the setup, less what ran
//! into it: where the shank, the holder, the machine's spindle or any of them on a rapid goes
//! through material, the picture has it gone, and [`PlayedStock::untouched`] tells which that was
//! (George, 2026-12-24: "It doesn't even remove the stock where it's colliding").
//!
//! Going back in time never cuts again from the start: copies of the stock (keyframes) are kept
//! along the way, and [`Playback::stock_at`] copies the nearest one before the asked time and cuts
//! on from there. A keyframe is the exact stock after a whole number of spans, so the answer is
//! the same whichever keyframes exist.

use std::sync::{Mutex, PoisonError, RwLock};

use solidcraft_cam_model::{Setup, Tool, Toolpath};
use solidcraft_math::{Rigid3, Vec3, Vec3Geom};

use crate::cutter::{Cutter, ToolPart};
use crate::head::{Head, SpindleShape};
use crate::motion::{Pose, Span, spans_through};
use crate::process::{InProcessStock, ProcessOptions, SetupRun, StockModel, into_stock, run_ends, start_stock};
use crate::round::{RoundWalls, round_walls};
use crate::stock::{DexelStock, Was};
use crate::{MAX_POSES, Obstacle, RoundWall, SimError};

/// The longest one span may take on the display clock, seconds (a day). A span that would take
/// longer (a feed that is next to nothing) is played at the rapid rate instead and noted.
const LONGEST_SPAN: f64 = 86_400.0;

/// How many spans are cut on every core at once between asking to stop.
const CUT_BATCH: usize = 2048;

/// How many copies of a stock part cut are planned in the memory of one whole stock.
const COPIES_A_STOCK: usize = 4;

/// How a [`Playback`] is built.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackOptions {
    /// The stock's grid and the chord tolerance, as for [`process::run`](crate::process::run).
    /// Its `model` is not read: playback always cuts with the tool as it is.
    pub process: ProcessOptions,
    /// The speed rapids are played at, mm/min.
    pub rapid_rate: f64,
    /// The speed a tool that tilts is played at, degrees/min: a span takes the longer of its
    /// travel's time and its tilt's, so a tilt in place takes time too.
    pub rotary_rate: f64,
    /// The most memory the kept copies of the stock may take, bytes (estimated): a cap. The
    /// uncut stock is always kept and is not counted.
    pub keyframe_bytes: usize,
}

impl Default for PlaybackOptions {
    fn default() -> Self {
        PlaybackOptions { process: ProcessOptions::default(), rapid_rate: 20_000.0, rotary_rate: 3_000.0, keyframe_bytes: 256 << 20 }
    }
}

/// One operation of the played setup, in time.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayedOp {
    /// The operation's id (its toolpath's `operation`).
    pub operation: String,
    /// When it starts and ends, seconds from the setup's start.
    pub start: f64,
    pub end: f64,
    /// Its spans among the playback's: the first, and one past the last.
    first: usize,
    last: usize,
    /// The tool as it cuts and is drawn.
    cutter: Cutter,
    /// What runs into the stock without cutting ([`Cutter::as_struck`]).
    struck: StruckBy,
    /// The machine's spindle and head over the tool.
    head: Option<Head>,
}

/// The stock at a moment of the playback.
#[derive(Clone, Debug)]
pub struct PlayedStock {
    /// The material left, less what ran into it.
    pub stock: InProcessStock,
    /// The same stock had only the flutes on feeds cut it; `None` while nothing else has.
    pub untouched: Option<DexelStock>,
    /// The same stock had the flutes cut it and the shank rubbed it, and nothing worse: `None` while
    /// a shank on a feed is all that ran into it.
    pub rubbed: Option<DexelStock>,
}

/// What of a tool runs into the stock without cutting it, each as one thing that takes it away.
#[derive(Clone, Debug, PartialEq)]
struct StruckBy {
    /// Its shank on a feed: it rubs.
    shank: Option<Cutter>,
    /// Its holder on a feed.
    holder: Option<Cutter>,
    /// All of it on a rapid.
    rapid: Option<Cutter>,
}

impl StruckBy {
    fn of(cutter: &Cutter) -> StruckBy {
        StruckBy {
            shank: cutter.as_struck(|p| p == ToolPart::Shank),
            holder: cutter.as_struck(|p| !matches!(p, ToolPart::Flutes | ToolPart::Shank)),
            rapid: cutter.as_struck(|_| true),
        }
    }
}

/// The stock while it is cut: as [`PlayedStock`], in the stock's own frame.
#[derive(Clone, Debug)]
struct Cut {
    stock: DexelStock,
    untouched: Option<DexelStock>,
    rubbed: Option<DexelStock>,
}

/// Moves of a toolpath that something but its flutes met the stock on, as a check found.
#[derive(Clone, Copy, Debug)]
pub struct Bite<'a> {
    pub toolpath: &'a Toolpath,
    pub tool: &'a Tool,
    /// The setup it is cut in, and its machine's spindle where that is known.
    pub setup: &'a Setup,
    pub spindle: Option<&'a SpindleShape>,
    /// The moves, by their place in the toolpath, in rising order.
    pub moves: &'a [usize],
    /// Those of them its shank was driven into the stock on, not only rubbing it, in rising order.
    pub driven: &'a [usize],
}

/// `stock` with what ran into it on `bites` gone too, for a picture of where that was. What is cut
/// from it later is gone already, so a bite shows only where the material still stands. `None` when
/// they leave it as it is, or `cancel` answers true. One that can't be followed is passed over: the
/// check says so.
#[must_use]
pub fn bitten(stock: &InProcessStock, bites: &[Bite<'_>], options: &ProcessOptions, cancel: &dyn Fn() -> bool) -> Option<PlayedStock> {
    let mut cut = Cut { stock: stock.dexels.clone(), untouched: None, rubbed: None };
    for b in bites {
        let Ok(cutter) = Cutter::from_tool(b.tool) else { continue };
        let Ok(tp) = into_stock(b.toolpath, &b.setup.wcs, &stock.frame) else { continue };
        let Ok((spans, _)) = spans_through(&tp, options.sim.start, options.sim.chord_tol) else { continue };
        let spans: Vec<Span> = spans.into_iter().filter(|s| b.moves.binary_search(&s.move_index).is_ok()).collect();
        let held = b.tool.holder.as_ref().is_some_and(|h| !h.segments.is_empty());
        let head = b.spindle.filter(|_| held).and_then(|s| Head::over(b.tool, s, b.toolpath, &tp).ok());
        let by = StruckBy::of(&cutter);
        for some in spans.chunks(CUT_BATCH) {
            if cancel() {
                return None;
            }
            cut.strike(&by, head.as_ref(), some, &|s| b.driven.binary_search(&s.move_index).is_ok());
        }
    }
    let Cut { stock: left, untouched, rubbed } = cut;
    untouched.is_some().then_some(PlayedStock { stock: InProcessStock { dexels: left, frame: stock.frame }, untouched, rubbed })
}

/// Less than this taken out by a part that doesn't cut is rounding, mm³.
const STRUCK: f64 = 1e-6;

impl Cut {
    /// Cuts `spans`, all of `op`. What is left is the start less everything any of them takes, so
    /// the order the two kinds of cut are made in changes nothing.
    fn cut(&mut self, op: &PlayedOp, spans: &[Span]) {
        let never = || false;
        self.stock.cut_spans(&op.cutter, spans, &never);
        for s in self.untouched.iter_mut().chain(&mut self.rubbed) {
            s.cut_spans(&op.cutter, spans, &never);
        }
        self.strike(&op.struck, op.head.as_ref(), spans, &|_| false);
    }

    /// Takes away what runs into the stock on `spans` without cutting it. A shank rubs on a feed, but
    /// where it is `driven` in it is as bad as a holder.
    fn strike(&mut self, by: &StruckBy, head: Option<&Head>, spans: &[Span], driven: &dyn Fn(&Span) -> bool) {
        let never = || false;
        let top = self.stock.top();
        // Only the moves that bring it down to the stock's top; as feeds, since a rapid cuts nothing.
        let coming_down = |struck: &Cutter, on: &dyn Fn(&Span) -> bool| -> Vec<Span> {
            let low = |s: &&Span| {
                !s.fixed_axis() || [s.from, s.to].into_iter().filter_map(|tip| struck.lowest_z(tip, s.axis_from, |_| true)).any(|z| z < top)
            };
            spans.iter().filter(|s| on(s)).filter(low).map(|s| Span { rapid: false, ..*s }).collect()
        };
        // The columns a shank takes something out of, as the flutes left them: only where one does is
        // the whole stock copied.
        let mut before_rubs = self.untouched.is_none().then(Was::default);
        let mut some = false;
        if let Some(shank) = &by.shank {
            let spans = coming_down(shank, &|s| !s.rapid && !driven(s));
            if !spans.is_empty() {
                some |= self.stock.cut_spans_noting(shank, &spans, &never, before_rubs.as_mut()) > STRUCK;
                if let Some(rubbed) = &mut self.rubbed {
                    rubbed.cut_spans(shank, &spans, &never);
                }
            }
        }
        // Then everything worse, the columns it changes as the shank left them.
        let mut before_hits = self.rubbed.is_none().then(Was::default);
        let mut hit = false;
        if let Some(head) = head
            && let Some(stands) = self.stock.bounds()
        {
            let spans: Vec<Span> = spans.iter().filter(|s| head.reaches(s, stands)).map(|s| Span { rapid: false, ..*s }).collect();
            if !spans.is_empty() {
                hit |= self.stock.cut_by_head(head, &spans, before_hits.as_mut()) > STRUCK;
            }
        }
        let feed = |s: &Span| !s.rapid;
        let worse: [(&Option<Cutter>, &dyn Fn(&Span) -> bool); 3] =
            [(&by.shank, &|s| feed(s) && driven(s)), (&by.holder, &feed), (&by.rapid, &|s| s.rapid)];
        for (struck, on) in worse {
            let Some(struck) = struck else { continue };
            let spans = coming_down(struck, on);
            if !spans.is_empty() {
                hit |= self.stock.cut_spans_noting(struck, &spans, &never, before_hits.as_mut()) > STRUCK;
            }
        }
        if let Some(was) = before_hits.filter(|_| hit) {
            self.rubbed = Some(self.stock.as_it_was(&was));
        }
        if let Some(was) = before_rubs.filter(|_| some || hit) {
            self.untouched = Some(self.rubbed.as_ref().unwrap_or(&self.stock).as_it_was(&was));
        }
    }

    /// A copy to be kept: how it differs from the uncut stock `start`.
    fn kept(&self, start: &DexelStock) -> Kept {
        let apart = |s: &DexelStock| self.stock.apart_from(s);
        Kept { stock: start.apart_from(&self.stock), untouched: self.untouched.as_ref().map(apart), rubbed: self.rubbed.as_ref().map(apart) }
    }
}

/// A kept copy of a [`Cut`]: only the columns that differ, so many copies fit the memory of one
/// whole stock where little of it is cut.
#[derive(Clone, Debug, Default)]
struct Kept {
    /// The columns the uncut stock has different.
    stock: Was,
    /// The columns the stock as the flutes alone leave it has different from this one.
    untouched: Option<Was>,
    /// Those the stock as the flutes and the shank leave it has different.
    rubbed: Option<Was>,
}

impl Kept {
    fn cut(&self, start: &DexelStock) -> Cut {
        let stock = start.as_it_was(&self.stock);
        let [untouched, rubbed] = [&self.untouched, &self.rubbed].map(|w| w.as_ref().map(|was| stock.as_it_was(was)));
        Cut { stock, untouched, rubbed }
    }

    /// Its size, bytes; never 0.
    fn bytes(&self) -> usize {
        let beside = self.untouched.iter().chain(&self.rubbed).map(Was::bytes).sum();
        self.stock.bytes().saturating_add(beside).max(1)
    }
}

/// Where the tool is at a time, in the design's coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayedPose {
    /// The operation being run: an index into [`Playback::operations`].
    pub operation: usize,
    /// The tip, the axis (tip to shank), the move it belongs to and whether it is a rapid.
    pub pose: Pose,
    /// The feed of the span, mm/min; 0 on a rapid.
    pub feed: f64,
}

/// The kept copies of the stock and how they are coming along.
#[derive(Clone, Debug)]
struct Keys {
    /// The stock after this many spans, in rising order; the first is the uncut stock (0 spans).
    list: Vec<(usize, Kept)>,
    /// The estimated size of the copies after the first, bytes.
    kept_bytes: usize,
    /// A copy is kept every so many spans: twice as many each time the memory runs out.
    every: usize,
    /// Whether every copy that will be kept is kept ([`Playback::prepare`] has run to the end).
    done: bool,
}

impl Keys {
    /// Keeps `key`, the stock after `k` spans, while the copies' sizes add up to at most `budget`
    /// bytes. When it would take them past that, every other copy is let go and from then on they
    /// are kept half as often, so what is kept stays spread over the whole setup.
    fn keep(&mut self, k: usize, key: Kept, budget: usize) {
        let size = key.bytes();
        if size > budget || self.list.last().is_none_or(|(n, _)| *n >= k) {
            return;
        }
        while self.kept_bytes.saturating_add(size) > budget && self.list.len() > 1 {
            let mut at = 0usize;
            self.list.retain(|_| {
                at += 1;
                at % 2 == 1
            });
            self.kept_bytes = self.list.iter().skip(1).map(|(_, key)| key.bytes()).sum();
            self.every = self.every.saturating_mul(2);
        }
        self.kept_bytes = self.kept_bytes.saturating_add(size);
        self.list.push((k, key));
    }
}

/// Where copies are kept besides every so many spans ([`Keys::every`]): at each operation's start
/// when `at_ops`; and the most memory they may take.
#[derive(Clone, Copy, Debug)]
struct KeyPlan {
    at_ops: bool,
    budget: usize,
}

/// The most moves [`Playback::tail_at`] gives: it is drawn afresh in every frame.
pub const MAX_TAIL: usize = 20_000;

/// A setup ready to be played. Owns everything it needs, so it can live on another thread and be
/// shared between threads: the copies of the stock are kept behind a lock as
/// [`Playback::prepare`] makes them, and every stock asked for meanwhile is cut from the latest.
#[derive(Debug)]
pub struct Playback {
    /// The stock's frame as a motion to the design's.
    frame: Rigid3,
    /// Every span of the setup in order, in the stock's frame.
    spans: Vec<Span>,
    /// The time each span ends at, seconds; never falls.
    ends: Vec<f64>,
    ops: Vec<PlayedOp>,
    /// The uncut stock.
    start: DexelStock,
    keys: RwLock<Keys>,
    plan: KeyPlan,
    /// Held while copies are being made, so two calls of [`Playback::prepare`] never both cut.
    preparing: Mutex<()>,
    notes: Vec<String>,
    /// The operations left out, by id.
    left_out: Vec<String>,
    /// The times a move of a toolpath starts at, and the end: rising, no two the same. A move
    /// that takes no time shares its time with the next one.
    stops: Vec<f64>,
    /// The round walls its toolpaths and those of the setups before leave, in the stock's frame.
    round: std::sync::Arc<Vec<RoundWall>>,
    /// The grid (mm) and the size (bytes) of each earlier setup's stock at its end.
    earlier: std::sync::Arc<Vec<(f64, usize)>>,
}

impl Clone for Playback {
    fn clone(&self) -> Self {
        Playback {
            frame: self.frame,
            spans: self.spans.clone(),
            ends: self.ends.clone(),
            ops: self.ops.clone(),
            start: self.start.clone(),
            keys: RwLock::new(self.keys().clone()),
            plan: self.plan,
            preparing: Mutex::new(()),
            notes: self.notes.clone(),
            left_out: self.left_out.clone(),
            stops: self.stops.clone(),
            round: self.round.clone(),
            earlier: self.earlier.clone(),
        }
    }
}

/// The seconds a span takes on the display clock, and whether its feed had to be replaced: the
/// longer of its travel at its feed (a rapid's at the rapid rate) and its tilt at the rotary rate.
fn span_seconds(span: &Span, rapid_rate: f64, rotary_rate: f64) -> (f64, bool) {
    let length = span.length();
    let length = if length.is_finite() && length > 0.0 { length } else { 0.0 };
    let tilt = span.axis_from.dot(span.axis_to).clamp(-1.0, 1.0).acos().to_degrees();
    let tilting = if tilt.is_finite() && !span.fixed_axis() { tilt / rotary_rate * 60.0 } else { 0.0 };
    let at_rapid = length / rapid_rate * 60.0;
    if span.rapid || length <= 0.0 {
        return (at_rapid.max(tilting), false);
    }
    let fed = length / span.feed * 60.0;
    if span.feed.is_finite() && span.feed > 0.0 && fed.is_finite() && fed <= LONGEST_SPAN {
        (fed.max(tilting), false)
    } else {
        (at_rapid.max(tilting), true)
    }
}

/// A rough size of a stock in memory, bytes.
fn stock_bytes(stock: &DexelStock) -> usize {
    let (nx, ny) = stock.dims();
    let mut intervals = 0usize;
    for j in 0..ny {
        for i in 0..nx {
            intervals += stock.column(i, j).len();
        }
    }
    nx.saturating_mul(ny).saturating_mul(24).saturating_add(intervals.saturating_mul(16)).max(1)
}

impl Playback {
    /// Reads the last of `setups` for playing; the setups before it are cut whole first (they
    /// give its starting stock when it carries on from one). `bodies` is as for
    /// [`process::run`](crate::process::run). `cancel` is asked now and then; once it answers
    /// true the answer is `None`.
    ///
    /// An operation that cannot be followed (a tool that cannot be simulated, a bad move) is left
    /// out and named in [`Playback::notes`]; the rest still plays.
    ///
    /// # Errors
    /// [`SimError`] for no setup, a stock that cannot be made, a rapid rate that is not above
    /// zero, or more spans than [`MAX_POSES`].
    pub fn build(
        setups: &[SetupRun<'_>],
        bodies: &[(&str, &(dyn Obstacle + Sync))],
        options: &PlaybackOptions,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Option<Playback>, SimError> {
        let Some(played) = Playback::plan(setups, bodies, options, cancel)? else { return Ok(None) };
        Ok(played.prepare(cancel).map(|_| played))
    }

    /// [`Playback::build`] without cutting the setup: the moves, their times and the uncut stock,
    /// ready to play at once (the setups before are still cut whole). The stock at any moment is
    /// then cut from the start until [`Playback::prepare`] (on any thread, while this one plays)
    /// has kept copies on the way; it is the same stock either way, only slower to come.
    ///
    /// # Errors
    /// As [`Playback::build`].
    pub fn plan(
        setups: &[SetupRun<'_>],
        bodies: &[(&str, &(dyn Obstacle + Sync))],
        options: &PlaybackOptions,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Option<Playback>, SimError> {
        let rapid_rate = crate::positive("rapid_rate", options.rapid_rate)?;
        let rotary_rate = crate::positive("rotary_rate", options.rotary_rate)?;
        let process = ProcessOptions { model: StockModel::Centre, ..options.process.clone() };
        let Some((played, earlier)) = setups.split_last() else {
            return Err(SimError::Stock("there is no setup to play".into()));
        };
        let before = run_ends(earlier, bodies, &process, cancel)?;
        if !before.complete || cancel() {
            return Ok(None);
        }
        let shape = options.process.spindles.get(&played.setup.id);
        let earlier_end = |id: &str| before.after_setup(id);
        let Some(start) = start_stock(played.setup, &earlier_end, bodies, &process, cancel)? else { return Ok(None) };
        let frame = start.frame;
        let mut all: Vec<Span> = Vec::new();
        let mut ends: Vec<f64> = Vec::new();
        let mut ops: Vec<PlayedOp> = Vec::new();
        let mut notes = Vec::new();
        let mut left_out = Vec::new();
        let mut now = 0.0_f64;
        let mut stops: Vec<f64> = Vec::new();
        let mut stop = |at: f64| {
            if stops.last().is_none_or(|last| at > *last) {
                stops.push(at);
            }
        };
        for op in &played.operations {
            if cancel() {
                return Ok(None);
            }
            let name = &op.toolpath.operation;
            let made = Cutter::from_tool(op.tool).and_then(|cutter| {
                let tp = into_stock(op.toolpath, &played.setup.wcs, &frame)?;
                let (spans, skipped) = spans_through(&tp, process.sim.start, process.sim.chord_tol)?;
                // With no holder nothing says how far over the tool the spindle starts, so it is
                // not shown to cut (the stock check says it isn't checked).
                let held = op.tool.holder.as_ref().is_some_and(|h| !h.segments.is_empty());
                let head = shape.filter(|_| held).map(|s| Head::over(op.tool, s, op.toolpath, &tp)).transpose()?;
                let struck = StruckBy::of(&cutter);
                Ok((cutter, struck, head, spans, skipped))
            });
            let (cutter, struck, head, these, skipped) = match made {
                Ok(x) => x,
                Err(e) => {
                    notes.push(format!("{name}: left out of the playback ({e})"));
                    left_out.push(name.clone());
                    continue;
                }
            };
            // Moves that could not be followed are not played (nor cut, as in the simulation).
            if let Some(first) = skipped.first() {
                let n = first.move_index + 1;
                let what = match skipped.len() - 1 {
                    0 => format!("move {n} could not be followed and is not played"),
                    more => format!("move {n} and {more} more could not be followed and are not played"),
                };
                notes.push(format!("{name}: {what} ({})", first.why));
            }
            if all.len().saturating_add(these.len()) > MAX_POSES {
                return Err(SimError::TooMuchWork(format!("the setup has more than {MAX_POSES} straight pieces of motion to play")));
            }
            let (first, begins) = (all.len(), now);
            let mut replaced = 0usize;
            let mut moving = None;
            for s in these {
                if moving != Some(s.move_index) {
                    moving = Some(s.move_index);
                    stop(now);
                }
                let (dt, bad) = span_seconds(&s, rapid_rate, rotary_rate);
                replaced += usize::from(bad);
                now += dt;
                all.push(s);
                ends.push(now);
            }
            if replaced > 0 {
                notes.push(format!("{name}: {replaced} feed moves have no usable feed and are played at the rapid rate"));
            }
            ops.push(PlayedOp { operation: name.clone(), start: begins, end: now, first, last: all.len(), cutter, struck, head });
        }
        stop(now);
        // Copies of the stock are kept evenly by span, as many as the memory is likely to allow,
        // and at each operation's start while that still fits (see `prepare`).
        // A copy is mostly a small part of a stock; where it is not, some are let go again.
        let room = (options.keyframe_bytes / stock_bytes(&start.dexels)).saturating_mul(COPIES_A_STOCK).clamp(1, 4096);
        let plan = KeyPlan { at_ops: ops.len() * 2 <= room, budget: options.keyframe_bytes };
        let keys = Keys { list: vec![(0usize, Kept::default())], kept_bytes: 0, every: all.len().div_ceil(room).max(1), done: false };
        let mut round = RoundWalls::of(round_walls(earlier, &frame, process.sim.chord_tol));
        for op in &ops {
            round.add_spans(&op.cutter, all.get(op.first..op.last).unwrap_or(&[]));
        }
        Ok(Some(Playback {
            frame,
            spans: all,
            ends,
            ops,
            start: start.dexels,
            keys: RwLock::new(keys),
            plan,
            preparing: Mutex::new(()),
            notes,
            left_out,
            stops,
            round: std::sync::Arc::new(round.walls()),
            earlier: std::sync::Arc::new(before.setups.iter().map(|e| (e.end.dexels.cell(), e.end.dexels.bytes())).collect()),
        }))
    }

    /// Cuts the setup once from start to end, keeping copies of the stock on the way (each one
    /// can be played from as soon as it is kept), and gives the stock at the end; `None` once
    /// `cancel` answers true (the copies kept so far stay). Each copy's size is added up as it is
    /// kept, and no copy is kept that would take the sum past the budget: the budget is a cap,
    /// whatever the cuts do to the stock's size. Once it has run to the end, a call only gives the
    /// end again.
    pub fn prepare(&self, cancel: &dyn Fn() -> bool) -> Option<InProcessStock> {
        let _one = self.preparing.lock().unwrap_or_else(PoisonError::into_inner);
        let (from_key, mut stock) = {
            let keys = self.keys();
            if keys.done {
                drop(keys);
                return self.stock_at(self.duration(), cancel);
            }
            let (n, last) = keys.list.last()?;
            (*n, last.cut(&self.start))
        };
        let KeyPlan { at_ops, budget } = self.plan;
        // The spans between two places a copy may be kept are cut together on every core
        // (`DexelStock::cut_spans`): the stock at each place is the one cutting them one by one
        // gives, so the copies and the playback are the same on any number of cores.
        // In batches of at most CUT_BATCH spans, so `cancel` (asked on this thread) is heard soon.
        // A call that comes back after a stop carries on from the last copy kept.
        for op in self.ops.iter().filter(|o| o.last > from_key) {
            let mut from = op.first.max(from_key);
            if at_ops && from > from_key {
                let kept = stock.kept(&self.start);
                self.keys_mut().keep(from, kept, budget);
            }
            while from < op.last {
                let every = self.keys().every;
                let k = (from / every + 1).saturating_mul(every).min(op.last);
                for batch in self.spans.get(from..k).unwrap_or(&[]).chunks(CUT_BATCH) {
                    if cancel() {
                        return None;
                    }
                    stock.cut(op, batch);
                }
                from = k;
                if k % every == 0 {
                    let kept = stock.kept(&self.start);
                    self.keys_mut().keep(k, kept, budget);
                }
            }
        }
        self.keys_mut().done = true;
        Some(InProcessStock { dexels: stock.stock, frame: self.frame })
    }

    /// The stock's grid, mm.
    #[must_use]
    pub fn cell(&self) -> f64 {
        self.start.cell()
    }

    /// Whether every copy [`Playback::prepare`] keeps is kept.
    #[must_use]
    pub fn prepared(&self) -> bool {
        self.keys().done
    }

    fn keys(&self) -> std::sync::RwLockReadGuard<'_, Keys> {
        self.keys.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn keys_mut(&self) -> std::sync::RwLockWriteGuard<'_, Keys> {
        self.keys.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// The setup's length on the display clock, seconds.
    #[must_use]
    pub fn duration(&self) -> f64 {
        self.ends.last().copied().unwrap_or(0.0)
    }

    /// The operations played, in order.
    #[must_use]
    pub fn operations(&self) -> &[PlayedOp] {
        &self.ops
    }

    /// What was left out or replaced, in words.
    #[must_use]
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// The operations left out of the playback (each also has a note), by id, in order.
    #[must_use]
    pub fn left_out(&self) -> &[String] {
        &self.left_out
    }

    /// The estimated size of the kept copies of the stock after the uncut one, bytes: never over
    /// the options' `keyframe_bytes`.
    #[must_use]
    pub fn kept_bytes(&self) -> usize {
        self.keys().kept_bytes
    }

    /// How many copies of the stock are kept.
    #[must_use]
    pub fn keyframes(&self) -> usize {
        self.keys().list.len()
    }

    /// When move `move_index` of operation `operation` (an index into its toolpath's moves)
    /// starts on the display clock, seconds: where a problem found at that move is marked. A move
    /// with no motion of its own (or one left out) is marked where the next move of the operation
    /// that moves starts, and one past its last at the operation's end. `None` when the operation
    /// is not played.
    #[must_use]
    pub fn time_of(&self, operation: &str, move_index: usize) -> Option<f64> {
        let op = self.ops.iter().find(|o| o.operation == operation)?;
        let spans = self.spans.get(op.first..op.last)?;
        let k = op.first + spans.partition_point(|s| s.move_index < move_index);
        if k >= op.last {
            return Some(op.end);
        }
        // A move before the operation's first moving one starts with the operation, not in the
        // gap before it (the tool change).
        Some(if k == op.first { op.start } else { self.ends.get(k - 1).copied().unwrap_or(op.start).max(op.start) })
    }

    /// One move on or back from `t`: forward, the time the next move of a toolpath starts (the
    /// end after the last); back, the start of the move under way, or of the one before when `t`
    /// is already at a start. Moves that take no time are passed over with their neighbor. Any
    /// `t` is taken; the answer is always a time of the playback.
    #[must_use]
    pub fn step(&self, t: f64, forward: bool) -> f64 {
        let t = self.clamp(t);
        // Two times closer than this are the same stop: a time read back from a slider or a
        // frame clock is not exact.
        let same = 1e-9 * self.duration().max(1.0);
        if forward {
            let next = self.stops.partition_point(|s| *s <= t + same);
            self.stops.get(next).copied().unwrap_or_else(|| self.duration())
        } else {
            let before = self.stops.partition_point(|s| *s < t - same);
            before.checked_sub(1).and_then(|k| self.stops.get(k).copied()).unwrap_or(0.0)
        }
    }

    /// `t` brought into the playback: a time that is not a number counts as the start.
    fn clamp(&self, t: f64) -> f64 {
        if t.is_nan() { 0.0 } else { t.clamp(0.0, self.duration()) }
    }

    /// How many spans are wholly done at `t` (every span that ends at or before it, so a span
    /// that takes no time is done the moment it is reached), and how far along the next one the
    /// tool is (0..1); `None` for the second when every span is done.
    fn progress(&self, t: f64) -> (usize, Option<f64>) {
        let t = self.clamp(t);
        let done = self.ends.partition_point(|e| *e <= t);
        let Some(end) = self.ends.get(done).copied() else { return (done, None) };
        let begin = done.checked_sub(1).and_then(|p| self.ends.get(p).copied()).unwrap_or(0.0);
        // The span under way ends after t, so it takes time.
        (done, Some(if end > begin { ((t - begin) / (end - begin)).clamp(0.0, 1.0) } else { 0.0 }))
    }

    /// The span the tool is on at `t` and how far along it (0..=1): the one under way, or the
    /// last one at its end once all are done.
    fn span_at(&self, t: f64) -> Option<(usize, f64)> {
        match self.progress(t) {
            (done, Some(f)) => Some((done, f)),
            (done, None) => Some((done.checked_sub(1)?, 1.0)),
        }
    }

    /// The operation span `k` belongs to.
    fn op_of(&self, k: usize) -> Option<usize> {
        let i = self.ops.partition_point(|o| o.last <= k);
        self.ops.get(i).filter(|o| o.first <= k).map(|_| i)
    }

    /// Where the tool is at `t` (clamped into the playback), in the design's coordinates; `None`
    /// when nothing moves.
    #[must_use]
    pub fn pose_at(&self, t: f64) -> Option<PlayedPose> {
        let (k, f) = self.span_at(t)?;
        let span = self.spans.get(k)?;
        let p = span.at(f);
        let pose = Pose { tip: self.frame.point(p.tip), axis: self.frame.vector(p.axis), ..p };
        Some(PlayedPose { operation: self.op_of(k)?, pose, feed: span.feed })
    }

    /// The moves just before `t`, oldest first, in the design's coordinates, the last one ending
    /// where the tool is: as far back as `seconds` of the clock, but at least `least` and at most
    /// `most` (mm of travel), and never past the start of the operation being run. The first is cut
    /// short to fit. At most [`MAX_TAIL`] of them.
    #[must_use]
    pub fn tail_at(&self, t: f64, seconds: f64, least: f64, most: f64) -> Vec<Span> {
        let Some((k, f)) = self.span_at(t) else { return Vec::new() };
        let Some(op) = self.op_of(k).and_then(|i| self.ops.get(i)) else { return Vec::new() };
        let [seconds, least, most] = [seconds, least, most].map(|v| if v.is_nan() { 0.0 } else { v });
        let (mut far, mut took) = (0.0, 0.0);
        let mut out = Vec::new();
        for i in (op.first..=k).rev().take(MAX_TAIL) {
            let Some(whole) = self.spans.get(i) else { break };
            let end = if i == k { f } else { 1.0 };
            let before = if i == op.first { op.start } else { self.ends.get(i - 1).copied().unwrap_or(op.start) };
            let (length, time) = (whole.length() * end, (self.ends.get(i).copied().unwrap_or(before) - before) * end);
            // How much of this one (0..=1) the tail still wants.
            let share = |wanted: f64, has: f64| if has > 0.0 { (wanted / has).clamp(0.0, 1.0) } else { 1.0 };
            let part = share(seconds - took, time).max(share(least - far, length)).min(share(most - far, length));
            let from = whole.at(end * (1.0 - part));
            let to = whole.at(end);
            out.push(Span {
                from: self.frame.point(from.tip),
                to: self.frame.point(to.tip),
                axis_from: self.frame.vector(from.axis),
                axis_to: self.frame.vector(to.axis),
                ..*whole
            });
            far += length * part;
            took += time * part;
            if part < 1.0 || far >= most || (far >= least && took >= seconds) {
                break;
            }
        }
        out.reverse();
        out
    }

    /// The tool in the spindle at `t`.
    #[must_use]
    pub fn tool_at(&self, t: f64) -> Option<&Cutter> {
        let (k, _) = self.span_at(t)?;
        self.ops.get(self.op_of(k)?).map(|o| &o.cutter)
    }

    /// The stock as cut up to `t` (clamped into the playback): the nearest kept copy before it,
    /// cut on to `t`, the span under way only as far as the tool has come. `cancel` is asked now
    /// and then; once it answers true the answer is `None`.
    #[must_use]
    pub fn stock_at(&self, t: f64, cancel: &dyn Fn() -> bool) -> Option<InProcessStock> {
        self.played_stock(t, cancel).map(|p| p.stock)
    }

    /// [`Playback::stock_at`], with the stock as it would be had nothing run into it.
    #[must_use]
    pub fn played_stock(&self, t: f64, cancel: &dyn Fn() -> bool) -> Option<PlayedStock> {
        // Asked once before anything, so a stop is honoured even where the stock is a keyframe
        // as it stands (no span to cut, so the check inside the loop is never reached).
        if cancel() {
            return None;
        }
        let (whole, part) = self.progress(t);
        let part = part.map(|f| (whole, f));
        let (done, mut stock) = {
            let keys = self.keys();
            let from = keys.list.partition_point(|(n, _)| *n <= whole).checked_sub(1)?;
            let (done, key) = keys.list.get(from)?;
            (*done, key.cut(&self.start))
        };
        // The whole spans since the copy, each operation's on every core at once: the stock
        // `cut_spans` leaves is the one cutting them one by one leaves, as in `build`.
        let mut k = done;
        while k < whole {
            if cancel() {
                return None;
            }
            let Some(op) = self.op_of(k).and_then(|i| self.ops.get(i)) else {
                k += 1;
                continue;
            };
            let to = whole.min(op.last).min(k + CUT_BATCH).max(k + 1);
            stock.cut(op, self.spans.get(k..to).unwrap_or(&[]));
            k = to;
        }
        if let Some((k, f)) = part.filter(|(_, f)| *f > 0.0) {
            self.cut(&mut stock, k, f);
        }
        Some(PlayedStock { stock: InProcessStock { dexels: stock.stock, frame: self.frame }, untouched: stock.untouched, rubbed: stock.rubbed })
    }

    /// Cuts span `k` from its start to the fraction `f` of it.
    fn cut(&self, stock: &mut Cut, k: usize, f: f64) {
        let (Some(span), Some(op)) = (self.spans.get(k), self.op_of(k).and_then(|i| self.ops.get(i))) else { return };
        let to = span.at(f);
        stock.cut(op, &[if f >= 1.0 { *span } else { Span { to: to.tip, axis_to: to.axis, ..*span } }]);
    }

    /// The grid (mm) and the memory (bytes) of each earlier setup's stock at its end, which reading
    /// this setup on another grid takes again.
    #[must_use]
    pub fn earlier(&self) -> &[(f64, usize)] {
        &self.earlier
    }

    /// The round walls in the stock at any moment, for [`DexelStock::round_picture`].
    #[must_use]
    pub fn round_walls(&self) -> &[RoundWall] {
        &self.round
    }

    /// The stock's frame as a motion to the design's.
    #[must_use]
    pub fn frame(&self) -> Rigid3 {
        self.frame
    }

    /// The tool tip's path through the design, one point per span end, for a trail.
    #[must_use]
    pub fn tip_path(&self) -> Vec<Vec3> {
        self.spans.iter().map(|s| self.frame.point(s.to)).collect()
    }
}
