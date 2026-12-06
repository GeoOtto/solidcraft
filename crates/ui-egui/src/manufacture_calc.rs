//! The Calculators window in Manufacture (MANAGE > Calculators, `cam.calculators`): a thread's
//! pitch, limits, tap drill and three-wire figures, and ISO 286 limits and fits. It only reads:
//! each answer is `cam.thread_calc` or `cam.fit_lookup`, asked again when an input changes, and
//! nothing goes into the design. Lengths are typed and shown in the shop's unit (Preferences);
//! an inch thread's limits are shown as the standard writes them, never through mm and back.

use serde_json::{Map, Value};
use solidcraft_engine::doc::expr::Kind;

use crate::SolveApp;
use crate::length_input;
use crate::ui_kit;

/// The open window: the typed boxes, and the last answer to each tab (or why there is none).
#[derive(Default)]
pub struct Calculators {
    /// 0 = Thread, 1 = Fits.
    pub tab: usize,
    pub designation: String,
    pub class: String,
    pub drill: String,
    pub percent: String,
    pub over_wires: String,
    pub size: String,
    pub fit: String,
    /// The inputs each answer was asked with, so a frame with nothing changed asks nothing.
    thread_asked: Option<[String; 5]>,
    fit_asked: Option<[String; 2]>,
    pub thread: Option<Result<Value, String>>,
    pub fits: Option<Result<Value, String>>,
}

/// Open the window (or keep it as it is when it is open).
pub fn open(app: &mut SolveApp) {
    if app.manufacture_calc.is_none() {
        app.manufacture_calc = Some(Calculators::default());
    }
}

/// True when the shop works in inches.
fn inch(app: &SolveApp) -> bool {
    crate::manufacture_window::shop_unit(app) == "in"
}

/// A typed length in mm, `None` when blank; the reason when it can't be read.
fn length_mm(app: &SolveApp, text: &str) -> Result<Option<f64>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    length_input::eval(&app.session.doc, text, Kind::Length).map(Some).map_err(|e| e.to_string())
}

fn ask_thread(app: &mut SolveApp, c: &Calculators) -> Option<Result<Value, String>> {
    if c.designation.trim().is_empty() {
        return None;
    }
    let mut p = Map::new();
    p.insert("designation".into(), c.designation.trim().into());
    if !c.class.trim().is_empty() {
        p.insert("class".into(), c.class.trim().into());
    }
    let lengths = [("drill", &c.drill), ("over_wires", &c.over_wires)];
    for (key, text) in lengths {
        match length_mm(app, text) {
            Ok(Some(mm)) => {
                p.insert(key.into(), mm.into());
            }
            Ok(None) => {}
            Err(e) => return Some(Err(e)),
        }
    }
    if !c.percent.trim().is_empty() {
        match c.percent.trim().trim_end_matches('%').trim().parse::<f64>() {
            Ok(pc) => {
                p.insert("percent".into(), pc.into());
            }
            Err(_) => return Some(Err(tr!("ui.cam.calc_percent_unread").to_string())),
        }
    }
    Some(app.session.execute("cam.thread_calc", &Value::Object(p)).map(|v| v["thread"].clone()).map_err(|e| e.to_string()))
}

fn ask_fit(app: &mut SolveApp, c: &Calculators) -> Option<Result<Value, String>> {
    if c.size.trim().is_empty() || c.fit.trim().is_empty() {
        return None;
    }
    let mm = match length_mm(app, &c.size) {
        Ok(Some(mm)) => mm,
        Ok(None) => return None,
        Err(e) => return Some(Err(e)),
    };
    let p = serde_json::json!({ "size": mm, "fit": c.fit.trim() });
    Some(app.session.execute("cam.fit_lookup", &p).map(|v| v["fit"].clone()).map_err(|e| e.to_string()))
}

