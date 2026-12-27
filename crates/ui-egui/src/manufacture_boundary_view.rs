//! The open 3D toolpath form's limit in the view: the box, circle, chain or sketch it may cut in, at
//! the top and the bottom of what was picked, with a handle to drag it out or in. A box has a handle
//! on each side, which moves that side alone. A drag puts the offset in the form's box as if typed,
//! and a value typed there moves the limit. The engine says where the limit stands, the same as the
//! toolpath is cut to, so nothing here measures the model.

use std::cell::Cell;

use cad_geom::det::DetMath;
use egui::{Pos2, Stroke, Vec2};
use solidcraft_engine::cmd::manufacture_plane::plane_to_design;
use solidcraft_engine::doc::expr::Kind;
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::manufacture_boundary_form::{BOX, Drawn, SIDES, made};
use crate::manufacture_height_view::{halo_text, settle};
use crate::manufacture_operation_form::OperationForm;
use crate::manufacture_saw_cut_view::dragged_at;
use crate::manufacture_window::Form;
use crate::viewport::Proj;

/// How near the handle (screen points) a press grabs it.
const GRAB_RADIUS: f32 = 9.0;
/// How far (screen points) a handle stands out from the limit.
const STEM: f32 = 22.0;
/// How far (screen points) the pointer goes from the press before the limit moves with it.
const START_POINTS: f32 = 3.0;
/// A handle whose way out is shorter than this on the screen (points per mm) can't be dragged.
const FACE_ON: f32 = 0.05;
/// The least a box is wide or a circle's radius is, mm: a drag stops there.
const LEAST: f64 = 1e-3;
/// How many straight pieces a circle is drawn with.
const ROUND: usize = 96;

/// The way out of each side of a box, in the order of its offsets.
const OUT: [[f64; 2]; 4] = [[-1.0, 0.0], [1.0, 0.0], [0.0, -1.0], [0.0, 1.0]];

/// What there is to draw: the loops, their heights, and a handle for each offset.
#[derive(Clone, Debug, Default, PartialEq)]
struct Shape {
    loops: Vec<Vec<[f64; 2]>>,
    z: [f64; 2],
    grips: Vec<Grip>,
}

/// A handle: the point of the limit it stands on, the way out there, and the least its offset can be.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Grip {
    at: [f64; 2],
    out: [f64; 2],
    least: f64,
}

/// A drag in progress: the handle, its offset at the press (mm), where the press was, what a mm out
/// is on the screen there, and whether the pointer went on from it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drag {
    grip: usize,
    from: f64,
    press: Pos2,
    per_mm: Vec2,
    least: f64,
    moved: bool,
}

thread_local! {
    static DRAG: Cell<Option<Drag>> = const { Cell::new(None) };
}

/// Whether a limit is being dragged now: a live toolpath waits for its end.
pub(crate) fn dragging() -> bool {
    DRAG.with(Cell::get).is_some()
}

/// `drawn` with `offsets` (all four for a box, else the first), as the view shows it. No loops when
/// nothing is left inside.
fn shape(drawn: &Drawn, offsets: [f64; 4]) -> Shape {
    match drawn {
        Drawn::Box { lo, hi, z } => {
            let (x0, x1) = (lo[0] - offsets[0], hi[0] + offsets[1]);
            let (y0, y1) = (lo[1] - offsets[2], hi[1] + offsets[3]);
            if !(x1 > x0 && y1 > y0) {
                return Shape { z: *z, ..Shape::default() };
            }
            let (x, y) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
            let at = [[x0, y], [x1, y], [x, y0], [x, y1]];
            let grips = (0..4)
                .map(|side| {
                    let across = side / 2;
                    let least = lo[across] - hi[across] - offsets[side ^ 1] + LEAST;
                    Grip { at: at[side], out: OUT[side], least }
                })
                .collect();
            Shape { loops: vec![vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]], z: *z, grips }
        }
        Drawn::Circle { center: [x, y], radius, z } => {
            let r = radius + offsets[0];
            if !(r > 0.0) {
                return Shape { z: *z, ..Shape::default() };
            }
            let turn = std::f64::consts::TAU / ROUND as f64;
            let ring = (0..ROUND).map(|i| (i as f64 * turn).det_sin_cos()).map(|(s, c)| [x + r * c, y + r * s]).collect();
            Shape { loops: vec![ring], z: *z, grips: vec![Grip { at: [x + r, *y], out: [1.0, 0.0], least: LEAST - radius }] }
        }
        Drawn::Loops { loops, z } => {
            let grip = loops.iter().max_by(|a, b| area(a).abs().total_cmp(&area(b).abs())).and_then(|outside| middle(outside));
            Shape { loops: loops.clone(), z: *z, grips: grip.into_iter().collect() }
        }
    }
}

