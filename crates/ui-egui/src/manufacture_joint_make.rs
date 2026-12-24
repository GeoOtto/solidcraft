//! New joint point: a click on a flat face or a hole of any piece in the setup makes a place for
//! something to stand on it (George, 2026-12-22: "we can define a new one in position if we need
//! to"), a clamp on a plate above all. On a face its X and Y are typed from the face's middle.
//! It stays in the setup, and goes in the shop's library unless that is unticked.

use egui::Stroke;
use serde_json::json;
use solidcraft_engine::cmd::manufacture_fixture_edit::entry_hash;
use solidcraft_engine::cmd::manufacture_joint_point::{NewJoint, joint_from_click};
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
    /// The next click in the view is on the face or hole it goes on; what was wrong with the last.
    Click(Option<String>),
    /// It is there, its place still to be typed.
    /// `on_face`: whether the face is still under the place last looked at.
    Place { new: Box<NewJoint>, x: String, y: String, keep: bool, said: Option<String>, on_face: Option<([f64; 2], bool)> },
}

/// `mm` as a place to start from: to the tenth of an inch, or the millimetre.
pub(crate) fn round_start(doc: &Document, mm: f64) -> String {
    let step = if length_input::unit(doc) == "in" { 2.54 } else { 1.0 };
    length_input::shown(doc, (mm / step).round() * step)
}

impl Making {
    pub(crate) fn placed(doc: &Document, new: NewJoint) -> Self {
        let [x, y] = new.off.map(|mm| round_start(doc, mm));
        Self::Place { new: Box::new(new), x, y, keep: true, said: None, on_face: None }
    }
}

/// How far from the middle of the face the rows say, mm.
fn offset(doc: &Document, new: &NewJoint, x: &str, y: &str) -> Result<[f64; 2], String> {
    if new.hole {
        return Ok([0.0; 2]);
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
            f.build.joint = Some(Making::Click(None));
            (f.build.moving, f.build.joining) = (None, None);
        }
        return;
    };
    ui_kit::text(ui, tr!("ui.cam.fix_joint_new"), ui_kit::Text::Heading("cam_fix_joint_new"));
    let mut done = None;
    match making {
        Making::Click(wrong) => {
            ui_kit::text(ui, tr!("ui.cam.fix_joint_click"), ui_kit::Text::Note("cam_fix_joint_click"));
            if let Some(why) = wrong {
                ui_kit::text(ui, why, ui_kit::Text::Error("cam_fix_joint_wrong"));
            }
        }
        Making::Place { new, x, y, keep, said, on_face } => {
            let name = f.uses.iter().find(|u| u.use_id() == new.on).map(|u| u.def.name.clone()).unwrap_or_default();
            let where_ =
                if new.hole { tr!("ui.cam.fix_joint_hole", name = name.as_str()) } else { tr!("ui.cam.fix_joint_face", name = name.as_str()) };
            ui_kit::text(ui, &where_, ui_kit::Text::Note("cam_fix_joint_where"));
            if !new.hole {
                ui_kit::expr_row(ui, tr!("ui.cam.fix_joint_x"), x);
                ui_kit::expr_row(ui, tr!("ui.cam.fix_joint_y"), y);
                if let Ok(off) = offset(&app.session.doc, new, x, y) {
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
                match offset(&app.session.doc, new, x, y) {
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

/// Whether the next click in the view is for a new joint point: it then neither orbits nor selects.
pub(crate) fn waiting(app: &SolveApp) -> bool {
    matches!(making(app), Some(Making::Click(_)))
}

/// What a click along the ray makes.
fn click(app: &SolveApp, origin: [f64; 3], direction: [f64; 3]) -> Making {
    let made = || match app.manufacture.as_ref()?.form.as_ref()? {
        Form::Setup(f) => f.preview.as_ref()?.1.as_ref()?.made.clone(),
        _ => None,
    };
    let Some(made) = made() else { return Making::Click(Some(tr!("ui.cam.fix_save_all_wait").to_string())) };
    let folder = crate::manufacture_fixture_view::library_folder(app, false);
    match joint_from_click(&made.0, made.1, std::path::Path::new(&folder), origin, direction) {
        Ok(Some(new)) => Making::placed(&app.session.doc, new),
        Ok(None) => Making::Click(Some(tr!("ui.cam.fix_joint_missed").to_string())),
        Err(why) => Making::Click(Some(shop_error(&why).to_string())),
    }
}

/// Takes the click a new joint point waits for, and draws the one being placed where its rows say.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj) {
    match making(app) {
        None => {}
        Some(Making::Click(_)) => {
            let spot = ui.interact(painter.clip_rect(), ui.scope_id().with("cam_joint_new"), egui::Sense::click());
            if spot.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
            let at = spot.clicked().then(|| spot.interact_pointer_pos()).flatten().filter(|p| !crate::shell::covered(app, *p));
            let Some(p) = at else { return };
            let (o, d) = proj.ray(p);
            let next = click(app, [o.x, o.y, o.z], [d.x, d.y, d.z]);
            if let Some(Form::Setup(f)) = app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
                f.workholding.build.joint = Some(next);
            }
            ui.ctx().request_repaint();
        }
        Some(Making::Place { new, x, y, .. }) => {
            let Ok(off) = offset(&app.session.doc, new, x, y) else { return };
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

#[cfg(test)]
#[path = "manufacture_joint_make_tests.rs"]
mod tests;
