//! Joining a vise to the part (George, 2026-12-23: "we should be able to joint it to wherever we
//! want if I need more control over the location, but automatically work how it currently does"):
//! a click on a point of its jaws, then one on the part or the stock. The vise then stays there,
//! and typed distances move it from that point. Several vises can be joined to one long part.

use egui::{Pos2, Stroke};
use solidcraft_engine::cmd::manufacture_stock_joint::{Click, JointTarget, at_a_height_that_holds, jaw_points, joined_at, joint_target};
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind;
use solidcraft_engine::doc::manufacture::model::{JawMix, JawPoint, JointMiss, SetupFinding, StockJoint, ZeroPick};
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::length_input;
use crate::manufacture_fixture_build::{Build, beside, settle_bottoms};
use crate::manufacture_window::{Form, shop_error, tenths};
use crate::manufacture_workholding::{UseFields, WorkholdingFields, give_offsets, holder_of};
use crate::ui_kit;
use crate::ui_kit::BackingTooltipExt as _;
use crate::viewport::Proj;

/// How near a point (screen points) a click is on it.
const GRAB_RADIUS: f32 = 11.0;

/// Where a vise is joined, as typed.
#[derive(Clone, Debug, PartialEq)]
pub struct Joined {
    pub point: JawPoint,
    pub to: ZeroPick,
    pub at: [f64; 3],
    pub near: Option<[f64; 3]>,
    pub along: String,
    pub up: String,
    pub keep_grip: bool,
    /// How far across its jaws from the point, once it is placed that way too.
    pub across: Option<String>,
}

impl Joined {
    pub(crate) fn of(doc: &Document, j: StockJoint) -> Self {
        let [along, up] = j.offset.map(|mm| length_input::shown(doc, mm));
        Self {
            point: j.point,
            to: j.to,
            at: j.at,
            near: j.near,
            along,
            up,
            keep_grip: j.keep_grip,
            across: j.across.map(|mm| length_input::shown(doc, mm)),
        }
    }

    /// The joint the rows make.
    ///
    /// # Errors
    /// In words, when a distance does not read.
    pub(crate) fn read(&self, doc: &Document) -> Result<StockJoint, String> {
        let mm = |text: &str, label: &str| length_input::eval(doc, text, Kind::Length).map_err(|e| format!("{label}: {e}"));
        let offset = [mm(&self.along, tr!("ui.cam.fix_join_along"))?, mm(&self.up, tr!("ui.cam.fix_join_up"))?];
        let across = self.across.as_deref().map(|text| mm(text, tr!("ui.cam.fix_join_across"))).transpose()?;
        Ok(StockJoint { point: self.point, to: self.to.clone(), at: self.at, near: self.near, offset, keep_grip: self.keep_grip, across })
    }
}

/// A vise being joined: the point of its jaws clicked, once it is, and what was wrong with the
/// last click.
#[derive(Clone, Debug, PartialEq)]
pub struct Joining {
    pub id: String,
    pub point: Option<JawPoint>,
    pub wrong: Option<String>,
}

/// Where the vise holding the stock is placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// In the middle of the stock.
    Automatic,
    /// By a point on the part or stock.
    Part,
    /// Against another fixture.
    Fixture,
}

/// The pick of where the vise holding the stock is placed; what a person picked. It says what is
/// being joined, else what is, and the buttons that join it wait behind it (George, 2026-12-30).
/// With `drawn` false there is nothing on the screen to click a point of, so it only says.
pub(crate) fn place_row(ui: &mut egui::Ui, u: &UseFields, build: &Build, on: Option<&str>, drawn: bool) -> Option<Place> {
    let to_part = match u.joined.as_ref().map(|j| &j.to) {
        None => tr!("ui.cam.fix_place_to_part").to_string(),
        Some(ZeroPick::Part { body, .. }) => tr!("ui.cam.fix_place_joined", name = body.as_str()).to_string(),
        Some(_) => tr!("ui.cam.fix_place_joined_stock").to_string(),
    };
    let to_fixture = match (&u.joint, on) {
        (Some(_), Some(on)) => tr!("ui.cam.fix_place_joined", name = on).to_string(),
        _ => tr!("ui.cam.fix_pj_fixture").to_string(),
    };
    let was = if build.joining.as_ref().is_some_and(|j| j.id == u.use_id()) {
        Place::Part
    } else if build.piece.as_ref().is_some_and(|p| p.id == u.use_id()) {
        Place::Fixture
    } else if u.joined.is_some() {
        Place::Part
    } else if u.joint.is_some() {
        Place::Fixture
    } else {
        Place::Automatic
    };
    let places = [Place::Automatic, Place::Part, Place::Fixture];
    let names = [tr!("ui.cam.fix_place_auto"), to_part.as_str(), to_fixture.as_str()];
    let mut at = places.iter().position(|p| *p == was).unwrap_or(0);
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.fix_place_tip"), |ui| {
        if drawn {
            ui_kit::choice_row(ui, tr!("ui.cam.fix_place"), "cam_fix_place", &mut at, &names);
        } else {
            ui_kit::value_row(ui, tr!("ui.cam.fix_place"), names.get(at).copied().unwrap_or_default());
        }
    });
    places.get(at).copied().filter(|now| *now != was)
}