/// The area inside a loop, above zero when it runs counterclockwise.
fn area(points: &[[f64; 2]]) -> f64 {
    points.iter().zip(points.iter().cycle().skip(1)).map(|(a, b)| a[0] * b[1] - a[1] * b[0]).sum::<f64>() / 2.0
}

/// A handle halfway along the longest straight piece of the outside loop.
fn middle(points: &[[f64; 2]]) -> Option<Grip> {
    let long = |a: &[f64; 2], b: &[f64; 2]| (b[0] - a[0]).det_hypot(b[1] - a[1]);
    let pieces = points.iter().zip(points.iter().cycle().skip(1));
    let (a, b) = pieces.max_by(|p, q| long(p.0, p.1).total_cmp(&long(q.0, q.1)))?;
    let length = long(a, b);
    if !(length > 0.0) {
        return None;
    }
    let way = if area(points) < 0.0 { -1.0 } else { 1.0 };
    let out = [way * (b[1] - a[1]) / length, way * (a[0] - b[0]) / length];
    Some(Grip { at: [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0], out, least: f64::NEG_INFINITY })
}

fn form(app: &SolveApp) -> Option<&OperationForm> {
    match app.manufacture.as_ref()?.form.as_ref()? {
        Form::Operation(f) if made(f) => Some(f),
        _ => None,
    }
}

fn offsets(app: &SolveApp, f: &OperationForm) -> Option<[f64; 4]> {
    let mm = |text: &str| f.eval(&app.session.doc, text, Kind::Length).ok().filter(|v| v.is_finite());
    if f.boundary != BOX {
        return mm(&f.limit.offset).map(|v| [v; 4]);
    }
    let mut out = [0.0; 4];
    for (o, text) in out.iter_mut().zip(&f.limit.sides) {
        *o = mm(text)?;
    }
    Some(out)
}

fn screen(app: &SolveApp, f: &OperationForm, proj: &Proj, [x, y]: [f64; 2], z: f64) -> Option<Pos2> {
    plane_to_design(&app.session, &f.setup, f.plane(), [x, y, z]).and_then(|d| proj.to_screen(d))
}

/// Where a handle stands, the foot of its stem, and how far on the screen one mm out goes.
fn stands(app: &SolveApp, f: &OperationForm, proj: &Proj, grip: &Grip, z: f64) -> Option<(Pos2, Pos2, Vec2)> {
    let foot = screen(app, f, proj, grip.at, z)?;
    let per_mm = screen(app, f, proj, [grip.at[0] + grip.out[0], grip.at[1] + grip.out[1]], z)? - foot;
    let way = if per_mm.length() > FACE_ON { per_mm.normalized() } else { Vec2::ZERO };
    Some((foot + way * STEM, foot, per_mm))
}

