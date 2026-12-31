//! The math typed in a toolpath's boxes, kept with it: which box is which saved number, what a
//! Save sends, and what an opened toolpath's boxes show.

use std::collections::HashMap;
use std::sync::Arc;

use solidcraft_cam_library::tool_words;
use solidcraft_engine::cmd::manufacture_formulas::{FormulaFault, faults, is_math};
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind;
use solidcraft_engine::doc::manufacture::model::{FieldFormula, FieldKind, Operation, formula};

use crate::manufacture_height_view::Height;
use crate::manufacture_operation_form::{OperationForm, StrategyChoice as S};
use crate::{SolveApp, length_input};

/// The height `field` is, when it is one.
fn height(field: &str) -> Option<Height> {
    Some(match field {
        "top" => Height::Top,
        "bottom" => Height::Bottom,
        "clearance" => Height::Clearance,
        "retract" => Height::Retract,
        _ => return None,
    })
}

/// The box of the saved number `field` in the form as it is; `None` where the form shows none. A
/// height's is where its math is typed: over what it is measured from, or the height itself.
fn box_of<'a>(f: &'a mut OperationForm, field: &str) -> Option<&'a mut String> {
    if let Some(height) = height(field) {
        return Some(if f.heights_from.chosen(height) { f.heights_from.offset_mut(height) } else { height.text_mut(f) });
    }
    let of = f.strategy;
    Some(match field {
        "stepdown" => &mut f.stepdown,
        "stepover" => &mut f.stepover,
        "radial_stock" => &mut f.radial_stock,
        "axial_stock" => &mut f.axial_stock,
        "ramp_angle" => &mut f.ramp_angle,
        "lead_radius" => &mut f.lead_radius,
        "overlap" => &mut f.overlap,
        "optimal_load" => &mut f.optimal_load,
        "fine_stepdown" => &mut f.fine_stepdown,
        "corner_to_leave" => &mut f.corner_to_leave,
        "past_part" => &mut f.past_part,
        "finish_stepover" => &mut f.finish_stepover,
        "finish_depth" => &mut f.face_finish_depth,
        "tolerance" => &mut f.tolerance,
        "cusp" if of != S::Chamfer => &mut f.cusp,
        "angle" if of == S::Engrave => &mut f.angle,
        "angle" => &mut f.parallel_angle,
        "slope" => &mut f.slope,
        "slope_from" => &mut f.slope_from,
        "slope_to" => &mut f.slope_to,
        "extension" => &mut f.blend_extension,
        "chamfer_width" if of == S::Drill => &mut f.hole_chamfer_size,
        "chamfer_width" => &mut f.chamfer_width,
        "tip_offset" => &mut f.tip_offset,
        "axial_offset" => &mut f.axial_offset,
        "peck" => &mut f.peck,
        "break_through" if of == S::Bore => &mut f.bore_through,
        "break_through" => &mut f.break_through,
        "feed_height" => &mut f.drill_feed_height,
        "pitch" if of == S::Bore => &mut f.bore_pitch,
        "pitch" => &mut f.pitch,
        "thread_depth" => &mut f.thread_depth,
        "letter_height" => &mut f.letter_height,
        "depth" => &mut f.depth,
        _ => return None,
    })
}

/// What every box holds, as Save sends it: the engine keeps those that are math and make their
/// number. Math typed while the design was in another unit goes as it was saved until its box
/// is changed.
pub(crate) fn typed(doc: &Document, f: &mut OperationForm) -> Vec<FieldFormula> {
    let mut all = held(doc, f, &|_| true);
    for m in &mut all {
        if let Some(text) = mended(doc, f, m) {
            m.text = text;
        }
    }
    all
}

/// The math `m` of a box as it is read, where that isn't as it was typed.
fn mended(doc: &Document, f: &OperationForm, m: &FieldFormula) -> Option<String> {
    let length = formula::kind_of(&m.field) == Some(FieldKind::Length) && m.unit == length_input::unit(doc);
    length.then(|| crate::manufacture_operation_form::mended(doc, doc.manufacture.tool(&f.tool), &m.text, Kind::Length)).flatten()
}

/// Puts the math in the boxes as it is read, once no box is being typed in.
fn tidy(doc: &Document, f: &mut OperationForm, math: &[FieldFormula]) {
    for m in math {
        let Some(text) = mended(doc, f, m) else { continue };
        if let Some(shown) = box_of(f, &m.field).filter(|shown| **shown == m.text) {
            *shown = text;
        }
    }
}

