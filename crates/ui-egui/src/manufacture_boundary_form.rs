//! What a 3D toolpath is kept inside of, or what a Face faces, when that is made from picks: a box or a
//! circle around the part, faces or bodies, a chain of the part's edges, or a sketch. The rows of the form, how they
//! are read and saved, and the limit as the engine works it out, read beside the window for the
//! view to draw ([`crate::manufacture_boundary_view`]).

use std::sync::atomic::AtomicBool;

use serde_json::json;
use solidcraft_engine::Sel;
use solidcraft_engine::cmd::manufacture_boundary::{NotMade, boundary_read};
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind;
use solidcraft_engine::doc::manufacture::model::{Boundary3d, BoundaryAround, Stock};

use crate::manufacture_operation_form::{OperationForm, PartRead, PickInto, StrategyChoice, action, tip};
use crate::{SolveApp, length_input, tr, ui_kit};

/// The choices of [`OperationForm::boundary`] this file draws, after those the form had before.
pub(crate) const BOX: usize = 5;
pub(crate) const CIRCLE: usize = 6;
pub(crate) const CHAIN: usize = 7;
pub(crate) const SKETCH: usize = 8;
/// A Face's own two: the whole stock, and inside the faces and loops picked for it.
pub(crate) const WHOLE: usize = 0;
pub(crate) const PICKED: usize = 2;
/// A contour's outline ([`crate::manufacture_contour_outline`]), whose picks are a box's.
const OUTLINE: usize = 9;

/// Which picks of [`Limit`] a click goes to: the boundary's, or a contour's outline's.
fn goes_by(form: &OperationForm) -> usize {
    if crate::manufacture_contour_outline::on(form) { OUTLINE } else { form.boundary }
}

/// What a box or a circle goes around ([`Limit::around`]).
const PART: usize = 0;
const FACES: usize = 1;
const BODIES: usize = 2;

/// The names of a box's sides in the order of their offsets.
pub(crate) const SIDES: [&str; 4] = ["X-", "X+", "Y-", "Y+"];

/// The rows' values. A sketch's lines are in [`OperationForm::trace_sketch`], picked as a trace's.
#[derive(Clone, Debug, Default)]
pub(crate) struct Limit {
    pub(crate) around: usize,
    pub(crate) faces: Vec<String>,
    pub(crate) bodies: Vec<String>,
    pub(crate) edges: Vec<String>,
    /// How far out of what is picked the limit is; more is always more cut. For a box, what its
    /// four sides have in common, blank when they differ.
    pub(crate) offset: String,
    pub(crate) sides: [String; 4],
    /// A circle's radius as it was typed, with the offset it gave and the radius before that offset:
    /// it stays as typed for as long as both hold.
    radius: Option<(String, String, f64)>,
    /// Whether the four sides are open under Offset, once somebody chose.
    open: Option<bool>,
    /// The side whose box is pointed at in the form.
    pub(crate) pointed: Option<usize>,
    /// The picks on the model, for the view to light, and what they were found from.
    lit_from: Option<(std::sync::Arc<solidcraft_engine::doc::ModelState>, usize, Vec<String>)>,
    pub(crate) lit: Vec<Sel>,
    read: PartRead<Result<Drawn, Why>>,
    /// The last answer, which stays in the view until the next one is there.
    pub(crate) drawn: Option<Result<Drawn, Why>>,
}

/// The limit as the engine works it out, mm in the toolpath's own axes: a box and a circle before
/// their offsets, the rest as cut. `z`: the lowest and the highest of what was picked.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Drawn {
    Box { lo: [f64; 2], hi: [f64; 2], z: [f64; 2] },
    Circle { center: [f64; 2], radius: f64, z: [f64; 2] },
    Loops { loops: Vec<Vec<[f64; 2]>>, z: [f64; 2] },
}

/// Why there is no limit, and the two ends an open chain has a gap between.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Why {
    pub(crate) why: String,
    pub(crate) gap: Option<[[f64; 3]; 2]>,
}

