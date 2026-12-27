//! The open operation form's heights in the view (George, 2026-12-06: heights are draggable planes
//! and typed values). While a form with passes is open, its top, bottom, clearance and retract are
//! drawn as see-through planes across the stock, in the setup's WCS or the form's work plane, each
//! with a handle. A drag on a handle slides that plane along the tool axis and puts the new value
//! in the form's box, as if typed (so a refill from picks leaves it); a value typed in the box
//! moves the plane. The engine places the WCS and the work plane in the design
//! (`plane_to_design`), gives the stock's box (`saw_cut_box`) and the part's floors and tops
//! (`facing_heights`), so nothing here measures the model.
//!
//! A dragged value is a clean number: it snaps to a floor or top of the part, the stock's top or
//! bottom or the zero when the handle passes near one, and otherwise rounds to a step that the
//! zoom makes a few points long. The view names what it sits on; Alt or Ctrl held drags past it.
//! Let go on a level the height's list has (the stock's top, say), it is measured from that.

use std::cell::{Cell, RefCell};

use cad_geom::det::DetMath;
use egui::{Pos2, Shape, Stroke};
use solidcraft_engine::cmd::manufacture_plane::{facing_heights, plane_to_design};
use solidcraft_engine::cmd::manufacture_saw_cut::saw_cut_box;
use solidcraft_engine::doc::expr::Kind;
use solidcraft_engine::doc::manufacture::model::HeightFrom;
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::manufacture_height_from::{let_go_on, level_name};
use crate::manufacture_operation_form::OperationForm;
use crate::manufacture_saw_cut_view::dragged_at;
use crate::manufacture_window::Form;
use crate::viewport::Proj;

/// How near the handle (screen points) a press grabs it.
const GRAB_RADIUS: f32 = 9.0;

/// How far past the stock (a share of its size) a plane is drawn.
const MARGIN: f64 = 0.1;

/// How near (screen points) a dragged handle comes to a face's height before it snaps there.
const SNAP_POINTS: f64 = 6.0;

/// The shortest step (screen points) a dragged value rounds to: finer than this, a drag would
/// type digits the hand can't place.
const STEP_POINTS: f64 = 3.0;

/// The steps a dragged value rounds to, finest first: in inches for an inch design, in mm for a
/// metric one.
const INCH_STEPS: [f64; 8] = [0.0005, 0.001, 0.005, 0.01, 0.05, 0.1, 0.5, 1.0];
const MM_STEPS: [f64; 7] = [0.01, 0.05, 0.1, 0.5, 1.0, 5.0, 10.0];

/// Two snaps this close (mm) are one.
const SAME_LEVEL: f64 = 1e-3;

/// Below this (screen points per mm along the tool axis) the planes face the view and a handle
/// can't be dragged: the view says to turn it.
const FACE_ON: f64 = 0.05;

/// One of the form's heights.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Height {
    Clearance,
    Retract,
    Top,
    Bottom,
}

/// Every height, in the order they are drawn (the cut's own last, on top).
pub(crate) const HEIGHTS: [Height; 4] = [Height::Clearance, Height::Retract, Height::Top, Height::Bottom];

impl Height {
    pub(crate) fn text(self, f: &OperationForm) -> &str {
        match self {
            Height::Clearance => &f.clearance,
            Height::Retract => &f.retract,
            Height::Top => &f.top,
            Height::Bottom => f.bottom_text(),
        }
    }

    pub(crate) fn text_mut(self, f: &mut OperationForm) -> &mut String {
        match self {
            Height::Clearance => &mut f.clearance,
            Height::Retract => &mut f.retract,
            Height::Top => &mut f.top,
            Height::Bottom => &mut f.bottom,
        }
    }

    /// What the form last filled its box with.
    pub(crate) fn filled_mut(self, f: &mut OperationForm) -> &mut Option<String> {
        match self {
            Height::Clearance => &mut f.filled.clearance,
            Height::Retract => &mut f.filled.retract,
            Height::Top => &mut f.filled.top,
            Height::Bottom => &mut f.filled.bottom,
        }
    }

