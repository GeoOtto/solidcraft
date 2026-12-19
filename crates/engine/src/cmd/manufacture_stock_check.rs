//! The stock check that holds a post: a rapid that takes the tool through material, or the shank
//! or holder rubbing material on a feed move (the classic crash). Run on the job's in-process
//! stock (`cam_sim::run_ends`, kept for the next check: `kept_process`): the setups the stock comes from are cut first, in order, so
//! a setup whose stock is an earlier setup's is checked against what that setup left, not a
//! fresh box.
//!
//! Verify Vera's rules (2026-12-06):
//! 1. Decided on [`StockModel::Conservative`] stock, which never takes away material the tool
//!    left, so it errs toward holding.
//! 2. Each hit names the operation, the move and the depth; one no deeper than the conservative
//!    margin ([`margin`]) reads "may touch", and it still holds.
//! 3. A simulation that errors, is stopped or leaves an operation unsimulated holds like a hit
//!    (`unchecked`).
//! 4. The stock follows the setups it comes from ([`stock_chain`]).
//!
//! Its tests are in `manufacture_output_tests.rs`, beside the post's.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use solidcraft_cam_sim as cam_sim;
use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{Setup, Stock, Toolpath};

use cam_sim::Obstacle;
use cam_sim::process::{OperationRun, ProcessEnds, ProcessOptions, SetupRun, StockModel, conservative_erosion};
use solidcraft_doc::manufacture::model::Tool;
use solidcraft_kernel::Body;

use super::manufacture_output::{display_units, length_words};
use crate::Session;
use crate::schema::manufacture_output::SimulationIssue;

/// What the stock check found on one setup's toolpaths.
#[derive(Debug, Default)]
pub(crate) struct StockCheck {
    /// Every event the simulation raised on the setup's operations, in program order, as an
    /// issue. Those of kind `rapid_into_stock` and `holder_hits_stock` hold a post.
    pub(crate) issues: Vec<SimulationIssue>,
    /// What could not be checked, and why. A post holds for these too.
    pub(crate) unchecked: Vec<String>,
    /// Notes that hold nothing back.
    pub(crate) notes: Vec<String>,
}

impl StockCheck {
    /// The issues a post holds for.
    pub(crate) fn holding(&self) -> impl Iterator<Item = &SimulationIssue> {
        self.issues.iter().filter(|i| holds(&i.kind))
    }

    fn unchecked(why: String) -> Self {
        Self { unchecked: vec![why], ..Self::default() }
    }
}

/// The stock issue kinds a post holds for.
pub(crate) fn holds(kind: &str) -> bool {
    matches!(kind, "rapid_into_stock" | "holder_hits_stock")
}

/// How deep a stock hit may be and still be only the conservative stock's own extra material:
/// the column's half diagonal (the grid) plus the flutes' erosion, cell/√2 each (the skin across,
/// `cam_sim::conservative_skin`).
pub(crate) fn margin(cell: f64) -> f64 {
    2.0 * conservative_erosion(cell)
}

/// The setups whose cutting `setup` (index `si`) starts from, in the order they run, ending with
/// `si`: each `FromSetup` stock is followed back to the setup it names, which must come earlier.
pub(crate) fn stock_chain(m: &Manufacture, si: usize) -> Result<Vec<usize>, String> {
    let mut chain = vec![si];
    let mut k = si;
    while let Some(Stock::FromSetup { setup, .. }) = m.setups.get(k).map(|s| &s.stock) {
        let name = m.setups.get(k).map_or("", |s| s.name.as_str());
        match m.setups.iter().position(|s| s.id == *setup) {
            Some(j) if j < k && !chain.contains(&j) => {
                chain.push(j);
                k = j;
            }
            Some(_) => return Err(format!("{name}'s stock comes from a setup that does not run before it")),
            None => return Err(format!("{name}'s stock comes from a setup that is not in the program")),
        }
    }
    chain.reverse();
    Ok(chain)
}

/// The toolpaths of the setups `setup`'s stock comes from (not its own), earlier ones first, made
/// (or taken from the session's) as Generate makes them. `Err` says why the stock can't be
/// followed, or names a setup whose toolpaths cannot be made.
pub(crate) fn earlier_toolpaths(s: &mut Session, setup: &str) -> Result<Vec<(String, Vec<(String, Arc<Toolpath>)>)>, String> {
    let m = &s.doc.manufacture;
    let si = m.setups.iter().position(|x| x.id == setup).ok_or_else(|| format!("no setup {setup:?}"))?;
    let chain: Vec<(String, String)> =
        stock_chain(m, si)?.into_iter().filter(|&k| k != si).filter_map(|k| m.setups.get(k).map(|x| (x.id.clone(), x.name.clone()))).collect();
    let mut out = Vec::new();
    for (id, name) in chain {
        let paths = super::manufacture_toolpath::setup_toolpaths(s, &id).map_err(|e| format!("{name}: {e}"))?;
        out.push((id, paths));
    }
    Ok(out)
}

