//! `cam.operation.compare_import`: how a rebuilt operation's cut differs from its original's (plan
//! `cam-plan/Plan - Rebuilt SurfCAM operations (2026-12-09).md`, step B3, Verify Vera's
//! conditions 1 and 2 on #338).
//!
//! Both toolpaths run through the same stock, a dexel grid over the area either can reach, and
//! the material left is compared column by column, both ways. A column one cut lower than the
//! other counts by the smaller of how much lower it is and how far across the other cut reaches
//! the same depth, so a wall a hair to one side reads as that hair, not as the wall's height. The
//! grid is stated with the result: finer than [`ImportedFrom::COMPARE_TOLERANCE`] where the
//! column count allows, and said when it is not. The result is kept on the operation with the key
//! of what was compared; a change to either toolpath, the tool or the stock makes it "not yet
//! compared" again.

use std::sync::Arc;

use serde_json::Value;
use solidcraft_cam_sim::sim::{SimOptions, simulate};
use solidcraft_cam_sim::stock::{DexelStock, MAX_COLUMNS};
use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{
    Finding, FindingKind, ImportCompare, ImportedFrom, MoveKind, Operation, OperationKind, Setup, Stock, Tool, Toolpath,
};
use solidcraft_doc::manufacture_locked as locked;

use super::CommandSpec;
use crate::params::bad;
use crate::schema::manufacture_import_compare::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const COMPARE: TypedContract<CompareImportParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] =
    &[CommandSpec::new("cam.operation.compare_import", "Compare With Original", crate::checked!("cam.operation.compare_import", compare_import))
        .icon("cam_locked")
        .contract(&COMPARE)
        .output(output_schema_for::<ImportCompared>)
        .params("operation: id of an operation rebuilt from an imported job → deeper, leaves, cell (mm), within_tolerance")];

/// How far across a column's match is looked for, mm, whatever the grid: a fixed distance, so a
/// coarse grid's search can't make a real gouge read small (Verify Vera, #350, who asked for about
/// 0.5 mm; 1.5 mm so that a wall 1 mm over still reads as 1 mm, her own test, not as its height).
/// Past it a difference counts by height, "up to"; within it, by how far across, "at least".
const REACH_MM: f64 = 1.5;
/// Past this many differing columns, a difference counts by height alone (the search across
/// would take too long); the result then reads larger, never smaller.
const MAX_SEARCHED: usize = 200_000;

/// The original operation `op` keeps beside it, when it is still in the setup as an imported
/// toolpath.
fn original_of<'a>(setup: &'a Setup, op: &Operation) -> Option<&'a Operation> {
    let id = op.imported.as_ref()?.original.as_deref()?;
    setup.operations.iter().find(|o| o.id == id && o.id != op.id && locked::locked_of(&o.kind).is_some())
}

/// The tool of `op`'s original imported toolpath, when both are still there.
pub(super) fn original_tool<'a>(program: &'a Manufacture, setup: &Setup, op: &Operation) -> Option<&'a Tool> {
    program.tool(&original_of(setup, op)?.tool)
}

/// The key of what a compare of `op` reads now: its toolpath's moves, the original's moves hash,
/// both tools and the stock. `None` when there is no original to compare with.
pub(super) fn key(setup: &Setup, op: &Operation, tool: &Tool, original_tool: &Tool, toolpath: &Toolpath) -> Option<String> {
    let original = locked::locked_of(&original_of(setup, op)?.kind)?;
    let bytes = serde_json::to_vec(&(&toolpath.moves, &original.moves_hash, tool, original_tool, &setup.stock)).ok()?;
    Some(locked::sha256_hex(&bytes))
}

/// The findings a kept compare gives: red where the cut differs past the tolerance, deeper or
/// wider first, or where the grid was too coarse to say; otherwise a note that it matches.
pub(super) fn findings(c: &ImportCompare) -> Vec<Finding> {
    let tol = ImportedFrom::COMPARE_TOLERANCE;
    let mut out = Vec::new();
    if c.deeper > tol {
        out.push(Finding {
            at: c.deeper_at.unwrap_or([0.0; 3]),
            kind: FindingKind::ImportCutsDeeper { by: c.deeper, cell: c.cell, at_least: c.deeper_at_least },
        });
    }
    if c.leaves > tol {
        out.push(Finding {
            at: c.leaves_at.unwrap_or([0.0; 3]),
            kind: FindingKind::ImportLeavesMore { by: c.leaves, cell: c.cell, at_least: c.leaves_at_least },
        });
    }
    if out.is_empty() {
        let kind = if c.cell > tol {
            FindingKind::ImportCompareCoarse { cell: c.cell }
        } else {
            FindingKind::note("Matches its original imported toolpath within {}, compared on a {} grid", &[tol, c.cell])
        };
        out.push(Finding { at: [0.0; 3], kind });
    }
    out
}