/// The rows of one vise joined to the part or stock, and the button that joins it. True when it is
/// to be placed by itself again. With `drawn` false the vise is not on the screen to click a point
/// of, so joining is not offered.
pub(crate) fn show_rows(ui: &mut egui::Ui, u: &mut UseFields, joining: &mut Option<Joining>, drawn: bool) -> bool {
    if !drawn && joining.as_ref().is_some_and(|j| j.id == u.use_id()) {
        *joining = None;
    }
    if let Some(j) = joining.as_ref().filter(|j| j.id == u.use_id()) {
        let now = if j.point.is_none() { tr!("ui.cam.fix_join_jaw") } else { tr!("ui.cam.fix_join_part") };
        ui_kit::text(ui, now, ui_kit::Text::Note("cam_fix_join_now"));
        if let Some(why) = &j.wrong {
            ui_kit::text(ui, why, ui_kit::Text::Error("cam_fix_join_wrong"));
        }
        if ui_kit::icon_label_button(ui, tr!("ui.cam.fix_joint_cancel"), "close", true, false).clicked() {
            *joining = None;
        }
        return false;
    }
    let mut back = false;
    let label = if u.joined.is_some() { tr!("ui.cam.fix_join_again") } else { tr!("ui.cam.fix_join") };
    if let Some(j) = u.joined.as_mut() {
        ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.fix_join_along_tip"), |ui| {
            ui_kit::expr_row(ui, tr!("ui.cam.fix_join_along"), &mut j.along);
        });
        let tip = tr!("ui.cam.fix_join_across_on_tip");
        if ui_kit::checkbox_row_with_help(ui, "cam_fix_join_across_on", tr!("ui.cam.fix_join_across_on"), j.across.is_some(), tip) {
            j.across = if j.across.is_some() { None } else { Some("0".into()) };
        }
        if let Some(across) = &mut j.across {
            ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.fix_join_across_tip"), |ui| {
                ui_kit::expr_row(ui, tr!("ui.cam.fix_join_across"), across);
            });
        }
        if !u.parallels {
            if ui_kit::checkbox_row_with_help(ui, "cam_fix_join_grip", tr!("ui.cam.fix_join_grip"), j.keep_grip, tr!("ui.cam.fix_join_grip_tip")) {
                j.keep_grip = !j.keep_grip;
            }
            if !j.keep_grip {
                ui_kit::expr_row(ui, tr!("ui.cam.fix_join_up"), &mut j.up);
            }
        }
        back = ui_kit::icon_label_button(ui, tr!("ui.cam.fix_join_back"), "undo", true, false).clicked();
    }
    // The vise holding the stock is joined from its pick ([`place_row`]).
    let offered = drawn && (u.joined.is_some() || !u.holds());
    let button = offered.then(|| ui_kit::icon_label_button(ui, label, "joint", true, false));
    if let Some(button) = &button {
        crate::scenario::publish_target(&format!("cam:fix-join:{}", u.use_id()), button.rect);
    }
    if button.is_some_and(|b| b.backing_on_hover_text(tr!("ui.cam.fix_join_tip")).clicked()) {
        *joining = Some(Joining { id: u.use_id().to_string(), point: None, wrong: None });
    }
    back
}