/// The stock check of the last setup in `chain` (each setup's id and toolpaths, earlier setups
/// first: [`earlier_toolpaths`], then the setup's own). `cancel` is asked between operations.
pub(crate) fn stock_check(s: &Session, chain: &[(String, Vec<(String, Arc<Toolpath>)>)], cancel: &dyn Fn() -> bool) -> StockCheck {
    let m = &s.doc.manufacture;
    let Some((last, own)) = chain.last() else {
        return StockCheck::default();
    };
    let Some(setup) = m.setup(last) else {
        return StockCheck::unchecked(format!("no setup {last:?}"));
    };
    if own.is_empty() {
        return StockCheck::default();
    }
    let st = match s.world_state() {
        Ok(st) => st,
        Err(e) => return StockCheck::unchecked(format!("the stock could not be checked: {e}")),
    };
    // Body stocks are read as exact solids.
    let mut solids = Vec::new();
    let mut shapes = Vec::new();
    for (id, _) in chain {
        if let Some(Stock::Body { body }) = m.setup(id).map(|x| &x.stock) {
            let Some(b) = st.body(body) else {
                return StockCheck::unchecked(format!("the stock body {body:?} is not in the design, so the stock is not checked"));
            };
            match solidcraft_cam_part::PartSolid::new(vec![b.body.clone()]) {
                Ok(p) => solids.push((body.clone(), p)),
                Err(e) => return StockCheck::unchecked(format!("the stock body {body:?} could not be measured: {e}")),
            }
            shapes.push((body.clone(), b.body.clone()));
        }
    }
    let bodies: Vec<(&str, &dyn Obstacle)> = solids.iter().map(|(n, p)| (n.as_str(), p as &dyn Obstacle)).collect();
    let mut missing_tools = Vec::new();
    let mut ran: Vec<&str> = Vec::new();
    let mut made = Vec::new();
    for (id, paths) in chain {
        let Some(su) = m.setup(id) else { continue };
        let mut ops = Vec::new();
        for (op, t) in paths {
            match m.tool(&t.tool) {
                Some(tool) => {
                    if id == last {
                        ran.push(t.operation.as_str());
                    }
                    ops.push((t.clone(), tool, op.as_str()));
                }
                None => missing_tools.push(format!("{} uses tool {:?}, which is not in the program", name_of(su, &t.operation), t.tool)),
            }
        }
        made.push((su, ops));
    }
    let stock = match kept_process(s, &made, &missing_tools, &shapes, &bodies, cancel) {
        Ok(stock) => stock,
        Err(_) if cancel() => return StockCheck::unchecked("the stock check was stopped before every operation was checked".into()),
        Err(e) => return StockCheck::unchecked(format!("the stock could not be simulated: {e}")),
    };
    let mut out = StockCheck { unchecked: missing_tools, ..StockCheck::default() };
    if !stock.complete {
        out.unchecked.push("the stock check was stopped before every operation was checked".into());
    }
    // Setups whose stock could not be made: none of their operations was cut, so the stock this
    // setup starts from (or its own) is not checked. Said, never read as clear.
    for n in &stock.not_run {
        let named = s.doc.manufacture.setup(&n.setup).map_or_else(|| n.setup.clone(), |x| x.name.clone());
        out.unchecked.push(format!("{named} could not be simulated against the stock: {}", n.why));
    }
    let own_not_run = stock.not_run.iter().any(|n| n.setup == setup.id);
    let done = stock.setups.iter().find(|x| x.setup == setup.id);
    for (op, _) in own {
        let name = name_of(setup, op);
        let Some(record) = done.and_then(|d| d.operations.iter().find(|o| o.operation == *op)) else {
            if stock.complete && !own_not_run && ran.contains(&op.as_str()) {
                out.unchecked.push(format!("{name} was not simulated against the stock"));
            }
            continue;
        };
        let report = match &record.report {
            Ok(r) => r,
            Err(e) => {
                out.unchecked.push(format!("{name} could not be simulated against the stock: {e}"));
                continue;
            }
        };
        let edge = margin(done.map_or(0.0, |d| d.end.dexels.cell()));
        let units = display_units(s);
        for e in &report.events {
            let mut issue = super::manufacture_output::issue_of(op, &name, e, units);
            if holds(&issue.kind) && e.within_erosion {
                // The depth is how much of the kept skin the tool runs through (up a wall it cut,
                // the wall's height), not how far into real material: Bill read "3.000 mm deep
                // (... 0.407 mm margin)" as a contradiction. Say what it is instead.
                let deep = format!(", {} deep", length_words(e.depth, units));
                let head = issue.message.strip_suffix(deep.as_str()).unwrap_or(&issue.message).to_string();
                issue.message = format!(
                    "{head} (may touch: it only reaches the thin layer (about {}) that the stock check keeps along cuts already made)",
                    length_words(edge, units)
                );
            } else if holds(&issue.kind) && e.depth.is_finite() && e.depth <= edge {
                issue.message = format!("{} (may touch: within the stock check's {} margin)", issue.message, length_words(edge, units));
            }
            out.issues.push(issue);
        }
        if report.truncated {
            out.notes.push(format!("{name} has more problems than are listed"));
        }
        // Moves the simulation could not follow: not checked against the stock.
        let left_out = super::manufacture_part_check::left_out_words(&report.left_out);
        out.unchecked.extend(left_out.into_iter().map(|w| format!("{name}, against the stock: {w}")));
    }
    out
}