/// Ask again whatever tab's inputs changed since its last answer.
pub(crate) fn refresh(app: &mut SolveApp, c: &mut Calculators) {
    let thread_now = [c.designation.clone(), c.class.clone(), c.drill.clone(), c.percent.clone(), c.over_wires.clone()];
    if c.thread_asked.as_ref() != Some(&thread_now) {
        c.thread = ask_thread(app, c);
        c.thread_asked = Some(thread_now);
    }
    let fit_now = [c.size.clone(), c.fit.clone()];
    if c.fit_asked.as_ref() != Some(&fit_now) {
        c.fits = ask_fit(app, c);
        c.fit_asked = Some(fit_now);
    }
}

/// `v` to `places`, trailing zeros kept: a limit reads as the standard prints it (0.2489, 7.972).
fn fixed(v: f64, places: usize) -> String {
    let s = format!("{v:.places$}");
    if s.starts_with('-') && s[1..].chars().all(|ch| ch == '0' || ch == '.') { s[1..].to_string() } else { s }
}

/// A length the standard gives in `std_inch` units (inch or mm), shown in the shop's unit; where
/// the two differ, the standard's own figure follows in brackets. Inches to `in_places`.
pub(crate) fn length_text(v: f64, std_inch: bool, shop_inch: bool, in_places: usize) -> String {
    let mm_places = in_places.saturating_sub(1).max(3);
    match (std_inch, shop_inch) {
        (true, true) => format!("{} in", fixed(v, in_places)),
        (false, false) => format!("{} mm", fixed(v, mm_places)),
        (true, false) => format!("{} mm ({} in)", fixed(v * 25.4, mm_places), fixed(v, in_places)),
        (false, true) => format!("{} in ({} mm)", fixed(v / 25.4, in_places), fixed(v, mm_places)),
    }
}

/// A deviation or clearance in µm, shown in the shop's unit with µm beside it.
pub(crate) fn micron_text(um: f64, shop_inch: bool) -> String {
    let sign = if um > 0.0 { "+" } else { "" };
    let um_text = format!("{sign}{um:.0} µm");
    if shop_inch {
        format!("{sign}{} in ({um_text})", fixed(um / 25_400.0, 5))
    } else {
        format!("{sign}{} mm ({um_text})", fixed(um / 1000.0, 3))
    }
}

fn line(ui: &mut egui::Ui, label: &str, tip: &str, value: &str) {
    ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::value_row(ui, label, value));
}

fn min_max(a: Option<f64>, b: Option<f64>, std_inch: bool, shop_inch: bool) -> Option<String> {
    let show = |v: Option<f64>| v.map_or_else(|| "-".to_string(), |v| length_text(v, std_inch, shop_inch, 4));
    (a.is_some() || b.is_some()).then(|| format!("{} / {}", show(a), show(b)))
}

