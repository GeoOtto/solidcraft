//! Holding tabs on the 2D Contour form: off until ticked, then how many, how wide, how tall, and
//! whether the tool ramps over them. They are spaced evenly, or stand where the part is clicked.

use crate::SolveApp;
use crate::manufacture_operation_form::{OperationForm, PickInto, StrategyChoice, action, tip};
use crate::{length_input, ui_kit};
use solidcraft_engine::Sel;
use solidcraft_engine::cmd::manufacture_plane::plane_to_design;
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::manufacture::model::{MAX_TABS, TabPlacement, Tabs};

const INCH: f64 = 25.4;

/// The tabs' rows, as typed.
#[derive(Clone, Debug)]
pub struct TabRows {
    pub on: bool,
    pub count: String,
    pub width: String,
    pub height: String,
    pub ramp: bool,
    /// Picked places, in design coordinates: a tab at each, not a number of them. Never empty.
    pub(crate) picked: Option<Vec<[f64; 3]>>,
    /// What the count, width and height boxes were filled with: one that still says so follows the
    /// picks. `None` for a contour saved with tabs.
    started: Option<[String; 3]>,
}

/// The count, width and height boxes for `tabs`, the height up to the next .005 in.
fn starting_texts(doc: &Document, tabs: &Tabs) -> [String; 3] {
    let TabPlacement::Even { count } = tabs.placement else { return Default::default() };
    let height = (tabs.height / INCH * 200.0 - 1e-6).ceil() / 200.0 * INCH;
    [count.to_string(), length_input::shown(doc, tabs.width), length_input::shown(doc, height)]
}

impl TabRows {
    /// Off, with the numbers a ticked box starts from, which [`TabRows::follow`] keeps to the picks.
    pub(crate) fn new(doc: &Document) -> TabRows {
        let started = starting_texts(doc, &Tabs::starting(0.0, 0.0));
        let [count, width, height] = started.clone();
        TabRows { on: false, count, width, height, ramp: true, picked: None, started: Some(started) }
    }

    /// Puts the tabs that suit the picks in the boxes nobody typed in. A contour saved with tabs
    /// keeps its own.
    pub(crate) fn follow(&mut self, doc: &Document, start: &Tabs) {
        let Some(was) = &mut self.started else { return };
        let now = starting_texts(doc, start);
        for ((text, was), now) in [&mut self.count, &mut self.width, &mut self.height].into_iter().zip(was).zip(now) {
            if text == was {
                text.clone_from(&now);
                *was = now;
            }
        }
    }

    /// The rows of a saved contour.
    pub(crate) fn read(doc: &Document, saved: Option<&Tabs>) -> TabRows {
        let new = TabRows::new(doc);
        let Some(tabs) = saved else { return new };
        let (count, picked) = match &tabs.placement {
            TabPlacement::Even { count } => (count.to_string(), None),
            TabPlacement::At { points } => (new.count, Some(points.clone())),
        };
        TabRows {
            on: true,
            count,
            width: length_input::shown(doc, tabs.width),
            height: length_input::shown(doc, tabs.height),
            ramp: tabs.ramp,
            picked,
            started: None,
        }
    }

    /// The tabs to save, or which box can't be read. `eval` reads a typed length.
    pub(crate) fn tabs(&self, eval: impl Fn(&str) -> solidcraft_engine::doc::Result<f64>) -> Result<Option<Tabs>, String> {
        if !self.on {
            return Ok(None);
        }
        let bad = |label: &str, reason: &str| tr!("ui.cam_op_bad_value", field = label, reason = reason).to_string();
        let length = |text: &str, label: &str| -> Result<f64, String> {
            let mm = eval(text).map_err(|e| bad(label, &e.to_string()))?;
            if mm > 0.0 { Ok(mm) } else { Err(bad(label, text.trim())) }
        };
        let placement = match &self.picked {
            Some(points) => TabPlacement::At { points: points.clone() },
            None => {
                let count = self.count.trim().parse::<u32>().ok().filter(|n| (1..=MAX_TABS).contains(n));
                TabPlacement::Even { count: count.ok_or_else(|| bad(tr!("ui.cam_op_tab_count"), self.count.trim()))? }
            }
        };
        Ok(Some(Tabs {
            placement,
            width: length(&self.width, tr!("ui.cam_op_tab_width"))?,
            height: length(&self.height, tr!("ui.cam_op_tab_height"))?,
            ramp: self.ramp,
        }))
    }
}

