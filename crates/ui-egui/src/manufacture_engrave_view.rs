//! The open operation form's marks in the view. A 3+2 form's work plane is drawn as its three
//! axes at its origin. The Engrave form's text box is drawn on the face it is cut into, in the
//! setup's WCS or in the tilted work plane, and a drag on it moves the text (the form's Start X
//! and Y). It lines up with the face's middle, holes, edges and corners as it nears them, with
//! the one it is on lit and named; Ctrl held moves it freely. The box is the engraving crate's
//! (`text_box`, SolidCraft's single-line font), and so is the lining up (`snap`); the engine reads
//! the face's spots from the exact model (`face_spots`) and places the WCS and the work plane in
//! the design (`plane_to_design`, `plane_ray`), so nothing here measures the model.

use cad_geom::det::DetMath;
use egui::{Pos2, Shape, Stroke};
use solidcraft_cam_engrave::snap::{Guide, Snapped, SpotKind, Spots, snap};
use solidcraft_cam_engrave::{place, shown_text, text_box, text_length};
use solidcraft_engine::cmd::manufacture_face_spots::face_spots;
use solidcraft_engine::cmd::manufacture_plane::{plane_ray, plane_to_design};
use solidcraft_engine::doc::manufacture::model::Engrave;
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::manufacture_operation_form::{HeldText, OperationForm, StrategyChoice};
use crate::manufacture_window::Form;
use crate::viewport::Proj;

/// How far outside the box (a share of the letter height) a press still grabs it.
const GRAB_MARGIN: f64 = 0.25;

/// How near (screen points) the box comes to a spot of the face before it snaps there: the
/// heights' own reach is 6 along one line; this is over the whole face.
const SNAP_POINTS: f64 = 8.0;

/// How near (screen points) the box a hole, an edge's middle or a corner must be to count.
const NEAR_POINTS: f64 = 120.0;

/// Length of each drawn work-plane axis on screen, points.
const AXIS_POINTS: f32 = 60.0;

/// The open operation form, when it has one the view marks (a 2.5D strategy's).
fn open_form(app: &SolveApp) -> Option<&OperationForm> {
    match app.manufacture.as_ref()?.form.as_ref()? {
        Form::Operation(f) if f.kept_kind.is_none() => Some(f),
        _ => None,
    }
}

/// The open Engrave form, when its box can be drawn: in the WCS, or in a work plane once one is
/// picked.
fn form(app: &SolveApp) -> Option<&OperationForm> {
    open_form(app).filter(|f| f.strategy == StrategyChoice::Engrave && (f.orientation == 0 || f.work_plane.is_some()))
}

fn form_mut(app: &mut SolveApp) -> Option<&mut OperationForm> {
    match app.manufacture.as_mut()?.form.as_mut()? {
        Form::Operation(f) if f.kept_kind.is_none() && f.strategy == StrategyChoice::Engrave && (f.orientation == 0 || f.work_plane.is_some()) => {
            Some(f)
        }
        _ => None,
    }
}

/// The engraving the form describes now, if its values read (a bare number in the shop's unit, as
/// the form reads it).
fn engraving(app: &SolveApp, f: &OperationForm) -> Option<Engrave> {
    let e = crate::length_input::with_unit(&crate::manufacture_window::shop_unit(app), || f.engrave(&app.session.doc)).ok()?;
    (e.height.is_finite() && e.height > 0.0).then_some(e)
}

/// `p` (WCS X and Y) in the text's own frame: along the baseline and up the letters.
pub(crate) fn in_text_frame(e: &Engrave, p: [f64; 2]) -> [f64; 2] {
    let (s, c) = e.angle.det_sin_cos();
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
    plane_ray(&app.session, &f.setup, f.plane(), origin, direction, e.top)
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
    let spots = f.geometry.first().and_then(|face| {
        let st = app.session.world_state().ok()?;
        face_spots(&st, &app.session, &f.setup, f.plane(), face, e.angle).map(|on| on.spots)
    });
    if let Some(f) = form_mut(app) {
        f.drag_grab = Some(grab);
        f.drag_spots = spots;
    }
    true
}

