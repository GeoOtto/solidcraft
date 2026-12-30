//! The sketch lines and texts a Trace form follows beside the part's edges: what a click adds or
//! takes out, and a row for each. A text is one pick, and a sketch clicked in the browser is all of
//! its lines.

use std::sync::Arc;

use solidcraft_engine::Sel;
use solidcraft_engine::cmd::manufacture_trace::{trace_sketch_level, trace_sketch_pick, trace_sketch_words};
use solidcraft_engine::doc::ModelState;
use solidcraft_engine::doc::manufacture::model::SketchCurves;

use crate::manufacture_operation_form::{OperationForm, StrategyChoice};
use crate::viewport::Hit;
use crate::{SolveApp, tr};

/// The rows as the form shows them, and what they were built from.
#[derive(Clone, Debug, Default)]
pub(crate) struct Rows {
    built_from: Option<(Arc<ModelState>, Vec<SketchCurves>)>,
    rows: Vec<Row>,
    /// The row the pointer is on.
    hover: Option<usize>,
}

/// One pick: what it says, the sketch, the curve or text in it (none: the whole sketch) and its
/// curves in the view.
#[derive(Clone, Debug)]
struct Row {
    label: String,
    sketch: u64,
    id: Option<String>,
    sels: Vec<Sel>,
}

impl Rows {
    /// What the view lights: the row the pointer is on; else, with no edge row pointed at (`edge`),
    /// every one.
    pub(crate) fn lit(&self, edge: bool) -> Vec<Sel> {
        match self.hover.and_then(|i| self.rows.get(i)) {
            Some(row) => row.sels.clone(),
            None if edge => Vec::new(),
            None => self.rows.iter().flat_map(|r| r.sels.iter().cloned()).collect(),
        }
    }

    pub(crate) fn pointed(&self) -> bool {
        self.hover.is_some()
    }

    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    #[cfg(test)]
    pub(crate) fn labels(&self) -> Vec<&str> {
        self.rows.iter().map(|r| r.label.as_str()).collect()
    }
}

/// The curves of the pick `id` of `sketch` in the view: a text's are all its letters.
fn curves(st: &ModelState, sketch: u64, id: Option<&str>) -> Vec<Sel> {
    let Some(solved) = st.sketch(sketch) else { return Vec::new() };
    let wanted = |c: &solidcraft_engine::sketch::Curve| match id {
        Some(id) => c.id == id || c.link.as_deref() == Some(id),
        None => !c.construction,
    };
    solved.sketch.curves.iter().filter(|c| wanted(c)).map(|c| Sel::ExternalSketchCurve { sketch, id: c.id.clone() }).collect()
}

/// Whether the form takes sketch lines: a trace follows them, a sketch boundary stays in them.
fn follows(form: &OperationForm) -> bool {
    form.strategy == StrategyChoice::Trace || crate::manufacture_boundary_form::sketched(form)
}

/// Builds the rows again when the design or the picks changed.
pub(crate) fn refresh(app: &SolveApp, form: &mut OperationForm) {
    if !follows(form) {
        if form.sketch_rows.built_from.is_some() {
            form.sketch_rows = Rows::default();
        }
        form.sketch_level = None;
        return;
    }
    let Ok(st) = app.session.world_state() else { return };
    form.sketch_level = trace_sketch_level(&app.session, &st, &form.setup, form.plane(), &form.trace_sketch);
    if form.sketch_rows.built_from.as_ref().is_some_and(|(m, picks)| Arc::ptr_eq(m, &st) && *picks == form.trace_sketch) {
        return;
    }
    let row = |sketch: u64, id: Option<&str>| {
        let label = match trace_sketch_words(&app.session, sketch, id) {
            Some((name, Some(what))) => format!("{name}: {what}"),
            Some((name, None)) => name,
            None => tr!("ui.cam_op_trace_sketch_gone").to_string(),
        };
        Row { label, sketch, id: id.map(str::to_string), sels: curves(&st, sketch, id) }
    };
    let mut rows = Vec::new();
    for pick in &form.trace_sketch {
        if pick.curves.is_empty() {
            rows.push(row(pick.sketch, None));
        }
        rows.extend(pick.curves.iter().map(|id| row(pick.sketch, Some(id))));
    }
    form.sketch_rows = Rows { built_from: Some((st, form.trace_sketch.clone())), rows, hover: None };
}

/// Takes the sketch curves among what was clicked into a Trace, or out when picked already. Whether
/// that was all that was clicked.
pub(crate) fn take(app: &SolveApp, form: &mut OperationForm) -> bool {
    if !follows(form) {
        return false;
    }
    let mut others = false;
    let mut clicked: Vec<(u64, Option<String>)> = Vec::new();
    for sel in &app.session.selection {
        match pick_of(app, sel) {
            Some(pick) if !clicked.contains(&pick) => clicked.push(pick),
            Some(_) => {}
            None => others = true,
        }
    }
    if clicked.is_empty() {
        return false;
    }
    for (sketch, id) in clicked {
        toggle(&mut form.trace_sketch, sketch, id);
    }
    form.note = None;
    !others
}

/// The sketch and the curve or text in it that `sel` stands for; a sketch itself is all of it.
fn pick_of(app: &SolveApp, sel: &Sel) -> Option<(u64, Option<String>)> {
    if let Sel::Feature { id } = sel {
        return app.session.world_state().ok()?.sketch(*id).map(|_| (*id, None));
    }
    // A click in the view can name the curve alone, and ids repeat from sketch to sketch: the
    // pointer still on it says which sketch it is of.
    let named = match (sel, app.viewport.hover.as_ref()) {
        (Sel::SketchCurve { id, sketch: None }, Some(Hit::SketchCurve { sketch, id: over, .. })) if id == over => {
            Some(Sel::ExternalSketchCurve { sketch: *sketch, id: id.clone() })
        }
        _ => None,
    };
    trace_sketch_pick(&app.session, named.as_ref().unwrap_or(sel)).map(|(sketch, id)| (sketch, Some(id)))
}

/// Adds the pick, or takes it out when it is there. With the whole sketch picked, a line of it
/// takes the sketch out; the whole sketch picked takes the place of its lines.
fn toggle(picks: &mut Vec<SketchCurves>, sketch: u64, id: Option<String>) {
    let Some(at) = picks.iter().position(|p| p.sketch == sketch) else {
        picks.push(SketchCurves { sketch, curves: id.into_iter().collect() });
        return;
    };
    match id {
        Some(id) if !picks[at].curves.is_empty() => match picks[at].curves.iter().position(|c| *c == id) {
            Some(i) => {
                picks[at].curves.remove(i);
                // An empty list would mean the whole sketch.
                if picks[at].curves.is_empty() {
                    picks.remove(at);
                }
            }
            None => picks[at].curves.push(id),
        },
        None if !picks[at].curves.is_empty() => picks[at].curves.clear(),
        _ => {
            picks.remove(at);
        }
    }
}

/// One row a picked line, text or sketch, with its x; the pointer on a row lights just it.
pub(crate) fn rows(ui: &mut egui::Ui, form: &mut OperationForm) {
    let (mut hover, mut gone) = (None, None);
    for (i, row) in form.sketch_rows.rows.iter().enumerate() {
        let line = crate::manufacture_rows::picked(ui, "sketch", &row.label, tr!("ui.cam_op_pick_remove"));
        if line.removed {
            gone = Some((row.sketch, row.id.clone()));
        }
        if line.pointed {
            hover = Some(i);
        }
    }
    form.sketch_rows.hover = hover;
    if let Some((sketch, id)) = gone {
        toggle(&mut form.trace_sketch, sketch, id);
    }
}
