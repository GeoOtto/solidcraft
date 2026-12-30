//! Sliding a vise along the part by hand: each vise holding the stock has a handle at the middle
//! of its jaws while the setup form is open. A drag slides it along its jaws and the typed
//! distance follows; one placed by itself is joined to the stock where it stands first.

use egui::{Pos2, Stroke};
use solidcraft_engine::cmd::manufacture_stock_joint::{JawLine, JointTarget, along_line, jaw_line, joint_where_it_stands};
use solidcraft_engine::doc::expr::Kind;
use solidcraft_engine::doc::manufacture::model::{FixtureUse, JawPoint};
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::length_input;
use crate::manufacture_joint_make::round_start;
use crate::manufacture_stock_joint::{Made, back_to_automatic, join, joining, made};
use crate::manufacture_window::{Form, in_shop_unit};
use crate::manufacture_workholding::WorkholdingFields;
use crate::viewport::Proj;

/// How near the handle (screen points) a press grabs it.
const GRAB_RADIUS: f32 = 10.0;

/// A vise being dragged along its jaws.
#[derive(Clone, Debug, PartialEq)]
pub struct Sliding {
    pub id: String,
    /// The line it slides on, as it was when grabbed: the preview moves the vise meanwhile.
    pub line: JawLine,
    /// How far along that line it was grabbed, mm.
    pub grab: f64,
    /// Its distance along the jaws when grabbed, mm.
    pub start: f64,
    /// The same as it was typed.
    pub typed: String,
    /// What joins it where it stands, for one placed by itself.
    pub first: Option<JointTarget>,
}

/// The vises that can be slid in one preview, and the lines they slide on. Placing the vises is too
/// slow to do for every frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Slides {
    made: Made,
    vises: Vec<(String, JawLine)>,
}

fn fields(app: &SolveApp) -> Option<&WorkholdingFields> {
    match app.manufacture.as_ref()?.form.as_ref()? {
        Form::Setup(f) => Some(&f.workholding),
        _ => None,
    }
}

fn fields_mut(app: &mut SolveApp) -> Option<&mut WorkholdingFields> {
    match app.manufacture.as_mut()?.form.as_mut()? {
        Form::Setup(f) => Some(&mut f.workholding),
        _ => None,
    }
}

/// Works out the vises that can be slid and their lines again when the preview is a new one.
fn follow_preview(app: &mut SolveApp) {
    let Some(made) = made(app) else {
        if let Some(f) = fields_mut(app) {
            f.build.slides = None;
        }
        return;
    };
    if fields(app).and_then(|f| f.build.slides.as_ref()).is_some_and(|s| std::sync::Arc::ptr_eq(&s.made, &made)) {
        return;
    }
    let (setup, stock_box) = &*made;
    let can = |u: &&FixtureUse| u.joined.is_some() || joint_where_it_stands(setup, *stock_box, u.use_id()).is_some();
    let line = |u: &FixtureUse| Some((u.use_id().to_string(), jaw_line(setup, *stock_box, u.use_id())?));
    let vises = setup.workholding.iter().filter(can).filter_map(line).collect();
    if let Some(f) = fields_mut(app) {
        f.build.slides = Some(Slides { made, vises });
    }
}

/// Each vise shown that can be slid, and the line it slides on, as [`follow_preview`] last had it.
fn vises(app: &SolveApp) -> Vec<(String, JawLine)> {
    let Some(f) = fields(app) else { return Vec::new() };
    let shown = |id: &str| f.uses.iter().any(|u| u.use_id() == id && u.holds()) && !f.hidden.iter().any(|h| h == id);
    f.build.slides.iter().flat_map(|s| &s.vises).filter(|(id, _)| shown(id)).cloned().collect()
}

/// The vise whose handle is under `p`, nearest first.
fn grabbed(app: &SolveApp, proj: &Proj, p: Pos2) -> Option<(String, JawLine)> {
    let near = vises(app).into_iter().filter_map(|v| proj.to_screen(v.1.0.into()).map(|h| (v, h.distance_sq(p))));
    near.filter(|(_, d)| *d <= GRAB_RADIUS * GRAB_RADIUS).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(v, _)| v)
}

/// Whether a press at `p` would grab a vise: the view then neither orbits nor selects.
pub(crate) fn owns_pointer(app: &SolveApp, proj: &Proj, p: Pos2) -> bool {
    grabbed(app, proj, p).is_some()
}

/// How far along `line` the pointer at `p` is.
fn along(proj: &Proj, line: JawLine, p: Pos2) -> Option<f64> {
    let (o, d) = proj.ray(p);
    along_line(line, [o.x, o.y, o.z], [d.x, d.y, d.z])
}