/// Whether the form's boundary is one of this file's.
pub(crate) fn made(form: &OperationForm) -> bool {
    let has_one = form.strategy.is_3d() && !matches!(form.strategy, StrategyChoice::Flow | StrategyChoice::Blend);
    (has_one || form.strategy == StrategyChoice::Face) && drawn_by_picks(form.boundary)
}

/// Whether the choice `boundary` is a box, a circle, a chain or a sketch.
pub(crate) fn drawn_by_picks(boundary: usize) -> bool {
    (BOX..=SKETCH).contains(&boundary)
}

/// Whether the clicks and the rows of a Trace's sketch lines belong to the boundary.
pub(crate) fn sketched(form: &OperationForm) -> bool {
    made(form) && form.boundary == SKETCH
}

/// The picks a click goes to, by [`Limit::picks_mut`].
pub(crate) fn picks(form: &OperationForm) -> &[String] {
    form.limit.picks(goes_by(form))
}

/// The list a click goes to.
pub(crate) fn picks_mut(form: &mut OperationForm) -> Option<&mut Vec<String>> {
    let by = goes_by(form);
    form.limit.picks_mut(by)
}

/// Every choice of the Boundary row, in the order it lists them, with its words.
pub(crate) fn choices(doc: &Document, form: &OperationForm) -> Vec<(usize, &'static str)> {
    let made = [
        (BOX, tr!("ui.cam_op_boundary_box")),
        (CIRCLE, tr!("ui.cam_op_boundary_circle")),
        (CHAIN, tr!("ui.cam_op_boundary_chain")),
        (SKETCH, tr!("ui.cam_op_boundary_sketch")),
    ];
    if form.strategy == StrategyChoice::Face {
        let mut all = vec![(WHOLE, tr!("ui.cam_op_face_outline_none"))];
        all.extend(made);
        all.push((PICKED, tr!("ui.cam_op_boundary_face_picks")));
        return all;
    }
    // Round stock is followed round; any other is taken as the box round it.
    let round = doc.manufacture.setup(&form.setup).is_some_and(|s| matches!(s.stock, Stock::Cylinder { .. } | Stock::Tube { .. }));
    let mut all = vec![
        (0, tr!("ui.cam_op_boundary_part")),
        (1, if round { tr!("ui.cam_op_boundary_stock") } else { tr!("ui.cam_op_boundary_stock_box") }),
        (3, tr!("ui.cam_op_boundary_around")),
    ];
    all.extend(made);
    all.push((2, tr!("ui.cam_op_boundary_faces")));
    if form.boundary_region.is_some() {
        all.push((4, tr!("ui.cam_op_boundary_region")));
    }
    all
}

impl Limit {
    fn picks(&self, boundary: usize) -> &[String] {
        match (boundary, self.around) {
            (CHAIN, _) => &self.edges,
            (BOX | CIRCLE | OUTLINE, FACES) => &self.faces,
            (BOX | CIRCLE | OUTLINE, BODIES) => &self.bodies,
            _ => &[],
        }
    }

    fn picks_mut(&mut self, boundary: usize) -> Option<&mut Vec<String>> {
        match (boundary, self.around) {
            (CHAIN, _) => Some(&mut self.edges),
            (BOX | CIRCLE | OUTLINE, FACES) => Some(&mut self.faces),
            (BOX | CIRCLE | OUTLINE, BODIES) => Some(&mut self.bodies),
            _ => None,
        }
    }

    /// Puts `text` in Offset, for a box on all four sides.
    fn set_offset(&mut self, text: &str) {
        self.offset = text.to_string();
        self.sides = std::array::from_fn(|_| text.to_string());
    }

    /// One side of a box moved or typed: Offset says what they have in common, if anything.
    pub(crate) fn set_side(&mut self, side: usize, text: String) {
        if let Some(s) = self.sides.get_mut(side) {
            *s = text;
        }
        self.offset = if self.differ() { String::new() } else { self.sides[0].clone() };
    }

    pub(crate) fn differ(&self) -> bool {
        self.sides.iter().any(|s| s.trim() != self.sides[0].trim())
    }

