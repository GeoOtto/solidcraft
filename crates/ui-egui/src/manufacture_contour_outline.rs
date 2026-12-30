//! What a 2D Contour goes along: edges picked on the part, or the whole outline of the part, of
//! faces or of bodies as the tool sees it from above, cut down to the lowest point of what it goes
//! around. The Outline row, its picks, and what is measured for its heights.

use std::collections::{BTreeMap, BTreeSet};

use solidcraft_engine::doc::manufacture::model::BoundaryAround;
use solidcraft_engine::doc::naming;

use crate::manufacture_operation_form::{OperationForm, PickInto, StrategyChoice, action, measure, tip};
use crate::{SolveApp, tr, ui_kit};

/// What the toolpath goes along, beside the picks in [`OperationForm::limit`].
#[derive(Clone, Debug, Default)]
pub(crate) struct Outline {
    /// The outline of [`crate::manufacture_boundary_form::Limit::around`], in place of picked edges.
    on: bool,
    /// The edges picked before and how they were cut, back when edges are followed again.
    edges: Option<Edges>,
    /// What the heights were last measured for.
    measured: Option<(bool, Option<BoundaryAround>)>,
}

/// Picked edges, with the side they are cut on and whether they are an open chain.
#[derive(Clone, Debug)]
struct Edges {
    picks: Vec<String>,
    side: usize,
    sides: BTreeMap<String, usize>,
    sided: BTreeSet<String>,
    unread: BTreeSet<String>,
    side_set: bool,
    closed_side: Option<(usize, BTreeMap<String, usize>)>,
    open: bool,
    open_set: bool,
}

/// Takes the picked edges out of the form. What is left is what an outline has: closed, and cut on
/// its outside.
fn take_edges(form: &mut OperationForm) -> Edges {
    Edges {
        picks: std::mem::take(&mut form.geometry),
        side: std::mem::take(&mut form.side),
        sides: std::mem::take(&mut form.sides),
        sided: std::mem::take(&mut form.sided),
        unread: std::mem::take(&mut form.unread_sides),
        side_set: std::mem::take(&mut form.side_set),
        closed_side: form.closed_side.take(),
        open: std::mem::take(&mut form.contour_open_chain),
        open_set: std::mem::take(&mut form.open_chain_set),
    }
}

fn put_edges(form: &mut OperationForm, edges: Edges) {
    form.geometry = edges.picks;
    (form.side, form.sides, form.sided, form.side_set) = (edges.side, edges.sides, edges.sided, edges.side_set);
    (form.closed_side, form.contour_open_chain, form.open_chain_set) = (edges.closed_side, edges.open, edges.open_set);
    form.unread_sides = edges.unread;
}

/// Whether the form's toolpath goes round an outline.
pub(crate) fn on(form: &OperationForm) -> bool {
    form.strategy == StrategyChoice::Contour && form.contour_outline.on
}

/// What the outline is of, as saved, or what is still to be picked; `None` when edges are followed.
pub(crate) fn saved(form: &OperationForm) -> Result<Option<BoundaryAround>, String> {
    if !on(form) {
        return Ok(None);
    }
    form.limit.around().map(Some).map_err(|_| {
        if form.limit.of_bodies() { tr!("ui.cam_op_need_outline_bodies").to_string() } else { tr!("ui.cam_op_need_outline_faces").to_string() }
    })
}

/// Reads a saved toolpath's outline.
pub(crate) fn read(form: &mut OperationForm, saved: Option<&BoundaryAround>) {
    form.contour_outline = Outline { on: saved.is_some(), measured: Some((saved.is_some(), saved.cloned())), ..Outline::default() };
    if let Some(around) = saved {
        form.limit.read_around(around);
    }
}

/// Edges are followed again, those picked before and on the side they had.
pub(crate) fn off(form: &mut OperationForm) {
    if std::mem::take(&mut form.contour_outline.on) {
        form.geometry.clear();
        if let Some(edges) = form.contour_outline.edges.take() {
            put_edges(form, edges);
        }
        settle_pick(form);
    }
}