    /// Whether its box still holds what the form filled in.
    pub(crate) fn is_filled(self, f: &OperationForm) -> bool {
        match self {
            Height::Clearance => f.filled.clearance.as_ref() == Some(&f.clearance),
            Height::Retract => f.filled.retract.as_ref() == Some(&f.retract),
            Height::Top => f.filled.top.as_ref() == Some(&f.top),
            Height::Bottom => f.filled.bottom.as_ref() == Some(&f.bottom),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Height::Clearance => tr!("ui.cam_op_clearance"),
            Height::Retract => tr!("ui.cam_op_retract"),
            Height::Top => tr!("ui.cam_op_top"),
            Height::Bottom => tr!("ui.cam_op_bottom"),
        }
    }

    /// The top and bottom bound the cut and are drawn stronger than the moves above it.
    fn of_the_cut(self) -> bool {
        matches!(self, Height::Top | Height::Bottom)
    }

    fn handle_name(self) -> &'static str {
        match self {
            Height::Clearance => "cam-height-clearance",
            Height::Retract => "cam-height-retract",
            Height::Top => "cam-height-top",
            Height::Bottom => "cam-height-bottom",
        }
    }
}

/// How far (screen points) the pointer goes from the press before the height moves with it: a plain
/// click on a handle changes nothing.
const START_POINTS: f32 = 3.0;

/// A height a drag snaps to.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Snap {
    /// mm along the tool axis.
    z: f64,
    /// What it is, as the view names it.
    name: &'static str,
    /// What a height let go here is measured from; `None` for one that stays a plain number.
    from: Option<HeightFrom>,
}

/// A drag in progress: the height, its value at the press (mm), where the press was, whether the
/// pointer went on from there, and which of [`SNAPS`] the value now sits on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drag {
    height: Height,
    from: f64,
    press: [f32; 2],
    moved: bool,
    on: Option<usize>,
}

thread_local! {
    static DRAG: Cell<Option<Drag>> = const { Cell::new(None) };
    /// The heights a drag snaps to, read once as it starts.
    static SNAPS: RefCell<Vec<Snap>> = const { RefCell::new(Vec::new()) };
    /// A drag was let go since the last ask: the moment a live toolpath is made again.
    static SETTLED: Cell<bool> = const { Cell::new(false) };
}

/// What the height dragged by `d` sits on now.
fn snapped_on(d: Drag) -> Option<Snap> {
    SNAPS.with(|s| s.borrow().get(d.on?).cloned())
}

/// Whether a height is being dragged now: a live toolpath waits for the drag to end rather than
/// remaking itself at every step, and the view draws no selection box.
pub(crate) fn dragging() -> bool {
    DRAG.with(Cell::get).is_some()
}

/// Whether a drag ended since the last call (each end is told once): the toolpath is made again
/// from the height let go.
#[cfg_attr(not(test), expect(dead_code, reason = "the window calls it once live toolpaths land (Generate thread)"))]
pub(crate) fn drag_settled() -> bool {
    SETTLED.with(|s| s.replace(false))
}

/// Where a dragged value lands: on a snap height within [`SNAP_POINTS`] of it, else rounded to the
/// finest step of the design's unit that is at least [`STEP_POINTS`] long on the screen. `per_mm`
/// is screen points per mm along the tool axis. Which of `snaps` it landed on comes with it.
pub(crate) fn settle(raw: f64, per_mm: f64, snaps: &[Snap], inch: bool) -> (f64, Option<usize>) {
    if !(per_mm.is_finite() && per_mm > 0.0) {
        return (raw, None);
    }
    let off = |s: &Snap| (s.z - raw).abs();
    let near = snaps.iter().enumerate().filter(|(_, s)| s.z.is_finite()).min_by(|a, b| off(a.1).total_cmp(&off(b.1)));
    if let Some((i, s)) = near.filter(|(_, s)| off(s) * per_mm <= SNAP_POINTS) {
        return (s.z, Some(i));
    }
    let (steps, mm): (&[f64], f64) = if inch { (&INCH_STEPS, 25.4) } else { (&MM_STEPS, 1.0) };
    let step = steps.iter().map(|s| s * mm).find(|s| s * per_mm >= STEP_POINTS).unwrap_or(steps[steps.len() - 1] * mm);
    let rounded = (raw / step).round() * step;
    // Round off what dividing by a step that is not a whole number of mm leaves behind.
    ((rounded / mm * 1e6).round() / 1e6 * mm, None)
}

