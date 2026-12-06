//! The setup form's Stock section: the stock type (a box, cylinder or tube sized around the part
//! or of fixed sizes, a body of the design, or what an earlier setup left) and only that type's
//! fields. It builds the `stock_around`, `stock_fixed` or `stock` parameter of `cam.setup.create`
//! and `cam.setup.update`; the command does the sizing, on the part's exact bounds.
//!
//! Lengths are typed and shown in the design's unit and sent in mm.

use serde_json::{Value, json};
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind;

use crate::length_input;
use crate::ui_kit;

/// The stock types, in the picker's order, with their label ids.
pub const STOCK_TYPES: [(StockType, &str); 10] = [
    (StockType::RelativeBox, "ui.cam.stock_relative_box"),
    (StockType::FixedBox, "ui.cam.stock_fixed_box"),
    (StockType::RelativeDovetail, "ui.cam.stock_relative_dovetail"),
    (StockType::FixedDovetail, "ui.cam.stock_fixed_dovetail"),
    (StockType::RelativeCylinder, "ui.cam.stock_relative_cylinder"),
    (StockType::FixedCylinder, "ui.cam.stock_fixed_cylinder"),
    (StockType::RelativeTube, "ui.cam.stock_relative_tube"),
    (StockType::FixedTube, "ui.cam.stock_fixed_tube"),
    (StockType::Body, "ui.cam.stock_body"),
    (StockType::FromSetup, "ui.cam.stock_from_setup"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StockType {
    #[default]
    RelativeBox,
    FixedBox,
    /// A box blank with a dovetail tenon on its bottom.
    RelativeDovetail,
    FixedDovetail,
    RelativeCylinder,
    FixedCylinder,
    RelativeTube,
    FixedTube,
    Body,
    FromSetup,
}

impl StockType {
    fn relative(self) -> bool {
        matches!(self, StockType::RelativeBox | StockType::RelativeDovetail | StockType::RelativeCylinder | StockType::RelativeTube)
    }

    fn dovetail(self) -> bool {
        matches!(self, StockType::RelativeDovetail | StockType::FixedDovetail)
    }

    fn boxed(self) -> bool {
        matches!(self, StockType::FixedBox | StockType::FixedDovetail)
    }

    fn shape(self) -> &'static str {
        match self {
            StockType::RelativeCylinder | StockType::FixedCylinder => "cylinder",
            StockType::RelativeTube | StockType::FixedTube => "tube",
            _ => "box",
        }
    }
}

/// The Stock section's fields, as typed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StockFields {
    /// An index into [`STOCK_TYPES`].
    pub kind: usize,
    pub side: String,
    pub top: String,
    pub bottom: String,
    /// Round sizes up to a whole number of this; blank for no rounding.
    pub round_to: String,
    pub size: [String; 3],
    pub diameter: String,
    pub length: String,
    pub inner_diameter: String,
    /// A fixed stock's top above the part's top.
    pub fixed_top: String,
    /// A dovetail blank's tenon: its width at the top, height, flank angle from vertical, and
    /// the axis it runs along (0 X, 1 Y).
    pub tenon_width: String,
    pub tenon_height: String,
    pub tenon_angle: String,
    pub tenon_along: usize,
    /// The design's bodies, and the picked one for a stock from a body.
    pub bodies: Vec<String>,
    pub body: usize,
    /// The other setups `(id, name)`, and the picked one for a stock from an earlier setup.
    pub setups: Vec<(String, String)>,
    pub from_setup: usize,
    /// The parameter the fields made when the form opened: an edit sends the stock only when it
    /// differs.
    pub loaded: Option<(String, Value)>,
}

impl StockFields {
    /// A second or later setup starts from what the last setup left, as most of the shop's later
    /// setups do (two in three, in its Fusion jobs); the first starts as a box around the part.
    pub fn after_earlier_setups(mut self) -> Self {
        if let Some(last) = self.setups.len().checked_sub(1) {
            self.kind = index_of(StockType::FromSetup);
            self.from_setup = last;
        }
        self
    }

