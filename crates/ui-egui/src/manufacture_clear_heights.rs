//! The clearance and retract an operation's form fills in: above the part, the stock and the
//! fixtures by themselves (George, 2026-12-23: as much as possible is set by the stock, the tool
//! and the fixture). The engine says what stands highest (`clear_heights`), beside the window,
//! since it reads the fixture library on the shared drive and the stock the toolpaths before it
//! leave. A height the person typed stays, and one below what stands there says so.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use solidcraft_engine::cmd::manufacture_clear_top::{ClearAsk, begin_clear_heights};
use solidcraft_engine::cmd::manufacture_height_levels::HeightLevelsNow;
use solidcraft_engine::cmd::manufacture_toolpath::toolpaths_made;
use solidcraft_engine::doc::Document;
use solidcraft_engine::schema::manufacture_toolpath::{ClearHeights, Highest, NotRead, StandsHighest, StockRead};

use crate::{SolveApp, length_input};

/// Heights this close (mm) are the same: less than the boxes show.
const SAME: f64 = 2e-3;

/// How long the form's toolpath waits for its heights before it is made with the ones it has.
const WAIT_FOR_HEIGHTS: std::time::Duration = std::time::Duration::from_secs(3);

/// How long a pressed Save waits for the heights being read: a vise's model comes off the shop
/// drive in some 10 s the first time. A drive that answers no more doesn't hold it forever.
const SAVE_WAITS: std::time::Duration = std::time::Duration::from_secs(30);

/// How long the heights are read before the boxes say so.
const SAY_AFTER: std::time::Duration = std::time::Duration::from_millis(500);

/// What an answer was asked for: asked again when one of these changes.
#[derive(Clone, Debug, PartialEq)]
struct Asked {
    ask: ClearAsk,
    design: u64,
    folder: Option<String>,
}

#[derive(Clone, Debug)]
struct Waiting {
    asked: Asked,
    /// [`toolpaths_made`] as it was asked.
    made: u64,
    since: web_time::Instant,
    /// When this setup's heights were first asked for without an answer since: a question asked
    /// anew (the design still settling as a job opens) doesn't start the wait over.
    first: web_time::Instant,
    /// The levels, ready before the rest.
    levels: Arc<OnceLock<Option<HeightLevelsNow>>>,
    slot: Arc<OnceLock<Option<ClearHeights>>>,
    _stop: Arc<StopWhenDropped>,
}

/// Stops the thread once no form waits for it: another question, or the form closed.
#[derive(Debug)]
struct StopWhenDropped(Arc<AtomicBool>);

impl Drop for StopWhenDropped {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// The last answer and what it was asked for, and the question being asked now.
#[derive(Clone, Debug, Default)]
pub(crate) struct Held {
    asked: Option<Asked>,
    made: u64,
    answer: Option<ClearHeights>,
    /// The levels the heights can be measured from.
    levels: Option<HeightLevelsNow>,
    waiting: Option<Waiting>,
    /// Since when a question can't be asked yet, as many as may run being out.
    queued: Option<web_time::Instant>,
    /// The form's toolpath is made, or being made, from the heights as they are.
    pub(crate) in_use: bool,
}

impl Held {
    pub(crate) fn answer(&self) -> Option<&ClearHeights> {
        self.answer.as_ref()
    }

    /// The levels the form's heights can be measured from, once read.
    pub(crate) fn levels(&self) -> Option<&HeightLevelsNow> {
        self.levels.as_ref()
    }

    /// How much longer the form's toolpath should wait for the heights being read: made before they
    /// are in, it would be made a second time.
    pub(crate) fn wait(&self) -> Option<std::time::Duration> {
        let left = WAIT_FOR_HEIGHTS.checked_sub(self.waiting.as_ref()?.since.elapsed())?;
        (!left.is_zero()).then_some(left)
    }

    /// How long what stands highest has been waited for.
    fn waited(&self) -> Option<std::time::Duration> {
        self.waiting.as_ref().map(|w| w.first).or(self.queued).map(|first| first.elapsed())
    }