/// Whether a joined vise holds the stock: every vise holding it then runs in one offset.
pub(crate) fn holds(f: &WorkholdingFields) -> bool {
    f.uses.iter().any(|u| u.holds() && u.joined.is_some())
}

/// Joins vise `id` by `point` of its jaws to `to`. One already holding the stock keeps holding it,
/// and the setup's work offset stays the one it was.
pub(crate) fn join(doc: &Document, f: &mut WorkholdingFields, id: &str, point: JawPoint, to: JointTarget) {
    let before = holder_of(f).map(|(id, _)| id);
    let Some(u) = f.uses.iter_mut().find(|u| u.use_id() == id) else { return };
    let zero = length_input::shown(doc, 0.0);
    u.joined =
        Some(Joined { point, to: to.to, at: to.at, near: Some(to.near), along: zero.clone(), up: zero, keep_grip: to.keep_grip, across: None });
    // Where it stood on the table stays typed, for when it is taken off the part again.
    (u.idle, u.table, u.place_beside, u.at) = (false, false, None, None);
    f.build.joining = None;
    f.hold_note = None;
    f.saved = None;
    settle_bottoms(f);
    keep_offset(f, before);
}

/// Places vise `id` by itself again: in the middle of the stock, or, when another is placed there
/// by itself, back on the table or its joint point holding nothing.
pub(crate) fn back_to_automatic(f: &mut WorkholdingFields, id: &str) {
    let before = holder_of(f).map(|(id, _)| id);
    let other = f.uses.iter().any(|u| u.use_id() != id && u.holds() && u.joined.is_none());
    let next_to = beside(f, true).filter(|b| b != id);
    let Some(u) = f.uses.iter_mut().find(|u| u.use_id() == id) else { return };
    u.joined = None;
    if other && u.on.is_some() {
        u.idle = true;
    } else if other {
        u.table = true;
        u.place_beside = u.table_x.trim().is_empty().then_some(next_to).flatten();
    }
    settle_bottoms(f);
    keep_offset(f, before);
    if f.uses.iter().any(|u| u.use_id() == id && u.offset.trim().is_empty()) {
        give_offsets(f, &[id.to_string()]);
    }
}

/// Joining moved the setup's work offset onto another vise than `before`: that one takes it, and
/// `before` what it had, so the program runs in the offset it did.
pub(crate) fn keep_offset(f: &mut WorkholdingFields, before: Option<String>) {
    let (Some(was), Some((now, _))) = (before, holder_of(f)) else { return };
    if was == now {
        return;
    }
    let offset = |f: &WorkholdingFields, id: &str| f.uses.iter().find(|u| u.use_id() == id).map(|u| u.offset.clone()).unwrap_or_default();
    let (old, new) = (offset(f, &was), offset(f, &now));
    for u in &mut f.uses {
        if u.use_id() == was {
            u.offset.clone_from(&new);
        } else if u.use_id() == now {
            u.offset.clone_from(&old);
        }
    }
}