/// The heights a drag of `f`'s planes snaps to: the levels its lists have, the stock's top and
/// bottom (in the WCS) while those are read, the zero, and the part's floors and tops. Of two at one
/// height the first stands.
fn snap_heights(app: &SolveApp, f: &OperationForm) -> Vec<Snap> {
    let mut out: Vec<Snap> = Vec::new();
    let mut add = |z: f64, name: &'static str, from: Option<HeightFrom>| {
        if z.is_finite() && !out.iter().any(|s| (s.z - z).abs() < SAME_LEVEL) {
            out.push(Snap { z, name, from });
        }
    };
    if let Some(levels) = f.clear.levels() {
        for from in [HeightFrom::StockTop, HeightFrom::ModelTop, HeightFrom::StockBottom, HeightFrom::ModelBottom, HeightFrom::FixtureTop] {
            if let Some(z) = levels.of(&from) {
                add(z, level_name(&from), Some(from));
            }
        }
    } else if f.plane().is_none()
        && let Some((min, max)) = saw_cut_box(&app.session, &f.setup)
    {
        add(max[2], level_name(&HeightFrom::StockTop), None);
        add(min[2], level_name(&HeightFrom::StockBottom), None);
    }
    add(0.0, tr!("ui.cam_height_snap_zero"), None);
    if let Ok(st) = app.session.world_state() {
        for z in facing_heights(&st, &app.session, &f.setup, f.plane()) {
            add(z, tr!("ui.cam_height_snap_face"), None);
        }
    }
    out
}

/// The open operation form, when it has heights to draw: a strategy with passes, in the WCS or a
/// picked work plane.
fn form(app: &SolveApp) -> Option<&OperationForm> {
    match app.manufacture.as_ref()?.form.as_ref()? {
        Form::Operation(f) if shows_heights(f) => Some(f),
        _ => None,
    }
}

fn form_mut(app: &mut SolveApp) -> Option<&mut OperationForm> {
    match app.manufacture.as_mut()?.form.as_mut()? {
        Form::Operation(f) if shows_heights(f) => Some(f),
        _ => None,
    }
}

fn shows_heights(f: &OperationForm) -> bool {
    f.kept_kind.is_none() && f.strategy.has_passes() && (f.orientation == 0 || f.work_plane.is_some())
}

/// The heights the form shows now, with their values (mm along the tool axis); a box that doesn't
/// read is left out.
pub(crate) fn heights(app: &SolveApp, f: &OperationForm) -> Vec<(Height, f64)> {
    HEIGHTS.iter().filter_map(|h| f.eval(&app.session.doc, h.text(f), Kind::Length).ok().filter(|v| v.is_finite()).map(|v| (*h, v))).collect()
}

/// The plane's extent across the tool axis: the stock's box in the WCS; in a work plane, a square
/// round the plane's origin as wide as the box's diagonal.
fn extent(app: &SolveApp, f: &OperationForm) -> Option<([f64; 2], [f64; 2])> {
    let (min, max) = saw_cut_box(&app.session, &f.setup)?;
    let pad = |i: usize| (max[i] - min[i]).abs() * MARGIN;
    if f.plane().is_none() {
        return Some(([min[0] - pad(0), min[1] - pad(1)], [max[0] + pad(0), max[1] + pad(1)]));
    }
    let d = (0..3).map(|i| (max[i] - min[i]).det_powi(2)).sum::<f64>().sqrt() * 0.5 * (1.0 + MARGIN);
    Some(([-d, -d], [d, d]))
}

/// A point of a height's plane: `u` and `v` from 0 to 1 across the extent, at `z`.
fn on_plane((lo, hi): ([f64; 2], [f64; 2]), z: f64, u: f64, v: f64) -> [f64; 3] {
    [lo[0] + (hi[0] - lo[0]) * u, lo[1] + (hi[1] - lo[1]) * v, z]
}

fn screen(app: &SolveApp, f: &OperationForm, proj: &Proj, p: [f64; 3]) -> Option<Pos2> {
    plane_to_design(&app.session, &f.setup, f.plane(), p).and_then(|d| proj.to_screen(d))
}

/// A height's handle on the screen: the middle of the plane's +X edge, so it sits clear of the
/// part's middle.
fn handle(app: &SolveApp, f: &OperationForm, extent: ([f64; 2], [f64; 2]), proj: &Proj, z: f64) -> Option<Pos2> {
    screen(app, f, proj, on_plane(extent, z, 1.0, 0.5))
}

