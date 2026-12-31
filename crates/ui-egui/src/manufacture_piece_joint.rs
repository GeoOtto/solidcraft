//! Joining any piece of the workholding by a point of its own (George, 2026-12-30: "I need to be
//! able to joint the fixtures to the stock or to the model or to other fixture components"): a
//! click on a flat face or a hole of the piece, then one on the stock, the part or another piece.
//! The two faces meet there; typed distances and an angle move it from that point.

use egui::Pos2;
use solidcraft_engine::cmd::manufacture_piece_joint::{Meets, joined, meets};
use solidcraft_engine::cmd::manufacture_stock_joint::Click;
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind;
use solidcraft_engine::doc::manufacture::model::{Frame, PartPoint, PieceJoint, ZeroPick};
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::length_input;
use crate::manufacture_fixture_build::{Build, settle_bottoms, stand_on_table, under};
use crate::manufacture_joint_make::{Seen, draw_near, hover, landed, landed_on};
use crate::manufacture_page as page;
use crate::manufacture_stock_joint::{Made, made};
use crate::manufacture_window::{Form, shop_error};
use crate::manufacture_workholding::{UseFields, WorkholdingFields, holder_of, seated};
use crate::ui_kit::{self, BackingTooltipExt as _};
use crate::viewport::Proj;

/// How near a point (screen points) a click is on it.
const GRAB_RADIUS: f32 = 11.0;

/// Where a piece is joined, as typed.
#[derive(Clone, Debug, PartialEq)]
pub struct Jointed {
    own: Frame,
    /// The point on the part or stock; `None` for one on the fixture it stands on.
    pub to: Option<PartPoint>,
    target: Frame,
    x: String,
    y: String,
    away: String,
    pub(crate) angle: String,
    flip: bool,
}

impl Jointed {
    pub(crate) fn of(doc: &Document, j: PieceJoint) -> Self {
        let [x, y, away] = j.offset.map(|mm| length_input::shown(doc, mm));
        let angle = format!("{}°", crate::manufacture_operation_form::trim_number(j.angle));
        Self { own: j.own, to: j.to, target: j.target, x, y, away, angle, flip: j.flip }
    }

    /// The joint the rows make.
    ///
    /// # Errors
    /// In words, when a distance or the angle does not read.
    pub(crate) fn read(&self, doc: &Document) -> Result<PieceJoint, String> {
        let row = |text: &str, label: &str, kind: Kind| length_input::eval(doc, text, kind).map_err(|e| format!("{label}: {e}"));
        let mm = |text: &str, label: &str| row(text, label, Kind::Length);
        let offset = [mm(&self.x, tr!("ui.cam.fix_pj_x"))?, mm(&self.y, tr!("ui.cam.fix_pj_y"))?, mm(&self.away, tr!("ui.cam.fix_pj_away"))?];
        // Back to the degrees typed, so a quarter turn is one.
        let angle = (row(&self.angle, tr!("ui.cam.fix_pj_angle"), Kind::Angle)?.to_degrees() * 1e9).round() / 1e9;
        Ok(PieceJoint { own: self.own, to: self.to.clone(), target: self.target, offset, angle, flip: self.flip })
    }
}

/// A piece being joined: its own point, once it is clicked, and what was wrong with the last click.
#[derive(Clone, Debug, PartialEq)]
pub struct Placing {
    pub id: String,
    pub own: Option<Frame>,
    pub wrong: Option<String>,
    /// What the pointer last rested over, on the piece itself.
    seen: Option<Box<Seen>>,
}

impl Placing {
    pub(crate) fn start(id: &str) -> Self {
        Self { id: id.to_string(), own: None, wrong: None, seen: None }
    }
}

/// What the rows of a card ask for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Asked {
    #[default]
    Nothing,
    /// Its points are to be clicked: it has to be seen.
    Join,
    TakeOff,
}