fn thread_tab(ui: &mut egui::Ui, c: &mut Calculators, shop_inch: bool) {
    ui_kit::text_row(ui, tr!("ui.cam.calc_designation"), &mut c.designation, "1/4-20 UNC-2B");
    ui_kit::text_row(ui, tr!("ui.cam.calc_class"), &mut c.class, tr!("ui.cam.calc_class_hint"));
    let Some(answer) = &c.thread else {
        ui_kit::status_line(ui, tr!("ui.cam.calc_thread_start"), ui_kit::StatusTone::Dim);
        return;
    };
    let t = match answer {
        Ok(t) => t,
        Err(e) => {
            ui_kit::status_line(ui, e, ui_kit::StatusTone::Error);
            return;
        }
    };
    let std_inch = t["unit"] == "in";
    let len = |v: &Value, places: usize| v.as_f64().map(|v| length_text(v, std_inch, shop_inch, places));
    let mut pitch = len(&t["pitch"], 4).unwrap_or_default();
    if let Some(tpi) = t["tpi"].as_f64() {
        pitch = format!("{pitch} · {} TPI", fixed(tpi, if (tpi - tpi.round()).abs() < 1e-9 { 0 } else { 2 }));
    }
    line(ui, tr!("ui.cam.calc_pitch"), tr!("ui.cam.calc_pitch_tip"), &pitch);
    let hand = if t["left_hand"] == true { tr!("ui.cam.calc_left_hand") } else { tr!("ui.cam.calc_right_hand") };
    line(ui, tr!("ui.cam.calc_starts"), tr!("ui.cam.calc_starts_tip"), &format!("{} · {hand}", t["starts"].as_u64().unwrap_or(1)));
    let l = &t["limits"];
    let limits = [
        ("major", tr!("ui.cam.calc_major"), tr!("ui.cam.calc_major_tip")),
        ("pitch", tr!("ui.cam.calc_pitch_dia"), tr!("ui.cam.calc_pitch_dia_tip")),
        ("minor", tr!("ui.cam.calc_minor"), tr!("ui.cam.calc_minor_tip")),
    ];
    for (key, label, tip) in limits {
        if let Some(text) = min_max(l[format!("{key}_min")].as_f64(), l[format!("{key}_max")].as_f64(), std_inch, shop_inch) {
            line(ui, label, tip, &text);
        }
    }
    if let Some(d) = t.get("tap_drill") {
        let from_inch = d["from_inch_table"] == true;
        let mm = d["diameter_mm"].as_f64().unwrap_or_default();
        let size = if from_inch { length_text(mm / 25.4, true, shop_inch, 4) } else { length_text(mm, false, shop_inch, 4) };
        let text = match d["percent"].as_f64() {
            Some(pc) => format!("{size} · {pc:.0}%"),
            None => size,
        };
        line(ui, tr!("ui.cam.calc_tap_drill"), tr!("ui.cam.calc_tap_drill_tip"), &text);
    }
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.calc_drill_tip"), |ui| ui_kit::expr_row(ui, tr!("ui.cam.calc_drill"), &mut c.drill));
    if let Some(d) = t.get("drill") {
        let depth = len(&d["mill_depth"], 4).unwrap_or_default();
        let text = format!("{:.1}% · {} {depth}", d["percent"].as_f64().unwrap_or_default(), tr!("ui.cam.calc_mill_depth"));
        line(ui, tr!("ui.cam.calc_gives"), tr!("ui.cam.calc_drill_tip"), &text);
    }
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.calc_percent_tip"), |ui| ui_kit::text_row(ui, tr!("ui.cam.calc_percent"), &mut c.percent, "75"));
    if let Some(d) = t.get("for_percent") {
        line(ui, tr!("ui.cam.calc_drill_for"), tr!("ui.cam.calc_percent_tip"), &len(&d["diameter"], 4).unwrap_or_default());
    }
    if let Some(w) = t.get("wires") {
        line(ui, tr!("ui.cam.calc_best_wire"), tr!("ui.cam.calc_best_wire_tip"), &len(&w["best"], 5).unwrap_or_default());
        if let Some([a, b]) = w["range"].as_array().map(|r| [r.first(), r.get(1)]) {
            let text = format!("{} - {}", a.and_then(|v| len(v, 5)).unwrap_or_default(), b.and_then(|v| len(v, 5)).unwrap_or_default());
            line(ui, tr!("ui.cam.calc_wire_range"), tr!("ui.cam.calc_wire_range_tip"), &text);
        }
        if let Some(over) = w["over_best"].as_array() {
            let text = min_max(over.first().and_then(Value::as_f64), over.get(1).and_then(Value::as_f64), std_inch, shop_inch).unwrap_or_default();
            line(ui, tr!("ui.cam.calc_over_wires"), tr!("ui.cam.calc_over_wires_tip"), &text);
        }
        // Vera (#83): the over-wires figure never shows without this.
        ui_kit::status_line(ui, tr!("ui.cam.calc_lead_angle_note"), ui_kit::StatusTone::Warning);
        ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.calc_reading_tip"), |ui| {
            ui_kit::expr_row(ui, tr!("ui.cam.calc_reading"), &mut c.over_wires)
        });
        if let Some(e) = t.get("from_wires") {
            line(ui, tr!("ui.cam.calc_pd_from_reading"), tr!("ui.cam.calc_reading_tip"), &len(&e["pitch_diameter"], 4).unwrap_or_default());
        }
    }
}