fn name_of(setup: &Setup, op: &str) -> String {
    setup.operations.iter().find(|o| o.id == op).map_or_else(|| op.to_string(), |o| o.name.clone())
}

/// One stock check's simulation kept ([`kept_process`]): everything it was made from, and each
/// setup's stock at its end with every operation's report.
struct KeptStock {
    session: u64,
    /// Each setup of the chain whole, its operations left out, as text.
    setups: Vec<String>,
    /// The stock bodies read, with the shapes they had.
    bodies: Vec<(String, Body)>,
    /// Per setup of the chain, each operation simulated: its id, its tool as text, its toolpath.
    runs: Vec<Vec<(String, String, Arc<Toolpath>)>>,
    /// The operations left out (a tool not in the program), as said.
    skipped: Vec<String>,
    options: ProcessOptions,
    ends: Arc<ProcessEnds>,
}

impl KeptStock {
    /// How many operations it simulated.
    fn ran(&self) -> usize {
        self.runs.iter().map(Vec::len).sum()
    }

    /// Whether it is exactly what `setups`, `shapes`, `runs` and `skipped` are made from.
    fn is(&self, setups: &[String], shapes: &[(String, Body)], runs: &[Vec<(String, String, Arc<Toolpath>)>], skipped: &[String]) -> bool {
        self.skipped == skipped
            && self.setups == setups
            && self.same_bodies(shapes, true)
            && self.runs.len() == runs.len()
            && self.runs.iter().zip(runs).all(|(was, is)| was.len() == is.len() && same_runs(was, is))
    }

    /// Whether it is the start of a job of `setups`, `shapes` and `runs`, exactly: its setups
    /// the first of them, each whole and the same; its stock bodies the first of them, the same
    /// shapes; every operation it simulated the same (id, tool, toolpath), all of each setup's
    /// but its last one's, where it may have stopped earlier. Then the stock it ends with is the
    /// stock a run of the whole job has at that point (`cam_sim::run_from`).
    fn starts(&self, setups: &[String], shapes: &[(String, Body)], runs: &[Vec<(String, String, Arc<Toolpath>)>]) -> bool {
        !self.runs.is_empty()
            && self.runs.len() == self.setups.len()
            && self.setups.len() <= setups.len()
            && self.runs.len() <= runs.len()
            && self.setups.iter().zip(setups).all(|(a, b)| a == b)
            && self.same_bodies(shapes, false)
            && self.runs.iter().zip(runs).enumerate().all(|(i, (was, is))| {
                let last = i + 1 == self.runs.len();
                (if last { was.len() <= is.len() } else { was.len() == is.len() }) && same_runs(was, is)
            })
    }

    /// Whether its stock bodies are the same shapes as the first of `shapes` (all of them, `all`).
    fn same_bodies(&self, shapes: &[(String, Body)], all: bool) -> bool {
        (if all { self.bodies.len() == shapes.len() } else { self.bodies.len() <= shapes.len() })
            && self.bodies.iter().zip(shapes).all(|((a, was), (b, is))| a == b && is.same_shape(was))
    }
}

/// Whether the operations of `is` start with those of `was`: id, tool and toolpath.
fn same_runs(was: &[(String, String, Arc<Toolpath>)], is: &[(String, String, Arc<Toolpath>)]) -> bool {
    was.iter().zip(is).all(|((a, ta, pa), (b, tb, pb))| a == b && ta == tb && (Arc::ptr_eq(pa, pb) || **pa == **pb))
}