    pub(crate) fn of_part(&self) -> bool {
        self.around == PART
    }

    pub(crate) fn of_bodies(&self) -> bool {
        self.around == BODIES
    }

    /// The faces or bodies it goes around.
    pub(crate) fn around_picks(&self) -> &[String] {
        self.picks(OUTLINE)
    }

    pub(crate) fn clear_around(&mut self) {
        if let Some(list) = self.picks_mut(OUTLINE) {
            list.clear();
        }
    }

    pub(crate) fn around(&self) -> Result<BoundaryAround, String> {
        Ok(match self.around {
            FACES if self.faces.is_empty() => return Err(tr!("ui.cam_op_need_limit_faces").to_string()),
            FACES => BoundaryAround::Faces { faces: self.faces.clone() },
            BODIES if self.bodies.is_empty() => return Err(tr!("ui.cam_op_need_limit_bodies").to_string()),
            BODIES => BoundaryAround::Bodies { bodies: self.bodies.clone() },
            _ => BoundaryAround::Part,
        })
    }

    pub(crate) fn read_around(&mut self, around: &BoundaryAround) {
        match around {
            BoundaryAround::Part => self.around = PART,
            BoundaryAround::Faces { faces } => (self.around, self.faces) = (FACES, faces.clone()),
            BoundaryAround::Bodies { bodies } => (self.around, self.bodies) = (BODIES, bodies.clone()),
        }
    }
}

/// Reads a saved boundary into the rows; its choice, or `None` when it is not one of this file's.
pub(crate) fn read_saved(doc: &Document, form: &mut OperationForm, boundary: &Boundary3d) -> Option<usize> {
    let shown = |mm: f64| length_input::shown(doc, mm);
    form.limit = Limit::default();
    form.filled.limit_offset = None;
    Some(match boundary {
        Boundary3d::Box { around, offsets } => {
            form.limit.read_around(around);
            form.limit.sides = offsets.map(shown);
            form.limit.offset = if form.limit.differ() { String::new() } else { form.limit.sides[0].clone() };
            BOX
        }
        Boundary3d::Circle { around, offset } => {
            form.limit.read_around(around);
            form.limit.set_offset(&shown(*offset));
            CIRCLE
        }
        Boundary3d::Chain { edges, offset } => {
            form.limit.edges = edges.clone();
            form.limit.set_offset(&shown(*offset));
            CHAIN
        }
        Boundary3d::Sketch { sketch_curves, offset } => {
            form.trace_sketch = sketch_curves.clone();
            form.limit.set_offset(&shown(*offset));
            SKETCH
        }
        _ => return None,
    })
}

/// The boundary the rows say, or what is missing.
pub(crate) fn boundary(doc: &Document, form: &OperationForm) -> Result<Boundary3d, String> {
    let len = |text: &str, label: &str| -> Result<f64, String> {
        let bad = |reason: &str| tr!("ui.cam_op_bad_value", field = label, reason = reason).to_string();
        let mm = form.eval(doc, text, Kind::Length).map_err(|e| bad(&e.to_string()))?;
        if mm.is_finite() { Ok(mm) } else { Err(bad(text)) }
    };
    let offset = || len(&form.limit.offset, tr!("ui.cam_op_limit_offset"));
    Ok(match form.boundary {
        BOX => {
            let mut offsets = [0.0; 4];
            for (i, mm) in offsets.iter_mut().enumerate() {
                *mm = len(&form.limit.sides[i], if i < 2 { tr!("ui.cam_op_limit_x") } else { tr!("ui.cam_op_limit_y") })?;
            }
            Boundary3d::Box { around: form.limit.around()?, offsets }
        }
        CIRCLE => Boundary3d::Circle { around: form.limit.around()?, offset: offset()? },
        CHAIN if form.limit.edges.is_empty() => return Err(tr!("ui.cam_op_need_limit_chain").to_string()),
        CHAIN => Boundary3d::Chain { edges: form.limit.edges.clone(), offset: offset()? },
        _ if form.trace_sketch.is_empty() => return Err(tr!("ui.cam_op_need_limit_sketch").to_string()),
        _ => Boundary3d::Sketch { sketch_curves: form.trace_sketch.clone(), offset: offset()? },
    })
}

