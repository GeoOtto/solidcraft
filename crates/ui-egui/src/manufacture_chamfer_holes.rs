//! Picking a 2D chamfer's edges by the holes they go round: every hole of a diameter, in a range of
//! them, or tapped with one thread, whose chamfer size is then filled in.

use solidcraft_engine::cmd::manufacture_plane::{HoleTop, Plane, hole_top};
use solidcraft_engine::cmd::manufacture_tapped_holes::tapped_holes;
use solidcraft_engine::cmd::manufacture_toolpath::{WallSide, format_geometry_ref, go_round, parse_geometry_ref, wall_sides};
use solidcraft_engine::doc::{ModelState, naming};

use crate::manufacture_operation_form::{OperationForm, StrategyChoice, all_holes, limit_text, measure, take_chamfer_size};
use crate::ui_kit::BackingTooltipExt as _;
use crate::{SolveApp, length_input, tr, ui_kit};

/// A tapped hole's chamfer goes this much (mm, .010 in) past half its thread's pitch.
const PAST_HALF_PITCH: f64 = 0.254;

/// A hole within this share of its pitch of the thread's outside is drawn at that size, not drilled:
/// a chamfer measured out from it would come out too big.
const DRAWN_AT_MAJOR: f64 = 0.5;

/// The holes tapped with one thread, for the form's list.
#[derive(Clone, Debug)]
pub(crate) struct TapSize {
    name: String,
    pitch: f64,
    /// The holes' walls.
    holes: Vec<String>,
    /// The edges their chamfers go round.
    edges: Vec<String>,
    drawn_at_major: bool,
}

/// The form's list of tap sizes, and what it was read from.
#[derive(Clone, Debug, Default)]
pub(crate) struct TapSizes {
    of: Option<(u64, Option<Plane>)>,
    pub(crate) list: Vec<TapSize>,
}

/// What picking holes gave: the edges, and of those the ones that go round a chamfer already
/// modelled, with its size.
#[derive(Default)]
struct Tops {
    edges: Vec<String>,
    modelled: Option<solidcraft_engine::cmd::manufacture_plane::ChamferFace>,
    /// Holes with no level edge at the top, or not open to the tool.
    closed: usize,
    /// Holes left out for having a modelled chamfer where others have none, or the other way round:
    /// Width means the whole chamfer on one and what is cut past the model's on the other.
    other: usize,
    taken: usize,
}

/// The names of each body's edges, read once for all of its holes.
#[derive(Default)]
struct EdgeNames(std::collections::HashMap<String, Vec<String>>);

impl EdgeNames {
    fn of(&mut self, st: &ModelState, body: &str, edges: &[usize]) -> Vec<String> {
        let names = self.0.entry(body.to_string()).or_insert_with(|| st.body(body).map(naming::edge_names).unwrap_or_default());
        edges.iter().filter_map(|e| names.get(*e)).map(|n| format_geometry_ref(body, n)).collect()
    }
}

/// The edges a chamfer of `holes` (their walls) goes round. `past`: the picks they join are modelled
/// chamfers' (`Some(true)`) or sharp edges (`Some(false)`), and only their like is taken.
fn tops(app: &SolveApp, st: &ModelState, form: &OperationForm, names: &mut EdgeNames, holes: &[String], past: Option<bool>) -> Tops {
    let mut found: Vec<(String, HoleTop)> = Vec::new();
    let mut out = Tops::default();
    for hole in holes {
        let (Some(body), name) = parse_geometry_ref(hole) else { continue };
        let face = st.body(body).and_then(|b| naming::face_names(b).iter().position(|n| n == name));
        match face.and_then(|f| hole_top(st, &app.session, &form.setup, form.plane(), body, f)) {
            Some(top) => found.push((body.to_string(), top)),
            None => out.closed += 1,
        }
    }
    let modelled = past.unwrap_or_else(|| !found.is_empty() && found.iter().all(|(_, t)| t.modelled.is_some()));
    for (body, top) in found {
        if top.modelled.is_some() != modelled {
            out.other += 1;
            continue;
        }
        out.taken += 1;
        out.modelled = out.modelled.or(top.modelled);
        for edge in names.of(st, &body, &top.edges) {
            if !out.edges.contains(&edge) {
                out.edges.push(edge);
            }
        }
    }
    out
}

/// What the picks there already are, for [`tops`].
fn picked_so_far(form: &OperationForm) -> Option<bool> {
    (!form.geometry.is_empty()).then_some(form.modelled_chamfer_angle.is_some())
}

/// Puts `new`'s edges with the picks and says which holes didn't come in.
fn take(app: &mut SolveApp, form: &mut OperationForm, new: Tops) {
    let before = form.geometry.len();
    for edge in &new.edges {
        if !form.geometry.contains(edge) {
            form.geometry.push(edge.clone());
        }
    }
    let count = if form.geometry.len() == before { 0 } else { new.taken };
    // The ones that came in are listed: only a press that found none says how many.
    let mut said = Vec::new();
    if count == 0 {
        said.push(tr!("ui.cam_op_holes_added", count = "0").to_string());
    }
    if let Some(size) = new.modelled.filter(|_| count > 0) {
        take_chamfer_size(app, form, size);
        if let Some(modelled) = form.note.take() {
            said.push(modelled);
        }
    }
    for (left, why) in [
        (new.closed, tr!("ui.cam_op_chamfer_holes_closed", count = &new.closed.to_string())),
        (new.other, tr!("ui.cam_op_chamfer_holes_other", count = &new.other.to_string())),
    ] {
        if left > 0 {
            said.push(why.to_string());
        }
    }
    measure(app, form);
    form.note = (!said.is_empty()).then(|| said.join(" "));
}

