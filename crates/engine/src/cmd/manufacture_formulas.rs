//! Math kept in a toolpath ([`FieldFormula`]): its numbers follow the tool and the design's
//! parameters. The numbers are what every reader reads; here they are worked out again after a
//! command that changed what the math reads.

use std::cell::OnceCell;
use std::collections::BTreeMap;

use solidcraft_cam_library::tool_words::{self, Size};
use solidcraft_doc::expr::{self, Kind as ValueKind, Value};
use solidcraft_doc::manufacture as mfg;
use solidcraft_doc::manufacture::model::{FieldFormula, FieldKind, Operation, Tool};
use solidcraft_doc::{DocError, Document, Result};

use crate::Session;

/// Two lengths (mm) or angles (radians) nearer than this are the same.
const SAME: f64 = 1e-9;

/// A saved number can be this far from its math: a form shows a length to a millionth of an inch,
/// and one that shows as it did is saved as it was.
const ROUNDED: f64 = 2e-5;

/// The design's parameters, worked out the first time one is read.
struct Params<'a> {
    doc: &'a Document,
    values: OnceCell<BTreeMap<String, Value>>,
}

impl<'a> Params<'a> {
    fn of(doc: &'a Document) -> Self {
        Self { doc, values: OnceCell::new() }
    }

    fn get(&self, name: &str) -> Option<Value> {
        self.values.get_or_init(|| self.doc.param_values().0).get(name).copied()
    }
}

/// `text` read with `tool`'s sizes as words (`flute length`, `diameter`, ...: cam-library's
/// `tool_words`) and the design's parameters; a bare number is in `unit`. A name the design gave one
/// of its own parameters is that parameter. A size the tool doesn't have is refused, never read as 0;
/// a corner radius of 0 is a square end.
pub fn eval_typed(doc: &Document, tool: Option<&Tool>, unit: &str, text: &str, kind: ValueKind) -> Result<f64> {
    let own = |n: &str| doc.has_parameter(n);
    eval_with(&Params::of(doc), tool, &|n| !own(n), unit, &tool_words::one_word(text, &own), kind)
}

/// `text` worked out; `short` says whether a short name (`flute`) is the tool's size. The long
/// spelling always is.
fn eval_with(params: &Params<'_>, tool: Option<&Tool>, short: &dyn Fn(&str) -> bool, unit: &str, text: &str, kind: ValueKind) -> Result<f64> {
    let defaults = expr::Defaults::for_unit(unit, expr::unit_info(unit).map_or(1.0, |(_, scale)| scale));
    let value = expr::eval_with_defaults(
        text,
        &|n| {
            let word = tool_words::find(n).filter(|(_, always)| *always || short(n));
            if let (Some((word, _)), Some(tool)) = (word, tool) {
                return match word.size(tool) {
                    Some(Size::Length(mm)) => Ok(Value::length(mm)),
                    Some(Size::Angle(rad)) => Ok(Value::angle(rad)),
                    Some(Size::Number(v)) => Ok(Value::num(v)),
                    None => Err(DocError::Expr(format!("this tool has no {}", word.name.replace('_', " ")))),
                };
            }
            params.get(n).ok_or_else(|| DocError::Expr(format!("unknown parameter `{n}`")))
        },
        defaults,
    )?
    .to_kind(kind)?;
    if value.is_finite() { Ok(value) } else { Err(DocError::Expr("the result isn't a number".into())) }
}

/// Math as it is kept. A short name in it was the design's own when it was saved ([`kept`]), so one
/// the design no longer has is unknown, never the tool's.
fn worked_out(params: &Params<'_>, tool: Option<&Tool>, f: &FieldFormula) -> Result<f64> {
    let kind = match mfg::model::formula::kind_of(&f.field) {
        Some(FieldKind::Length) => ValueKind::Length,
        Some(FieldKind::Angle) => ValueKind::Angle,
        None => return Err(DocError::Expr(format!("no field {:?}", f.field))),
    };
    eval_with(params, tool, &|_| false, &f.unit, &f.text, kind)
}