/// [`typed`], of the boxes whose math passes `wanted`.
fn held(doc: &Document, f: &mut OperationForm, wanted: &dyn Fn(&str) -> bool) -> Vec<FieldFormula> {
    let unit = length_input::unit(doc);
    let mut out = Vec::new();
    for (field, _) in formula::FIELDS {
        let other = f.math_in_other_units.iter().any(|(m, _)| m.field == *field);
        let Some(text) = box_of(f, field).filter(|text| other || wanted(text)).map(|text| text.clone()) else { continue };
        let saved = f.math_in_other_units.iter().find(|(m, shown)| m.field == *field && *shown == text).map(|(m, _)| m);
        let math = saved.cloned().unwrap_or_else(|| FieldFormula { field: (*field).to_string(), text, unit: unit.to_string() });
        if wanted(&math.text) {
            out.push(math);
        }
    }
    out
}

/// What the math in the form's boxes comes to now, by the box's text. Text that is math for a
/// length and for an angle at once is left out: it would say the one for the other.
fn values(doc: &Document, f: &OperationForm, math: Vec<FieldFormula>) -> crate::ui_kit::MathValues {
    let mut values = HashMap::new();
    let mut two_kinds = Vec::new();
    for m in math {
        let Some(kind) = formula::kind_of(&m.field) else { continue };
        let read = match kind {
            FieldKind::Length => Kind::Length,
            FieldKind::Angle => Kind::Angle,
        };
        let Ok(v) = f.eval(doc, &m.text, read) else { continue };
        let said = shown(doc, kind, v);
        if values.insert(m.text.clone(), said.clone()).is_some_and(|was| was != said) {
            two_kinds.push(m.text);
        }
    }
    for text in two_kinds {
        values.remove(&text);
    }
    Arc::new(values)
}

/// The math in the form's boxes.
fn math_in(doc: &Document, f: &mut OperationForm) -> Vec<FieldFormula> {
    held(doc, f, &is_math)
}

/// What the form's math was last worked out for: the design, the tool and the math.
#[derive(Clone, PartialEq)]
struct ReadFor((u64, u64), String, Vec<FieldFormula>);

/// [`values`] of the open form: worked out again only when the math, the tool or the design has
/// changed, since it can read every parameter of the design.
pub(crate) fn shown_values(app: &SolveApp, ctx: &egui::Context, f: &mut OperationForm) -> crate::ui_kit::MathValues {
    let doc = &app.session.doc;
    let mut math = math_in(doc, f);
    if math.is_empty() {
        return Arc::default();
    }
    if ctx.memory(|m| m.focused()).is_none() {
        tidy(doc, f, &math);
        math = math_in(doc, f);
    }
    let now = ReadFor((app.session.uid, app.session.work_revision()), f.tool.clone(), math);
    let id = egui::Id::unique("cam_op_math_values");
    if let Some((_, kept)) = ctx.data(|d| d.get_temp::<(ReadFor, crate::ui_kit::MathValues)>(id)).filter(|(read, _)| *read == now) {
        return kept;
    }
    let values = values(doc, f, now.2.clone());
    ctx.data_mut(|d| d.insert_temp(id, (now, Arc::clone(&values))));
    values
}

/// `v` of this kind for a person to read.
fn shown(doc: &Document, kind: FieldKind, v: f64) -> String {
    match kind {
        FieldKind::Length => length_input::shown(doc, v),
        FieldKind::Angle => format!("{}°", crate::manufacture_operation_form::trim_number(v.to_degrees())),
    }
}

/// Puts the math `op` was saved with in the boxes of `f`, which hold its numbers.
pub(crate) fn show(doc: &Document, f: &mut OperationForm, op: &Operation) {
    let unit = length_input::unit(doc);
    let own = |n: &str| doc.has_parameter(n);
    for m in &op.formulas {
        // A name of the design that is gone and that a box would read as the tool's: the box keeps
        // the number, and the line over the form says what happened.
        if tool_words::always_the_tools(&m.text, &own) != m.text {
            continue;
        }
        let Some(text) = box_of(f, &m.field) else { continue };
        if m.unit != unit {
            let shown = text.clone();
            f.math_in_other_units.push((m.clone(), shown));
            continue;
        }
        *text = tool_words::as_offered(&m.text, &own);
        if let Some(height) = height(&m.field) {
            f.heights_from.offset_is_set(height);
        }
    }
}