    /// Whether what stands highest is still being read, not too long for a Save to wait for.
    pub(crate) fn reading(&self) -> bool {
        self.waited().is_some_and(|waited| waited < SAVE_WAITS)
    }

    /// Whether it is still being read and a Save no longer waits for it.
    pub(crate) fn too_long(&self) -> bool {
        self.waited().is_some_and(|waited| waited >= SAVE_WAITS)
    }

    /// [`Self::reading`] for longer than a blink: worth saying.
    pub(crate) fn reading_long(&self) -> bool {
        self.reading() && self.waited().is_some_and(|waited| waited > SAY_AFTER)
    }

    #[cfg(test)]
    pub(crate) fn set_answer(&mut self, answer: ClearHeights) {
        self.answer = Some(answer);
    }

    /// What is being read, as if it was asked for longer ago than a Save waits.
    #[cfg(test)]
    pub(crate) fn waited_too_long(&mut self) {
        self.asked_ago(SAVE_WAITS);
    }

    /// What is being read, as if it was asked for `ago`.
    #[cfg(test)]
    pub(crate) fn asked_ago(&mut self, ago: std::time::Duration) {
        if let Some((w, since)) = self.waiting.as_mut().and_then(|w| Some((w, web_time::Instant::now().checked_sub(ago)?))) {
            (w.since, w.first) = (since, since);
        }
    }

    /// The last question as if asked now and still being read; putting an answer in ends it.
    #[cfg(test)]
    pub(crate) fn read_slowly(&mut self) -> Arc<OnceLock<Option<ClearHeights>>> {
        let slot = Arc::new(OnceLock::new());
        self.waiting = self.asked.clone().map(|asked| Waiting {
            asked,
            made: self.made,
            since: web_time::Instant::now(),
            first: web_time::Instant::now(),
            levels: Arc::default(),
            slot: Arc::clone(&slot),
            _stop: Arc::new(StopWhenDropped(Arc::default())),
        });
        slot
    }

