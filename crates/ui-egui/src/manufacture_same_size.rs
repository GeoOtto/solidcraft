//! "All the same diameter": while it is on, a toolpath's holes are every hole as big as one of those
//! picked, whenever the picks, the tool's direction or the design change. A hole taken out by hand
//! stays out, and the form says how many are.

use solidcraft_engine::cmd::manufacture_plane::Plane;
use solidcraft_engine::doc::manufacture::model::{Operation, SameSize};

use crate::manufacture_chamfer_holes as chamfer_holes;
use crate::manufacture_operation_form::{Geometry, OperationForm, StrategyChoice, all_holes, measure, on_bosses, opened_up, whole_button};
use crate::{SolveApp, tr, ui_kit};

/// What the holes were last filled up from.
#[derive(Clone, Debug, PartialEq)]
struct ReadFrom {
    revision: u64,
    plane: Option<Plane>,
    strategy: StrategyChoice,
    internal: bool,
}

/// The form's switch.
#[derive(Clone, Debug, Default)]
pub(crate) struct AllOfSize {
    pub(crate) on: bool,
    pub(crate) kept: SameSize,
    /// The picks as [`follow`] left them, so what a person changed since shows.
    picks: Vec<String>,
    from: Option<ReadFrom>,
}

impl AllOfSize {
    /// As a saved toolpath has it.
    pub(crate) fn saved(op: &Operation, picks: &[String]) -> Self {
        let kept = op.same_size.clone();
        Self { on: kept.is_some(), kept: kept.unwrap_or_default(), picks: picks.to_vec(), from: None }
    }

    /// What the toolpath is saved with: no sizes while the switch is off.
    pub(crate) fn to_save(&self, form: &OperationForm) -> SameSize {
        if self.on && offered(form) { self.kept.clone() } else { SameSize::default() }
    }

    fn turn(&mut self, on: bool, form_sizes: &[(String, f64)], picks: &[String]) {
        *self = Self { on, picks: picks.to_vec(), ..Self::default() };
        if on {
            self.kept = SameSize { sizes: form_sizes.iter().map(|(_, d)| *d).collect(), left_out: Vec::new() }.usable().unwrap_or_default();
        }
    }
}

/// Whether the form's type picks holes, so it has the switch.
pub(crate) fn offered(form: &OperationForm) -> bool {
    form.kept_kind.is_none() && (form.strategy.geometry() == Geometry::Holes || form.strategy == StrategyChoice::Chamfer)
}

/// Brings `kept` up to date with what a person changed between `before` and `picks`, then adds to
/// `picks` every hole of its sizes in `holes` that isn't left out. How many came in.
///
/// A pick added brings its size and is no longer left out. One taken out is left out, and the last
/// one of its size takes the size with it.
fn fill_up(kept: &mut SameSize, before: &[String], picks: &mut Vec<String>, holes: &[(String, f64)]) -> usize {
    let size_of = |r: &String| holes.iter().find(|(h, _)| h == r).map(|(_, d)| *d);
    for (new, size) in picks.iter().filter(|r| !before.contains(r)).filter_map(|r| Some((r, size_of(r)?))) {
        kept.left_out.retain(|r| r != new);
        if !kept.has(size) {
            kept.sizes.push(size);
        }
    }
    for gone in before.iter().filter(|r| !picks.contains(r) && size_of(r).is_some()) {
        if !kept.left_out.contains(gone) {
            kept.left_out.push(gone.clone());
        }
    }
    // Only a change by hand drops a size: a design whose holes all moved keeps it.
    if before != picks.as_slice() {
        let left: Vec<f64> = picks.iter().filter_map(size_of).collect();
        kept.sizes.retain(|s| left.iter().any(|d| (s - d).abs() <= SameSize::WITHIN));
        let sizes = SameSize { sizes: kept.sizes.clone(), left_out: Vec::new() };
        kept.left_out.retain(|r| size_of(r).is_none_or(|d| sizes.has(d)));
    }
    let missing: Vec<String> =
        holes.iter().filter(|(r, d)| kept.has(*d) && !picks.contains(r) && !kept.left_out.contains(r)).map(|(r, _)| r.clone()).collect();
    let count = missing.len();
    picks.extend(missing);
    count
}

/// The sizes of `picks`, with every other hole of those sizes left out.
fn left_by_form(picks: &[String], holes: &[(String, f64)]) -> SameSize {
    let sizes = holes.iter().filter(|(r, _)| picks.contains(r)).map(|(_, d)| *d).collect();
    let mut kept = SameSize { sizes, left_out: Vec::new() }.usable().unwrap_or_default();
    kept.left_out = holes.iter().filter(|(r, d)| kept.has(*d) && !picks.contains(r)).map(|(r, _)| r.clone()).collect();
    kept
}

