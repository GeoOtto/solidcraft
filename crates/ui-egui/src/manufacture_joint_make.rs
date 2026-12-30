//! New joint point: a click on a flat face or a hole of any piece in the setup makes a place for
//! something to stand on it (George, 2026-12-22: "we can define a new one in position if we need
//! to"), a clamp on a plate above all. It snaps to the face's middle, corners, edge middles and
//! hole centers near the pointer; anywhere else its X and Y are typed from the face's middle.
//! It stays in the setup, and goes in the shop's library unless that is unticked.

use egui::{Pos2, Stroke};
use serde_json::json;
use solidcraft_engine::cmd::manufacture_fixture_edit::entry_hash;
use solidcraft_engine::cmd::manufacture_joint_point::{JointSpot, NewJoint, joint_from_click};
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind;
use solidcraft_engine::doc::manufacture::model::Frame;
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::length_input;
use crate::manufacture_window::{Form, shop_error};
use crate::manufacture_workholding::{WorkholdingFields, read_library};
use crate::ui_kit;
use crate::viewport::Proj;

/// A joint point being made.
#[derive(Clone, Debug, PartialEq)]
pub enum Making {
    /// The next click in the view is on the face or hole it goes on.
    Click {
        /// What was wrong with the last click.
        wrong: Option<String>,
        /// What the pointer last rested over.
        seen: Option<Box<Seen>>,
    },
    /// It is there, its place still to be typed.
    /// `on_face`: whether the face is still under the place last looked at.
    Place { new: Box<NewJoint>, x: String, y: String, snapped: Option<Snapped>, keep: bool, said: Option<String>, on_face: Option<([f64; 2], bool)> },
}

/// The face or hole under the pointer, with the places on it a click snaps to.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    /// The ray it was looked for along.
    ray: [[f64; 3]; 2],
    /// The last one met: it stays while the pointer is just past the face's edge.
    joint: Option<NewJoint>,
}

/// A place a click snapped to: exact while the rows still read as it filled them.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapped {
    rows: [String; 2],
    off: [f64; 2],
}

/// How near the pointer (screen points) a place must be for a click to snap to it.
const SNAP_RADIUS: f32 = 12.0;
/// How near the pointer a place must be to be drawn.
const NEAR_RADIUS: f32 = 110.0;

/// `mm` as a place to start from: to the tenth of an inch, or the millimetre.
pub(crate) fn round_start(doc: &Document, mm: f64) -> String {
    let step = if length_input::unit(doc) == "in" { 2.54 } else { 1.0 };
    length_input::shown(doc, (mm / step).round() * step)
}

impl Making {
    pub(crate) fn placed(doc: &Document, new: NewJoint) -> Self {
        let [x, y] = new.off.map(|mm| round_start(doc, mm));
        Self::Place { new: Box::new(new), x, y, snapped: None, keep: true, said: None, on_face: None }
    }

    /// On the place `off` from the middle, one the model gives.
    fn on_spot(doc: &Document, new: NewJoint, off: [f64; 2]) -> Self {
        let rows = off.map(|mm| length_input::shown(doc, mm));
        let [x, y] = rows.clone();
        // A hole's center is over nothing of the face, and meant.
        let on_face = Some((off, true));
        Self::Place { new: Box::new(new), x, y, snapped: Some(Snapped { rows, off }), keep: true, said: None, on_face }
    }

    fn click() -> Self {
        Self::Click { wrong: None, seen: None }
    }
}

/// How far from the middle of the face the rows say, mm.
fn offset(doc: &Document, new: &NewJoint, x: &str, y: &str, snapped: Option<&Snapped>) -> Result<[f64; 2], String> {
    offset_of(doc, new.hole, x, y, snapped)
}

fn offset_of(doc: &Document, hole: bool, x: &str, y: &str, snapped: Option<&Snapped>) -> Result<[f64; 2], String> {
    if hole {
        return Ok([0.0; 2]);
    }
    if let Some(s) = snapped.filter(|s| s.rows[0] == x && s.rows[1] == y) {
        return Ok(s.off);
    }
    let mm = |text: &str, label: &str| {
        length_input::no_definition(text, label)?;
        length_input::eval(doc, text, Kind::Length).map_err(|e| format!("{label}: {e}"))
    };
    Ok([mm(x, tr!("ui.cam.fix_joint_x"))?, mm(y, tr!("ui.cam.fix_joint_y"))?])
}

/// Puts joint point `at` on use `on`, last in its list, and makes it where the next piece goes.
pub(crate) fn put(f: &mut WorkholdingFields, on: &str, at: Frame) {
    let Some(u) = f.uses.iter_mut().find(|u| u.use_id() == on) else { return };
    u.def.stations.push(at);
    let Ok(station) = u32::try_from(u.def.stations.len()) else { return };
    f.build.target = Some((on.to_string(), station));
    f.saved = None;
}