/// Adds the top edges of every hole whose diameter passes `keep`.
pub(crate) fn add_by_diameter(app: &mut SolveApp, form: &mut OperationForm, keep: impl Fn(f64) -> bool) {
    let holes: Vec<String> = all_holes(app, form).into_iter().filter(|(_, d)| keep(*d)).map(|(r, _)| r).collect();
    let Ok(st) = app.session.world_state() else { return };
    // A pocket's round corner is no hole.
    let refs: Vec<&str> = holes.iter().map(String::as_str).collect();
    let round = go_round(&st, &app.session, &form.setup, form.plane(), &refs);
    let holes: Vec<String> = holes.into_iter().zip(round).filter(|(_, round)| *round).map(|(r, _)| r).collect();
    let new = tops(app, &st, form, &mut EdgeNames::default(), &holes, picked_so_far(form));
    drop(st);
    take(app, form, new);
}

/// The top edges a chamfer can take, each with the diameter of the hole it goes round, for holes of
/// the kind `picks` are: with a chamfer modelled, or sharp.
pub(crate) fn edges_by_size(app: &mut SolveApp, form: &OperationForm, picks: &[String]) -> Vec<(String, f64)> {
    let holes = all_holes(app, form);
    let Ok(st) = app.session.world_state() else { return Vec::new() };
    let past = (!picks.is_empty()).then_some(form.modelled_chamfer_angle.is_some());
    let refs: Vec<&str> = holes.iter().map(|(r, _)| r.as_str()).collect();
    let round = go_round(&st, &app.session, &form.setup, form.plane(), &refs);
    let mut names = EdgeNames::default();
    let round = holes.iter().zip(round).filter(|(_, round)| *round).map(|(hole, _)| hole);
    round.flat_map(|(r, d)| tops(app, &st, form, &mut names, std::slice::from_ref(r), past).edges.into_iter().map(|e| (e, *d))).collect()
}

/// The diameter of the hole each picked edge goes round, by edge; none for any other edge.
pub(crate) fn picked_diameters(app: &SolveApp, form: &OperationForm) -> Vec<(String, f64)> {
    use solidcraft_engine::cmd::manufacture_plane::{FaceLevel, face_level};
    let Ok(st) = app.session.world_state() else { return Vec::new() };
    // Each round wall along the tool beside a picked edge: the pick, the wall and its diameter.
    let mut beside: Vec<(&String, String, f64)> = Vec::new();
    let mut names: Vec<(&str, Vec<String>)> = Vec::new();
    for pick in &form.geometry {
        let (Some(body), name) = parse_geometry_ref(pick) else { continue };
        let Some(b) = st.body(body) else { continue };
        if !names.iter().any(|(n, _)| *n == body) {
            names.push((body, naming::edge_names(b)));
        }
        let Some(edge) = names.iter().find(|(n, _)| *n == body).and_then(|(_, all)| all.iter().position(|n| n == name)) else { continue };
        let edges = b.edge_points();
        let Some((faces, _)) = edges.get(edge) else { continue };
        for f in faces.iter().map(|f| *f as usize) {
            if face_level(&st, &app.session, &form.setup, form.plane(), body, f) != FaceLevel::Along {
                continue;
            }
            let surface = solidcraft_engine::cmd::manufacture_true_shape::face_surface(&b.body, f);
            if let (Some(solidcraft_kernel::FaceSurface::Cylinder { radius, .. }), Some(wall)) = (surface, naming::face_names(b).get(f)) {
                beside.push((pick, format_geometry_ref(body, wall), 2.0 * radius));
            }
        }
    }
    let refs: Vec<String> = beside.iter().map(|(_, wall, _)| wall.clone()).collect();
    let sides = wall_sides(&st, &app.session, &form.setup, form.plane(), &refs);
    beside.retain({
        let mut sides = sides.into_iter();
        move |_| sides.next().flatten() == Some(WallSide::Hole)
    });
    beside.dedup_by_key(|(pick, ..)| *pick);
    let refs: Vec<&str> = beside.iter().map(|(_, wall, _)| wall.as_str()).collect();
    let round = go_round(&st, &app.session, &form.setup, form.plane(), &refs);
    beside.iter().zip(round).filter(|(_, round)| *round).map(|((pick, _, d), _)| ((*pick).clone(), *d)).collect()
}