/// The start the text moves to when the pointer, grabbing the box at `grab`, is at `q`.
pub(crate) fn dragged_start(q: [f64; 2], grab: [f64; 2]) -> [f64; 2] {
    [q[0] - grab[0], q[1] - grab[1]]
}

/// The box `e` moved by a drag to its start, lined up with what `spots` has near it on the
/// screen; `None` when it is near nothing.
fn line_up(app: &SolveApp, f: &OperationForm, e: &Engrave, spots: &Spots, proj: &Proj) -> Option<Snapped> {
    let ([length, height], angle) = f.text_size(&app.session.doc)?;
    let middle = place([length / 2.0, height / 2.0], e.start, angle);
    let at = |p: [f64; 2]| plane_to_design(&app.session, &f.setup, f.plane(), [p[0], p[1], e.top]).and_then(|d| proj.to_screen(d));
    let here = at(middle)?;
    let (s, c) = angle.det_sin_cos();
    // Screen points per mm along the text and up the letters.
    let scale = [[c, s], [-s, c]].map(|d| at([middle[0] + d[0], middle[1] + d[1]]).map_or(0.0, |p| f64::from(p.distance(here))));
    if scale.iter().any(|k| !(k.is_finite() && *k > 1e-3)) {
        return None;
    }
    let near = NEAR_POINTS / scale[0].max(scale[1]);
    snap(spots, e.start, [length, height], angle, scale.map(|k| SNAP_POINTS / k), near)
}

/// What the box, or a new joint point, is lined up with, as the view names it.
pub(crate) fn spot_name(kind: SpotKind) -> &'static str {
    match kind {
        SpotKind::FaceMiddle => tr!("ui.cam_engrave_on_face_middle"),
        SpotKind::Circle => tr!("ui.cam_engrave_on_circle"),
        SpotKind::Shape => tr!("ui.cam_engrave_on_shape"),
        SpotKind::Corner => tr!("ui.cam_engrave_on_corner"),
        SpotKind::EdgeMiddle => tr!("ui.cam_engrave_on_edge_middle"),
        SpotKind::Edge => tr!("ui.cam_engrave_on_edge"),
    }
}

/// Light what the dragged box is lined up with: the line it shares, the spot, and its name.
fn show_guides(painter: &egui::Painter, guides: [Option<Guide>; 2], at: impl Fn([f64; 2]) -> Option<Pos2>) {
    let tk = Tokens::get();
    let mut named: Vec<Guide> = Vec::new();
    for g in guides.into_iter().flatten() {
        if let (Some(a), Some(b)) = (at(g.line[0]), at(g.line[1])) {
            painter.line_segment([a, b], Stroke::new(2.0, tk.warning));
        }
        if named.iter().any(|n| n.kind == g.kind && n.at == g.at) {
            continue;
        }
        if let Some(p) = at(g.at) {
            if g.kind != SpotKind::Edge {
                painter.circle_filled(p, 3.5, tk.warning);
                painter.circle_stroke(p, 8.0, Stroke::new(1.5, tk.warning));
            }
            // Two spots on one place are named one under the other.
            let below = 14.0 + 16.0 * named.len() as f32;
            crate::manufacture_height_view::halo_text(
                painter,
                p + egui::vec2(12.0, below),
                egui::Align2::LEFT_CENTER,
                spot_name(g.kind).to_string(),
                tk.warning,
            );
        }
        named.push(g);
    }
}