/// Clicks go to what the outline is of, with nothing to press first.
fn settle_pick(form: &mut OperationForm) {
    let picks = on(form) && !form.limit.of_part();
    match form.pick_into {
        PickInto::Geometry if picks => form.pick_into = PickInto::Limit,
        PickInto::Limit if form.strategy == StrategyChoice::Contour && !picks => form.pick_into = PickInto::Geometry,
        _ => {}
    }
}

/// Once a frame: where clicks go, and the heights when what the outline is of changed.
pub(crate) fn follow(app: &mut SolveApp, form: &mut OperationForm) {
    if form.strategy != StrategyChoice::Contour || form.kept_kind.is_some() {
        return;
    }
    settle_pick(form);
    let now = (on(form), saved(form).ok().flatten());
    let before = form.contour_outline.measured.replace(now.clone());
    if before.unwrap_or_default() != now {
        measure(app, form);
    }
}

/// The faces its outline is of; none where it is of the part or of bodies, or follows edges.
pub(crate) fn picked_faces(form: &OperationForm) -> &[String] {
    if on(form) && !form.limit.of_part() && !form.limit.of_bodies() { &form.limit.faces } else { &[] }
}

/// The faces its heights are measured on: none for the whole part, whose bottom is known.
pub(crate) fn measured_faces(app: &SolveApp, form: &OperationForm) -> Vec<String> {
    match saved(form) {
        Ok(Some(BoundaryAround::Faces { faces })) => faces,
        Ok(Some(BoundaryAround::Bodies { bodies })) => {
            let Ok(st) = app.session.world_state() else { return Vec::new() };
            let faces =
                |body: &String| st.body(body).map(naming::face_names).unwrap_or_default().iter().map(|f| format!("{body}::{f}")).collect::<Vec<_>>();
            bodies.iter().flat_map(faces).collect()
        }
        _ => Vec::new(),
    }
}

/// What is picked, for the band over the rows.
pub(crate) fn words(form: &OperationForm) -> String {
    let count = form.limit.around_picks().len().to_string();
    if form.limit.of_part() {
        tr!("ui.cam_op_follow_part").to_string()
    } else if form.limit.of_bodies() {
        tr!("ui.cam_op_outline_bodies_picked", count = &count).to_string()
    } else {
        tr!("ui.cam_op_faces_picked", count = &count).to_string()
    }
}

/// The Outline row, and under it what is picked when an outline is followed.
pub(crate) fn rows(ui: &mut egui::Ui, form: &mut OperationForm) {
    let options = [tr!("ui.cam_op_follow_edges"), tr!("ui.cam_op_follow_part"), tr!("ui.cam_op_follow_faces"), tr!("ui.cam_op_follow_bodies")];
    let was = if on(form) { form.limit.around + 1 } else { 0 };
    let mut now = was;
    tip(ui, tr!("ui.cam_op_tip_follow"), |ui| ui_kit::choice_row(ui, tr!("ui.cam_op_follow"), "cam_op_follow", &mut now, &options));
    if now != was {
        choose(form, now);
    }
    if !on(form) || form.limit.of_part() {
        return;
    }
    let (label, help) = if form.limit.of_bodies() {
        (tr!("ui.cam_op_limit_bodies"), tr!("ui.cam_op_tip_limit_bodies"))
    } else {
        (tr!("ui.cam_op_limit_faces"), tr!("ui.cam_op_tip_limit_faces"))
    };
    let count = form.limit.around_picks().len();
    tip(ui, help, |ui| ui_kit::value_row(ui, label, &tr!("ui.cam_op_limit_picked", count = &count.to_string())));
    if count == 0 {
        ui_kit::status_line(ui, help, ui_kit::StatusTone::Dim);
    } else if action(ui, "cam_op_outline_clear", tr!("ui.cam_op_clear"), tr!("ui.cam_op_tip_clear")) {
        form.limit.clear_around();
    }
}

/// Follows picked edges (0), or the outline of the part (1), of faces (2) or of bodies (3).
pub(crate) fn choose(form: &mut OperationForm, what: usize) {
    form.note = None;
    let Some(around) = what.checked_sub(1) else { return off(form) };
    if !form.contour_outline.on {
        form.contour_outline.on = true;
        form.contour_outline.edges = Some(take_edges(form));
    }
    form.limit.around = around;
    settle_pick(form);
}

#[cfg(test)]
#[path = "manufacture_contour_outline_tests.rs"]
mod tests;