/// The lowest and highest heights `t` cuts at (feed moves and the bottoms of its cycles), and its
/// XY reach (moves other than rapids).
fn cut_extent(t: &Toolpath) -> Option<([f64; 2], [f64; 2], f64, f64)> {
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    let (mut z_lo, mut z_hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for m in &t.moves {
        let bottom = match &m.kind {
            MoveKind::Rapid => continue,
            MoveKind::Cycle { depth, .. } => m.to[2] - depth,
            _ => m.to[2],
        };
        for k in 0..2 {
            lo[k] = lo[k].min(m.to[k]);
            hi[k] = hi[k].max(m.to[k]);
        }
        z_lo = z_lo.min(bottom);
        z_hi = z_hi.max(m.to[2]);
    }
    (z_lo.is_finite() && z_hi.is_finite()).then_some((lo, hi, z_lo, z_hi))
}

/// Runs `rebuilt` with `tool` and `original` with `original_tool` (each its own, Verify Vera on
/// #350) through the same stock (the setup's `stock` top, or the original's highest cut) and
/// compares what each leaves. In the operation's frame.
pub(super) fn compare(
    stock: &Stock,
    tool: &Tool,
    original_tool: &Tool,
    rebuilt: &Toolpath,
    original: &Toolpath,
) -> std::result::Result<ImportCompare, String> {
    let (alo, ahi, az_lo, _) = cut_extent(rebuilt).ok_or("the rebuilt operation cuts nothing")?;
    let (blo, bhi, bz_lo, bz_hi) = cut_extent(original).ok_or("the original toolpath cuts nothing")?;
    let reach = tool.diameter.max(original_tool.diameter) / 2.0 + 1.0;
    let lo = [alo[0].min(blo[0]) - reach, alo[1].min(blo[1]) - reach];
    let hi = [ahi[0].max(bhi[0]) + reach, ahi[1].max(bhi[1]) + reach];
    let top = match stock {
        Stock::Box { max, .. } => max[2],
        Stock::Cylinder { z_max, .. } | Stock::Tube { z_max, .. } => *z_max,
        _ => bz_hi,
    };
    let bottom = az_lo.min(bz_lo) - 1.0;
    if !(top > bottom) {
        return Err("neither toolpath reaches the stock".into());
    }
    let area = (hi[0] - lo[0]) * (hi[1] - lo[1]);
    // As fine as the tolerance asks, unless the area needs more columns than a grid holds.
    let cell = (ImportedFrom::COMPARE_TOLERANCE / 2.0).max((area / (MAX_COLUMNS as f64 * 0.9)).sqrt());
    let fresh = DexelStock::boxed([lo[0], lo[1], bottom], [hi[0], hi[1], top], cell).map_err(|e| e.to_string())?;
    let (mut a, mut b) = (fresh.clone(), fresh);
    let options = SimOptions::default();
    simulate(rebuilt, tool, &mut a, &options).map_err(|e| e.to_string())?;
    simulate(original, original_tool, &mut b, &options).map_err(|e| e.to_string())?;
    let (nx, ny) = a.dims();
    let height = |s: &DexelStock, i: usize, j: usize| s.column(i, j).last().map_or(bottom, |iv| iv.1);
    // Most found, where, and whether it came from the search across (then it is a least).
    let mut deeper = (0.0, None, false);
    let mut leaves = (0.0, None, false);
    let reach_cells = (REACH_MM / cell).floor() as i64;
    let mut searched = 0;
    for j in 0..ny {
        for i in 0..nx {
            let (ha, hb) = (height(&a, i, j), height(&b, i, j));
            if (ha - hb).abs() <= 1e-9 {
                continue;
            }
            // `low` cut deeper here than `high`: how far across does `high` reach the same depth?
            let (low, high, down, worst) = if ha < hb { (ha, &b, hb - ha, &mut deeper) } else { (hb, &a, ha - hb, &mut leaves) };
            if down <= worst.0 {
                continue;
            }
            let near = if searched < MAX_SEARCHED && reach_cells > 0 {
                searched += 1;
                across(high, i, j, low, nx, ny, bottom, reach_cells).filter(|d| *d < down)
            } else {
                None
            };
            let by = near.unwrap_or(down);
            if by > worst.0 {
                let (x, y) = a.center(i, j);
                *worst = (by, Some([x, y, low]), near.is_some());
            }
        }
    }
    Ok(ImportCompare {
        key: String::new(),
        cell,
        deeper: deeper.0,
        deeper_at: deeper.1,
        deeper_at_least: deeper.2,
        leaves: leaves.0,
        leaves_at: leaves.1,
        leaves_at_least: leaves.2,
    })
}

/// The distance from column `(i, j)` to the nearest column of `s` cut down to `depth` or lower,
/// within `reach` cells and [`REACH_MM`]. Looked for ring by ring outwards, stopping once no
/// farther ring can be nearer.
#[allow(clippy::too_many_arguments)]
fn across(s: &DexelStock, i: usize, j: usize, depth: f64, nx: usize, ny: usize, bottom: f64, reach: i64) -> Option<f64> {
    let cell = s.cell();
    let mut best: Option<f64> = None;
    let look = |di: i64, dj: i64, best: &mut Option<f64>| {
        let (ii, jj) = (i as i64 + di, j as i64 + dj);
        if ii < 0 || jj < 0 || ii >= nx as i64 || jj >= ny as i64 {
            return;
        }
        let h = s.column(ii as usize, jj as usize).last().map_or(bottom, |iv| iv.1);
        let d = ((di * di + dj * dj) as f64).sqrt() * cell;
        if h <= depth + 1e-9 && d <= REACH_MM && best.is_none_or(|b| d < b) {
            *best = Some(d);
        }
    };
    for k in 1..=reach {
        if best.is_some_and(|b| b <= k as f64 * cell) {
            break;
        }
        for t in -k..=k {
            look(t, -k, &mut best);
            look(t, k, &mut best);
            if t != -k && t != k {
                look(-k, t, &mut best);
                look(k, t, &mut best);
            }
        }
    }
    best
}

fn compare_import(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.operation.compare_import";
    let r: CompareImportParams = crate::schema::read(CMD, p)?;
    let (si, oi) = s.doc.manufacture.find_operation(&r.operation).ok_or_else(|| bad(CMD, format!("no operation {:?}", r.operation)))?;
    let setup = s.doc.manufacture.setups[si].clone();
    let op = setup.operations[oi].clone();
    if op.imported.is_none() {
        return Err(bad(CMD, "this operation was not rebuilt from an imported job, so there is nothing to compare it with"));
    }
    let original = original_of(&setup, &op).ok_or_else(|| bad(CMD, "its original imported toolpath is no longer in the setup"))?.clone();
    if !matches!(op.kind, OperationKind::ThreeAxis(_)) || !matches!(original.kind, OperationKind::ThreeAxis(_)) {
        return Err(bad(CMD, "only 3-axis operations can be compared with their original yet"));
    }
    let tool = s.doc.manufacture.tool(&op.tool).cloned().ok_or_else(|| bad(CMD, format!("its tool {:?} is not in the program", op.tool)))?;
    let original_tool = s.doc.manufacture.tool(&original.tool).cloned().ok_or_else(|| bad(CMD, "its original's tool is not in the program"))?;
    let st = s.world_state()?;
    let (rebuilt, _, _) = super::manufacture_toolpath::toolpath_of(s, &st, &op.id).map_err(|e| bad(CMD, e))?;
    let theirs = locked::toolpath(&s.doc.plugin_data, &setup, &original, &original_tool, None)
        .ok_or_else(|| bad(CMD, "its original is not an imported toolpath"))?;
    if theirs.moves.is_empty() {
        return Err(bad(CMD, "its original imported toolpath's moves are missing or damaged"));
    }
    let mut result = compare(&setup.stock, &tool, &original_tool, &rebuilt, &theirs).map_err(|e| bad(CMD, e))?;
    result.key =
        key(&setup, &op, &tool, &original_tool, &rebuilt).ok_or_else(|| bad(CMD, "its original imported toolpath is no longer in the setup"))?;
    let tol = ImportedFrom::COMPARE_TOLERANCE;
    let out = ImportCompared {
        operation: op.id.clone(),
        deeper: result.deeper,
        leaves: result.leaves,
        cell: result.cell,
        within_tolerance: result.deeper <= tol && result.leaves <= tol && result.cell <= tol,
    };
    let mut program = (*s.doc.manufacture).clone();
    if let Some(i) = program.setups[si].operations[oi].imported.as_mut() {
        i.compared = Some(result);
    }
    s.doc_mut().manufacture = Arc::new(program);
    serde_json::to_value(out).map_err(|e| bad(CMD, e.to_string()))
}

#[cfg(test)]
#[path = "manufacture_import_compare_tests.rs"]
mod tests;