    /// Ask for `ask` once each time what it depends on changes. With `ctx` a thread works it out
    /// and wakes the form; without it (and in the browser) the answer is there at once. Returns
    /// whether a new answer came in. The last answer of the same setup stays until then.
    pub(crate) fn read_once(&mut self, app: &SolveApp, ctx: Option<&egui::Context>, ask: ClearAsk) -> bool {
        let asked = Asked { ask, design: app.session.work_revision(), folder: app.session.cam_fixture_folder.clone() };
        let mut came = false;
        let levels = self.waiting.as_ref().filter(|w| w.asked == asked).and_then(|w| w.levels.get().copied());
        if let Some(levels) = levels {
            self.levels = levels;
        }
        let mut first = self.queued.take();
        if let Some(w) = self.waiting.take() {
            first = Some(w.first);
            if let Some(answer) = w.slot.get().filter(|_| w.asked == asked) {
                came = true;
                (self.asked, self.made, self.answer) = (Some(w.asked), w.made, answer.clone());
            } else if w.asked == asked {
                if let Some(ctx) = ctx.filter(|_| w.first.elapsed() <= SAY_AFTER) {
                    ctx.request_repaint_after(SAY_AFTER);
                }
                self.waiting = Some(w);
                return false;
            }
        }
        let same_frame = |a: &Asked| a.ask.setup == asked.ask.setup && a.ask.work_plane == asked.ask.work_plane;
        if !self.asked.as_ref().is_some_and(same_frame) {
            (self.answer, self.levels) = (None, None);
        }
        let now = web_time::Instant::now();
        let first = first.filter(|_| !came).unwrap_or(now);
        // The stock left is known once the toolpaths before it are made. It is never over the raw
        // stock, so it only brings the retract down: no reason to make a good toolpath again. It is
        // asked when something else in the form changes.
        let made = toolpaths_made();
        let for_now = !self.in_use && self.answer.as_ref().is_some_and(|a| a.stock == StockRead::RawForNow) && self.made != made;
        if self.asked.as_ref() == Some(&asked) && !for_now {
            return came;
        }
        let job = begin_clear_heights(&app.session, &asked.ask);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(ctx) = ctx {
            let stop = Arc::new(AtomicBool::new(false));
            let set = Arc::clone(&stop);
            let levels = Arc::new(OnceLock::new());
            let (say, wake) = (Arc::clone(&levels), ctx.clone());
            let work = move || {
                let _ = say.set(job.levels(&set));
                wake.request_repaint();
                job.run(&set).ok()
            };
            if let Some(slot) = crate::manufacture_shop_feeds::beside(ctx, work) {
                self.waiting = Some(Waiting { asked, made, since: now, first, levels, slot, _stop: Arc::new(StopWhenDropped(stop)) });
                // Another frame to say that it is being read, also when nobody moves the mouse.
                ctx.request_repaint_after(SAY_AFTER + std::time::Duration::from_millis(50));
            } else {
                self.queued = Some(first);
                // As many as may run are out: asked again shortly.
                ctx.request_repaint_after(std::time::Duration::from_millis(500));
            }
            return came;
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (ctx, now, first);
        self.levels = job.levels(&AtomicBool::new(false));
        let answer = job.run(&AtomicBool::new(false)).ok();
        (self.asked, self.made, self.answer) = (Some(asked), made, answer);
        true
    }
}

/// The height `above` over what stands highest, never lower than the toolpath itself keeps over
/// the fixtures.
pub(crate) fn height(over: &Highest, above: f64) -> f64 {
    (over.top + above).max(over.at_least.unwrap_or(f64::NEG_INFINITY))
}

/// What `h` is, in words that end "above ..." and "below ...".
fn thing(h: &Highest) -> String {
    match h.by {
        StandsHighest::Part => tr!("ui.cam_op_stands_part").to_string(),
        StandsHighest::Stock => tr!("ui.cam_op_stands_stock").to_string(),
        StandsHighest::Fixture => h.fixture_name.clone().or_else(|| h.fixture.clone()).unwrap_or_else(|| tr!("ui.cam_op_stands_fixture").to_string()),
    }
}

/// `tip` and what the box's height was set by, for its hover.
pub(crate) fn hover(tip: &str, over: Option<&Highest>, retract_of: Option<&ClearHeights>) -> String {
    let mut lines = vec![tip.to_string()];
    if let Some(h) = over {
        lines.push(match (h.by, retract_of.map(|c| c.stock)) {
            (StandsHighest::Stock, Some(StockRead::Left)) => tr!("ui.cam_op_above_stock_left").to_string(),
            (StandsHighest::Stock, Some(StockRead::RawForNow)) => tr!("ui.cam_op_above_stock_for_now").to_string(),
            _ => tr!("ui.cam_op_above", thing = &thing(h)).to_string(),
        });
    }
    if let Some(h) = retract_of.and_then(|c| c.ignored.as_ref()) {
        lines.push(tr!("ui.cam_op_above_ignored", thing = &thing(h)).to_string());
    }
    lines.join("\n")
}

/// The warning under a height of `at` that is not over what stands there.
pub(crate) fn below(doc: &Document, at: f64, over: &Highest) -> Option<String> {
    let short = over.top - at;
    (short > SAME).then(|| tr!("ui.cam_op_height_below", thing = &thing(over), by = &length_input::shown(doc, short)).to_string())
}

/// The lines for what the heights leave out and for what they are over at a guessed place, each
/// with why (its hover).
pub(crate) fn unsure(c: &ClearHeights) -> Vec<(String, String)> {
    let named = |which: &[NotRead]| {
        let mut names: Vec<&str> = which.iter().map(|u| if u.name == "stock" { tr!("ui.cam_op_stands_stock") } else { u.name.as_str() }).collect();
        names.dedup();
        let why: Vec<String> = which.iter().map(|u| format!("{}: {}", u.name, u.why)).collect();
        (names.join(", "), why.join("\n"))
    };
    let mut lines = Vec::new();
    if !c.unread.is_empty() {
        let (names, why) = named(&c.unread);
        lines.push((tr!("ui.cam_op_heights_unread", names = &names).to_string(), why));
    }
    if !c.guessed.is_empty() {
        let (names, why) = named(&c.guessed);
        lines.push((tr!("ui.cam_op_heights_guessed", names = &names).to_string(), why));
    }
    lines
}
