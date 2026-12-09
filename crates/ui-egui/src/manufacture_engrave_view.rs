//! The Engrave form's text box in the view: while the form is open, the box the text fills is
//! drawn on the face it is cut into, and a drag on it moves the text (the form's Start X and Y).
//! The box is the engraving crate's (`text_box`, SolidCraft's single-line font); the setup's WCS
//! is placed in the design by the engine (`wcs_to_design`, `wcs_ray_on_plane`), so nothing here
//! measures the model. A 3+2 engraving (in a tilted work plane) is not drawn yet.

use egui::{Pos2, Shape, Stroke};
use solidcraft_cam_engrave::{shown_text, text_box, text_length};
use solidcraft_engine::cmd::manufacture_toolpath::{wcs_ray_on_plane, wcs_to_design};
use solidcraft_engine::doc::manufacture::model::Engrave;
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::manufacture_operation_form::{OperationForm, StrategyChoice};
use crate::manufacture_window::Form;
use crate::viewport::Proj;

/// How far outside the box (a share of the letter height) a press still grabs it.
const GRAB_MARGIN: f64 = 0.25;

/// The open Engrave form, when its box can be drawn (a 3-axis engraving).
fn form(app: &SolveApp) -> Option<&OperationForm> {
    match app.manufacture.as_ref()?.form.as_ref()? {
        Form::Operation(f) if f.strategy == StrategyChoice::Engrave && f.work_plane.is_none() && f.kept_kind.is_none() => Some(f),
        _ => None,
    }
}

fn form_mut(app: &mut SolveApp) -> Option<&mut OperationForm> {
    match app.manufacture.as_mut()?.form.as_mut()? {
        Form::Operation(f) if f.strategy == StrategyChoice::Engrave && f.work_plane.is_none() && f.kept_kind.is_none() => Some(f),
        _ => None,
    }
}

/// The engraving the form describes now, if its values read.
fn engraving(app: &SolveApp, f: &OperationForm) -> Option<Engrave> {
    let e = f.engrave(&app.session.doc).ok()?;
    (e.height.is_finite() && e.height > 0.0).then_some(e)
}

/// `p` (WCS X and Y) in the text's own frame: along the baseline and up the letters.
pub(crate) fn in_text_frame(e: &Engrave, p: [f64; 2]) -> [f64; 2] {
    let (s, c) = e.angle.sin_cos();
    let d = [p[0] - e.start[0], p[1] - e.start[1]];
    [d[0] * c + d[1] * s, -d[0] * s + d[1] * c]
}

/// Whether `p` (WCS X and Y) lies on the text's box, with a margin to grab small text by.
pub(crate) fn on_box(e: &Engrave, p: [f64; 2]) -> bool {
    let length = text_length(&shown_text(&e.content), e.height).max(e.height);
    let m = e.height * GRAB_MARGIN;
    let [u, v] = in_text_frame(e, p);
    (-m..=length + m).contains(&u) && (-m..=e.height + m).contains(&v)
}

/// Where the pointer at `p` meets the face's plane, in WCS X and Y.
fn pointer_on_face(app: &SolveApp, f: &OperationForm, e: &Engrave, proj: &Proj, p: Pos2) -> Option<[f64; 2]> {
    let (origin, direction) = proj.ray(p);
    wcs_ray_on_plane(&app.session, &f.setup, origin, direction, e.top)
}

/// Whether a press at `p` would grab the box: the view then neither orbits nor selects.
pub(crate) fn owns_pointer(app: &SolveApp, proj: &Proj, p: Pos2) -> bool {
    let Some(f) = form(app) else { return false };
    let Some(e) = engraving(app, f) else { return false };
    pointer_on_face(app, f, &e, proj, p).is_some_and(|q| on_box(&e, q))
}

/// Start dragging the box when the press at `p` is on it; whether it was.
pub(crate) fn start_drag(app: &mut SolveApp, proj: &Proj, p: Pos2) -> bool {
    let Some(f) = form(app) else { return false };
    let Some(e) = engraving(app, f) else { return false };
    let Some(q) = pointer_on_face(app, f, &e, proj, p).filter(|q| on_box(&e, *q)) else { return false };
    let grab = [q[0] - e.start[0], q[1] - e.start[1]];
    if let Some(f) = form_mut(app) {
        f.drag_grab = Some(grab);
    }
    true
}

/// The start the text moves to when the pointer, grabbing the box at `grab`, is at `q`.
pub(crate) fn dragged_start(q: [f64; 2], grab: [f64; 2]) -> [f64; 2] {
    [q[0] - grab[0], q[1] - grab[1]]
}

/// Draw the box, and follow a drag that started on it until the button is let go.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj) {
    let Some(f) = form(app) else { return };
    let Some(e) = engraving(app, f) else { return };
    let setup = f.setup.clone();
    let grab = f.drag_grab;

    // Follow the drag first, so the box drawn is where the pointer is.
    let mut e = e;
    if let Some(grab) = grab {
        let down = ui.input(|i| i.pointer.primary_down());
        let at = ui.input(|i| i.pointer.interact_pos()).filter(|p| p.is_finite());
        if let (true, Some(p)) = (down, at)
            && let Some(q) = form(app).and_then(|f| pointer_on_face(app, f, &e, proj, p))
        {
            let start = dragged_start(q, grab);
            let doc = &app.session.doc;
            let (x, y) = (crate::length_input::shown(doc, start[0]), crate::length_input::shown(doc, start[1]));
            if let Some(f) = form_mut(app) {
                f.start_x = x;
                f.start_y = y;
            }
            e.start = start;
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if !down && let Some(f) = form_mut(app) {
            f.drag_grab = None;
        }
    }

    let corners = text_box(&e.content, e.start, e.height, e.angle);
    let screen: Vec<Pos2> =
        corners.iter().filter_map(|c| wcs_to_design(&app.session, &setup, [c[0], c[1], e.top]).and_then(|d| proj.to_screen(d))).collect();
    if screen.len() != corners.len() {
        return;
    }
    let tk = Tokens::get();
    let hot = grab.is_some() || ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| owns_pointer(app, proj, p));
    let stroke = Stroke::new(if hot { 2.0 } else { 1.5 }, tk.accent);
    painter.add(Shape::convex_polygon(screen.clone(), tk.accent.gamma_multiply(0.12), Stroke::NONE));
    painter.add(Shape::closed_line(screen.clone(), stroke));
    // The baseline's start, where Start X and Y are.
    if let Some(start) = screen.first() {
        painter.circle_filled(*start, 3.5, tk.accent);
        crate::scenario::publish_handle("cam-engrave-box", *start);
    }
    if hot && grab.is_none() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
}

#[cfg(test)]
#[path = "manufacture_engrave_view_tests.rs"]
mod tests;