/// Puts it on the library's own `on` too, when that still has the joint points this setup's has.
fn keep_in_library(app: &mut SolveApp, f: &mut WorkholdingFields, on: &str, at: Frame) -> Result<(), String> {
    let Some(mine) = f.uses.iter().find(|u| u.use_id() == on).map(|u| u.def.clone()) else { return Ok(()) };
    // A plate only in this design takes its joint points along when it is saved to the library.
    if solidcraft_engine::cmd::manufacture_new_plate::only_in_design(&mine) {
        return Ok(());
    }
    let folder = f.folder.clone();
    read_library(app, f, &folder);
    let Some(theirs) = f.library.iter().find(|d| d.id == mine.id) else {
        return Err(tr!("ui.cam.fix_joint_not_kept", name = mine.name.as_str()).to_string());
    };
    if mine.stations.split_last().is_none_or(|(_, before)| before != theirs.stations) {
        return Err(tr!("ui.cam.fix_joint_not_kept", name = mine.name.as_str()).to_string());
    }
    let was = entry_hash(theirs);
    let mut def = theirs.clone();
    def.stations.push(at);
    let fixture = serde_json::to_value(&def).map_err(|e| e.to_string())?;
    let p = json!({"folder": folder, "fixture": fixture, "was": was, "make_default": false});
    app.session.execute("cam.fixtures.save", &p).map_err(|e| shop_error(&e.to_string()).to_string())?;
    read_library(app, f, &folder);
    Ok(())
}

/// The New joint point button, and what it is waiting for.
pub(crate) fn show_rows(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut WorkholdingFields) {
    if f.uses.is_empty() {
        f.build.joint = None;
        return;
    }
    let Some(making) = f.build.joint.as_mut() else {
        if ui_kit::icon_label_button(ui, tr!("ui.cam.fix_joint_new"), "plus", true, false).clicked() {
            f.build.joint = Some(Making::click());
            (f.build.moving, f.build.joining, f.build.piece) = (None, None, None);
        }
        return;
    };
    ui_kit::text(ui, tr!("ui.cam.fix_joint_new"), ui_kit::Text::Heading("cam_fix_joint_new"));
    let mut done = None;
    match making {
        Making::Click { wrong, .. } => {
            ui_kit::text(ui, tr!("ui.cam.fix_joint_click"), ui_kit::Text::Note("cam_fix_joint_click"));
            if let Some(why) = wrong {
                ui_kit::text(ui, why, ui_kit::Text::Error("cam_fix_joint_wrong"));
            }
        }
        Making::Place { new, x, y, snapped, keep, said, on_face } => {
            let name = f.uses.iter().find(|u| u.use_id() == new.on).map(|u| u.def.name.clone()).unwrap_or_default();
            let where_ =
                if new.hole { tr!("ui.cam.fix_joint_hole", name = name.as_str()) } else { tr!("ui.cam.fix_joint_face", name = name.as_str()) };
            ui_kit::text(ui, &where_, ui_kit::Text::Note("cam_fix_joint_where"));
            if !new.hole {
                ui_kit::expr_row(ui, tr!("ui.cam.fix_joint_x"), x);
                ui_kit::expr_row(ui, tr!("ui.cam.fix_joint_y"), y);
                if let Ok(off) = offset(&app.session.doc, new, x, y, snapped.as_ref()) {
                    if on_face.is_none_or(|(at, _)| at != off) {
                        *on_face =
                            Some((off, new.on_its_face(std::path::Path::new(&crate::manufacture_fixture_view::library_folder(app, false)), off)));
                    }
                    if on_face.is_some_and(|(_, on)| !on) {
                        ui_kit::text(ui, tr!("ui.cam.fix_joint_off_face"), ui_kit::Text::Error("cam_fix_joint_off_face"));
                    }
                }
            }
            if ui_kit::checkbox_row(ui, "cam_fix_joint_keep", tr!("ui.cam.fix_joint_keep"), *keep) {
                *keep = !*keep;
            }
            if let Some(why) = said {
                ui_kit::text(ui, why, ui_kit::Text::Error("cam_fix_joint_said"));
            }
            if ui_kit::icon_label_button(ui, tr!("ui.cam.fix_joint_add"), "plus", true, false).clicked() {
                match offset(&app.session.doc, new, x, y, snapped.as_ref()) {
                    Ok(off) => done = Some((new.on.clone(), new.frame(off), *keep)),
                    Err(why) => *said = Some(why),
                }
            }
        }
    }
    if ui_kit::icon_label_button(ui, tr!("ui.cam.fix_joint_cancel"), "close", true, false).clicked() {
        f.build.joint = None;
    }
    if let Some((on, at, keep)) = done {
        f.build.joint = None;
        f.build.notes.clear();
        put(f, &on, at);
        if keep && let Err(why) = keep_in_library(app, f, &on, at) {
            f.build.notes.push(why);
        }
    }
}