/// What the row of `field` is called.
fn label(field: &str) -> &'static str {
    match field {
        "top" => tr!("ui.cam_op_top"),
        "bottom" => tr!("ui.cam_op_bottom"),
        "clearance" => tr!("ui.cam_op_clearance"),
        "retract" => tr!("ui.cam_op_retract"),
        "stepdown" => tr!("ui.cam_op_stepdown"),
        "stepover" => tr!("ui.cam_op_stepover"),
        "radial_stock" => tr!("ui.cam_op_radial_stock"),
        "axial_stock" => tr!("ui.cam_op_axial_stock"),
        "ramp_angle" => tr!("ui.cam_op_ramp_angle"),
        "lead_radius" => tr!("ui.cam_op_lead_radius"),
        "overlap" => tr!("ui.cam_op_overlap"),
        "optimal_load" => tr!("ui.cam_op_optimal_load"),
        "fine_stepdown" => tr!("ui.cam_op_fine_stepdown"),
        "corner_to_leave" => tr!("ui.cam_op_corner_to_leave"),
        "past_part" => tr!("ui.cam_op_past_part"),
        "finish_stepover" => tr!("ui.cam_op_finish_stepover"),
        "finish_depth" => tr!("ui.cam_op_finish_depth"),
        "tolerance" => tr!("ui.cam_op_tolerance"),
        "cusp" => tr!("ui.cam_op_cusp"),
        "slope" => tr!("ui.cam_op_slope"),
        "slope_from" => tr!("ui.cam_op_slope_from"),
        "slope_to" => tr!("ui.cam_op_slope_to"),
        "extension" => tr!("ui.cam_op_blend_extension"),
        "chamfer_width" => tr!("ui.cam_op_chamfer_width"),
        "tip_offset" => tr!("ui.cam_op_tip_offset"),
        "axial_offset" => tr!("ui.cam_op_axial_offset"),
        "peck" => tr!("ui.cam_op_peck"),
        "break_through" => tr!("ui.cam_op_break_through"),
        "feed_height" => tr!("ui.cam_op_drill_feed_height"),
        "pitch" => tr!("ui.cam_op_pitch"),
        "thread_depth" => tr!("ui.cam_op_thread_depth"),
        "letter_height" => tr!("ui.cam_op_letter_height"),
        "depth" => tr!("ui.cam_op_depth"),
        _ => tr!("ui.cam_op_angle"),
    }
}

/// A line for each number of `op` its math no longer makes; the saved number is the one that cuts.
pub(crate) fn wrong_lines(doc: &Document, op: &Operation) -> Vec<String> {
    let shown = |field: &str, v: f64| shown(doc, formula::kind_of(field).unwrap_or(FieldKind::Length), v);
    let line = |(field, saved, fault): (String, f64, FormulaFault)| {
        let math = op.formulas.iter().find(|f| f.field == field)?.text.replace('_', " ");
        let saved = shown(&field, saved);
        Some(match fault {
            FormulaFault::NotWorkedOut(why) => {
                let kind = if formula::kind_of(&field) == Some(FieldKind::Angle) { Kind::Angle } else { Kind::Length };
                let why = crate::manufacture_math::plain(&why, kind, true);
                tr!("ui.cam_op_math_fails", field = label(&field), math = &math, saved = &saved, reason = &why).to_string()
            }
            FormulaFault::Differs { comes_to } => {
                tr!("ui.cam_op_math_differs", field = label(&field), math = &math, saved = &saved, now = &shown(&field, comes_to)).to_string()
            }
        })
    };
    faults(doc, op).into_iter().filter_map(line).collect()
}

/// [`wrong_lines`] of each toolpath that has any, and the design they were read in.
#[derive(Clone)]
struct Wrong((u64, u64), Arc<HashMap<String, Vec<String>>>);

/// The lines of every toolpath whose math no longer makes its numbers, by its id: read once for
/// each change to the design, never each frame.
pub(crate) fn wrong(app: &SolveApp, ctx: &egui::Context) -> Arc<HashMap<String, Vec<String>>> {
    let now = (app.session.uid, app.session.work_revision());
    let id = egui::Id::unique("cam_op_wrong_math");
    if let Some(Wrong(read, lines)) = ctx.data(|d| d.get_temp::<Wrong>(id))
        && read == now
    {
        return lines;
    }
    let doc = &app.session.doc;
    let all = doc.manufacture.setups.iter().flat_map(|s| &s.operations);
    let lines = all.map(|op| (op.id.clone(), wrong_lines(doc, op))).filter(|(_, l)| !l.is_empty()).collect();
    let lines = Arc::new(lines);
    ctx.data_mut(|d| d.insert_temp(id, Wrong(now, Arc::clone(&lines))));
    lines
}

#[cfg(test)]
#[path = "manufacture_formula_boxes_tests.rs"]
mod tests;