/// What is wrong with where vises are joined, in the setup as last drawn.
pub(crate) fn said(doc: &Document, f: &WorkholdingFields, found: &[SetupFinding]) -> Vec<String> {
    let name = |id: &str| f.uses.iter().find(|u| u.use_id() == id).map(|u| u.def.name.clone());
    let line = |s: &SetupFinding| match s {
        SetupFinding::JointMisses { fixture, miss } => {
            let name = name(fixture)?;
            Some(match miss {
                JointMiss::PastEnd { by } => tr!("ui.cam.fix_join_past", name = name.as_str(), by = &tenths(doc, *by)).to_string(),
                JointMiss::OffJaw { by } => tr!("ui.cam.fix_join_off_jaw", name = name.as_str(), by = &tenths(doc, *by)).to_string(),
                JointMiss::InStock { by } => tr!("ui.cam.fix_join_in_stock", name = name.as_str(), by = &tenths(doc, *by)).to_string(),
                JointMiss::Above { by } => tr!("ui.cam.fix_join_above", name = name.as_str(), by = &tenths(doc, *by)).to_string(),
                JointMiss::UnderFloor { by } => tr!("ui.cam.fix_join_under", name = name.as_str(), by = &tenths(doc, *by)).to_string(),
            })
        }
        SetupFinding::JawsMixed { fixture, what } => {
            let name = name(fixture)?;
            Some(match what {
                JawMix::LipOnOneSide => tr!("ui.cam.fix_jaws_lip", name = name.as_str()).to_string(),
                JawMix::Floors { by } => tr!("ui.cam.fix_jaws_floors", name = name.as_str(), by = &tenths(doc, *by)).to_string(),
                JawMix::DovetailOnOneSide => tr!("ui.cam.fix_jaws_dove", name = name.as_str()).to_string(),
                JawMix::DovetailsDiffer => tr!("ui.cam.fix_jaws_doves", name = name.as_str()).to_string(),
                JawMix::NoneHeld => tr!("ui.cam.fix_jaws_none", name = name.as_str()).to_string(),
            })
        }
        SetupFinding::JointLost { fixture, .. } => Some(tr!("ui.cam.fix_join_lost", name = name(fixture)?.as_str()).to_string()),
        SetupFinding::PieceFaceGone { fixture, .. } => Some(tr!("ui.cam.fix_piece_face_gone", name = name(fixture)?.as_str()).to_string()),
        SetupFinding::JointOffStation { fixture, on, by } => {
            Some(tr!("ui.cam.fix_join_off", name = name(fixture)?.as_str(), on = name(on)?.as_str(), by = &tenths(doc, *by)).to_string())
        }
        SetupFinding::JointTiltsTable { fixture } => Some(tr!("ui.cam.fix_pj_tilts", name = name(fixture)?.as_str()).to_string()),
        _ => None,
    };
    found.iter().filter_map(line).collect()
}

/// The open setup form's vise being joined.
pub(crate) fn joining(app: &SolveApp) -> Option<&Joining> {
    match app.manufacture.as_ref()?.form.as_ref()? {
        Form::Setup(f) => f.workholding.build.joining.as_ref(),
        _ => None,
    }
}

/// Esc puts down a vise or piece being joined, or a joint point being made, or puts back one being slid,
/// and nothing else: called before a panel reads the key, so the open form is not lost with it.
pub(crate) fn escape(app: &mut SolveApp, ctx: &egui::Context) {
    if crate::manufacture_vise_slide::sliding(app) && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        crate::manufacture_vise_slide::put_back(app);
        return;
    }
    if let Some(Form::Setup(f)) = app.manufacture.as_mut().and_then(|w| w.form.as_mut())
        && (f.workholding.build.joining.is_some() || f.workholding.build.joint.is_some() || f.workholding.build.piece.is_some())
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        let build = &mut f.workholding.build;
        (build.joining, build.joint, build.piece) = (None, None, None);
    }
}

/// The setup as the open form last made it.
pub(crate) fn made(app: &SolveApp) -> Option<Made> {
    match app.manufacture.as_ref()?.form.as_ref()? {
        Form::Setup(f) => f.preview.as_ref()?.1.as_ref()?.made.clone(),
        _ => None,
    }
}

/// A setup and its stock's box, as the preview keeps them.
pub(crate) type Made =
    std::sync::Arc<(solidcraft_engine::doc::manufacture::model::Setup, Option<solidcraft_engine::cmd::manufacture_fixture_solids::StockBox>)>;

/// The points of the jaws to click, on the screen.
fn dots(app: &SolveApp, proj: &Proj) -> Vec<(JawPoint, Pos2)> {
    let Some(j) = joining(app).filter(|j| j.point.is_none()) else { return Vec::new() };
    let Some(made) = made(app) else { return Vec::new() };
    jaw_points(&made.0, made.1, &j.id).into_iter().filter_map(|(point, at)| Some((point, proj.to_screen(at.into())?))).collect()
}

fn dot_at(dots: &[(JawPoint, Pos2)], p: Pos2) -> Option<JawPoint> {
    let near = dots.iter().map(|(point, at)| (*point, at.distance_sq(p))).filter(|(_, d)| *d <= GRAB_RADIUS * GRAB_RADIUS);
    near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(point, _)| point)
}

/// What a point of the jaws is called.
fn point_name(point: JawPoint) -> &'static str {
    match (point.end == 0, point.floor) {
        (true, false) => tr!("ui.cam.fix_jaw_top_middle"),
        (false, false) => tr!("ui.cam.fix_jaw_top_end"),
        (true, true) => tr!("ui.cam.fix_jaw_bed_middle"),
        (false, true) => tr!("ui.cam.fix_jaw_bed_end"),
    }
}

