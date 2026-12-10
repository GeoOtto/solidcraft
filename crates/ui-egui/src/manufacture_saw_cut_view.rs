//! The setup form's saw cuts in the view: while a stock from an earlier setup is being set, each
//! cut square to an axis of that setup's WCS (and the one being typed) is drawn as a plane across
//! its stock, with an arrow into the offcut. A drag on the plane's handle slides it along its axis,
//! and the form's value follows; a value typed in the form moves the plane. The engine places
//! the WCS in the design (`wcs_to_design`) and gives the box (`saw_cut_box`), so nothing here
//! measures the model.

use egui::{Pos2, Shape, Stroke};
use solidcraft_engine::cmd::manufacture_saw_cut::saw_cut_box;
use solidcraft_engine::cmd::manufacture_toolpath::wcs_to_design;
use solidcraft_engine::doc::expr::Kind;
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::manufacture_stock::{CutDrag, StockFields, StockType, place_cut};
use crate::manufacture_window::Form;
use crate::viewport::Proj;

/// How near the handle (screen points) a press grabs it.
const GRAB_RADIUS: f32 = 9.0;

/// How far past the stock (a share of its size) a plane is drawn.
const MARGIN: f64 = 0.1;

fn fields(app: &SolveApp) -> Option<&StockFields> {
    match app.manufacture.as_ref()?.form.as_ref()? {
        Form::Setup(f) if f.stock.stock_type() == StockType::FromSetup => Some(&f.stock),
        _ => None,
    }
}

fn fields_mut(app: &mut SolveApp) -> Option<&mut StockFields> {
    match app.manufacture.as_mut()?.form.as_mut()? {
        Form::Setup(f) if f.stock.stock_type() == StockType::FromSetup => Some(&mut f.stock),
        _ => None,
    }
}

/// One plane to draw: which cut (`None`: the one being typed), its axis, where it crosses it (mm
/// in the earlier setup's WCS) and whether the + side is kept.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Plane {
    pub cut: Option<usize>,
    pub axis: usize,
    pub at: f64,
    pub plus: bool,
}

/// The planes the form shows now: each cut square to an axis, then the typed one when its value
/// reads.
pub(crate) fn planes(app: &SolveApp, f: &StockFields) -> Vec<Plane> {
    let mut out: Vec<Plane> =
        f.cuts.iter().enumerate().filter_map(|(i, c)| c.read.map(|(axis, at, plus)| Plane { cut: Some(i), axis, at, plus })).collect();
    if !f.cut_at.trim().is_empty()
        && let Ok(at) = crate::length_input::eval(&app.session.doc, &f.cut_at, Kind::Length)
        && at.is_finite()
    {
        out.push(Plane { cut: None, axis: f.cut_axis.min(2), at, plus: f.cut_keep == 1 });
    }
    out
}

/// A point of the plane in the earlier setup's WCS: `u` and `v` from 0 to 1 across the box on the
/// two other axes.
fn on_plane(plane: &Plane, (min, max): ([f64; 3], [f64; 3]), u: f64, v: f64) -> [f64; 3] {
    let (j, k) = ((plane.axis + 1) % 3, (plane.axis + 2) % 3);
    let span = |i: usize, t: f64| {
        let pad = (max[i] - min[i]) * MARGIN;
        min[i] - pad + (max[i] - min[i] + 2.0 * pad) * t
    };
    let mut p = [0.0; 3];
    p[plane.axis] = plane.at;
    p[j] = span(j, u);
    p[k] = span(k, v);
    p
}

fn screen(app: &SolveApp, setup: &str, proj: &Proj, p: [f64; 3]) -> Option<Pos2> {
    wcs_to_design(&app.session, setup, p).and_then(|d| proj.to_screen(d))
}

/// The handle of `plane` on the screen: the middle of the plane.
fn handle(app: &SolveApp, setup: &str, bounds: ([f64; 3], [f64; 3]), proj: &Proj, plane: &Plane) -> Option<Pos2> {
    screen(app, setup, proj, on_plane(plane, bounds, 0.5, 0.5))
}

/// The plane whose handle is under `p`, nearest first.
fn grabbed(app: &SolveApp, proj: &Proj, p: Pos2) -> Option<Plane> {
    let f = fields(app)?;
    let setup = f.setups.get(f.from_setup)?.0.as_str();
    let bounds = saw_cut_box(&app.session, setup)?;
    planes(app, f)
        .into_iter()
        .filter_map(|plane| handle(app, setup, bounds, proj, &plane).map(|h| (plane, h.distance_sq(p))))
        .filter(|(_, d)| *d <= GRAB_RADIUS * GRAB_RADIUS)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(plane, _)| plane)
}

/// Whether a press at `p` would grab a plane: the view then neither orbits nor selects.
pub(crate) fn owns_pointer(app: &SolveApp, proj: &Proj, p: Pos2) -> bool {
    grabbed(app, proj, p).is_some()
}

/// Start dragging the plane whose handle is under the press at `p`; whether there was one.
pub(crate) fn start_drag(app: &mut SolveApp, proj: &Proj, p: Pos2) -> bool {
    let Some(plane) = grabbed(app, proj, p) else { return false };
    if let Some(f) = fields_mut(app) {
        f.drag = Some(CutDrag { cut: plane.cut, from: plane.at, press: [p.x, p.y] });
    }
    true
}