/// The open setup form's joint point being made.
fn making(app: &SolveApp) -> Option<&Making> {
    match app.manufacture.as_ref()?.form.as_ref()? {
        Form::Setup(f) => f.workholding.build.joint.as_ref(),
        _ => None,
    }
}

/// Whether the next click in the view is for a new joint point or a piece being joined: it then neither orbits nor selects.
pub(crate) fn waiting(app: &SolveApp) -> bool {
    matches!(making(app), Some(Making::Click { .. })) || crate::manufacture_piece_joint::placing(app).is_some()
}

/// The joint point where a ray meets a fixture of the open setup form, or what is wrong, in words.
fn met(app: &SolveApp, [origin, direction]: [[f64; 3]; 2]) -> Result<NewJoint, String> {
    let made = || match app.manufacture.as_ref()?.form.as_ref()? {
        Form::Setup(f) => f.preview.as_ref()?.1.as_ref()?.made.clone(),
        _ => None,
    };
    let Some(made) = made() else { return Err(tr!("ui.cam.fix_save_all_wait").to_string()) };
    let folder = crate::manufacture_fixture_view::library_folder(app, false);
    match joint_from_click(&made.0, made.1, std::path::Path::new(&folder), origin, direction) {
        Ok(Some(new)) => Ok(new),
        Ok(None) => Err(tr!("ui.cam.fix_joint_missed").to_string()),
        Err(why) => Err(shop_error(&why).to_string()),
    }
}

/// What is along `ray`, with what a click there snaps to.
fn look(app: &SolveApp, ray: [[f64; 3]; 2], last: Option<Box<Seen>>) -> Box<Seen> {
    let last = last.and_then(|s| s.joint);
    let joint = match met(app, ray) {
        Ok(mut new) => {
            new.read_spots(std::path::Path::new(&crate::manufacture_fixture_view::library_folder(app, false)), last.as_ref());
            Some(new)
        }
        Err(_) => last,
    };
    Box::new(Seen { ray, joint })
}

/// The places of `seen` near the pointer, where they are on the screen, nearest first.
fn near(seen: &Seen, at: Pos2, proj: &Proj) -> Vec<(JointSpot, Pos2)> {
    let Some(joint) = &seen.joint else { return Vec::new() };
    let on_screen = |s: &JointSpot| Some((*s, joint.shown(s.off).and_then(|p| proj.to_screen(p.into()))?));
    let mut spots: Vec<_> = joint.spots.iter().filter_map(on_screen).filter(|(_, p)| p.distance(at) <= NEAR_RADIUS).collect();
    spots.sort_by(|a, b| a.1.distance(at).total_cmp(&b.1.distance(at)));
    spots
}

/// The place a click at `at` snaps to, how far from the face's middle.
fn snapped_to(seen: &Seen, at: Pos2, proj: &Proj) -> Option<[f64; 2]> {
    near(seen, at, proj).first().filter(|(_, p)| p.distance(at) <= SNAP_RADIUS).map(|(s, _)| s.off)
}

/// Where a click at `at` lands, and how far that is from the middle of the face: on the place it is
/// near (then the last is true), else where it met the face.
///
/// # Errors
/// It is on no fixture, or on what can't be joined, in words.
pub(crate) fn landed(app: &SolveApp, seen: &Seen, at: Pos2, proj: &Proj) -> Result<(NewJoint, [f64; 2], bool), String> {
    if let (Some(off), Some(joint)) = (snapped_to(seen, at, proj), &seen.joint) {
        return Ok((joint.clone(), off, true));
    }
    let new = met(app, seen.ray)?;
    let off = new.off;
    Ok((new, off, false))
}

/// `new`, met by a click at `at`, and the place on its face that click snaps to, else where it met it.
pub(crate) fn landed_on(app: &SolveApp, mut new: NewJoint, at: Pos2, proj: &Proj) -> (NewJoint, [f64; 2]) {
    new.read_spots(std::path::Path::new(&crate::manufacture_fixture_view::library_folder(app, false)), None);
    let off = new.off;
    let seen = Seen { ray: [[0.0; 3]; 2], joint: Some(new.clone()) };
    let off = snapped_to(&seen, at, proj).unwrap_or(off);
    (new, off)
}

