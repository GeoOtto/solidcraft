//! The shop calculators: thread figures as the standard gives them, ISO 286 fits worked by hand.

use serde_json::Value;
use solidcraft_derive::json;

use crate::Session;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn refused(s: &mut Session, id: &str, params: Value) -> String {
    match s.execute(id, &params) {
        Ok(v) => panic!("{id} {params} should be refused, gave {v}"),
        Err(e) => e.to_string(),
    }
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

#[test]
fn an_inch_thread_gives_its_limits_in_inches_as_the_standard_writes_them() {
    let mut s = Session::default();
    let t = run(&mut s, "cam.thread_calc", json!({"designation": "1/4-20 UNC-2A"}))["thread"].clone();
    assert_eq!(t["unit"], "in");
    assert!(close(num(&t["pitch"]), 0.05, 1e-12), "{t}");
    assert!(close(num(&t["tpi"]), 20.0, 1e-9), "{t}");
    assert_eq!(t["class"]["side"], "external");
    // ASME B1.1, 1/4-20 UNC-2A: major 0.2489 / 0.2408, pitch 0.2164 / 0.2127, held in inches.
    let l = &t["limits"];
    assert!(close(num(&l["major_max"]), 0.2489, 1e-9), "{l}");
    assert!(close(num(&l["major_min"]), 0.2408, 1e-9), "{l}");
    assert!(close(num(&l["pitch_max"]), 0.2164, 1e-9), "{l}");
    assert!(close(num(&l["pitch_min"]), 0.2127, 1e-9), "{l}");
    // Best wire 0.57735 × pitch for 60°.
    assert!(close(num(&t["wires"]["best"]), 0.05 / 3f64.sqrt(), 1e-9), "{t}");
    assert!(t["wires"]["note"].as_str().is_some_and(|n| n.contains("lead-angle")), "{t}");
}

#[test]
fn a_metric_thread_gives_its_pitch_and_bolt_limits_in_mm() {
    let mut s = Session::default();
    let t = run(&mut s, "cam.thread_calc", json!({"designation": "M8x1.25-6g"}))["thread"].clone();
    assert_eq!(t["unit"], "mm");
    assert!(close(num(&t["pitch"]), 1.25, 1e-12), "{t}");
    assert!(t.get("tpi").is_none(), "{t}");
    // ISO 965: 6g has a 28 µm allowance at 1.25 pitch, so the major max is 7.972.
    assert!(close(num(&t["limits"]["major_max"]), 7.972, 1e-9), "{t}");
}

#[test]
fn a_tapped_hole_gives_its_drill_and_percent_both_ways() {
    let mut s = Session::default();
    let t = run(&mut s, "cam.thread_calc", json!({"designation": "1/4-20 UNC-2B", "percent": 75}))["thread"].clone();
    // The handbook's #7 drill, 0.201".
    assert!(close(num(&t["tap_drill"]["diameter_mm"]), 0.201 * 25.4, 1e-6), "{t}");
    assert_eq!(t["tap_drill"]["from_inch_table"], true);
    let d_in = num(&t["for_percent"]["diameter"]);
    let d_mm = num(&t["for_percent"]["diameter_mm"]);
    assert!(close(d_mm, d_in * 25.4, 1e-9), "{t}");
    // The drill for 75 % gives 75 % back.
    let back = run(&mut s, "cam.thread_calc", json!({"designation": "1/4-20 UNC-2B", "drill": d_mm}))["thread"].clone();
    assert!(close(num(&back["drill"]["percent"]), 75.0, 1e-6), "{back}");
    assert!(num(&back["drill"]["mill_depth"]) > 0.0, "{back}");
}

#[test]
fn a_fit_gives_both_members_and_its_clearances() {
    let mut s = Session::default();
    let f = run(&mut s, "cam.fit_lookup", json!({"size": 25, "fit": "H7/g6"}))["fit"].clone();
    // ISO 286 at 18-30 mm: H7 0/+21, g6 −7/−20; clearance 7 to 41 µm.
    assert!(close(num(&f["hole"]["upper_um"]), 21.0, 1e-9) && close(num(&f["hole"]["lower_um"]), 0.0, 1e-9), "{f}");
    assert!(close(num(&f["shaft"]["upper_um"]), -7.0, 1e-9) && close(num(&f["shaft"]["lower_um"]), -20.0, 1e-9), "{f}");
    assert_eq!(f["kind"], "clearance");
    assert!(close(num(&f["max_clearance_um"]), 41.0, 1e-9) && close(num(&f["min_clearance_um"]), 7.0, 1e-9), "{f}");
    assert!(close(num(&f["hole"]["max_mm"]), 25.021, 1e-9), "{f}");
    let one = run(&mut s, "cam.fit_lookup", json!({"size": 25, "fit": "h6"}))["fit"].clone();
    assert!(one.get("hole").is_none() && close(num(&one["shaft"]["lower_um"]), -13.0, 1e-9), "{one}");
}

#[test]
fn a_size_on_a_range_boundary_belongs_to_the_lower_range() {
    let mut s = Session::default();
    // 30 mm is the top of 18-30 (IT7 21 µm); just above it is 30-50 (IT7 25 µm).
    let at = run(&mut s, "cam.fit_lookup", json!({"size": 30, "fit": "H7"}))["fit"].clone();
    let above = run(&mut s, "cam.fit_lookup", json!({"size": 30.001, "fit": "H7"}))["fit"].clone();
    assert!(close(num(&at["hole"]["upper_um"]), 21.0, 1e-9), "{at}");
    assert!(close(num(&above["hole"]["upper_um"]), 25.0, 1e-9), "{above}");
}

#[test]
fn bad_calculator_input_is_refused_with_its_reason() {
    let mut s = Session::default();
    assert!(refused(&mut s, "cam.thread_calc", json!({"designation": "  "})).contains("designation"));
    assert!(refused(&mut s, "cam.thread_calc", json!({"designation": "1/4-20 UNC", "percent": 0})).contains("percent"));
    assert!(refused(&mut s, "cam.thread_calc", json!({"designation": "1/4-20 UNC", "drill": -1})).contains("drill"));
    assert!(!refused(&mut s, "cam.thread_calc", json!({"designation": "not a thread"})).is_empty());
    assert!(refused(&mut s, "cam.fit_lookup", json!({"size": -1, "fit": "H7"})).contains("size"));
    assert!(refused(&mut s, "cam.fit_lookup", json!({"size": 10, "fit": "Q9/zz"})).contains("Q9"));
    assert!(!refused(&mut s, "cam.fit_lookup", json!({"size": 5000, "fit": "H7"})).is_empty());
}

#[test]
fn the_calculators_window_is_refused_headless() {
    let mut s = Session::default();
    assert!(refused(&mut s, "cam.calculators", json!({})).contains("cam.thread_calc"));
}

#[test]
fn hole_figures_work_from_the_basic_major_whatever_class_is_typed() {
    let mut s = Session::default();
    let percent = |s: &mut Session, d: &str| {
        let t = run(s, "cam.thread_calc", json!({"designation": d, "drill": 0.201 * 25.4}))["thread"].clone();
        let tap = num(&t["tap_drill"]["percent"]);
        (tap, num(&t["drill"]["percent"]), num(&t["drill"]["mill_depth"]))
    };
    let a = percent(&mut s, "1/4-20 UNC-2A");
    let b = percent(&mut s, "1/4-20 UNC-2B");
    let none = percent(&mut s, "1/4-20 UNC");
    assert_eq!(a, b, "a bolt class and a nut class give the hole the same figures");
    assert_eq!(a, none, "no class still gives the hole figures");
    // #7 drill (0.201) in 1/4-20 on the basic 0.250: 0.049 / (1.299038 × 0.05) = 75.4 %.
    assert!(close(a.1, 75.4, 0.5), "{a:?}");
    assert!(close(a.0, a.1, 1e-6), "the tap drill is the #7: {a:?}");
    assert!(close(a.2, (0.25 - 0.201) / 2.0, 1e-9), "{a:?}");
}