/// Whether where piece `u` is placed is a pick of its own on its card.
pub(crate) fn picked_in_row(u: &UseFields) -> bool {
    u.holds() && u.def.seat.is_some()
}

/// The rows of piece `u` on its card: where it is joined, and the button that joins it. `on` is the
/// name of what it stands on. With `drawn` false it is not on the screen to click a point of.
pub(crate) fn show_rows(ui: &mut egui::Ui, u: &mut UseFields, called: &str, on: Option<&str>, build: &mut Build, drawn: bool) -> Asked {
    let holds = u.holds();
    if let Some(p) = build.piece.as_ref().filter(|p| p.id == u.use_id()) {
        let now = match (&p.own, holds) {
            _ if !drawn => tr!("ui.cam.fix_join_wait").to_string(),
            (None, _) => tr!("ui.cam.fix_pj_own", name = called).to_string(),
            (Some(_), true) => tr!("ui.cam.fix_pj_to_piece").to_string(),
            (Some(_), false) => tr!("ui.cam.fix_pj_to").to_string(),
        };
        ui_kit::text(ui, &now, ui_kit::Text::Note("cam_fix_pj_now"));
        if let Some(why) = &p.wrong {
            ui_kit::text(ui, why, ui_kit::Text::Error("cam_fix_pj_wrong"));
        }
        if ui_kit::icon_label_button(ui, tr!("ui.cam.fix_joint_cancel"), "close", true, false).clicked() {
            build.piece = None;
        }
        return Asked::Nothing;
    }
    let mut asked = Asked::Nothing;
    // The pick says what it is joined to, unless it says the part or stock.
    let said = picked_in_row(u) && u.joined.is_none();
    let label = if u.joint.is_some() {
        tr!("ui.cam.fix_join_again")
    } else if holds {
        tr!("ui.cam.fix_pj_fixture")
    } else {
        tr!("ui.cam.fix_pj_joint")
    };
    if let Some(j) = u.joint.as_mut() {
        let to = match j.to.as_ref().map(|to| &to.to) {
            Some(ZeroPick::Part { body, .. }) => tr!("ui.cam.fix_place_joined", name = body.as_str()).to_string(),
            Some(_) => tr!("ui.cam.fix_place_joined_stock").to_string(),
            None => tr!("ui.cam.fix_place_joined", name = on.unwrap_or_default()).to_string(),
        };
        if !said {
            ui_kit::value_row(ui, tr!("ui.cam.fix_pj_joint"), &to);
        }
        ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.fix_pj_slide_tip"), |ui| {
            page::pair(
                ui,
                j,
                |ui, j| {
                    ui_kit::expr_row(ui, tr!("ui.cam.fix_pj_x"), &mut j.x);
                },
                |ui, j| {
                    ui_kit::expr_row(ui, tr!("ui.cam.fix_pj_y"), &mut j.y);
                },
            );
        });
        ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.fix_pj_away_tip"), |ui| {
            page::pair(
                ui,
                j,
                |ui, j| {
                    ui_kit::expr_row(ui, tr!("ui.cam.fix_pj_away"), &mut j.away);
                },
                |ui, j| {
                    ui_kit::expr_row(ui, tr!("ui.cam.fix_pj_angle"), &mut j.angle);
                },
            );
        });
        if ui_kit::checkbox_row_with_help(ui, "cam_fix_pj_flip", tr!("ui.cam.fix_pj_flip"), j.flip, tr!("ui.cam.fix_pj_flip_tip")) {
            j.flip = !j.flip;
        }
        if ui_kit::icon_label_button(ui, tr!("ui.cam.fix_pj_off"), "undo", true, false).clicked() {
            asked = Asked::TakeOff;
        }
    }
    // The vise holding the stock is joined from its pick, `manufacture_stock_joint::place_row`.
    if picked_in_row(u) && u.joint.is_none() {
        return asked;
    }
    let button = ui_kit::icon_label_button(ui, label, "joint", drawn, false);
    crate::scenario::publish_target(&format!("cam:fix-joint:{}", u.use_id()), button.rect);
    if button.backing_on_hover_text(tr!("ui.cam.fix_pj_tip")).clicked() {
        asked = Asked::Join;
    }
    asked
}