/// Start sliding the vise whose handle is under the press at `p`; whether there was one.
pub(crate) fn start_drag(app: &mut SolveApp, proj: &Proj, p: Pos2) -> bool {
    if joining(app).is_some() || crate::manufacture_joint_make::waiting(app) {
        return false;
    }
    let Some(sliding) = in_shop_unit(app, |app| grab(app, proj, p)) else { return false };
    if let Some(f) = fields_mut(app) {
        f.build.sliding = Some(sliding);
    }
    true
}

fn grab(app: &SolveApp, proj: &Proj, p: Pos2) -> Option<Sliding> {
    let (id, line) = grabbed(app, proj, p)?;
    let grab = along(proj, line, p)?;
    let u = fields(app)?.uses.iter().find(|u| u.use_id() == id)?;
    let (start, typed, first) = match &u.joined {
        Some(j) => (length_input::eval(&app.session.doc, &j.along, Kind::Length).ok()?, j.along.clone(), None),
        None => {
            let (setup, stock_box) = &*made(app)?;
            (0.0, String::new(), Some(joint_where_it_stands(setup, *stock_box, &id)?))
        }
    };
    Some(Sliding { id, line, grab, start, typed, first })
}

/// Puts the vise being slid where the pointer, `at` along its line, has it.
fn slide(app: &mut SolveApp, s: &Sliding, at: f64) {
    let to = round_start(&app.session.doc, s.start + at - s.grab);
    let still = round_start(&app.session.doc, s.start);
    let doc = &app.session.doc;
    let Some(Form::Setup(f)) = app.manufacture.as_mut().and_then(|w| w.form.as_mut()) else { return };
    let f = &mut f.workholding;
    let is_joined = |f: &WorkholdingFields| f.uses.iter().any(|u| u.use_id() == s.id && u.joined.is_some());
    // A press that goes nowhere changes nothing.
    if !is_joined(f) {
        let Some(first) = s.first.clone().filter(|_| to != still) else { return };
        join(doc, f, &s.id, JawPoint::default(), first);
    } else if s.first.is_none() && to == still {
        return;
    }
    if let Some(j) = f.uses.iter_mut().find(|u| u.use_id() == s.id).and_then(|u| u.joined.as_mut()) {
        j.along = to;
    }
}

/// Whether a vise is being slid.
pub(crate) fn sliding(app: &SolveApp) -> bool {
    fields(app).is_some_and(|f| f.build.sliding.is_some())
}

/// Ends the drag with the vise back where it was grabbed.
pub(crate) fn put_back(app: &mut SolveApp) {
    let Some(f) = fields_mut(app) else { return };
    let Some(s) = f.build.sliding.take() else { return };
    let Some(j) = f.uses.iter_mut().find(|u| u.use_id() == s.id).and_then(|u| u.joined.as_mut()) else { return };
    j.along = s.typed;
    if s.first.is_some() {
        back_to_automatic(f, &s.id);
    }
}

/// Follow a drag until the button is let go, then draw the handles.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj) {
    follow_preview(app);
    let sliding = fields(app).and_then(|f| f.build.sliding.clone());
    if let Some(s) = &sliding {
        if !ui.input(|i| i.pointer.primary_down()) {
            if let Some(f) = fields_mut(app) {
                f.build.sliding = None;
            }
        } else if let Some(at) = ui.input(|i| i.pointer.interact_pos()).filter(|p| p.is_finite()).and_then(|p| along(proj, s.line, p)) {
            slide(app, s, at);
        }
    }
    let tk = Tokens::get();
    let hot = ui.input(|i| i.pointer.hover_pos()).and_then(|p| grabbed(app, proj, p)).map(|(id, _)| id);
    if let Some(f) = fields_mut(app) {
        f.build.on_handle = hot.is_some();
    }
    for (id, line) in vises(app) {
        let Some(h) = proj.to_screen(line.0.into()) else { continue };
        let held = sliding.as_ref().is_some_and(|s| s.id == id);
        let lit = held || hot.as_ref() == Some(&id);
        let r = if lit { 6.5 } else { 5.5 };
        let square = egui::Rect::from_center_size(h, egui::vec2(2.0 * r, 2.0 * r));
        painter.rect_filled(square, 1.5, tk.accent);
        painter.rect_stroke(square, 1.5, Stroke::new(if lit { 2.0 } else { 1.0 }, tk.text), egui::StrokeKind::Outside);
        crate::scenario::publish_handle(&format!("cam-slide-{id}"), h);
        if lit {
            ui.ctx().set_cursor_icon(if held { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
        }
    }
}