/// What a click at `at` makes: on the place it is near, else where it landed.
fn clicked(app: &SolveApp, seen: Box<Seen>, at: Pos2, proj: &Proj) -> Making {
    match landed(app, &seen, at, proj) {
        Ok((new, off, true)) => Making::on_spot(&app.session.doc, new, off),
        Ok((new, _, false)) => Making::placed(&app.session.doc, new),
        Err(why) => Making::Click { wrong: Some(why), seen: Some(seen) },
    }
}

/// Draws the places near the pointer, the one a click takes lit and named.
pub(crate) fn draw_near(painter: &egui::Painter, seen: &Seen, at: Pos2, proj: &Proj) {
    let tk = Tokens::get();
    for (i, (spot, p)) in near(seen, at, proj).into_iter().enumerate() {
        if i > 0 || p.distance(at) > SNAP_RADIUS {
            painter.circle_filled(p, 3.0, tk.warning);
            continue;
        }
        painter.circle_filled(p, 4.0, tk.warning);
        painter.circle_stroke(p, 9.0, Stroke::new(2.0, tk.warning));
        let name = crate::manufacture_engrave_view::spot_name(spot.kind).to_string();
        crate::manufacture_height_view::halo_text(painter, p + egui::vec2(14.0, 14.0), egui::Align2::LEFT_CENTER, name, tk.warning);
        crate::scenario::publish_handle("cam-joint-snap", p);
    }
}

/// The open setup form's joint point being made, to change.
fn making_mut(app: &mut SolveApp) -> Option<&mut Making> {
    match app.manufacture.as_mut()?.form.as_mut()? {
        Form::Setup(f) => f.workholding.build.joint.as_mut(),
        _ => None,
    }
}

/// Takes the click a new joint point waits for, and draws the one being placed where its rows say.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj) {
    match making(app) {
        None => {}
        Some(Making::Click { .. }) => wait(app, ui, painter, proj),
        Some(Making::Place { new, x, y, snapped, .. }) => {
            let Ok(off) = offset(&app.session.doc, new, x, y, snapped.as_ref()) else { return };
            let Some(at) = new.shown(off).and_then(|p| proj.to_screen(p.into())) else { return };
            let ink = Tokens::get().warning;
            painter.circle_stroke(at, 8.0, Stroke::new(2.5, ink));
            for d in [egui::vec2(12.0, 0.0), egui::vec2(0.0, 12.0)] {
                painter.line_segment([at - d, at + d], Stroke::new(1.5, ink));
            }
            crate::scenario::publish_handle("cam-joint-new", at);
        }
    }
}

impl Seen {
    /// The fixture last met.
    pub(crate) fn on(&self) -> Option<&str> {
        self.joint.as_ref().map(|j| j.on.as_str())
    }
}

/// The click `spot` had, if any, and what is under the pointer there: `seen` as long as it has not
/// moved.
pub(crate) fn hover(app: &SolveApp, ui: &egui::Ui, spot: &egui::Response, proj: &Proj, seen: Option<Box<Seen>>) -> (Option<Pos2>, Option<Box<Seen>>) {
    let clicking = spot.clicked().then(|| spot.interact_pointer_pos()).flatten();
    let Some(at) = clicking.or_else(|| spot.hover_pos()).filter(|p| !crate::shell::covered(app, *p)) else { return (None, seen) };
    ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    let (o, d) = proj.ray(at);
    let ray = [[o.x, o.y, o.z], [d.x, d.y, d.z]];
    if seen.as_ref().is_some_and(|s| s.ray == ray) {
        return (clicking, seen);
    }
    ui.ctx().request_repaint();
    // The fixtures' exact models are asked: only once the pointer rests, never on every move.
    let rests = clicking.is_some() || ui.input(|i| i.pointer.is_still());
    (clicking, if rests { Some(look(app, ray, seen)) } else { seen })
}

/// Waits for the click, showing what it would snap to.
fn wait(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj) {
    let spot = ui.interact(painter.clip_rect(), ui.scope_id().with("cam_joint_new"), egui::Sense::click());
    let seen = match making_mut(app) {
        Some(Making::Click { seen, .. }) => seen.take(),
        _ => return,
    };
    let (clicking, seen) = hover(app, ui, &spot, proj, seen);
    let next = match (clicking, seen) {
        (Some(at), Some(seen)) => clicked(app, seen, at, proj),
        (_, seen) => {
            if let (Some(seen), Some(at)) = (&seen, spot.hover_pos()) {
                draw_near(painter, seen, at, proj);
            }
            if let Some(Making::Click { seen: kept, .. }) = making_mut(app) {
                *kept = seen;
            }
            return;
        }
    };
    if let Some(making) = making_mut(app) {
        *making = next;
    }
}

#[cfg(test)]
#[path = "manufacture_joint_make_tests.rs"]
mod tests;