    pub fn stock_type(&self) -> StockType {
        STOCK_TYPES.get(self.kind).map_or(StockType::RelativeBox, |(t, _)| *t)
    }
}

fn index_of(t: StockType) -> usize {
    STOCK_TYPES.iter().position(|(x, _)| *x == t).unwrap_or(0)
}

/// The shop's dovetail tenon: always 0.080" high with 45 degree flanks; only its width changes
/// from job to job (George, 2026-12-06).
const TENON_HEIGHT_MM: f64 = 0.080 * 25.4;
const TENON_ANGLE_DEG: f64 = 45.0;

/// Fields for a new setup: a box around the part, nothing added.
pub fn new_fields(doc: &Document, bodies: Vec<String>, setups: Vec<(String, String)>) -> StockFields {
    let zero = length_input::shown(doc, 0.0);
    StockFields {
        side: zero.clone(),
        top: zero.clone(),
        bottom: zero.clone(),
        fixed_top: zero,
        tenon_height: length_input::shown(doc, TENON_HEIGHT_MM),
        tenon_angle: format!("{} deg", trim_number(TENON_ANGLE_DEG)),
        bodies,
        setups,
        ..StockFields::default()
    }
}

/// Fields showing setup `s` (the program's JSON) as it was made.
pub fn edit_fields(doc: &Document, s: &Value, bodies: Vec<String>, setups: Vec<(String, String)>) -> StockFields {
    let mut f = new_fields(doc, bodies, setups);
    let len = |v: &Value| v.as_f64().map(|mm| length_input::shown(doc, mm)).unwrap_or_default();
    let stock = &s["stock"];
    let rule = &s["stock_rule"];
    if rule.is_object() {
        f.side = len(&rule["side"]);
        f.top = len(&rule["top"]);
        f.bottom = len(&rule["bottom"]);
        f.round_to = if rule["round_to"].is_number() { len(&rule["round_to"]) } else { String::new() };
    }
    let num = |k: &str| stock[k].as_f64().unwrap_or(0.0);
    let tenon = &stock["tenon"];
    let kind = match (stock["kind"].as_str().unwrap_or(""), rule.is_object()) {
        ("box", true) if tenon.is_object() => StockType::RelativeDovetail,
        ("box", false) if tenon.is_object() => StockType::FixedDovetail,
        ("box", true) => StockType::RelativeBox,
        ("cylinder", true) => StockType::RelativeCylinder,
        ("tube", true) => StockType::RelativeTube,
        ("box", false) => StockType::FixedBox,
        ("cylinder", false) => StockType::FixedCylinder,
        ("tube", false) => StockType::FixedTube,
        ("body", _) => StockType::Body,
        ("from_setup", _) => StockType::FromSetup,
        _ => StockType::RelativeBox,
    };
    f.kind = index_of(kind);
    match stock["kind"].as_str() {
        Some("box") => {
            for (i, v) in f.size.iter_mut().enumerate() {
                let (lo, hi) = (stock["min"][i].as_f64().unwrap_or(0.0), stock["max"][i].as_f64().unwrap_or(0.0));
                *v = length_input::shown(doc, hi - lo);
            }
            if tenon.is_object() {
                f.tenon_width = len(&tenon["width"]);
                f.tenon_height = len(&tenon["height"]);
                f.tenon_angle = format!("{} deg", trim_number(tenon["angle"].as_f64().unwrap_or(0.0).to_degrees()));
                f.tenon_along = usize::from(tenon["along"] == "y");
            }
        }
        Some("cylinder") => {
            f.diameter = length_input::shown(doc, 2.0 * num("radius"));
            f.length = length_input::shown(doc, num("z_max") - num("z_min"));
        }
        Some("tube") => {
            f.diameter = length_input::shown(doc, 2.0 * num("outer_radius"));
            f.inner_diameter = length_input::shown(doc, 2.0 * num("inner_radius"));
            f.length = length_input::shown(doc, num("z_max") - num("z_min"));
        }
        Some("body") => f.body = f.bodies.iter().position(|b| stock["body"] == **b).unwrap_or(0),
        Some("from_setup") => f.from_setup = f.setups.iter().position(|(id, _)| stock["setup"] == **id).unwrap_or(0),
        _ => {}
    }
    // A fixed stock's top above the part is not stored; it is shown as 0 and only used when the
    // stock is made again.
    f.loaded = stock_param(doc, &f).ok().flatten();
    f
}