/// The handle under `p`, nearest first, as a drag from there.
fn grabbed(app: &SolveApp, proj: &Proj, p: Pos2) -> Option<Drag> {
    let f = form(app)?;
    let drawn = f.limit.drawn.as_ref()?.as_ref().ok()?;
    let offsets = offsets(app, f)?;
    let shape = shape(drawn, offsets);
    let near = shape.grips.iter().enumerate().filter_map(|(i, g)| {
        let (at, _, per_mm) = stands(app, f, proj, g, shape.z[1])?;
        Some((i, g, at.distance(p), per_mm))
    });
    near.filter(|(_, _, far, per_mm)| *far <= GRAB_RADIUS && per_mm.length() > FACE_ON)
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(grip, g, _, per_mm)| Drag { grip, from: offsets[grip], press: p, per_mm, least: g.least, moved: false })
}

/// Whether a press at `p` would grab a handle: the view then neither orbits nor selects.
pub(crate) fn owns_pointer(app: &SolveApp, proj: &Proj, p: Pos2) -> bool {
    grabbed(app, proj, p).is_some()
}

/// Start dragging the handle under the press at `p`; whether there was one.
pub(crate) fn start_drag(app: &SolveApp, proj: &Proj, p: Pos2) -> bool {
    let grabbed = grabbed(app, proj, p);
    if grabbed.is_some() {
        DRAG.with(|d| d.set(grabbed));
    }
    grabbed.is_some()
}

/// Moves the limit with the pointer until the button is let go.
fn follow(app: &mut SolveApp, ui: &egui::Ui) {
    let Some(d) = DRAG.with(Cell::get) else { return };
    let (down, at) = ui.input(|i| (i.pointer.primary_down(), i.pointer.interact_pos()));
    let (true, true) = (down, form(app).is_some()) else {
        return DRAG.with(|d| d.set(None));
    };
    let Some(p) = at.filter(|p| p.is_finite()) else { return };
    let gone = p - d.press;
    let moved = d.moved || gone.length() > START_POINTS;
    let raw = dragged_at(d.from, [gone.x, gone.y], [d.per_mm.x, d.per_mm.y]).filter(|_| moved);
    if let Some(raw) = raw {
        let inch = crate::length_input::unit(&app.session.doc) == "in";
        let (value, _) = settle(raw, f64::from(d.per_mm.length()), &[], inch);
        let shown = crate::length_input::shown(&app.session.doc, value.max(d.least));
        DRAG.with(|c| c.set(Some(Drag { moved, ..d })));
        if let Some(Form::Operation(f)) = app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
            f.filled.limit_offset = None;
            if f.boundary == BOX {
                f.limit.set_side(d.grip, shown);
            } else {
                f.limit.offset = shown;
            }
        }
    }
    crate::manufacture_toolpath_view::hide_while_picking(ui.ctx());
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
}