/// The height whose handle is under `p`, nearest first.
fn grabbed(app: &SolveApp, proj: &Proj, p: Pos2) -> Option<(Height, f64)> {
    let f = form(app)?;
    let e = extent(app, f)?;
    heights(app, f)
        .into_iter()
        .filter_map(|(h, z)| handle(app, f, e, proj, z).map(|s| ((h, z), s.distance_sq(p))))
        .filter(|(_, d)| *d <= GRAB_RADIUS * GRAB_RADIUS)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(h, _)| h)
}

/// Whether a press at `p` would grab a height: the view then neither orbits nor selects.
pub(crate) fn owns_pointer(app: &SolveApp, proj: &Proj, p: Pos2) -> bool {
    grabbed(app, proj, p).is_some()
}

/// Start dragging the height whose handle is under the press at `p`; whether there was one.
pub(crate) fn start_drag(app: &mut SolveApp, proj: &Proj, p: Pos2) -> bool {
    let Some((height, from)) = grabbed(app, proj, p) else { return false };
    let snaps = form(app).map(|f| snap_heights(app, f)).unwrap_or_default();
    SNAPS.with(|s| *s.borrow_mut() = snaps);
    DRAG.with(|d| d.set(Some(Drag { height, from, press: [p.x, p.y], moved: false, on: None })));
    true
}

/// Puts `height` at `z` mm: its box gets the value as the person would type it. A plain number
/// replaces whatever the box held (a formula too), and it no longer matches what the form filled
/// in, so a refill leaves it.
pub(crate) fn move_height(app: &mut SolveApp, height: Height, z: f64) {
    let shown = crate::length_input::shown(&app.session.doc, z);
    if let Some(f) = form_mut(app) {
        *height.text_mut(f) = shown;
    }
}