/// The offset a boundary starts with, mm: a box or a circle reaches as far past what it is around
/// as the part's outline does, a tool's diameter and the stock left; a chain or a sketch is drawn
/// where the limit is meant to be. A Face's is the area faced, which its passes run past by themselves.
fn starts_at(doc: &Document, form: &OperationForm) -> Option<f64> {
    if !matches!(form.boundary, BOX | CIRCLE) || form.strategy == StrategyChoice::Face {
        return Some(0.0);
    }
    let diameter = doc.manufacture.tool(&form.tool).map(|t| t.diameter).filter(|d| d.is_finite() && *d > 0.0)?;
    let left = form.eval(doc, &form.radial_stock, Kind::Length).ok().filter(|v| v.is_finite())?;
    Some(diameter + left.max(0.0))
}

/// Keeps Offset at [`starts_at`] until somebody types or drags it.
pub(crate) fn follow_offset(doc: &Document, form: &mut OperationForm, typing: bool) {
    if !made(form) || (form.boundary == BOX && form.limit.differ()) {
        return;
    }
    let Some(mm) = starts_at(doc, form) else { return };
    let before = form.limit.offset.clone();
    crate::manufacture_operation_form::drive(&mut form.limit.offset, &mut form.filled.limit_offset, length_input::shown(doc, mm), typing);
    if form.limit.offset != before || form.limit.sides[0].is_empty() {
        let now = form.limit.offset.clone();
        form.limit.set_offset(&now);
    }
}

/// Reads the limit again when what it is made of changed, and finds the picks on the model.
pub(crate) fn refresh(app: &SolveApp, ctx: Option<&egui::Context>, form: &mut OperationForm) {
    let outline = crate::manufacture_contour_outline::on(form);
    if (!made(form) || form.kept_kind.is_some()) && !outline {
        form.limit.read.clear();
        (form.limit.drawn, form.limit.lit_from) = (None, None);
        form.limit.lit.clear();
        return;
    }
    light(app, form);
    if outline {
        return;
    }
    let limit = match boundary(&app.session.doc, form) {
        Ok(limit) => limit,
        // A box or a circle stands where it does whatever its offset reads.
        Err(_) => match (form.boundary, form.limit.around()) {
            (BOX, Ok(around)) => Boundary3d::Box { around, offsets: [0.0; 4] },
            (CIRCLE, Ok(around)) => Boundary3d::Circle { around, offset: 0.0 },
            _ => {
                form.limit.read.clear();
                form.limit.drawn = None;
                return;
            }
        },
    };
    let limit = match limit {
        Boundary3d::Box { around, .. } => Boundary3d::Box { around, offsets: [0.0; 4] },
        Boundary3d::Circle { around, .. } => Boundary3d::Circle { around, offset: 0.0 },
        other => other,
    };
    let by = json!({"setup": form.setup, "editing": form.editing, "plane": form.plane(), "boundary": limit});
    let key = (app.session.uid, app.session.revision, String::new(), by);
    let (setup, editing, plane) = (form.setup.clone(), form.editing.clone(), form.plane().copied());
    let mut read = std::mem::take(&mut form.limit.read);
    read.follow(ctx, key.clone(), || {
        let part = boundary_read(&app.session, &setup, editing.as_deref(), plane);
        Some(move |stop: &AtomicBool| {
            Some(
                part.and_then(|part| {
                    match &limit {
                        Boundary3d::Box { around, .. } => part.picked_box(around).map(|b| Drawn::Box {
                            lo: [b.min[0], b.min[1]],
                            hi: [b.max[0], b.max[1]],
                            z: [b.min[2], b.max[2]],
                        }),
                        Boundary3d::Circle { around, .. } => {
                            part.picked_circle(around, stop).map(|c| Drawn::Circle { center: c.center, radius: c.radius, z: c.z })
                        }
                        other => return Ok(part.as_cut(other, stop).map(|cut| Drawn::Loops { loops: cut.loops, z: cut.z })),
                    }
                    .map(Ok)
                })
                .unwrap_or_else(|why| Err(NotMade { why, gap: None }))
                .map_err(|no| Why { why: no.why, gap: no.gap }),
            )
        })
    });
    if read.settled(&key) {
        form.limit.drawn = read.read.clone();
    }
    form.limit.read = read;
}

