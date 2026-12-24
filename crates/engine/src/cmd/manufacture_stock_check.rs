//! The stock check that holds a post: a rapid that takes the tool through material, or the shank
//! or holder rubbing material on a feed move (the classic crash). Run on the job's in-process
//! stock (`cam_sim::process::run`): the setups the stock comes from are cut first, in order, so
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

use std::sync::Arc;

use solidcraft_cam_sim as cam_sim;
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{MoveKind, Setup, Stock, Toolpath};

use cam_sim::Obstacle;
use cam_sim::process::{OperationRun, ProcessOptions, SetupRun, StockModel, conservative_erosion};

use solidcraft_cam_sheet::SheetUnits;

use super::manufacture_output::length_words;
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

/// A stock's solid as the simulation reads it, on several cores at once.
pub(super) type StockSolid = Box<dyn Obstacle + Send + Sync>;

/// The shapes of a stock's bodies by name, for telling whether a kept stock still holds.
pub(super) fn stock_shapes(st: &ModelState, stock: &Stock) -> Vec<(String, solidcraft_kernel::Body)> {
    stock.bodies().into_iter().filter_map(|b| st.body(&b).map(|m| (b.clone(), m.body.clone()))).collect()
}

/// How far a body stock's facets may stand off its faces, mm (0.0004 in, far below the stock's
/// grid), then coarser ones (0.002 and 0.008 in) for a body they don't work out on: the stock is
/// that much larger, never smaller.
const STOCK_CHORDS: [f64; 3] = [0.01, 0.05, 0.2];

/// A body stock, ready to simulate.
pub(super) struct ReadStock {
    /// The name the simulation finds the solid by.
    pub(super) name: String,
    pub(super) solid: StockSolid,
    /// The most the solid stands outside the body, mm: nothing on the exact faces.
    pub(super) proud: f64,
    /// What to say about how it is read: that it is on its exact faces, and why.
    pub(super) note: Option<String>,
}

/// The solid of a body stock, all of its bodies as one; `None` for any other stock. Read on its
/// facets, never smaller than the body; a body that has no closed facets is measured exactly and
/// the note says so (Verify Vera on #684: never slow without a word). `Err` names a body that is
/// gone or can't be measured.
pub(super) fn stock_solid(st: &ModelState, stock: &Stock) -> Result<Option<ReadStock>, String> {
    read_stock(st, stock, solidcraft_cam_part::EXACT_WITHIN)
}

/// [`stock_solid`] for a stock that is grown: its distance is exact however far out, where a body
/// on its exact faces otherwise gives its box's from a few millimetres off.
pub(super) fn stock_solid_to_grow(st: &ModelState, stock: &Stock) -> Result<Option<ReadStock>, String> {
    read_stock(st, stock, f64::MAX)
}

/// The solid of [`stock_solid`], its exact faces measured to `within` mm outside each body's box.
fn read_stock(st: &ModelState, stock: &Stock, within: f64) -> Result<Option<ReadStock>, String> {
    let Some(name) = stock.solid_name() else { return Ok(None) };
    let bodies = stock.bodies();
    let solids = bodies
        .iter()
        .map(|b| st.body(b).map(|m| m.body.clone()).ok_or_else(|| format!("the stock body {b:?} is not in the design")))
        .collect::<Result<Vec<_>, _>>()?;
    let mesh = solids.iter().any(solidcraft_kernel::Body::is_mesh);
    let mut solid = solidcraft_cam_part::PartSolid::for_stock(solids)
        .map_err(|e| format!("the stock body {:?} could not be measured: {e}", bodies.join(", ")))?
        .with_exact_within(within);
    let mut reason = String::new();
    for chord in STOCK_CHORDS {
        match solidcraft_cam_part::FacetSolid::for_stock(solid, chord) {
            Ok(facets) => return Ok(Some(ReadStock { name, proud: facets.proud(), solid: Box::new(facets), note: None })),
            // The finest facets' reason: the coarser ones only stand in for them.
            Err((exact, why)) => {
                solid = *exact;
                if reason.is_empty() {
                    reason = why;
                }
            }
        }
    }
    // A mesh body has no exact faces to be read on.
    if mesh {
        return Err(format!("the stock body {:?} could not be measured: {reason}", bodies.join(", ")));
    }
    let note = format!("the stock {} is read on its exact faces, which is slow: {reason}", bodies.join(", "));
    Ok(Some(ReadStock { name, solid: Box::new(solid), proud: 0.0, note: Some(note) }))
}

/// What there is to say about how `stocks` are read, once each.
pub(super) fn read_notes(stocks: &[ReadStock]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for note in stocks.iter().filter_map(|r| r.note.as_ref()) {
        if !out.contains(note) {
            out.push(note.clone());
        }
    }
    out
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
pub(crate) fn stock_check(s: &Session, chain: &[(String, Vec<(String, Arc<Toolpath>)>)], cancel: &dyn Fn() -> bool, units: SheetUnits) -> StockCheck {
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
    let mut solids = Vec::new();
    for (id, _) in chain {
        match m.setup(id).map(|x| stock_solid(&st, &x.stock)) {
            Some(Ok(Some(solid))) => solids.push(solid),
            Some(Err(e)) => return StockCheck::unchecked(format!("{e}, so the stock is not checked")),
            _ => {}
        }
    }
    let bodies: Vec<(&str, &(dyn Obstacle + Sync))> = solids.iter().map(|r| (r.name.as_str(), &*r.solid as &(dyn Obstacle + Sync))).collect();
    let mut missing_tools = Vec::new();
    let mut ran: Vec<&str> = Vec::new();
    let mut runs = Vec::new();
    for (id, paths) in chain {
        let Some(su) = m.setup(id) else { continue };
        let mut ops = Vec::new();
        for (_, t) in paths {
            // A Manual NC entry (a stop, a note) runs with no tool and cuts nothing; `manual_note`
            // says what it does.
            if t.tool.is_empty() && t.moves.iter().all(|mv| matches!(mv.kind, MoveKind::Manual { .. })) {
                continue;
            }
            match m.tool(&t.tool) {
                Some(tool) => {
                    if id == last {
                        ran.push(t.operation.as_str());
                    }
                    ops.push(OperationRun { toolpath: t, tool });
                }
                None => missing_tools.push(format!("{} uses tool {:?}, which is not in the program", name_of(su, &t.operation), t.tool)),
            }
        }
        runs.push(SetupRun { setup: su, operations: ops });
    }
    let options = ProcessOptions { model: StockModel::Conservative, ..ProcessOptions::default() };
    let stock = match cam_sim::process::run(&runs, &bodies, &options, cancel) {
        Ok(stock) => stock,
        Err(e) => return StockCheck::unchecked(format!("the stock could not be simulated: {e}")),
    };
    let mut out = StockCheck { unchecked: missing_tools, notes: read_notes(&solids), ..StockCheck::default() };
    if !stock.complete {
        out.unchecked.push("the stock check was stopped before every toolpath was checked".into());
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
            // A probe cuts nothing: its moves are named once for the setup, with the part check's
            // notes (`manufacture_output::probe_note`).
            Err(_) if setup.operations.iter().any(|o| o.id == *op && super::manufacture_toolpath::is_probing(o)) => continue,
            Err(e) => {
                out.unchecked.push(format!("{name} could not be simulated against the stock: {e}"));
                continue;
            }
        };
        let edge = margin(record.after.dexels.cell());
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