/// The value a plane takes when the pointer has moved `moved` (screen points) since the press,
/// where one mm along its axis moves the handle `per_mm` on the screen: the share of the move
/// along that direction. `None` when the axis points at the viewer.
pub(crate) fn dragged_at(from: f64, moved: [f32; 2], per_mm: [f32; 2]) -> Option<f64> {
    let len2 = f64::from(per_mm[0]) * f64::from(per_mm[0]) + f64::from(per_mm[1]) * f64::from(per_mm[1]);
    if len2 < 1e-6 {
        return None;
    }
    let along = f64::from(moved[0]) * f64::from(per_mm[0]) + f64::from(moved[1]) * f64::from(per_mm[1]);
    Some(from + along / len2)
}

/// Follow a drag that started on a plane until the button is let go, then draw the planes.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj) {
    let Some(f) = fields(app) else { return };
    let Some(setup) = f.setups.get(f.from_setup).map(|(id, _)| id.clone()) else { return };
    let Some(bounds) = saw_cut_box(&app.session, &setup) else { return };
    let drag = f.drag;

    if let Some(d) = drag {
        let down = ui.input(|i| i.pointer.primary_down());
        let at = ui.input(|i| i.pointer.interact_pos()).filter(|p| p.is_finite());
        let plane = planes(app, f).into_iter().find(|p| p.cut == d.cut);
        if let (true, Some(p), Some(plane)) = (down, at, plane) {
            let here = Plane { at: d.from, ..plane };
            let mut ahead = here;
            ahead.at += 1.0;
            let h0 = handle(app, &setup, bounds, proj, &here);
            let h1 = handle(app, &setup, bounds, proj, &ahead);
            if let (Some(h0), Some(h1)) = (h0, h1)
                && let Some(value) = dragged_at(d.from, [p.x - d.press[0], p.y - d.press[1]], [h1.x - h0.x, h1.y - h0.y])
            {
                move_plane(app, &setup, d.cut, value);
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if !down && let Some(f) = fields_mut(app) {
            f.drag = None;
        }
    }

    let Some(f) = fields(app) else { return };
    let tk = Tokens::get();
    let hover = ui.input(|i| i.pointer.hover_pos());
    let hot = hover.and_then(|p| grabbed(app, proj, p));
    for plane in planes(app, f) {
        let corners: Vec<Pos2> = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
            .iter()
            .filter_map(|(u, v)| screen(app, &setup, proj, on_plane(&plane, bounds, *u, *v)))
            .collect();
        if corners.len() != 4 {
            continue;
        }
        let lit = hot == Some(plane) || drag.is_some_and(|d| d.cut == plane.cut);
        let typed = plane.cut.is_none();
        let fill = tk.warning.gamma_multiply(if typed { 0.08 } else { 0.14 });
        let stroke = Stroke::new(if lit { 2.0 } else { 1.25 }, tk.warning);
        painter.add(Shape::convex_polygon(corners.clone(), fill, Stroke::NONE));
        painter.add(Shape::closed_line(corners, stroke));
        // The arrow points into the offcut, the side thrown away.
        let mut off = on_plane(&plane, bounds, 0.5, 0.5);
        let size = (bounds.1[plane.axis] - bounds.0[plane.axis]).abs().max(1.0) * 0.2;
        off[plane.axis] += if plane.plus { -size } else { size };
        if let (Some(h), Some(tip)) = (handle(app, &setup, bounds, proj, &plane), screen(app, &setup, proj, off)) {
            painter.arrow(h, tip - h, Stroke::new(1.5, tk.form_error));
            painter.text(tip, egui::Align2::CENTER_BOTTOM, tr!("ui.cam.saw_cut_offcut"), egui::FontId::proportional(tk.font_small), tk.form_error);
            painter.circle_filled(h, if lit { 5.5 } else { 4.5 }, tk.warning);
            let name = match plane.cut {
                Some(i) => format!("cam-saw-cut-{i}"),
                None => "cam-saw-cut-new".to_string(),
            };
            crate::scenario::publish_handle(&name, h);
        }
    }
    if hot.is_some() && drag.is_none() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
}

/// Puts cut `cut` (`None`: the typed one) at `at` mm, and its value in the form.
fn move_plane(app: &mut SolveApp, setup: &str, cut: Option<usize>, at: f64) {
    let shown = crate::length_input::shown(&app.session.doc, at);
    match cut {
        None => {
            if let Some(f) = fields_mut(app) {
                f.cut_at = shown;
            }
        }
        Some(i) => {
            let Some(mut row) = fields_mut(app).and_then(|f| f.cuts.get_mut(i)).map(std::mem::take) else { return };
            place_cut(app, setup, &mut row, at);
            if let Some(c) = fields_mut(app).and_then(|f| f.cuts.get_mut(i)) {
                *c = row;
            }
        }
    }
}

#[cfg(test)]
#[path = "manufacture_saw_cut_view_tests.rs"]
mod tests;
