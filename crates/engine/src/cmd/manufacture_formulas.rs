//! Works an operation's kept formulas out again (`cam_model::formula`, PR #469).
//!
//! George, 2026-12-09: "i use the parameter flutelength a lot when programing". A formula such
//! as `flute - 0.02` was typed into a box and kept beside its number. When the operation is
//! saved, its tool is swapped, or its tool changes (`cam.tools.add` replacing it,
//! `cam.tools.take_master`), each formula is worked out again with the tool's words (`flute`,
//! `dia`, `radius`, `stickout`, `shoulder`, `shank`) and the design's parameters, inside that
//! command's undo step. Never when a design is opened.
//!
//! A formula that can't be worked out, or whose answer the operation's own checks refuse,
//! leaves the box at its last number and is named in a `SetupFinding::FormulaNotUsed` warning.
//! A formula whose box went away is dropped and named the same way. A box whose formula works
//! loses its warning.

use solidcraft_cam_library::tool_words;
use solidcraft_doc::Document;
use solidcraft_doc::expr;
use solidcraft_doc::manufacture as mfg;
use solidcraft_doc::manufacture::model::{FormulaUnit, Operation, SetupFinding, Tool};

use super::manufacture::manufacture;
use crate::Session;

/// One formula worked out, mm, or why not.
pub(crate) fn work_out(doc: &Document, tool: Option<&Tool>, text: &str, unit: FormulaUnit) -> Result<f64, String> {
    let words = tool.map(tool_words::values).unwrap_or_default();
    let u = match unit {
        FormulaUnit::Mm => "mm",
        FormulaUnit::Inch => "in",
    };
    let defaults = expr::Defaults::for_unit(u, unit.mm());
    let params = std::cell::OnceCell::new();
    let value = expr::eval_with_defaults(
        text,
        &|n| match words.iter().find(|(w, _)| *w == n) {
            Some((_, mm)) => Ok(expr::Value::length(*mm)),
            None => params
                .get_or_init(|| doc.param_values().0)
                .get(n)
                .copied()
                .ok_or_else(|| solidcraft_doc::DocError::Expr(format!("no tool word or parameter named `{n}`"))),
        },
        defaults,
    )
    .and_then(|v| v.to_kind_in(expr::Kind::Length, defaults))
    .map_err(|e| e.to_string())?;
    if value.is_finite() { Ok(value) } else { Err("it does not give a number".into()) }
}

/// The operation with its formulas worked out again, and the warnings for the formulas not used
/// (each a `FormulaNotUsed` for this operation). Each formula is tried on its own: a refused one
/// keeps its box's last number and does not stop the others.
pub(crate) fn reworked(doc: &Document, op: &Operation) -> (Operation, Vec<SetupFinding>) {
    let mut out = op.clone();
    let mut findings = Vec::new();
    let not_used = |field: &str, why: String| SetupFinding::FormulaNotUsed { operation: op.id.clone(), field: field.to_string(), why };
    for field in mfg::model::drop_stale_formulas(&mut out) {
        findings.push(not_used(&field, "the operation no longer has that box, so the formula was dropped".into()));
    }
    let tool = doc.manufacture.tool(&out.tool);
    for f in out.formulas.clone() {
        let mm = match work_out(doc, tool, &f.text, f.unit) {
            Ok(mm) => mm,
            Err(why) => {
                findings.push(not_used(&f.field, format!("\"{}\" could not be worked out: {why}", short(&f.text))));
                continue;
            }
        };
        let mut trial = out.clone();
        let checked = mfg::model::set_formula_value(&mut trial.kind, &f.field, mm)
            .and_then(|()| mfg::check_operation(&mut trial))
            .and_then(|()| tool.map_or(Ok(()), |t| mfg::check_operation_tool(&trial, t)));
        match checked {
            Ok(()) => out = trial,
            Err(why) => findings.push(not_used(&f.field, format!("its answer was refused: {why}"))),
        }
    }
    (out, findings)
}

fn short(s: &str) -> String {
    let cut: String = s.chars().take(60).collect();
    if cut.len() < s.len() { format!("{cut}...") } else { cut }
}

/// Puts an operation's formula warnings in its setup: the old ones for this operation are
/// replaced by `findings`.
pub(crate) fn set_findings(s: &mut Session, setup: usize, op: &str, findings: Vec<SetupFinding>) {
    let had = s.doc.manufacture.setups[setup].findings.iter().any(|f| is_for(f, op));
    if !had && findings.is_empty() {
        return;
    }
    let list = &mut manufacture(s).setups[setup].findings;
    list.retain(|f| !is_for(f, op));
    list.extend(findings);
}

fn is_for(f: &SetupFinding, op: &str) -> bool {
    matches!(f, SetupFinding::FormulaNotUsed { operation, .. } if operation == op)
}

/// Works out again the formulas of every operation that uses one of `tools`, after those tools
/// changed. Returns the ids of the operations whose numbers changed.
pub(crate) fn rework_tool_users(s: &mut Session, tools: &[String]) -> Vec<String> {
    let mut changed = Vec::new();
    for si in 0..s.doc.manufacture.setups.len() {
        for oi in 0..s.doc.manufacture.setups[si].operations.len() {
            let op = &s.doc.manufacture.setups[si].operations[oi];
            if op.formulas.is_empty() || !tools.contains(&op.tool) {
                continue;
            }
            let (new, findings) = reworked(&s.doc, op);
            let id = new.id.clone();
            if new != *op {
                manufacture(s).setups[si].operations[oi] = new;
                changed.push(id.clone());
            }
            set_findings(s, si, &id, findings);
        }
    }
    changed
}

#[cfg(test)]
#[path = "manufacture_formulas_tests.rs"]
mod tests;