/// The stock parameter the fields make: its name and value. `None` when an edit leaves the stock
/// as it was. Lengths are read in the design's unit.
pub fn stock_param(doc: &Document, f: &StockFields) -> Result<Option<(String, Value)>, String> {
    let mm = |v: &str| length_input::eval(doc, v, Kind::Length).map_err(|e| e.to_string());
    let mm_or_zero = |v: &str| if v.trim().is_empty() { Ok(0.0) } else { mm(v) };
    let t = f.stock_type();
    let param = match t {
        StockType::Body => {
            let body = f.bodies.get(f.body).ok_or_else(|| tr!("ui.cam.stock_no_body").to_string())?;
            ("stock".to_string(), json!({ "kind": "body", "body": body }))
        }
        StockType::FromSetup => {
            let (setup, _) = f.setups.get(f.from_setup).ok_or_else(|| tr!("ui.cam.stock_no_setup").to_string())?;
            ("stock".to_string(), json!({ "kind": "from_setup", "setup": setup }))
        }
        _ if t.relative() => {
            let mut p = json!({ "shape": t.shape(), "side": mm_or_zero(&f.side)?, "top": mm_or_zero(&f.top)?, "bottom": mm_or_zero(&f.bottom)? });
            if !f.round_to.trim().is_empty() {
                p["round_to"] = json!(mm(&f.round_to)?);
            }
            if t == StockType::RelativeTube {
                p["inner_diameter"] = json!(mm(&f.inner_diameter)?);
            }
            if t.dovetail() {
                p["tenon"] = tenon(doc, f)?;
            }
            ("stock_around".to_string(), p)
        }
        _ => {
            let mut p = json!({ "shape": t.shape(), "top": mm_or_zero(&f.fixed_top)? });
            if t.boxed() {
                p["size"] = json!([mm(&f.size[0])?, mm(&f.size[1])?, mm(&f.size[2])?]);
                if t.dovetail() {
                    p["tenon"] = tenon(doc, f)?;
                }
            } else {
                p["diameter"] = json!(mm(&f.diameter)?);
                p["length"] = json!(mm(&f.length)?);
                if t == StockType::FixedTube {
                    p["inner_diameter"] = json!(mm(&f.inner_diameter)?);
                }
            }
            ("stock_fixed".to_string(), p)
        }
    };
    Ok((f.loaded.as_ref() != Some(&param)).then_some(param))
}

/// A dovetail blank's tenon parameter: lengths in mm, the angle in radians.
fn tenon(doc: &Document, f: &StockFields) -> Result<Value, String> {
    let mm = |v: &str| length_input::eval(doc, v, Kind::Length).map_err(|e| e.to_string());
    let angle =
        if f.tenon_angle.trim().is_empty() { 0.0 } else { length_input::eval(doc, &f.tenon_angle, Kind::Angle).map_err(|e| e.to_string())? };
    let along = if f.tenon_along == 1 { "y" } else { "x" };
    Ok(json!({ "width": mm(&f.tenon_width)?, "height": mm(&f.tenon_height)?, "angle": angle, "along": along }))
}

