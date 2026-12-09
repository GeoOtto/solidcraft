//! The shop calculators against values worked by hand from their formulas, and the named-thread
//! report against the app's thread service. Each expected value is derived in its comment; where
//! a published value is the same, the comment says where it is printed.

use solidcraft_cam_calc::{
    CalcError, best_wire, drill_for_percent, over_wires, percent_thread, pitch_diameter_from_wires, thread_mill_depth, thread_report, wire_range_60,
};
use solidcraft_kernel::backend::Solidcore;
use solidcraft_kernel_api::record::threads::{ThreadSide, ThreadUnit};

const K: Solidcore = Solidcore;
const A60: f64 = std::f64::consts::FRAC_PI_6;

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

#[test]
fn best_wire_and_measurement_over_wires() {
    // 1/4-20: p = 0.05 in. Best wire 0.57735 p = 0.028868 in. Basic pitch diameter
    // E = 0.25 - 0.649519 p = 0.217524; M = E - 0.866025 p + 3 w = 0.217524 - 0.043301 + 0.086603
    // = 0.260826 in (the 1/4-20 three-wire figure printed in shop wire tables, 0.2608).
    let w = best_wire(0.05, A60).unwrap();
    assert!(close(w, 0.028868, 1e-6), "{w}");
    let m = over_wires(0.25 - 0.649_519 * 0.05, 0.05, w, A60).unwrap();
    assert!(close(m, 0.260826, 1e-6), "{m}");
    // The inverse gives the pitch diameter back.
    assert!(close(pitch_diameter_from_wires(m, 0.05, w, A60).unwrap(), 0.25 - 0.649_519 * 0.05, 1e-12));
    // With the best wire on a 60° thread, M = E + 0.866025 p: the wires add exactly as much as
    // the flanks take away at the pitch line.
    assert!(close(over_wires(7.188, 1.25, best_wire(1.25, A60).unwrap(), A60).unwrap(), 7.188 + 0.866_025_4 * 1.25, 1e-6));
    // A 29° Acme thread (half angle 14.5°), p = 0.2 in: best wire p / (2 cos 14.5°) = 0.103290.
    assert!(close(best_wire(0.2, 14.5f64.to_radians()).unwrap(), 0.103_290, 1e-6));
    // Usable 60° wires for p = 1.5 mm: 0.757773 to 1.515545.
    let (lo, hi) = wire_range_60(1.5).unwrap();
    assert!(close(lo, 0.757_773, 1e-6) && close(hi, 1.515_544_5, 1e-6));
}

#[test]
fn percent_of_thread_and_the_drill_for_it() {
    // 1/4-20 with a #7 drill (0.201 in): 20 * (0.25 - 0.201) / 0.01299038 = 75.4 %, the 75 %
    // tap drill of the usual charts.
    let pct = percent_thread(0.25, 0.05, 0.201).unwrap();
    assert!(close(pct, 75.44, 0.01), "{pct}");
    // The drill for 75 %: 0.25 - 0.75 * 1.299038 * 0.05 = 0.201286 in.
    assert!(close(drill_for_percent(0.25, 0.05, 75.0).unwrap(), 0.201_286, 1e-6));
    // M8x1.25 at 75 %: 8 - 0.75 * 1.299038 * 1.25 = 6.782 mm (the 6.8 mm tap drill gives 1.2 / 1.623798 = 73.9 %).
    assert!(close(drill_for_percent(8.0, 1.25, 75.0).unwrap(), 6.782_152, 1e-6));
    assert!(close(percent_thread(8.0, 1.25, 6.8).unwrap(), 73.90, 0.01));
    // A thread mill from a 6.8 mm hole to the 8 mm major: 0.6 mm radial.
    assert!(close(thread_mill_depth(8.0, 6.8).unwrap(), 0.6, 1e-12));
}