/// The picks on the model: whole bodies by their faces, faces and edges as they are.
fn light(app: &SolveApp, form: &mut OperationForm) {
    use solidcraft_engine::cmd::manufacture_toolpath::parse_geometry_ref;
    use solidcraft_engine::doc::naming;
    let Ok(st) = app.session.world_state() else { return };
    let by = goes_by(form);
    let kind = if by == CHAIN { CHAIN } else { form.limit.around };
    let picks = form.limit.picks(by).to_vec();
    if form.limit.lit_from.as_ref().is_some_and(|(m, k, p)| std::sync::Arc::ptr_eq(m, &st) && *k == kind && *p == picks) {
        return;
    }
    let point = solidcraft_kernel::api::record::Vec3::new(0.0, 0.0, 0.0);
    let mut lit = Vec::new();
    for pick in &picks {
        if kind == BODIES {
            let faces = st.body(pick).map_or(0, |b| naming::face_names(b).len());
            lit.extend((0..faces).map(|index| Sel::Face { body: pick.clone(), index, point }));
            continue;
        }
        let (Some(body), name) = parse_geometry_ref(pick) else { continue };
        let Some(b) = st.body(body) else { continue };
        let at = |names: &[String]| names.iter().position(|n| n == name);
        if kind == CHAIN {
            lit.extend(at(&naming::edge_names(b)).map(|index| Sel::Edge { body: body.to_string(), index, point }));
        } else {
            lit.extend(at(&naming::face_names(b)).map(|index| Sel::Face { body: body.to_string(), index, point }));
        }
    }
    form.limit.lit = lit;
    form.limit.lit_from = Some((st, kind, picks));
}

/// Whether a click names a whole body.
pub(crate) fn picks_bodies(form: &OperationForm) -> bool {
    form.pick_into == PickInto::Limit && matches!(goes_by(form), BOX | CIRCLE | OUTLINE) && form.limit.around == BODIES
}

/// A box around `bodies`, for tests.
#[cfg(test)]
pub(crate) fn go_by_bodies(form: &mut OperationForm, bodies: &[&str]) {
    form.boundary = BOX;
    (form.limit.around, form.limit.bodies) = (BODIES, bodies.iter().map(|b| b.to_string()).collect());
}

/// Whether the form's limit is made from `body`, or from faces or edges of it, or waits for a body.
pub(crate) fn goes_by_body(form: &OperationForm, body: &str) -> bool {
    picks_bodies(form) || picks(form).iter().any(|p| p == body || solidcraft_engine::cmd::manufacture_toolpath::parse_geometry_ref(p).0 == Some(body))
}

/// Whether a click names a face.
pub(crate) fn picks_faces(form: &OperationForm) -> bool {
    form.pick_into == PickInto::Limit && matches!(goes_by(form), BOX | CIRCLE | OUTLINE) && form.limit.around == FACES
}

/// Whether a click names an edge.
pub(crate) fn picks_edges(form: &OperationForm) -> bool {
    form.pick_into == PickInto::Limit && goes_by(form) == CHAIN
}

/// Puts the bodies clicked on in the list, or takes them out when they are all in it.
pub(crate) fn toggle_bodies(app: &SolveApp, form: &mut OperationForm) {
    let mut clicked: Vec<String> = Vec::new();
    for sel in &app.session.selection {
        let (Sel::Body { name } | Sel::Face { body: name, .. } | Sel::Edge { body: name, .. }) = sel else { continue };
        if !clicked.contains(name) {
            clicked.push(name.clone());
        }
    }
    let list = &mut form.limit.bodies;
    if clicked.iter().all(|b| list.contains(b)) {
        list.retain(|b| !clicked.contains(b));
    } else {
        for b in clicked {
            if !list.contains(&b) {
                list.push(b);
            }
        }
    }
    form.note = None;
}