/// Starts joining piece `id`: the next clicks in the view are its two points.
pub(crate) fn start(f: &mut WorkholdingFields, id: &str) {
    (f.build.joining, f.build.joint, f.build.moving, f.build.target) = (None, None, None, None);
    f.build.piece = Some(Placing::start(id));
}

/// Takes the joint of piece `id` off: it stands on the table again, or a vise holding the stock
/// goes on holding that.
pub(crate) fn take_off(f: &mut WorkholdingFields, id: &str) {
    if let Some(u) = f.uses.iter_mut().find(|u| u.use_id() == id) {
        u.joint = None;
    }
    stand_on_table(f, id);
    f.saved = None;
}

/// Joins piece `id` by `j`, on fixture `on` or on the part or stock. The one holding the stock goes
/// on holding it, and what it is joined to goes where it is.
pub(crate) fn join(doc: &Document, f: &mut WorkholdingFields, id: &str, j: PieceJoint, on: Option<&str>) {
    let Some(u) = f.uses.iter_mut().find(|u| u.use_id() == id) else { return };
    u.idle = seated(&u.def) && !(on.is_some() && u.holds());
    if u.idle {
        u.joined = None;
    }
    (u.on, u.station, u.on_turn, u.on_at) = (on.map(str::to_string), 1, 0, None);
    (u.table, u.place_beside, u.at) = (false, None, None);
    u.joint = Some(Jointed::of(doc, j));
    f.build.piece = None;
    f.hold_note = None;
    f.saved = None;
    settle_bottoms(f);
}

/// The open setup form's piece being joined.
pub(crate) fn placing(app: &SolveApp) -> Option<&Placing> {
    match app.manufacture.as_ref()?.form.as_ref()? {
        Form::Setup(f) => f.workholding.build.piece.as_ref(),
        _ => None,
    }
}

fn fields(app: &mut SolveApp) -> Option<&mut WorkholdingFields> {
    match app.manufacture.as_mut()?.form.as_mut()? {
        Form::Setup(f) => Some(&mut f.workholding),
        _ => None,
    }
}

/// Marks where pieces are joined, and takes the clicks of one being joined.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj) {
    let tk = Tokens::get();
    for at in shown(app).iter().filter_map(|(_, at)| proj.to_screen((*at).into())) {
        painter.circle_filled(at, 4.0, tk.accent);
        painter.circle_stroke(at, 8.0, egui::Stroke::new(1.8, tk.accent));
        crate::scenario::publish_handle("cam-piece-joint", at);
    }
    let Some(mut p) = placing(app).cloned() else { return };
    let spot = ui.interact(painter.clip_rect(), ui.scope_id().with("cam_piece_joint"), egui::Sense::click());
    if let Some(own) = p.own {
        if spot.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        // Only a click looks for what is there: the part and every fixture are asked.
        let at = spot.clicked().then(|| spot.interact_pointer_pos()).flatten().filter(|q| !crate::shell::covered(app, *q));
        let Some(at) = at else { return };
        match target(app, proj, at, &p.id, own) {
            Ok((j, on)) => {
                let doc = app.session.doc.clone();
                if let Some(f) = fields(app) {
                    join(&doc, f, &p.id, j, on.as_deref());
                }
            }
            Err(why) => {
                if let Some(f) = fields(app) {
                    f.build.piece = Some(Placing { wrong: Some(why), ..p });
                }
            }
        }
        ui.ctx().request_repaint();
        return;
    }
    let (clicking, seen) = hover(app, ui, &spot, proj, p.seen.take());
    p.seen = seen;
    let here = p.seen.as_ref().filter(|s| s.on() == Some(p.id.as_str()));
    match (clicking, &p.seen) {
        (Some(at), Some(seen)) => match landed(app, seen, at, proj) {
            Ok((new, off, _)) if new.on == p.id => (p.own, p.wrong, p.seen) = (Some(new.frame(off)), None, None),
            Ok(_) => p.wrong = Some(tr!("ui.cam.fix_pj_not_it", name = name_of(app, &p.id).as_str()).to_string()),
            Err(why) => p.wrong = Some(why),
        },
        _ => {
            if let (Some(seen), Some(at)) = (here, spot.hover_pos()) {
                draw_near(painter, seen, at, proj);
            }
        }
    }
    if let Some(f) = fields(app) {
        f.build.piece = Some(p);
    }
}