/// A number without trailing zeros.
fn trim_number(v: f64) -> String {
    let text = format!("{v:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" || text.is_empty() { "0".into() } else { text.into() }
}

/// The tenon's rows under a dovetail blank's sizes.
fn tenon_rows(ui: &mut egui::Ui, f: &mut StockFields) {
    ui_kit::text(ui, tr!("ui.cam.tenon_note"), ui_kit::Text::Note("cam_tenon_note"));
    ui_kit::expr_row(ui, tr!("ui.cam.tenon_width"), &mut f.tenon_width);
    ui_kit::expr_row(ui, tr!("ui.cam.tenon_height"), &mut f.tenon_height);
    ui_kit::expr_row(ui, tr!("ui.cam.tenon_angle"), &mut f.tenon_angle);
    let along = [tr!("ui.cam.along_x").to_string(), tr!("ui.cam.along_y").to_string()];
    let along: Vec<&str> = along.iter().map(String::as_str).collect();
    ui_kit::choice_row(ui, tr!("ui.cam.tenon_along"), "cam_tenon_along", &mut f.tenon_along, &along);
}

/// Draw the Stock section.
pub fn show(ui: &mut egui::Ui, f: &mut StockFields) {
    let names: Vec<String> = STOCK_TYPES.iter().map(|(_, key)| solidcraft_ui_text::tr_by_id(key).to_string()).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    ui_kit::choice_row(ui, tr!("ui.cam.stock_type"), "cam_stock_type", &mut f.kind, &names);
    let t = f.stock_type();
    match t {
        StockType::Body => {
            let bodies: Vec<&str> = f.bodies.iter().map(String::as_str).collect();
            ui_kit::choice_row(ui, tr!("ui.cam.stock_body_pick"), "cam_stock_body", &mut f.body, &bodies);
        }
        StockType::FromSetup => {
            let setups: Vec<&str> = f.setups.iter().map(|(_, name)| name.as_str()).collect();
            ui_kit::choice_row(ui, tr!("ui.cam.stock_setup_pick"), "cam_stock_setup", &mut f.from_setup, &setups);
        }
        _ if t.relative() => {
            ui_kit::text(ui, tr!("ui.cam.stock_note"), ui_kit::Text::Note("cam_stock_note"));
            ui_kit::expr_row(ui, tr!("ui.cam.stock_side"), &mut f.side);
            ui_kit::expr_row(ui, tr!("ui.cam.stock_top"), &mut f.top);
            ui_kit::expr_row(ui, tr!("ui.cam.stock_bottom"), &mut f.bottom);
            if t == StockType::RelativeTube {
                ui_kit::expr_row(ui, tr!("ui.cam.stock_inner_diameter"), &mut f.inner_diameter);
            }
            ui_kit::expr_row(ui, tr!("ui.cam.stock_round_to"), &mut f.round_to);
            if t.dovetail() {
                tenon_rows(ui, f);
            }
        }
        _ => {
            ui_kit::text(ui, tr!("ui.cam.stock_fixed_note"), ui_kit::Text::Note("cam_stock_fixed_note"));
            if t.boxed() {
                ui_kit::expr_row(ui, tr!("ui.cam.stock_size_x"), &mut f.size[0]);
                ui_kit::expr_row(ui, tr!("ui.cam.stock_size_y"), &mut f.size[1]);
                ui_kit::expr_row(ui, tr!("ui.cam.stock_size_z"), &mut f.size[2]);
            } else {
                ui_kit::expr_row(ui, tr!("ui.cam.stock_diameter"), &mut f.diameter);
                if t == StockType::FixedTube {
                    ui_kit::expr_row(ui, tr!("ui.cam.stock_inner_diameter"), &mut f.inner_diameter);
                }
                ui_kit::expr_row(ui, tr!("ui.cam.stock_length"), &mut f.length);
            }
            ui_kit::expr_row(ui, tr!("ui.cam.stock_fixed_top"), &mut f.fixed_top);
            if t.dovetail() {
                tenon_rows(ui, f);
            }
        }
    }
}
