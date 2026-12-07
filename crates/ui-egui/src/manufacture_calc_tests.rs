//! The Calculators window: it opens from its command, reads in the shop's unit, and shows an inch
//! thread's limits as the standard writes them.

use serde_json::Value;

use super::*;
use crate::scenario::Harness;

fn harness_in_inches() -> Harness {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.preferences.default_units = "in".into();
    h
}

/// Type into the window, then let a frame ask again.
fn typed(h: &mut Harness, set: impl FnOnce(&mut Calculators)) {
    set(h.app.manufacture_calc.as_mut().expect("the window is open"));
    h.frames(1);
}

fn calc(h: &Harness) -> &Calculators {
    h.app.manufacture_calc.as_ref().expect("the window is open")
}

fn answer(a: &Option<Result<Value, String>>) -> Value {
    match a {
        Some(Ok(v)) => v.clone(),
        other => panic!("no answer: {other:?}"),
    }
}

#[test]
fn the_command_opens_the_window_and_a_thread_reads_in_inches() {
    let mut h = harness_in_inches();
    h.app.start("cam.calculators");
    h.frames(1);
    assert!(h.app.manufacture_calc.is_some(), "Calculators opens its window");
    typed(&mut h, |c| c.designation = "1/4-20 UNC-2A".into());
    let t = answer(&calc(&h).thread);
    assert_eq!(t["unit"], "in");
    // 1/4-20 UNC-2A's major max is 0.2489 in the standard: shown so, never through mm.
    let major = t["limits"]["major_max"].as_f64().unwrap();
    assert_eq!(length_text(major, true, true, 4), "0.2489 in");
    assert_eq!(length_text(t["pitch"].as_f64().unwrap(), true, true, 4), "0.0500 in");
    // The wire figures come with the lead-angle note.
    assert!(t["wires"]["note"].as_str().is_some_and(|n| n.contains("lead-angle")), "{t}");
    // A drill typed in inches (#7, 0.201) goes to the engine in mm.
    typed(&mut h, |c| {
        c.designation = "1/4-20 UNC-2B".into();
        c.drill = "0.201".into();
    });
    let t = answer(&calc(&h).thread);
    assert!((t["drill"]["diameter_mm"].as_f64().unwrap() - 5.1054).abs() < 1e-9, "{t}");
    assert!(t["drill"]["percent"].as_f64().unwrap() > 60.0, "{t}");
}

#[test]
fn a_size_on_an_iso_boundary_belongs_to_the_lower_range_through_the_inch_box() {
    let mut h = harness_in_inches();
    h.app.start("cam.calculators");
    h.frames(1);
    let upper = |h: &mut Harness, size: &str| {
        let size = size.to_string();
        typed(h, |c| {
            c.size = size;
            c.fit = "H7".into();
        });
        answer(&calc(h).fits)["hole"]["upper_um"].as_f64().unwrap()
    };
    // 30 mm is the top of 18-30 mm (IT7 21 µm); above it is 30-50 mm (IT7 25 µm).
    assert_eq!(upper(&mut h, "30 mm"), 21.0);
    assert_eq!(upper(&mut h, "30.001 mm"), 25.0);
    // Bare numbers are inches: 1.1811 in is 29.99994 mm, 1.1812 in is 30.00248 mm.
    assert_eq!(upper(&mut h, "1.1811"), 21.0);
    assert_eq!(upper(&mut h, "1.1812"), 25.0);
}

#[test]
fn a_fit_shows_in_inches_with_microns_and_a_bad_fit_says_why() {
    let mut h = harness_in_inches();
    h.app.start("cam.calculators");
    h.frames(1);
    typed(&mut h, |c| {
        c.tab = 1;
        c.size = "25 mm".into();
        c.fit = "H7/g6".into();
    });
    let f = answer(&calc(&h).fits);
    assert_eq!(f["kind"], "clearance");
    assert_eq!(micron_text(f["hole"]["upper_um"].as_f64().unwrap(), true), "+0.00083 in (+21 µm)");
    assert_eq!(micron_text(f["shaft"]["lower_um"].as_f64().unwrap(), true), "-0.00079 in (-20 µm)");
    typed(&mut h, |c| c.fit = "Q9/zz".into());
    match &calc(&h).fits {
        Some(Err(e)) => assert!(e.contains("Q9"), "{e}"),
        other => panic!("a bad fit is refused: {other:?}"),
    }
    // Blank boxes ask nothing.
    typed(&mut h, |c| c.size.clear());
    assert!(calc(&h).fits.is_none());
}

#[test]
fn lengths_show_in_the_shop_unit_with_the_standards_figure_beside() {
    assert_eq!(length_text(7.972, false, true, 4), "0.3139 in (7.972 mm)");
    assert_eq!(length_text(0.2489, true, false, 4), "6.322 mm (0.2489 in)");
    assert_eq!(length_text(7.972, false, false, 4), "7.972 mm");
    assert_eq!(micron_text(0.0, false), "0.000 mm (0 µm)");
}