/// Where pieces are joined in the setup as last drawn.
fn shown(app: &SolveApp) -> Vec<(String, [f64; 3])> {
    match app.manufacture.as_ref().and_then(|w| w.form.as_ref()) {
        Some(Form::Setup(f)) => f.preview.as_ref().and_then(|p| p.1.as_ref()).map(|p| p.piece_joints.clone()).unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// What fixture `id` is called in the open setup form.
fn name_of(app: &SolveApp, id: &str) -> String {
    let Some(Form::Setup(f)) = app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else { return id.to_string() };
    f.workholding.uses.iter().find(|u| u.use_id() == id).map_or_else(|| id.to_string(), |u| f.workholding.called(u).to_string())
}

/// The joint of piece `id`, by its point `own`, to what a click at `p` met, and the fixture that is
/// on; or why it can't be joined there.
fn target(app: &SolveApp, proj: &Proj, p: Pos2, id: &str, own: Frame) -> Result<(PieceJoint, Option<String>), String> {
    let made: Made = made(app).ok_or_else(|| tr!("ui.cam.fix_join_wait").to_string())?;
    let (setup, stock_box) = (&made.0, made.1);
    let Some(Form::Setup(form)) = app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else {
        return Err(tr!("ui.cam.fix_join_wait").to_string());
    };
    let f = &form.workholding;
    let (o, d) = proj.ray(p);
    let near = |q: [f64; 3]| proj.to_screen(q.into()).is_some_and(|s| s.distance(p) <= GRAB_RADIUS);
    let click = Click { origin: [o.x, o.y, o.z], direction: [d.x, d.y, d.z], near: &near };
    let folder = crate::manufacture_fixture_view::library_folder(app, false);
    let shop = |why: String| shop_error(&why).to_string();
    let met = meets(&app.session, setup, stock_box, std::path::Path::new(&folder), &click, id).map_err(shop)?;
    match met {
        None => Err(tr!("ui.cam.fix_pj_missed").to_string()),
        Some(Meets::Fixture(new)) => {
            if under(f, &new.on).iter().any(|u| u == id) {
                let (on, name) = (name_of(app, &new.on), name_of(app, id));
                return Err(tr!("ui.cam.fix_pj_on_it", on = on.as_str(), name = name.as_str()).to_string());
            }
            let (new, off) = landed_on(app, *new, p, proj);
            let j = joined(setup, stock_box, id, own, new.frame(off), None, Some(&new.on)).map_err(shop)?;
            Ok((j, Some(new.on)))
        }
        Some(Meets::Part { to, target }) => {
            let holder = holder_of(f).map(|(id, _)| id);
            if holder.as_deref() == Some(id) || f.uses.iter().any(|u| u.use_id() == id && u.holds()) {
                return Err(tr!("ui.cam.fix_pj_holds").to_string());
            }
            if f.uses.iter().any(|u| u.holds() && under(f, u.use_id()).iter().any(|under| under == id)) {
                return Err(tr!("ui.cam.fix_pj_under", name = name_of(app, id).as_str()).to_string());
            }
            joined(setup, stock_box, id, own, target, Some(*to), None).map(|j| (j, None)).map_err(shop)
        }
    }
}

#[cfg(test)]
#[path = "manufacture_piece_joint_tests.rs"]
mod tests;