/// The rows of a boundary of this file, under the Boundary row; `fresh` on the frame it was chosen.
pub(crate) fn rows(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm, fresh: bool) {
    if fresh {
        // The picks come next, except around the part, which is there already.
        form.pick_into = if form.limit.picks(form.boundary).is_empty() && (matches!(form.boundary, CHAIN | SKETCH) || form.limit.around != PART) {
            PickInto::Limit
        } else {
            PickInto::Geometry
        };
        form.filled.limit_offset = None;
        form.limit.set_offset("");
        form.limit.open = None;
        follow_offset(doc, form, false);
    }
    if matches!(form.boundary, BOX | CIRCLE) {
        around_row(ui, form);
    }
    match form.boundary {
        CHAIN => picks_row(ui, form, tr!("ui.cam_op_limit_chain"), form.limit.edges.len(), tr!("ui.cam_op_tip_limit_chain")),
        SKETCH => {
            crate::manufacture_trace_sketch::rows(ui, form);
            picks_row(ui, form, tr!("ui.cam_op_limit_sketch"), form.sketch_rows.len(), tr!("ui.cam_op_tip_limit_sketch"));
        }
        _ if form.limit.around == FACES => {
            picks_row(ui, form, tr!("ui.cam_op_limit_faces"), form.limit.faces.len(), tr!("ui.cam_op_tip_limit_faces"));
        }
        _ if form.limit.around == BODIES => {
            picks_row(ui, form, tr!("ui.cam_op_limit_bodies"), form.limit.bodies.len(), tr!("ui.cam_op_tip_limit_bodies"));
        }
        _ => {}
    }
    match form.boundary {
        BOX => box_offsets(ui, form),
        CIRCLE => circle_offset(doc, ui, form),
        _ if form.strategy == StrategyChoice::Face => tip(ui, tr!("ui.cam_op_tip_face_offset"), |ui| {
            ui_kit::expr_row(ui, tr!("ui.cam_op_limit_offset"), &mut form.limit.offset);
        }),
        _ => tip(ui, tr!("ui.cam_op_tip_limit_offset_loop"), |ui| {
            ui_kit::expr_row(ui, tr!("ui.cam_op_limit_offset"), &mut form.limit.offset);
        }),
    }
    // Why nothing is cut, as soon as it is known: an open chain, an offset with nothing left in it.
    if let Some(Err(no)) = &form.limit.drawn {
        ui_kit::status_line(ui, &no.why, ui_kit::StatusTone::Error);
    }
}

/// What the box or the circle goes around.
fn around_row(ui: &mut egui::Ui, form: &mut OperationForm) {
    let (label, help) = if form.boundary == BOX {
        (tr!("ui.cam_op_box_around"), tr!("ui.cam_op_tip_box_around"))
    } else {
        (tr!("ui.cam_op_circle_around"), tr!("ui.cam_op_tip_circle_around"))
    };
    let was = form.limit.around;
    let options = [tr!("ui.cam_op_around_part"), tr!("ui.cam_op_around_faces"), tr!("ui.cam_op_around_bodies")];
    tip(ui, help, |ui| ui_kit::choice_row(ui, label, "cam_op_limit_around", &mut form.limit.around, &options));
    if form.limit.around != was {
        let to_pick = form.limit.around != PART && form.limit.picks(form.boundary).is_empty();
        form.pick_into = if to_pick { PickInto::Limit } else { PickInto::Geometry };
    }
}

/// How many are picked, with a button on the row to pick, and Done while picking.
fn picks_row(ui: &mut egui::Ui, form: &mut OperationForm, label: &str, count: usize, help: &str) {
    let picked = tr!("ui.cam_op_limit_picked", count = &count.to_string());
    let picking = form.pick_into == PickInto::Limit;
    tip(ui, help, |ui| ui_kit::value_row(ui, label, &picked));
    if picking {
        ui_kit::status_line(ui, help, ui_kit::StatusTone::Dim);
        if action(ui, "cam_op_limit_done", tr!("ui.cam_op_pick_done"), tr!("ui.cam_op_tip_pick_done")) {
            form.pick_into = PickInto::Geometry;
        }
    } else if action(ui, "cam_op_limit_pick", tr!("ui.cam_op_limit_pick"), help) {
        form.pick_into = PickInto::Limit;
    }
}