/// Follow a drag, then draw the limit.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj) {
    follow(app, ui);
    let Some(f) = form(app) else { return };
    let tk = Tokens::get();
    let line = |a: [f64; 2], za: f64, b: [f64; 2], zb: f64, stroke: Stroke| {
        if let (Some(a), Some(b)) = (screen(app, f, proj, a, za), screen(app, f, proj, b, zb)) {
            painter.line_segment([a, b], stroke);
        }
    };
    let drawn = match &f.limit.drawn {
        Some(Ok(drawn)) => drawn,
        // Where an open chain or sketch doesn't close, on its two ends.
        Some(Err(no)) => {
            for end in no.gap.iter().flatten() {
                if let Some(at) = screen(app, f, proj, [end[0], end[1]], end[2]) {
                    painter.circle_stroke(at, 6.0, Stroke::new(2.0, tk.error));
                }
            }
            return;
        }
        None => return,
    };
    let Some(offsets) = offsets(app, f) else { return };
    let shape = shape(drawn, offsets);
    let drag = DRAG.with(Cell::get);
    let over = ui.input(|i| i.pointer.hover_pos()).filter(|_| drag.is_none()).and_then(|p| grabbed(app, proj, p));
    if over.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
    let hot = drag.or(over).map(|d| d.grip).or(f.limit.pointed);
    let (orange, thin) = (tk.joint_manipulator, Stroke::new(1.0, tk.joint_manipulator.gamma_multiply(0.6)));
    let [low, high] = shape.z;
    for points in &shape.loops {
        for (a, b) in points.iter().zip(points.iter().cycle().skip(1)) {
            line(*a, low, *b, low, thin);
            line(*a, high, *b, high, Stroke::new(2.0, orange));
        }
    }
    if let (Drawn::Box { .. }, Some([p, q, r, s])) = (drawn, shape.loops.first().map(Vec::as_slice)) {
        for corner in [p, q, r, s] {
            line(*corner, low, *corner, high, thin);
        }
        if let Some((a, b)) = hot.and_then(|side| [(s, p), (q, r), (p, q), (r, s)].get(side).copied()) {
            line(*a, high, *b, high, Stroke::new(4.0, tk.cam_stock));
        }
    }
    for (i, grip) in shape.grips.iter().enumerate() {
        let Some((at, foot, _)) = stands(app, f, proj, grip, high) else { continue };
        let lit = hot == Some(i);
        let ink = if lit { tk.cam_stock } else { tk.text };
        painter.line_segment([foot, at], Stroke::new(2.0, ink));
        painter.circle_filled(at, if lit { 6.0 } else { 5.0 }, ink);
        crate::scenario::publish_handle(["cam-limit-x-min", "cam-limit-x-max", "cam-limit-y-min", "cam-limit-y-max"][i.min(3)], at);
        if lit {
            let label =
                if f.boundary == BOX { format!("{} {}", SIDES[i.min(3)], f.limit.sides[i.min(3)].trim()) } else { f.limit.offset.trim().to_string() };
            halo_text(painter, at + egui::vec2(10.0, 0.0), egui::Align2::LEFT_CENTER, label, tk.text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_s_side_moves_alone_and_never_past_the_one_across_from_it() {
        let drawn = Drawn::Box { lo: [0.0, 0.0], hi: [40.0, 30.0], z: [0.0, 20.0] };
        let offsets = [1.0, 2.0, 3.0, 4.0];
        let now = shape(&drawn, offsets);
        assert_eq!(now.loops, [[[-1.0, -3.0], [42.0, -3.0], [42.0, 34.0], [-1.0, 34.0]]]);
        for side in 0..4 {
            let mut least = offsets;
            least[side] = now.grips[side].least;
            assert_eq!(shape(&drawn, least).loops.len(), 1, "{side}");
            least[side] -= 2.0 * LEAST;
            assert!(shape(&drawn, least).loops.is_empty(), "{side}");
        }
    }

    #[test]
    fn a_loop_s_handle_points_out_whichever_way_the_loop_runs() {
        let round = vec![[0.0, 0.0], [40.0, 0.0], [40.0, 10.0], [0.0, 10.0]];
        let island = vec![[5.0, 4.0], [6.0, 4.0], [6.0, 5.0]];
        let back: Vec<_> = round.iter().rev().copied().collect();
        for outside in [round, back] {
            let now = shape(&Drawn::Loops { loops: vec![island.clone(), outside], z: [0.0, 1.0] }, [0.0; 4]);
            let [grip] = now.grips[..] else { panic!("{now:?}") };
            assert_eq!(grip.at[0], 20.0);
            assert_eq!(grip.out, if grip.at[1] == 0.0 { [0.0, -1.0] } else { [0.0, 1.0] });
        }
    }

    #[test]
    fn a_circle_drags_in_to_a_point_and_no_further() {
        let drawn = Drawn::Circle { center: [10.0, 10.0], radius: 8.0, z: [0.0, 1.0] };
        let now = shape(&drawn, [2.0; 4]);
        assert_eq!(now.grips[0].at, [20.0, 10.0]);
        assert_eq!(shape(&drawn, [now.grips[0].least; 4]).loops.len(), 1);
        assert!(shape(&drawn, [-8.0; 4]).loops.is_empty());
    }
}