/// The work plane's axes at its origin, in the theme's axis colours, each a fixed length on
/// screen; `None` when its origin is not on screen.
pub(crate) fn plane_axes(app: &SolveApp, f: &OperationForm, proj: &Proj) -> Option<(Pos2, [Pos2; 3])> {
    let plane = f.plane()?;
    let at = |p: [f64; 3]| plane_to_design(&app.session, &f.setup, Some(plane), p).and_then(|d| proj.to_screen(d));
    let origin = at([0.0, 0.0, 0.0])?;
    let tip = |p: [f64; 3]| {
        let d = at(p)? - origin;
        let l = d.length();
        Some(if l > 1e-3 { origin + d * (AXIS_POINTS / l) } else { origin })
    };
    Some((origin, [tip([1.0, 0.0, 0.0])?, tip([0.0, 1.0, 0.0])?, tip([0.0, 0.0, 1.0])?]))
}

/// Draw the open form's marks: the work plane's axes, and the engraving's box (following a drag
/// that started on it until the button is let go).
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj) {
    if let Some((origin, tips)) = open_form(app).and_then(|f| plane_axes(app, f, proj)) {
        let tk = Tokens::get();
        for (tip, colour) in tips.into_iter().zip([tk.axis_x, tk.axis_y, tk.axis_z]) {
            painter.line_segment([origin, tip], Stroke::new(2.0, colour));
            painter.circle_filled(tip, 3.0, colour);
        }
        crate::scenario::publish_handle("cam-work-plane", origin);
    }
    // Start X and Y read and show in the unit the form itself uses.
    crate::manufacture_window::in_shop_unit(app, |app| show_engraving(app, ui, painter, proj));
}

fn show_engraving(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj) {
    let Some(f) = form(app) else { return };
    let Some(e) = engraving(app, f) else { return };
    let setup = f.setup.clone();
    let plane = f.plane().copied();
    let grab = f.drag_grab;

    // Follow the drag first, so the box drawn is where the pointer is.
    let mut e = e;
    if let Some(grab) = grab {
        let down = ui.input(|i| i.pointer.primary_down());
        let at = ui.input(|i| i.pointer.interact_pos()).filter(|p| p.is_finite());
        if let (true, Some(p)) = (down, at)
            && let Some(q) = form(app).and_then(|f| pointer_on_face(app, f, &e, proj, p))
        {
            e.start = dragged_start(q, grab);
            let free = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
            let snapped = form(app).filter(|_| !free).and_then(|f| line_up(app, f, &e, f.drag_spots.as_ref()?, proj));
            if let Some(s) = &snapped {
                e.start = s.start;
            }
            let doc = &app.session.doc;
            let (x, y) = (crate::length_input::shown(doc, e.start[0]), crate::length_input::shown(doc, e.start[1]));
            if let Some(f) = form_mut(app) {
                f.start_x = x;
                f.start_y = y;
                f.text_held = snapped.as_ref().map(|s| HeldText { held: s.held, start: s.start });
                f.drag_guides = snapped.map_or([None, None], |s| s.on);
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if !down && let Some(f) = form_mut(app) {
            f.drag_grab = None;
            f.drag_spots = None;
            f.drag_guides = [None, None];
        }
    }

    let corners = text_box(&e.content, e.start, e.height, e.angle);
    let screen: Vec<Pos2> = corners
        .iter()
        .filter_map(|c| plane_to_design(&app.session, &setup, plane.as_ref(), [c[0], c[1], e.top]).and_then(|d| proj.to_screen(d)))
        .collect();
    if screen.len() != corners.len() {
        return;
    }
    let tk = Tokens::get();
    let hot = grab.is_some() || ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| owns_pointer(app, proj, p));
    let stroke = Stroke::new(if hot { 2.0 } else { 1.5 }, tk.accent);
    painter.add(Shape::convex_polygon(screen.clone(), tk.accent.gamma_multiply(0.12), Stroke::NONE));
    painter.add(Shape::closed_line(screen.clone(), stroke));
    let guides = form(app).map_or([None, None], |f| f.drag_guides);
    show_guides(painter, guides, |p| plane_to_design(&app.session, &setup, plane.as_ref(), [p[0], p[1], e.top]).and_then(|d| proj.to_screen(d)));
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