/// Fills the picks up when they, the tool's direction or the design changed since the last time.
pub(crate) fn follow(app: &mut SolveApp, form: &mut OperationForm) {
    if !form.all_of_size.on || !offered(form) {
        return;
    }
    // Nothing picked, nothing to follow: the design isn't read for it.
    if form.geometry.is_empty() && form.all_of_size.picks.is_empty() && form.all_of_size.kept.sizes.is_empty() {
        return;
    }
    let from = ReadFrom { revision: app.session.revision, plane: form.plane().copied(), strategy: form.strategy, internal: form.internal };
    let same_design = form.all_of_size.from.as_ref() == Some(&from);
    if same_design && form.all_of_size.picks == form.geometry {
        return;
    }
    // A hole in two halves goes by the half that is picked or left out.
    let picks = form.geometry.clone();
    form.geometry.extend(form.all_of_size.kept.left_out.iter().cloned());
    let holes = if form.strategy == StrategyChoice::Chamfer { chamfer_holes::edges_by_size(app, form, &picks) } else { all_holes(app, form) };
    form.geometry = picks;
    let mut state = std::mem::take(&mut form.all_of_size);
    if form.auto_holes {
        // The form's own pick for the tool: what it left of that size, as holes the tool can't reach
        // or of another thread, stays out till it is taken back.
        state.kept = left_by_form(&form.geometry, &holes);
        state.picks.clone_from(&form.geometry);
        state.from = Some(from);
        form.all_of_size = state;
        return;
    }
    let before = std::mem::take(&mut state.picks);
    let added = fill_up(&mut state.kept, &before, &mut form.geometry, &holes);
    state.picks.clone_from(&form.geometry);
    state.from = Some(from);
    form.all_of_size = state;
    if added > 0 {
        measure(app, form);
        // Taken out in `measure` for being of the other kind, they were nobody's to leave out.
        form.all_of_size.picks.clone_from(&form.geometry);
        let count = added.to_string();
        let said = if on_bosses(form) { tr!("ui.cam_op_bosses_added", count = &count) } else { tr!("ui.cam_op_holes_added", count = &count) };
        let small = opened_up(&app.session.doc, form, form.geometry.get(form.geometry.len().saturating_sub(added)..).unwrap_or_default());
        form.plain_note = small.is_none().then(|| said.to_string());
        form.note = Some(small.map_or_else(|| said.to_string(), |small| format!("{said} {small}")));
    }
}

/// What a press on the switch's rows asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Asked {
    Turn(bool),
    TakeBack,
}

/// The switch, and while holes are left out how many, with a press that takes them back.
pub(crate) fn rows(ui: &mut egui::Ui, form: &OperationForm) -> Option<Asked> {
    let bosses = on_bosses(form);
    let label = if bosses { tr!("ui.cam_op_same_diameter_bosses") } else { tr!("ui.cam_op_same_diameter") };
    let mut on = form.all_of_size.on;
    ui.scope(|ui| ui_kit::checkbox(ui, label, &mut on)).response.on_hover_text(tr!("ui.cam_op_tip_same_diameter"));
    if on != form.all_of_size.on {
        return Some(Asked::Turn(on));
    }
    let out = form.all_of_size.kept.left_out.len();
    if !on || out == 0 {
        return None;
    }
    let words = tr!("ui.cam_op_same_diameter_left_out", count = &out.to_string());
    let pressed = ui.scope(|ui| whole_button(ui, "cam_op_same_diameter_back", &words));
    pressed.response.on_hover_text(tr!("ui.cam_op_tip_same_diameter_left_out"));
    pressed.inner.then_some(Asked::TakeBack)
}

/// Does what [`rows`] asked.
pub(crate) fn act(app: &mut SolveApp, form: &mut OperationForm, asked: Asked) {
    match asked {
        Asked::Turn(on) => {
            if on {
                // Now a pick of the person's, no longer the one that goes with the tool.
                form.auto_holes = false;
            }
            // The next new toolpath starts the same way.
            app.preferences.cam_same_diameter = on;
            let (sizes, picks) = (form.diameters.clone(), form.geometry.clone());
            form.all_of_size.turn(on, &sizes, &picks);
        }
        Asked::TakeBack => {
            form.auto_holes = false;
            form.all_of_size.kept.left_out.clear();
            form.all_of_size.from = None;
        }
    }
    follow(app, form);
}

#[cfg(test)]
#[path = "manufacture_same_size_tests.rs"]
mod tests;
