//! The setup form's fixtures that stand on the table (a second and third vise beside the one
//! holding the stock) in the view: each has a handle at its place, with its name. A drag on the
//! handle slides the fixture across the table (its WCS X and Y; its height stays), and the form's
//! X and Y follow; a value typed in the form moves the handle. The engine places the WCS in the
//! design (`wcs_to_design`, `wcs_ray_on_plane`), so nothing here measures the model. Shown while a
//! saved setup is edited, like the fixtures themselves.

use egui::{Pos2, Stroke};
use solidcraft_engine::cmd::manufacture_toolpath::{wcs_ray_on_plane, wcs_to_design};
use solidcraft_engine::doc::expr::Kind;
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::manufacture_window::Form;
use crate::manufacture_workholding::{WorkholdingFields, seated};
use crate::viewport::Proj;

/// How near the handle (screen points) a press grabs it.
const GRAB_RADIUS: f32 = 10.0;

/// The saved setup being edited, and its fixture fields.
fn form(app: &SolveApp) -> Option<(&str, &WorkholdingFields)> {
    match app.manufacture.as_ref()?.form.as_ref()? {
        Form::Setup(f) => Some((f.editing.as_deref()?, &f.workholding)),
        _ => None,
    }
}

fn fields_mut(app: &mut SolveApp) -> Option<&mut WorkholdingFields> {
    match app.manufacture.as_mut()?.form.as_mut()? {
        Form::Setup(f) => Some(&mut f.workholding),
        _ => None,
    }
}

/// One fixture standing on the table: its place in `uses`, its name and where it stands (WCS, mm).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Standing {
    pub index: usize,
    pub name: String,
    pub at: [f64; 3],
}

/// The fixtures the form has standing on the table whose place reads now. One still waiting for
/// its place beside another has none yet.
pub(crate) fn standing(app: &SolveApp, f: &WorkholdingFields) -> Vec<Standing> {
    let doc = &app.session.doc;
    let mm = |v: &str| crate::length_input::eval(doc, v, Kind::Length).ok().filter(|x| x.is_finite());
    f.uses
        .iter()
        .enumerate()
        .filter(|(_, u)| u.table && seated(&u.def) && u.place_beside.is_none())
        .filter_map(|(index, u)| {
            let at = [mm(&u.table_x)?, mm(&u.table_y)?, mm(&u.table_z)?];
            Some(Standing { index, name: u.use_id().to_string(), at })
        })
        .collect()
}

fn screen(app: &SolveApp, setup: &str, proj: &Proj, p: [f64; 3]) -> Option<Pos2> {
    wcs_to_design(&app.session, setup, p).and_then(|d| proj.to_screen(d))
}

/// The fixture whose handle is under `p`, nearest first.
fn grabbed(app: &SolveApp, proj: &Proj, p: Pos2) -> Option<Standing> {
    let (setup, f) = form(app)?;
    standing(app, f)
        .into_iter()
        .filter_map(|s| screen(app, setup, proj, s.at).map(|h| (s, h.distance_sq(p))))
        .filter(|(_, d)| *d <= GRAB_RADIUS * GRAB_RADIUS)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(s, _)| s)
}

/// Whether a press at `p` would grab a fixture's handle: the view then neither orbits nor selects.
pub(crate) fn owns_pointer(app: &SolveApp, proj: &Proj, p: Pos2) -> bool {
    grabbed(app, proj, p).is_some()
}

/// Where the pointer at `p` meets the table plane at height `z`, in WCS X and Y.
fn on_table(app: &SolveApp, setup: &str, proj: &Proj, p: Pos2, z: f64) -> Option<[f64; 2]> {
    let (origin, direction) = proj.ray(p);
    wcs_ray_on_plane(&app.session, setup, origin, direction, z)
}

/// Start dragging the fixture whose handle is under the press at `p`; whether there was one.
pub(crate) fn start_drag(app: &mut SolveApp, proj: &Proj, p: Pos2) -> bool {
    let Some(s) = grabbed(app, proj, p) else { return false };
    let Some((setup, _)) = form(app) else { return false };
    let Some(q) = on_table(app, setup, proj, p, s.at[2]) else { return false };
    if let Some(f) = fields_mut(app) {
        f.table_drag = Some((s.index, [q[0] - s.at[0], q[1] - s.at[1]]));
    }
    true
}

/// The place a fixture moves to when the pointer, grabbing it `grab` from its place, is at `q`.
pub(crate) fn dragged_place(q: [f64; 2], grab: [f64; 2]) -> [f64; 2] {
    [q[0] - grab[0], q[1] - grab[1]]
}

/// Follow a drag that started on a handle until the button is let go, then draw the handles.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj) {
    let Some((setup, f)) = form(app) else { return };
    let setup = setup.to_string();
    let drag = f.table_drag;

    if let Some((index, grab)) = drag {
        let down = ui.input(|i| i.pointer.primary_down());
        let at = ui.input(|i| i.pointer.interact_pos()).filter(|p| p.is_finite());
        let z = form(app).and_then(|(_, f)| standing(app, f).into_iter().find(|s| s.index == index)).map(|s| s.at[2]);
        if let (true, Some(p), Some(z)) = (down, at, z)
            && let Some(q) = on_table(app, &setup, proj, p, z)
        {
            let place = dragged_place(q, grab);
            let doc = &app.session.doc;
            let (x, y) = (crate::length_input::shown(doc, place[0]), crate::length_input::shown(doc, place[1]));
            if let Some(u) = fields_mut(app).and_then(|f| f.uses.get_mut(index)) {
                u.table_x = x;
                u.table_y = y;
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if !down && let Some(f) = fields_mut(app) {
            f.table_drag = None;
        }
    }

    let Some((_, f)) = form(app) else { return };
    let tk = Tokens::get();
    let hover = ui.input(|i| i.pointer.hover_pos());
    let hot = hover.and_then(|p| grabbed(app, proj, p)).map(|s| s.index);
    for s in standing(app, f) {
        let Some(h) = screen(app, &setup, proj, s.at) else { continue };
        let lit = hot == Some(s.index) || drag.is_some_and(|(i, _)| i == s.index);
        let r = if lit { 6.5 } else { 5.5 };
        painter.rect_filled(egui::Rect::from_center_size(h, egui::vec2(2.0 * r, 2.0 * r)), 1.5, tk.accent);
        painter.rect_stroke(
            egui::Rect::from_center_size(h, egui::vec2(2.0 * r, 2.0 * r)),
            1.5,
            Stroke::new(if lit { 2.0 } else { 1.0 }, tk.text),
            egui::StrokeKind::Outside,
        );
        painter.text(h + egui::vec2(r + 4.0, 0.0), egui::Align2::LEFT_CENTER, &s.name, egui::FontId::proportional(tk.font_small), tk.text);
        crate::scenario::publish_handle(&format!("cam-table-place-{}", s.index), h);
    }
    if hot.is_some() && drag.is_none() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
}

#[cfg(test)]
#[path = "manufacture_table_view_tests.rs"]
mod tests;