/// A click on the part puts a tab there; one on a tab already placed, seen along the tool, takes
/// that one out. With the last gone the tabs are spaced evenly again.
pub(crate) fn pick(app: &SolveApp, form: &mut OperationForm) {
    let at = |p| plane_to_design(&app.session, &form.setup, form.plane(), p).map(|v| [v.x, v.y, v.z]);
    let (Some(zero), Some(up)) = (at([0.0; 3]), at([0.0, 0.0, 1.0])) else { return };
    let apart = |a: &[f64; 3], b: &[f64; 3]| {
        let d: [f64; 3] = std::array::from_fn(|i| a[i] - b[i]);
        let along: f64 = (0..3).map(|i| d[i] * (up[i] - zero[i])).sum();
        (d.iter().map(|x| x * x).sum::<f64>() - along * along).max(0.0).sqrt()
    };
    let width = form.eval(&app.session.doc, &form.contour_tabs.width, solidcraft_engine::doc::expr::Kind::Length).unwrap_or(0.0);
    let mut places = form.contour_tabs.picked.take().unwrap_or_default();
    for item in &app.session.selection {
        let (Sel::Face { point, .. } | Sel::Edge { point, .. }) = item else { continue };
        let point: [f64; 3] = (*point).into();
        let nearest = places.iter().enumerate().map(|(i, p)| (i, apart(p, &point))).min_by(|a, b| a.1.total_cmp(&b.1));
        match nearest.filter(|(_, d)| *d <= width / 2.0) {
            Some((i, _)) => {
                places.remove(i);
            }
            None => places.push(point),
        }
    }
    places.truncate(MAX_TABS as usize);
    form.contour_tabs.picked = (!places.is_empty()).then_some(places);
}

/// The picked places in the view, a numbered dot on each, while the form is open.
pub(crate) fn paint(app: &SolveApp, painter: &egui::Painter, proj: &crate::viewport::Proj) {
    let Some(crate::manufacture_window::Form::Operation(form)) = app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else { return };
    if form.strategy != StrategyChoice::Contour {
        return;
    }
    let tk = solidcraft_theme::Tokens::get();
    // Each loop's number, as its line in the form has it.
    let font = crate::ui_kit::type_face::semibold(tk.font_small);
    for (i, row) in form.shown.rows.iter().enumerate() {
        let Some(at) = row.at.and_then(|p| proj.to_screen(p)) else { continue };
        painter.circle(at, 8.0, tk.control_fill, egui::Stroke::new(1.0, tk.accent));
        painter.text(at, egui::Align2::CENTER_CENTER, (i + 1).to_string(), font.clone(), tk.form_ink);
    }
    if !form.contour_tabs.on {
        return;
    }
    for (i, p) in form.contour_tabs.picked.iter().flatten().enumerate() {
        let Some(at) = proj.to_screen(solidcraft_kernel::api::Vec3::new(p[0], p[1], p[2])) else { continue };
        painter.circle_filled(at, 8.0, tk.accent);
        let font = crate::ui_kit::type_face::medium(tk.font_small);
        painter.text(at, egui::Align2::CENTER_CENTER, (i + 1).to_string(), font, tk.on_accent);
    }
}

/// The Tabs box and, once ticked, its rows, two to a line, and the way to pick their places.
pub(crate) fn draw(ui: &mut egui::Ui, form: &mut OperationForm) {
    tip(ui, tr!("ui.cam_op_tip_tabs"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_tabs"), &mut form.contour_tabs.on));
    let picking = form.pick_into == PickInto::Tabs;
    if !form.contour_tabs.on {
        // Ticked again, they start evenly spaced.
        form.contour_tabs.picked = None;
        if picking {
            form.pick_into = PickInto::Geometry;
        }
        return;
    }
    let rows = &mut form.contour_tabs;
    match &rows.picked {
        Some(places) => tip(ui, tr!("ui.cam_op_tip_tabs_picked"), |ui| {
            ui_kit::value_row(ui, tr!("ui.cam_op_tab_count"), &tr!("ui.cam_op_tabs_picked", count = &places.len().to_string()));
        }),
        None => tip(ui, tr!("ui.cam_op_tip_tab_count"), |ui| {
            ui_kit::text_row(ui, tr!("ui.cam_op_tab_count"), &mut rows.count, "");
        }),
    }
    tip(ui, tr!("ui.cam_op_tip_tab_size"), |ui| {
        ui_kit::boxes_row(ui, tr!("ui.cam_op_row_tab_size"), &[tr!("ui.cam_op_unit_wide"), tr!("ui.cam_op_unit_high")], |ui, i| match i {
            0 => {
                tip(ui, tr!("ui.cam_op_tip_tab_width"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_tab_width"), &mut rows.width));
            }
            _ => {
                tip(ui, tr!("ui.cam_op_tip_tab_height"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_tab_height"), &mut rows.height));
            }
        })
    });
    tip(ui, tr!("ui.cam_op_tip_tab_ramp"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_tab_ramp"), &mut rows.ramp));
    if picking {
        ui_kit::status_line(ui, tr!("ui.cam_op_tabs_picking"), ui_kit::StatusTone::Dim);
        if action(ui, "cam_op_tabs_done", tr!("ui.cam_op_pick_done"), tr!("ui.cam_op_tip_tabs_done")) {
            form.pick_into = PickInto::Geometry;
        }
        return;
    }
    if action(ui, "cam_op_tabs_pick", tr!("ui.cam_op_tabs_pick"), tr!("ui.cam_op_tip_tabs_pick")) {
        form.pick_into = PickInto::Tabs;
    }
    if form.contour_tabs.picked.is_some() && action(ui, "cam_op_tabs_even", tr!("ui.cam_op_tabs_even"), tr!("ui.cam_op_tip_tabs_even")) {
        form.contour_tabs.picked = None;
    }
}