/// How many stocks are kept for each open design.
const MAX_KEPT_STOCKS: usize = 3;

/// How many stocks are kept in all, the oldest out first: each holds every setup's stock, and a
/// design closed leaves its own behind (Vera, 2026-12-19).
const MAX_KEPT_STOCKS_IN_ALL: usize = 6;

/// The stock checks' simulations, newest last: the background check and Simulate, or a check
/// after the last operation changed, simulate only what is new (Sam, 2026-12-19: Simulate
/// simulated the whole job again right after the background check had). In memory only, never in
/// the design.
static STOCKS: Mutex<Vec<KeptStock>> = Mutex::new(Vec::new());

fn stocks() -> MutexGuard<'static, Vec<KeptStock>> {
    STOCKS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The conservative in-process stock (each setup's end and every operation's report) of the
/// setups `made` (each setup and the operations simulated in it: toolpath, tool, id, in order;
/// `skipped` says those left out), whose stock bodies are `shapes` (read as `bodies`). Kept
/// ([`STOCKS`]) and handed out again while everything it was made from is the same: the chain's
/// setups whole (their operations aside), the stock bodies' shapes, every operation simulated
/// with its tool and its toolpath move for move, those left out, and the simulation's options.
/// Else gone on from the longest kept exact start of it ([`KeptStock::starts`]), so only the
/// operations after it are simulated; else simulated from the start.
fn kept_process(
    s: &Session,
    made: &[(&Setup, Vec<(Arc<Toolpath>, &Tool, &str)>)],
    skipped: &[String],
    shapes: &[(String, Body)],
    bodies: &[(&str, &dyn Obstacle)],
    cancel: &dyn Fn() -> bool,
) -> Result<Arc<ProcessEnds>, String> {
    const STOPPED: &str = "stopped";
    let options = ProcessOptions { model: StockModel::Conservative, ..ProcessOptions::default() };
    // What this stock is made from, whole, for keeping it. A part of it that cannot be written
    // out keeps nothing.
    let from = (|| {
        let mut setups = Vec::new();
        let mut runs = Vec::new();
        for (su, ops) in made {
            let mut bare = (*su).clone();
            bare.operations.clear();
            setups.push(serde_json::to_string(&bare).ok()?);
            runs.push(
                ops.iter()
                    .map(|(t, tool, id)| Some(((*id).to_string(), serde_json::to_string(tool).ok()?, t.clone())))
                    .collect::<Option<Vec<_>>>()?,
            );
        }
        Some((setups, runs))
    })();
    if let Some((setups, runs)) = &from {
        let mut kept = stocks();
        if let Some(i) = kept.iter().position(|e| e.session == s.uid && e.options == options && e.is(setups, shapes, runs, skipped)) {
            // The newest last.
            let e = kept.remove(i);
            let ends = e.ends.clone();
            kept.push(e);
            return Ok(ends);
        }
    }
    // The kept stock that is the longest exact start of this job, to go on from.
    let prior = from.as_ref().and_then(|(setups, runs)| {
        stocks()
            .iter()
            .filter(|e| e.session == s.uid && e.options == options && e.starts(setups, shapes, runs))
            .max_by_key(|e| e.ran())
            .map(|e| e.ends.clone())
    });
    let setups: Vec<SetupRun<'_>> = made
        .iter()
        .map(|(setup, runs)| SetupRun { setup, operations: runs.iter().map(|(t, tool, _)| OperationRun { toolpath: t, tool }).collect() })
        .collect();
    let stock = match prior.map(|p| cam_sim::run_from(&p, &setups, bodies, &options, cancel)) {
        Some(Ok(ends)) => Ok(ends),
        // Not a start of this job after all (the simulation checks ids and order itself), or it
        // could not go on: from the start.
        _ if cancel() => return Err(STOPPED.into()),
        _ => cam_sim::run_ends(&setups, bodies, &options, cancel),
    };
    let stock = Arc::new(stock.map_err(|e| e.to_string())?);
    if stock.complete
        && let Some((setups, runs)) = from
    {
        let mut kept = stocks();
        let mine = kept.iter().filter(|e| e.session == s.uid).count();
        if mine >= MAX_KEPT_STOCKS
            && let Some(oldest) = kept.iter().position(|e| e.session == s.uid)
        {
            kept.remove(oldest);
        }
        while kept.len() >= MAX_KEPT_STOCKS_IN_ALL {
            kept.remove(0);
        }
        kept.push(KeptStock { session: s.uid, setups, bodies: shapes.to_vec(), runs, skipped: skipped.to_vec(), options, ends: stock.clone() });
    }
    Ok(stock)
}