/// Reads the part's tapped holes again when the design or the way it is looked at changed.
pub(crate) fn refresh(app: &SolveApp, form: &mut OperationForm) {
    if form.strategy != StrategyChoice::Chamfer || form.kept_kind.is_some() {
        return;
    }
    let key = (app.session.revision, form.plane().copied());
    if form.tap_sizes.of == Some(key) {
        return;
    }
    let Ok(st) = app.session.world_state() else { return };
    let (mut list, mut names) = (Vec::new(), EdgeNames::default());
    for tapped in tapped_holes(&app.session, &st, &form.setup) {
        let found = tops(app, &st, form, &mut names, &tapped.holes, None);
        if found.edges.is_empty() {
            continue;
        }
        let at_major = |r: &String| {
            let (body, name) = parse_geometry_ref(r);
            let b = body.and_then(|b| st.body(b))?;
            let face = naming::face_names(b).iter().position(|n| n == name)?;
            match solidcraft_engine::cmd::manufacture_true_shape::face_surface(&b.body, face)? {
                solidcraft_kernel::FaceSurface::Cylinder { radius, .. } => Some(2.0 * radius > tapped.major - DRAWN_AT_MAJOR * tapped.pitch),
                _ => None,
            }
        };
        let drawn_at_major = tapped.holes.iter().any(|r| at_major(r) == Some(true));
        list.push(TapSize { name: tapped.name, pitch: tapped.pitch, holes: tapped.holes, edges: found.edges, drawn_at_major });
    }
    form.tap_sizes = TapSizes { of: Some(key), list };
}

/// Which tap size's holes are picked: the first whose edges all are.
fn picked_tap(form: &OperationForm) -> Option<usize> {
    form.tap_sizes.list.iter().position(|t| t.edges.iter().all(|e| form.geometry.contains(e)))
}

/// The list of tap sizes on the part. Returns the one chosen (`Some(None)`: none of them) when that
/// changed.
pub(crate) fn tap_row(ui: &mut egui::Ui, form: &OperationForm) -> Option<Option<usize>> {
    let label = tr!("ui.cam_op_tap_size");
    if form.tap_sizes.list.is_empty() {
        let gray = |ui: &mut egui::Ui| ui_kit::value_row(ui, label, tr!("ui.cam_op_tap_size_unknown"));
        ui.scope(gray).response.backing_on_hover_text(tr!("ui.cam_op_tip_tap_size_unknown"));
        return None;
    }
    let words: Vec<String> = form.tap_sizes.list.iter().map(|t| format!("{} ({})", t.name, t.holes.len())).collect();
    let options: Vec<&str> = std::iter::once(tr!("ui.cam_op_tap_size_pick")).chain(words.iter().map(String::as_str)).collect();
    let was = picked_tap(form).map_or(0, |i| i + 1);
    let mut at = was;
    ui.scope(|ui| ui_kit::choice_row(ui, label, "cam_op_tap_size", &mut at, &options)).response.backing_on_hover_text(tr!("ui.cam_op_tip_tap_size"));
    (at != was).then(|| at.checked_sub(1))
}

/// Picks the holes of the tap size chosen in place of those of any other, and fills Width in: half the
/// pitch and .010 in, to be typed over where a very small or a very big one wants another.
pub(crate) fn take_tap(app: &mut SolveApp, form: &mut OperationForm, chosen: Option<usize>) {
    let all_in = |t: &&TapSize| t.edges.iter().all(|e| form.geometry.contains(e));
    let last: Vec<String> = form.tap_sizes.list.iter().filter(all_in).flat_map(|t| t.edges.iter().cloned()).collect();
    if !last.is_empty() {
        form.geometry.retain(|r| !last.contains(r));
        if form.geometry.is_empty() {
            form.modelled_chamfer_angle = None;
        }
    }
    let Some(tap) = chosen.and_then(|i| form.tap_sizes.list.get(i)).cloned() else {
        form.note = None;
        measure(app, form);
        return;
    };
    let Ok(st) = app.session.world_state() else { return };
    let new = tops(app, &st, form, &mut EdgeNames::default(), &tap.holes, picked_so_far(form));
    drop(st);
    let sharp = new.modelled.is_none() && new.taken > 0;
    if sharp && !tap.drawn_at_major {
        form.chamfer_width = limit_text(&app.session.doc, 0.5 * tap.pitch + PAST_HALF_PITCH, true);
        form.chamfer_width_saved_old = None;
    }
    let filled = sharp && !tap.drawn_at_major;
    take(app, form, new);
    let others = form.geometry.iter().any(|r| !tap.edges.contains(r));
    let more = match (sharp, filled && others) {
        (true, true) => tr!("ui.cam_op_tap_width_for_all"),
        (true, false) if !filled => tr!("ui.cam_op_tap_drawn_at_major"),
        _ => return,
    };
    let said = form.note.take().unwrap_or_default();
    form.note = Some(format!("{said} {more}"));
}

/// The smallest and the widest hole's diameter, or nothing where there is none: a range to start with.
pub(crate) fn range(doc: &solidcraft_engine::doc::Document, [least, most]: [f64; 2]) -> Option<[String; 2]> {
    (most > 0.0 && least.is_finite()).then(|| [least, most].map(|d| length_input::shown(doc, d)))
}

#[cfg(test)]
#[path = "manufacture_chamfer_holes_tests.rs"]
mod tests;