fn member(ui: &mut egui::Ui, side: &Value, label: &str, shop_inch: bool) {
    let class = side["class"].as_str().unwrap_or_default();
    let dev = format!(
        "{} / {}",
        micron_text(side["upper_um"].as_f64().unwrap_or_default(), shop_inch),
        micron_text(side["lower_um"].as_f64().unwrap_or_default(), shop_inch)
    );
    line(ui, &format!("{label} {class}"), tr!("ui.cam.calc_deviation_tip"), &dev);
    let size = |k: &str| side[k].as_f64().map(|mm| length_text(mm, false, shop_inch, 5)).unwrap_or_default();
    line(ui, tr!("ui.cam.calc_size_range"), tr!("ui.cam.calc_size_range_tip"), &format!("{} - {}", size("min_mm"), size("max_mm")));
}

fn fits_tab(ui: &mut egui::Ui, c: &mut Calculators, shop_inch: bool) {
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.calc_size_tip"), |ui| ui_kit::expr_row(ui, tr!("ui.cam.calc_size"), &mut c.size));
    ui_kit::text_row(ui, tr!("ui.cam.calc_fit"), &mut c.fit, "H7/g6");
    let Some(answer) = &c.fits else {
        ui_kit::status_line(ui, tr!("ui.cam.calc_fit_start"), ui_kit::StatusTone::Dim);
        return;
    };
    let f = match answer {
        Ok(f) => f,
        Err(e) => {
            ui_kit::status_line(ui, e, ui_kit::StatusTone::Error);
            return;
        }
    };
    if let Some(h) = f.get("hole") {
        member(ui, h, tr!("ui.cam.calc_hole"), shop_inch);
    }
    if let Some(s) = f.get("shaft") {
        member(ui, s, tr!("ui.cam.calc_shaft"), shop_inch);
    }
    if let Some(kind) = f["kind"].as_str() {
        let kind = match kind {
            "clearance" => tr!("ui.cam.calc_clearance_fit"),
            "transition" => tr!("ui.cam.calc_transition_fit"),
            _ => tr!("ui.cam.calc_interference_fit"),
        };
        line(ui, tr!("ui.cam.calc_fit_kind"), tr!("ui.cam.calc_fit_kind_tip"), kind);
        let text = format!(
            "{} / {}",
            micron_text(f["min_clearance_um"].as_f64().unwrap_or_default(), shop_inch),
            micron_text(f["max_clearance_um"].as_f64().unwrap_or_default(), shop_inch)
        );
        line(ui, tr!("ui.cam.calc_clearance"), tr!("ui.cam.calc_clearance_tip"), &text);
    }
}

/// Draw the window when it is open. Called once per frame.
pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    crate::manufacture_window::in_shop_unit(app, |app| show_in_unit(app, ctx));
}

fn show_in_unit(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(mut c) = app.manufacture_calc.take() else { return };
    refresh(app, &mut c);
    let shop_inch = inch(app);
    let tabs = [tr!("ui.cam.calc_thread_tab"), tr!("ui.cam.calc_fits_tab")];
    let (closed, action) = ui_kit::Window::new(egui::Id::unique("sc_cam_calculators"), "measure", tr!("cmd.cam.calculators"))
        .fields()
        .actions("", tr!("ui.close"), None)
        .show(ctx, true, |ui| {
            ui_kit::segmented(ui, &mut c.tab, &tabs, Default::default());
            if c.tab == 0 {
                thread_tab(ui, &mut c, shop_inch);
            } else {
                fits_tab(ui, &mut c, shop_inch);
            }
        });
    if closed || action != ui_kit::Action::None {
        return;
    }
    app.manufacture_calc = Some(c);
}

#[cfg(test)]
#[path = "manufacture_calc_tests.rs"]
mod tests;