/// Whether `text` is math and not a plain number: only math is kept.
pub fn is_math(text: &str) -> bool {
    !expr::references(&tool_words::one_word(text, &|_| false)).is_empty()
        || text.trim().trim_start_matches(['-', '+']).contains(['+', '-', '*', '/', '(', '^'])
}

/// `given` as a toolpath keeps it: plain numbers left out, and the tool's sizes in the spelling
/// that is always the tool's, so a design parameter named `flute` later changes nothing.
pub(super) fn kept(doc: &Document, given: Vec<FieldFormula>) -> Vec<FieldFormula> {
    let own = |name: &str| doc.has_parameter(name);
    given.into_iter().filter(|f| is_math(&f.text)).map(|f| FieldFormula { text: tool_words::always_the_tools(f.text.trim(), &own), ..f }).collect()
}

/// What is wrong with the math of one of a toolpath's numbers. The number stays as it was saved.
#[derive(Clone, Debug, PartialEq)]
pub enum FormulaFault {
    /// It no longer comes to a number, and why.
    NotWorkedOut(String),
    /// It comes to this and not to the number that is saved.
    Differs { comes_to: f64 },
}

/// Every number of `op` its math no longer makes: the field, what is saved, and what is wrong.
pub fn faults(doc: &Document, op: &Operation) -> Vec<(String, f64, FormulaFault)> {
    if op.formulas.is_empty() {
        return Vec::new();
    }
    let params = Params::of(doc);
    let tool = doc.manufacture.tool(&op.tool);
    let one = |f: &FieldFormula| {
        let saved = op.formula_number(&f.field)?;
        let fault = match worked_out(&params, tool, f) {
            Ok(v) if (v - saved).abs() <= ROUNDED => return None,
            Ok(comes_to) => FormulaFault::Differs { comes_to },
            Err(e) => FormulaFault::NotWorkedOut(e.to_string()),
        };
        Some((f.field.clone(), saved, fault))
    };
    op.formulas.iter().filter_map(one).collect()
}

/// [`faults`] of `ops` as Post says them, each by the name of its toolpath. The program is written
/// with the saved numbers.
pub(super) fn lines<'a>(doc: &Document, ops: impl Iterator<Item = &'a Operation>, words: &dyn Fn(f64) -> String) -> Vec<String> {
    let mut out = Vec::new();
    for op in ops.filter(|op| !op.suppressed) {
        for (field, saved, fault) in faults(doc, op) {
            let shown = |v: f64| match mfg::model::formula::kind_of(&field) {
                Some(FieldKind::Angle) => format!("{:.3}°", v.to_degrees()),
                _ => words(v),
            };
            let Some(f) = op.formulas.iter().find(|f| f.field == field) else { continue };
            let (what, math, was) = (field.replace('_', " "), f.text.replace('_', " "), shown(saved));
            out.push(match fault {
                FormulaFault::NotWorkedOut(why) => {
                    format!("{}: the math of its {what} ({math}) doesn't work out, so it is posted at {was}: {why}", op.name)
                }
                FormulaFault::Differs { comes_to } => {
                    format!("{}: the math of its {what} ({math}) comes to {} now, and it is posted at {was}", op.name, shown(comes_to))
                }
            });
        }
    }
    out
}

/// Whether `text` names a parameter that was renamed, or deleted, between `before` and `now`.
fn renamed(before: &Document, now: &Document, text: &str) -> bool {
    expr::references(text).iter().any(|n| before.has_parameter(n) && !now.has_parameter(n))
}

