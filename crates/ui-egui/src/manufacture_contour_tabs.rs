//! Holding tabs on the 2D Contour form: off until ticked, then how many, how wide, how tall, and
//! whether the tool ramps over them. Tabs saved at picked places keep their places.

use crate::manufacture_operation_form::tip;
use crate::{length_input, ui_kit};
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::manufacture::model::{MAX_TABS, TabPlacement, Tabs};
use solidcraft_ui_text::tr;

const INCH: f64 = 25.4;

/// The tabs' rows, as typed.
#[derive(Clone, Debug)]
pub struct TabRows {
    pub on: bool,
    pub count: String,
    pub width: String,
    pub height: String,
    pub ramp: bool,
    /// Tabs saved at picked places: these, not a number of them.
    picked: Option<Vec<[f64; 3]>>,
}

impl TabRows {
    /// Off, with the numbers a ticked box starts from: 4 evenly spaced, .25 wide, .04 tall,
    /// ramping over (George, 2026-12-06).
    pub(crate) fn new(doc: &Document) -> TabRows {
        TabRows {
            on: false,
            count: "4".into(),
            width: length_input::shown(doc, 0.25 * INCH),
            height: length_input::shown(doc, 0.04 * INCH),
            ramp: true,
            picked: None,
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

/// The Tabs box and, once ticked, its rows, two to a line.
pub(crate) fn draw(ui: &mut egui::Ui, rows: &mut TabRows) {
    tip(ui, tr!("ui.cam_op_tip_tabs"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_tabs"), &mut rows.on));
    if !rows.on {
        return;
    }
    crate::manufacture_page::pair(
        ui,
        rows,
        |ui, rows| {
            match &rows.picked {
                Some(points) => tip(ui, tr!("ui.cam_op_tip_tabs_picked"), |ui| {
                    ui_kit::value_row(ui, tr!("ui.cam_op_tab_count"), &tr!("ui.cam_op_tabs_picked", count = &points.len().to_string()));
                }),
                None => tip(ui, tr!("ui.cam_op_tip_tab_count"), |ui| {
                    ui_kit::text_row(ui, tr!("ui.cam_op_tab_count"), &mut rows.count, "");
                }),
            }
            tip(ui, tr!("ui.cam_op_tip_tab_width"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_tab_width"), &mut rows.width));
        },
        |ui, rows| {
            tip(ui, tr!("ui.cam_op_tip_tab_height"), |ui| ui_kit::expr_row_positive(ui, tr!("ui.cam_op_tab_height"), &mut rows.height));
            tip(ui, tr!("ui.cam_op_tip_tab_ramp"), |ui| ui_kit::checkbox(ui, tr!("ui.cam_op_tab_ramp"), &mut rows.ramp));
        },
    );
}