/// A box's Offset, one for all four sides, and the four behind its arrow.
fn box_offsets(ui: &mut egui::Ui, form: &mut OperationForm) {
    let differ = form.limit.differ();
    let open = form.limit.open.unwrap_or(differ);
    let mut all = form.limit.offset.clone();
    let mark = ui_kit::RowMark {
        icon: if open { "chevron" } else { "chevron_right" },
        tip: if open { tr!("ui.cam_op_tip_limit_sides_close") } else { tr!("ui.cam_op_tip_limit_sides") },
        button: true,
    };
    let hint = if differ { tr!("ui.cam_op_limit_sides_differ") } else { "" };
    let help = if form.strategy == StrategyChoice::Face { tr!("ui.cam_op_tip_face_offset") } else { tr!("ui.cam_op_tip_limit_offset") };
    let pressed =
        tip(ui, help, |ui| ui_kit::marked_signed_row(ui, tr!("ui.cam_op_limit_offset"), &mut all, hint, Some(mark)).1);
    if all != form.limit.offset {
        form.limit.set_offset(&all);
    }
    if pressed {
        form.limit.open = Some(!open);
    }
    let mut pointed = None;
    if open {
        for (axis, label) in [tr!("ui.cam_op_limit_x"), tr!("ui.cam_op_limit_y")].into_iter().enumerate() {
            tip(ui, tr!("ui.cam_op_tip_limit_side"), |ui| {
                ui_kit::boxes_row(ui, label, &["\u{2212}", "+"], |ui, i| {
                    let side = axis * 2 + i;
                    let mut text = form.limit.sides[side].clone();
                    let drawn = ui.scope(|ui| ui_kit::expr_row(ui, label, &mut text)).response;
                    if ui.rect_contains_pointer(drawn.rect) {
                        pointed = Some(side);
                    }
                    if text != form.limit.sides[side] {
                        form.limit.set_side(side, text);
                    }
                });
            });
        }
    }
    form.limit.pointed = pointed;
}

/// A circle's Offset beside its radius: typing the radius sets the offset, so the circle still
/// follows the part.
fn circle_offset(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    let base = match &form.limit.drawn {
        Some(Ok(Drawn::Circle { radius, .. })) => Some(*radius),
        _ => None,
    };
    let offset = form.eval(doc, &form.limit.offset, Kind::Length).ok().filter(|v| v.is_finite());
    let typed = form.limit.radius.as_ref().filter(|(_, gave, of)| *gave == form.limit.offset && base == Some(*of)).map(|(text, ..)| text.clone());
    let radius = typed.or_else(|| base.zip(offset).map(|(r, o)| length_input::shown(doc, r + o))).unwrap_or_default();
    let help = if form.strategy == StrategyChoice::Face { tr!("ui.cam_op_tip_face_offset") } else { tr!("ui.cam_op_tip_limit_offset_circle") };
    tip(ui, help, |ui| {
        ui_kit::boxes_row(ui, tr!("ui.cam_op_limit_offset"), &["", "R"], |ui, i| {
            if i == 0 {
                ui_kit::expr_row(ui, tr!("ui.cam_op_limit_offset"), &mut form.limit.offset);
                return;
            }
            let mut text = radius.clone();
            ui_kit::expr_row(ui, tr!("ui.cam_op_limit_radius"), &mut text);
            let Some(base) = base.filter(|_| text != radius) else { return };
            if let Some(r) = form.eval(doc, &text, Kind::Length).ok().filter(|r| r.is_finite()) {
                form.limit.set_offset(&length_input::shown(doc, r - base));
            }
            form.limit.radius = Some((text, form.limit.offset.clone(), base));
        });
    });
}