#[test]
fn hostile_values_are_refused_not_computed() {
    for x in [f64::NAN, f64::INFINITY, 0.0, -1.0] {
        assert!(matches!(best_wire(x, A60), Err(CalcError::Value { .. })));
        assert!(matches!(best_wire(1.0, x), Err(CalcError::Value { .. })));
        assert!(matches!(over_wires(x, 1.0, 1.0, A60), Err(CalcError::Value { .. })));
        assert!(matches!(percent_thread(8.0, x, 6.8), Err(CalcError::Value { .. })));
    }
    assert!(matches!(drill_for_percent(8.0, 1.25, 120.0), Err(CalcError::Value { .. })));
    assert!(matches!(thread_mill_depth(8.0, 9.0), Err(CalcError::Value { .. })));
    assert!(matches!(best_wire(1.0, std::f64::consts::FRAC_PI_2), Err(CalcError::Value { .. })));
}

#[test]
fn a_unified_thread_from_the_thread_service() {
    // 1/4-20 UNC-2A: the service's pitch diameter limits are ASME B1.1's 0.2127 to 0.2164 in;
    // over the best wires (0.028868) that is E + 0.866025 * 0.05 = E + 0.043301:
    // 0.256001 to 0.259701 in.
    let r = thread_report(&K, "1/4-20 UNC-2A", None).unwrap();
    assert_eq!(r.unit, ThreadUnit::Inch);
    assert!(close(r.pitch, 0.05, 1e-12));
    let class = r.class.clone().unwrap();
    assert_eq!((class.name.as_str(), class.side), ("2A", ThreadSide::External));
    let l = r.limits.unwrap();
    let (lo, hi) = (l.pitch_min.unwrap(), l.pitch_max.unwrap());
    assert!(close(lo, 0.2127, 1e-9) && close(hi, 0.2164, 1e-9), "{lo} {hi}");
    let w = r.wires.unwrap();
    assert!(close(w.best, 0.028868, 1e-6));
    let (m_lo, m_hi) = w.over_best.unwrap();
    assert!(close(m_lo, 0.256001, 1e-6) && close(m_hi, 0.259701, 1e-6), "{m_lo} {m_hi}");
    assert!(w.range.is_some());
    // An external class has no tap drill; the tapped hole's class does.
    assert!(r.tap_drill.is_none());
    let hole = thread_report(&K, "1/4-20 UNC", Some("2B")).unwrap();
    assert!(hole.tap_drill.is_some());
}

#[test]
fn a_metric_thread_from_the_thread_service() {
    // M8x1.25-6g: ISO 965-2 gives the pitch diameter 7.042 to 7.160 mm. Best wire
    // 0.57735 * 1.25 = 0.721688 mm; over it, E + 1.082532: 8.124532 to 8.242532 mm.
    let r = thread_report(&K, "M8x1.25-6g", None).unwrap();
    assert_eq!(r.unit, ThreadUnit::Millimetre);
    // ISO's case is the side: 6g is the bolt's class, never the nut's 6G.
    assert_eq!(r.class.as_ref().map(|c| (c.name.as_str(), c.side)), Some(("6g", ThreadSide::External)));
    let nut = thread_report(&K, "M8x1.25", Some("6G")).unwrap();
    assert_eq!(nut.class.map(|c| c.side), Some(ThreadSide::Internal));
    let l = r.limits.unwrap();
    assert!(close(l.pitch_min.unwrap(), 7.042, 1e-9) && close(l.pitch_max.unwrap(), 7.160, 1e-9), "{l:?}");
    let w = r.wires.unwrap();
    assert!(close(w.best, 0.721_688, 1e-6));
    let (m_lo, m_hi) = w.over_best.unwrap();
    assert!(close(m_lo, 8.124_532, 1e-6) && close(m_hi, 8.242_532, 1e-6), "{m_lo} {m_hi}");
    // A class the thread does not have is refused by name.
    assert!(matches!(thread_report(&K, "M8x1.25", Some("9z")), Err(CalcError::NoClass { .. })));
    assert!(matches!(thread_report(&K, "not a thread", None), Err(CalcError::Thread(_))));
}