/// Follow a drag that started on a handle until the button is let go, then draw the planes.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj) {
    let Some(f) = form(app) else {
        DRAG.with(|d| d.set(None));
        return;
    };
    let inch = crate::length_input::unit(&app.session.doc) == "in";
    let Some(e) = extent(app, f) else { return };
    let drag = DRAG.with(Cell::get);

    if let Some(d) = drag {
        let down = ui.input(|i| i.pointer.primary_down());
        let at = ui.input(|i| i.pointer.interact_pos()).filter(|p| p.is_finite());
        if let (true, Some(p)) = (down, at) {
            let h0 = handle(app, f, e, proj, d.from);
            let h1 = handle(app, f, e, proj, d.from + 1.0);
            let moved = d.moved || p.distance(egui::pos2(d.press[0], d.press[1])) > START_POINTS;
            if let (true, Some(h0), Some(h1)) = (moved, h0, h1)
                && let Some(raw) = dragged_at(d.from, [p.x - d.press[0], p.y - d.press[1]], [h1.x - h0.x, h1.y - h0.y])
            {
                let per_mm = f64::from(h0.distance(h1));
                let free = ui.input(|i| i.modifiers.alt || i.modifiers.command || i.modifiers.ctrl);
                let (value, on) = SNAPS.with(|s| if free { settle(raw, per_mm, &[], inch) } else { settle(raw, per_mm, &s.borrow(), inch) });
                DRAG.with(|c| c.set(Some(Drag { moved, on, ..d })));
                move_height(app, d.height, value);
            }
            // The toolpath would hide the planes it runs between (Fern: as while picking a height).
            crate::manufacture_toolpath_view::hide_while_picking(ui.ctx());
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else {
            DRAG.with(|d| d.set(None));
            SETTLED.with(|s| s.set(true));
            // Let go on a level of the height's list: measured from it from here on.
            if let Some(Snap { z, from: Some(from), .. }) = snapped_on(d) {
                let doc = app.session.doc.clone();
                if let Some(f) = form_mut(app) {
                    let_go_on(&doc, f, d.height, z, from);
                }
            }
        }
    }

    let Some(f) = form(app) else { return };
    let drag = DRAG.with(Cell::get);
    let tk = Tokens::get();
    let hover = ui.input(|i| i.pointer.hover_pos());
    let hot = if drag.is_none() { hover.and_then(|p| grabbed(app, proj, p)).map(|(h, _)| h) } else { None };
    let shown = heights(app, f);
    let mut names = Vec::new();
    for &(height, z) in &shown {
        let corners: Vec<Pos2> =
            [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].iter().filter_map(|(u, v)| screen(app, f, proj, on_plane(e, z, *u, *v))).collect();
        if corners.len() != 4 {
            continue;
        }
        let lit = hot == Some(height) || drag.is_some_and(|d| d.height == height);
        let colour = if height.of_the_cut() { tk.accent } else { tk.text_dim };
        let fill = colour.gamma_multiply(if lit {
            0.16
        } else if height.of_the_cut() {
            0.08
        } else {
            0.04
        });
        painter.add(Shape::convex_polygon(corners.clone(), fill, Stroke::NONE));
        painter.add(Shape::closed_line(corners, Stroke::new(if lit { 2.0 } else { 1.0 }, colour)));
        if let Some(h) = handle(app, f, e, proj, z) {
            painter.circle_filled(h, if lit { 5.5 } else { 4.5 }, colour);
            let mut label = format!("{} {}", height.label(), height.text(f).trim());
            // A ring round the handle says the value sits on something, and its name says on what.
            if let Some(on) = drag.filter(|d| d.height == height).and_then(snapped_on) {
                painter.circle_stroke(h, 9.0, Stroke::new(1.5, colour));
                label = format!("{label} \u{b7} {}", on.name);
            }
            names.push((h + egui::vec2(10.0, 0.0), label, colour));
            crate::scenario::publish_handle(height.handle_name(), h);
        }
    }
    let line = ui.fonts_mut(|fonts| fonts.row_height(&egui::FontId::proportional(tk.font_small)));
    let rows = one_under_another(&names.iter().map(|(at, _, _)| at.y).collect::<Vec<_>>(), line);
    let below = rows.iter().copied().fold(f32::NEG_INFINITY, f32::max) + line;
    for ((at, label, colour), y) in names.into_iter().zip(rows) {
        halo_text(painter, egui::pos2(at.x, y), egui::Align2::LEFT_CENTER, label, colour);
    }
    if hot.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
    // While it sits on something: how to get off it.
    if let Some(d) = drag.filter(|d| d.on.is_some())
        && let Some((_, z)) = shown.iter().find(|(h, _)| *h == d.height)
        && let Some(h) = handle(app, f, e, proj, *z)
    {
        let at = egui::pos2(h.x + 10.0, below.max(h.y + 18.0));
        halo_text(painter, at, egui::Align2::LEFT_CENTER, tr!("ui.cam_height_snap_free").to_string(), tk.text_dim);
    }
    // Looking straight down the tool axis, the planes lie on top of each other and a drag can't
    // move them: one line says to turn the view, under the heights' names.
    if let Some(&(_, z)) = shown.first()
        && let (Some(h0), Some(h1)) = (handle(app, f, e, proj, z), handle(app, f, e, proj, z + 1.0))
        && f64::from(h0.distance(h1)) < FACE_ON
    {
        let at = egui::pos2(h0.x + 10.0, below.max(h0.y + 18.0));
        halo_text(painter, at, egui::Align2::LEFT_CENTER, tr!("ui.cam_height_turn_view").to_string(), tk.text_dim);
    }
}

/// Where lines of text wanted at the heights `wanted` go so that none lies over another: each at its
/// own, or `line` under the one above it. Two wanted at one height keep their order.
fn one_under_another(wanted: &[f32], line: f32) -> Vec<f32> {
    let mut order: Vec<usize> = (0..wanted.len()).collect();
    order.sort_by(|a, b| wanted[*a].total_cmp(&wanted[*b]));
    let mut placed = wanted.to_vec();
    let mut free = f32::NEG_INFINITY;
    for i in order {
        placed[i] = placed[i].max(free);
        free = placed[i] + line;
    }
    placed
}

/// Text on a soft backing of the panel's colour, so it reads over the part and the toolpaths.
pub(crate) fn halo_text(painter: &egui::Painter, at: Pos2, align: egui::Align2, text: String, colour: egui::Color32) {
    let tk = Tokens::get();
    let galley = painter.layout_no_wrap(text, egui::FontId::proportional(tk.font_small), colour);
    let rect = align.anchor_size(at, galley.size());
    painter.rect_filled(rect.expand2(egui::vec2(4.0, 2.0)), tk.radius_sm, tk.panel.gamma_multiply(0.85));
    painter.galley(rect.min, galley, colour);
}

#[cfg(test)]
#[path = "manufacture_height_view_tests.rs"]
mod tests;