/// Marks where vises are joined, and takes the clicks of one being joined. True while one is.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj) -> bool {
    let tk = Tokens::get();
    if let Some(made) = made(app) {
        for at in joined_at(&made.0).into_iter().filter_map(|(_, at)| proj.to_screen(at.into())) {
            painter.circle_filled(at, 4.0, tk.accent);
            painter.circle_stroke(at, 8.0, Stroke::new(1.8, tk.accent));
        }
    }
    let Some(j) = joining(app).cloned() else { return false };
    let next = match j.point {
        None => {
            let dots = dots(app, proj);
            let hot = ui.input(|i| i.pointer.hover_pos()).and_then(|p| dot_at(&dots, p));
            // Under the points: a click beside them is said, and does nothing to the setup.
            let beside = ui.interact(painter.clip_rect(), ui.scope_id().with("cam_join_vise"), egui::Sense::click());
            let missed = beside.clicked().then(|| beside.interact_pointer_pos()).flatten().filter(|p| !crate::shell::covered(app, *p));
            let mut next = missed.map(|_| Joining { wrong: Some(tr!("ui.cam.fix_join_missed_jaw").to_string()), ..j.clone() });
            for (k, (point, at)) in dots.iter().enumerate() {
                let lit = hot == Some(*point);
                painter.circle_filled(*at, 6.5, if lit { tk.accent } else { tk.dialog_body });
                painter.circle_stroke(*at, 6.5, Stroke::new(if lit { 2.5 } else { 1.8 }, tk.accent));
                crate::scenario::publish_handle(&format!("cam-jaw-{}-{}", point.end, if point.floor { "bed" } else { "top" }), *at);
                if lit {
                    let rect = egui::Rect::from_center_size(*at, egui::vec2(2.0 * GRAB_RADIUS, 2.0 * GRAB_RADIUS));
                    let spot =
                        ui.interact(rect, ui.scope_id().with(("cam_jaw_point", k)), egui::Sense::click()).backing_on_hover_text(point_name(*point));
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    if spot.clicked() {
                        next = Some(Joining { point: Some(*point), wrong: None, ..j.clone() });
                    }
                }
            }
            next
        }
        Some(point) => {
            let spot = ui.interact(painter.clip_rect(), ui.scope_id().with("cam_join_part"), egui::Sense::click());
            if spot.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
            let at = spot.clicked().then(|| spot.interact_pointer_pos()).flatten().filter(|p| !crate::shell::covered(app, *p));
            let Some(p) = at else { return true };
            match target(app, proj, p, (&j.id, point)) {
                Ok(to) => {
                    if let Some(Form::Setup(f)) = app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
                        join(&app.session.doc, &mut f.workholding, &j.id, point, to);
                    }
                    ui.ctx().request_repaint();
                    return true;
                }
                Err(why) => Some(Joining { wrong: Some(why), ..j }),
            }
        }
    };
    if let Some(next) = next
        && let Some(Form::Setup(f)) = app.manufacture.as_mut().and_then(|w| w.form.as_mut())
    {
        f.workholding.build.joining = Some(next);
        ui.ctx().request_repaint();
    }
    true
}

/// What a click at `p` on the part or stock joins `point` of the jaws of vise `id` to, or why it
/// can't.
fn target(app: &SolveApp, proj: &Proj, p: Pos2, (id, point): (&str, JawPoint)) -> Result<JointTarget, String> {
    let made = made(app).ok_or_else(|| tr!("ui.cam.fix_join_wait").to_string())?;
    let (o, d) = proj.ray(p);
    let near = |q: [f64; 3]| proj.to_screen(q.into()).is_some_and(|s| s.distance(p) <= GRAB_RADIUS);
    let click = Click { origin: [o.x, o.y, o.z], direction: [d.x, d.y, d.z], near: &near };
    match joint_target(&app.session, &made.0, &click) {
        Ok(Some(to)) => Ok(at_a_height_that_holds(&made.0, made.1, id, point, to)),
        Ok(None) => Err(tr!("ui.cam.fix_join_missed").to_string()),
        Err(why) => Err(shop_error(&why).to_string()),
    }
}

#[cfg(test)]
#[path = "manufacture_stock_joint_tests.rs"]
mod tests;