/// `op` after a change to the design from `before`, `None` when it stays as it is.
///
/// A number whose math reads something that changed moves with it, unless the toolpath can't have
/// the answer: then the last number stays, and [`faults`] says so. A number that was itself written
/// to something else than its math makes loses the math: the last thing given counts.
fn followed(now: &Params<'_>, before: &Params<'_>, was: Option<&Operation>, op: &Operation) -> Option<Operation> {
    let tool = now.doc.manufacture.tool(&op.tool);
    let mut next = op.clone();
    for f in &op.formulas {
        let Some(saved) = op.formula_number(&f.field) else {
            next.formulas.retain(|x| x.field != f.field);
            continue;
        };
        let answer = worked_out(now, tool, f).ok();
        if answer.is_some_and(|v| (v - saved).abs() <= SAME) {
            continue;
        }
        let same_math = was.filter(|was| was.formulas.iter().any(|old| old == f || old.field == f.field && renamed(before.doc, now.doc, &old.text)));
        let untouched = same_math.and_then(|was| was.formula_number(&f.field)).is_some_and(|v| (v - saved).abs() <= SAME);
        if !untouched {
            // Rounded by a form on its way here: the math is still what was typed.
            if answer.is_some_and(|v| (v - saved).abs() > ROUNDED) || (same_math.is_some() && answer.is_none()) {
                next.formulas.retain(|x| x.field != f.field);
            }
            continue;
        }
        let old_tool = was.and_then(|was| before.doc.manufacture.tool(&was.tool));
        let moved = worked_out(before, old_tool, f).ok() != answer;
        let Some(answer) = answer.filter(|_| moved) else { continue };
        let mut tried = next.clone();
        let fits = tried.set_formula_number(&f.field, answer)
            && mfg::check_operation(&mut tried).is_ok()
            && tool.is_none_or(|t| mfg::check_operation_tool(&tried, t).is_ok());
        if fits {
            next = tried;
        }
    }
    (next != *op).then_some(next)
}

/// `op` with the numbers its math makes for its own tool. One the math doesn't come to, or the
/// toolpath can't have, stays as it is, and [`faults`] says so.
pub(super) fn worked_for_its_tool(doc: &Document, op: &Operation) -> Operation {
    let mut next = op.clone();
    let params = Params::of(doc);
    let tool = doc.manufacture.tool(&op.tool);
    for f in &op.formulas {
        let Ok(answer) = worked_out(&params, tool, f) else { continue };
        let mut tried = next.clone();
        let other = next.formula_number(&f.field).is_some_and(|v| (v - answer).abs() > SAME);
        let fits = other
            && tried.set_formula_number(&f.field, answer)
            && mfg::check_operation(&mut tried).is_ok()
            && tool.is_none_or(|t| mfg::check_operation_tool(&tried, t).is_ok());
        if fits {
            next = tried;
        }
    }
    next
}

/// After a change to the design, in its own undo step: every toolpath's numbers follow their math.
/// `before` is the design as it was. Whether the design changed.
pub(crate) fn follow(s: &mut Session, before: &Document) -> bool {
    let any = |doc: &Document| doc.manufacture.setups.iter().flat_map(|x| &x.operations).any(|o| !o.formulas.is_empty());
    if !any(&s.doc) {
        return false;
    }
    let doc = s.doc.clone();
    let (now, was) = (Params::of(&doc), Params::of(before));
    let mut changed = Vec::new();
    for (si, setup) in doc.manufacture.setups.iter().enumerate() {
        for (oi, op) in setup.operations.iter().enumerate().filter(|(_, o)| !o.formulas.is_empty()) {
            let old = before.manufacture.find_operation(&op.id).and_then(|(a, b)| before.manufacture.setups.get(a)?.operations.get(b));
            if let Some(next) = followed(&now, &was, old, op) {
                changed.push((si, oi, next));
            }
        }
    }
    if changed.is_empty() {
        return false;
    }
    let m = super::manufacture::manufacture(s);
    for (si, oi, next) in changed {
        if let Some(op) = m.setups.get_mut(si).and_then(|x| x.operations.get_mut(oi)) {
            *op = next;
        }
    }
    true
}

#[cfg(test)]
#[path = "manufacture_formulas_tests.rs"]
mod tests;
