//! ISO 286 values: the published limits of common classes, the Δ rule, the fit of H7/g6, the
//! standard's formulas run against the entered rows, and the refusals.
//!
//! Which values are derived and which entered: every expected value below is worked from the
//! standard's rules in its comment, out of the rows entered in `src/table.rs` (ISO 286-1:2010
//! Tables 1 to 3). The tests in "the formulas" re-derive those rows from ISO 286-1's formulas, so
//! where a formula holds, the entered row is checked against it; where the standard's table
//! departs from its own formula (sizes up to 3 mm, IT6 over 3 to 6 mm, c up to 40 mm, the p and s
//! allowances, b over 140 to 160 mm, t over 24 to 30 mm), the row stands as entered and the test
//! lists it as an exception. The expected limits were also compared with a second published copy
//! of ISO 286-2 (the `isofits` 1.0 data set, MIT, 1480 cells of 74 classes from 3 to 400 mm):
//! every cell agrees except three misprints in that copy (E7 over 315 mm, K6 over 6 to 10 mm, f6
//! over 120 to 180 mm) and js/JS of odd tolerances, which it gives as ±IT/2 exactly, as here.

#![expect(
    clippy::disallowed_methods,
    reason = "the standard's formulas against whole-micrometre rows: a last bit of the platform's libm changes nothing"
)]

use solidcraft_iso_fits::{Class, FitKind, FitsError, Grade, deviations, fit, mm_from_inch, parse_fit, standard_tolerance};

fn dev(class: &str, mm: f64) -> (f64, f64) {
    let class = Class::parse(class).unwrap_or_else(|e| panic!("{class}: {e}"));
    let d = deviations(class, mm).unwrap_or_else(|e| panic!("{class} at {mm}: {e}"));
    (d.upper, d.lower)
}

const SIZES: [f64; 6] = [3.0, 10.0, 25.0, 80.0, 250.0, 500.0];

#[test]
fn hole_h7() {
    // H: EI = 0, ES = IT7 of the main step (≤3, 6-10, 18-30, 50-80, 180-250, 400-500).
    let it7 = [10.0, 15.0, 21.0, 30.0, 46.0, 63.0];
    for (mm, t) in SIZES.iter().zip(it7) {
        assert_eq!(dev("H7", *mm), (t, 0.0), "H7 at {mm}");
    }
}

#[test]
fn shafts_g6_h6_k6_p6_s6() {
    // es = -g, ei = es - IT6. g: 2, 5, 7, 10, 15, 20; IT6: 6, 9, 13, 19, 29, 40.
    let g6 = [(-2.0, -8.0), (-5.0, -14.0), (-7.0, -20.0), (-10.0, -29.0), (-15.0, -44.0), (-20.0, -60.0)];
    // h: es = 0.
    let h6 = [(0.0, -6.0), (0.0, -9.0), (0.0, -13.0), (0.0, -19.0), (0.0, -29.0), (0.0, -40.0)];
    // k at IT4-7: ei = 0, 1, 2, 2, 4, 5; es = ei + IT6.
    let k6 = [(6.0, 0.0), (10.0, 1.0), (15.0, 2.0), (21.0, 2.0), (33.0, 4.0), (45.0, 5.0)];
    // p: ei = 6, 15, 22, 32, 50, 68.
    let p6 = [(12.0, 6.0), (24.0, 15.0), (35.0, 22.0), (51.0, 32.0), (79.0, 50.0), (108.0, 68.0)];
    // s on the intermediate steps (≤3, 6-10, 24-30, 65-80, 225-250, 450-500): 14, 23, 35, 59, 140, 252.
    let s6 = [(20.0, 14.0), (32.0, 23.0), (48.0, 35.0), (78.0, 59.0), (169.0, 140.0), (292.0, 252.0)];
    for (i, mm) in SIZES.iter().enumerate() {
        assert_eq!(dev("g6", *mm), g6[i], "g6 at {mm}");
        assert_eq!(dev("h6", *mm), h6[i], "h6 at {mm}");
        assert_eq!(dev("k6", *mm), k6[i], "k6 at {mm}");
        assert_eq!(dev("p6", *mm), p6[i], "p6 at {mm}");
        assert_eq!(dev("s6", *mm), s6[i], "s6 at {mm}");
    }
}

#[test]
fn hole_f8_mirrors_the_shaft_letter() {
    // F: EI = -es(f) = 6, 13, 20, 30, 50, 68; ES = EI + IT8 (14, 22, 33, 46, 72, 97).
    let f8 = [(20.0, 6.0), (35.0, 13.0), (53.0, 20.0), (76.0, 30.0), (122.0, 50.0), (165.0, 68.0)];
    for (mm, want) in SIZES.iter().zip(f8) {
        assert_eq!(dev("F8", *mm), want, "F8 at {mm}");
    }
}

#[test]
fn holes_k_to_zc_take_the_delta_rule() {
    // At 25 mm (18-30): Δ for IT7 = IT7 - IT6 = 21 - 13 = 8.
    assert_eq!(dev("K7", 25.0), (6.0, -15.0)); // ES = -2 + 8
    assert_eq!(dev("M7", 25.0), (0.0, -21.0)); // ES = -8 + 8
    assert_eq!(dev("N7", 25.0), (-7.0, -28.0)); // ES = -15 + 8
    assert_eq!(dev("P7", 25.0), (-14.0, -35.0)); // ES = -22 + 8
    // At 80 mm (65-80): Δ = 30 - 19 = 11. R: -43 + 11; S: -59 + 11.
    assert_eq!(dev("R7", 80.0), (-32.0, -62.0));
    assert_eq!(dev("S7", 80.0), (-48.0, -78.0));
    // Coarser than the Δ grades the shaft's value is mirrored: P8 at 25 mm is -22, IT8 33.
    assert_eq!(dev("P8", 25.0), (-22.0, -55.0));
    // M coarser than IT8 is -m, N coarser than IT8 is 0 above 3 mm.
    assert_eq!(dev("M9", 25.0), (-8.0, -60.0));
    assert_eq!(dev("N9", 25.0), (0.0, -52.0));
    // Up to 3 mm Δ is 0: K7 0, N7 -4.
    assert_eq!(dev("K7", 3.0), (0.0, -10.0));
    assert_eq!(dev("N7", 3.0), (-4.0, -14.0));
    // The footnote value: M6 over 250 to 315 mm is -9, IT6 32.
    assert_eq!(dev("M6", 300.0), (-9.0, -41.0));
}

#[test]
fn j_and_js() {
    // js and JS are ±IT/2: js7 at 25 mm is ±10.5.
    assert_eq!(dev("js7", 25.0), (10.5, -10.5));
    assert_eq!(dev("JS6", 80.0), (9.5, -9.5));
    // j6 at 25 mm: ei = -4, es = -4 + 13. J7 at 25 mm: ES = +12, EI = 12 - 21.
    assert_eq!(dev("j6", 25.0), (9.0, -4.0));
    assert_eq!(dev("J7", 25.0), (12.0, -9.0));
}

#[test]
fn fit_h7_g6_at_25() {
    let (hole, shaft) = parse_fit("H7/g6").expect("reads");
    let f = fit(hole, shaft, 25.0).expect("fit");
    // Hole +21/0, shaft -7/-20: largest clearance 21 + 20 = 41, smallest 0 + 7 = 7.
    assert_eq!(f.kind, FitKind::Clearance);
    assert_eq!((f.max_clearance, f.min_clearance), (41.0, 7.0));
    // H7/k6: hole +21/0, shaft +15/+2: 19 to -15, a transition fit.
    let (hole, shaft) = parse_fit("H7/k6").expect("reads");
    assert_eq!(fit(hole, shaft, 25.0).expect("fit").kind, FitKind::Transition);
    // H7/s6: shaft +48/+35: -14 to -48, interference.
    let (hole, shaft) = parse_fit("H7/s6").expect("reads");
    let f = fit(hole, shaft, 25.0).expect("fit");
    assert_eq!(f.kind, FitKind::Interference);
    assert_eq!((f.max_clearance, f.min_clearance), (-14.0, -48.0));
}

#[test]
fn an_inch_size_is_worked_in_mm() {
    // 1.000 in = 25.4 mm, in the 24-30 step: H7 is +21/0 µm.
    assert_eq!(dev("H7", mm_from_inch(1.0)), (21.0, 0.0));
}

#[test]
fn step_limits_belong_to_the_lower_step() {
    // 30 mm is "over 18 up to and including 30"; 30.001 is in the next step.
    assert_eq!(standard_tolerance(Grade::It(7), 30.0), Ok(21.0));
    assert_eq!(standard_tolerance(Grade::It(7), 30.001), Ok(25.0));
}

#[test]
fn the_coarse_grades_are_ten_times_five_finer() {
    // IT12 = 10 IT7 ... IT18 = 10 IT13 = 100 IT8. At 25 mm: IT12 210, IT18 3300.
    assert_eq!(standard_tolerance(Grade::It(12), 25.0), Ok(210.0));
    assert_eq!(standard_tolerance(Grade::It(18), 25.0), Ok(3300.0));
    // Above 500 mm: IT7 at 1000 mm (800-1000) is 90.
    assert_eq!(standard_tolerance(Grade::It(7), 1000.0), Ok(90.0));
    assert_eq!(dev("h7", 1000.0), (0.0, -90.0));
}

/// The formulas of ISO 286-1 against the entered rows, so a mistyped value shows.
mod the_formulas {
    use super::*;

    const MAIN: [(f64, f64); 21] = [
        (0.0, 3.0),
        (3.0, 6.0),
        (6.0, 10.0),
        (10.0, 18.0),
        (18.0, 30.0),
        (30.0, 50.0),
        (50.0, 80.0),
        (80.0, 120.0),
        (120.0, 180.0),
        (180.0, 250.0),
        (250.0, 315.0),
        (315.0, 400.0),
        (400.0, 500.0),
        (500.0, 630.0),
        (630.0, 800.0),
        (800.0, 1000.0),
        (1000.0, 1250.0),
        (1250.0, 1600.0),
        (1600.0, 2000.0),
        (2000.0, 2500.0),
        (2500.0, 3150.0),
    ];

    /// The geometric mean of a step, the first step counted from 1 mm.
    fn mean(lo: f64, hi: f64) -> f64 {
        (lo.max(1.0) * hi).sqrt()
    }

    #[test]
    fn standard_tolerances_follow_the_tolerance_unit() {
        // IT = k i, i = 0.45 ∛D + 0.001 D up to 500 mm, I = 0.004 D + 2.1 above; k = 7, 10, 16,
        // 25, 40, 64, 100 for IT5 to IT11. The table rounds, so within 6 % (or 0.5 µm).
        // Exceptions the standard's table makes: the step up to 3 mm, and IT6 over 3 to 6 mm (8).
        let k = [(5, 7.0), (6, 10.0), (7, 16.0), (8, 25.0), (9, 40.0), (10, 64.0), (11, 100.0)];
        for (lo, hi) in MAIN.iter().skip(1) {
            let d = mean(*lo, *hi);
            let unit = if *hi <= 500.0 { 0.45 * d.cbrt() + 0.001 * d } else { 0.004 * d + 2.1 };
            for (grade, factor) in k {
                if grade == 6 && *hi == 6.0 {
                    continue;
                }
                let t = standard_tolerance(Grade::It(grade), *hi).expect("value");
                let f = factor * unit;
                assert!((f - t).abs() <= (0.06 * t).max(0.5), "IT{grade} at {hi}: table {t}, formula {f}");
            }
        }
    }

    #[test]
    fn finest_grades_follow_their_formulas() {
        // IT01 = 0.3 + 0.008 D, IT0 = 0.5 + 0.012 D, rounded to 0.1 µm below 1 µm and to 0.5 above.
        for (lo, hi) in MAIN.iter().skip(8).take(5) {
            let d = mean(*lo, *hi);
            for (grade, f) in [(Grade::It01, 0.3 + 0.008 * d), (Grade::It0, 0.5 + 0.012 * d)] {
                let t = standard_tolerance(grade, *hi).expect("value");
                assert!((f - t).abs() <= 0.5, "IT{grade} at {hi}: table {t}, formula {f}");
            }
        }
    }

    /// A shaft's fundamental deviation at the top of a step, as its size (positive).
    fn fundamental(letter: &str, mm: f64) -> f64 {
        let class = Class::parse(&format!("{letter}7")).expect("class");
        let d = deviations(class, mm).expect("value");
        if "abcdefgh".contains(letter) && letter.len() == 1 { -d.upper } else { d.lower }
    }

    const INTERMEDIATE: [(f64, f64); 25] = [
        (0.0, 3.0),
        (3.0, 6.0),
        (6.0, 10.0),
        (10.0, 14.0),
        (14.0, 18.0),
        (18.0, 24.0),
        (24.0, 30.0),
        (30.0, 40.0),
        (40.0, 50.0),
        (50.0, 65.0),
        (65.0, 80.0),
        (80.0, 100.0),
        (100.0, 120.0),
        (120.0, 140.0),
        (140.0, 160.0),
        (160.0, 180.0),
        (180.0, 200.0),
        (200.0, 225.0),
        (225.0, 250.0),
        (250.0, 280.0),
        (280.0, 315.0),
        (315.0, 355.0),
        (355.0, 400.0),
        (400.0, 450.0),
        (450.0, 500.0),
    ];

    fn main_of(mm: f64) -> (f64, f64) {
        MAIN.iter().copied().find(|(_, hi)| mm <= *hi).unwrap_or((0.0, 3.0))
    }

    fn it(grade: u8, mm: f64) -> f64 {
        standard_tolerance(Grade::It(grade), mm).expect("value")
    }

    #[test]
    fn shaft_deviations_follow_their_formulas() {
        // ISO 286-1's formulas for the shaft deviations (µm, D the step's geometric mean: the
        // intermediate step for a, b and t to zc, the main step otherwise), within 4 % or 1 µm
        // of the table. The exceptions are steps the standard's table sets by hand: up to 3 mm
        // for g, m, n; up to 14 mm for u, x, z, za; up to 6 mm for zb, zc; b over 140 to 160 mm;
        // t over 24 to 30 mm. c up to 40 mm and the p and s allowances have no single formula.
        type Formula = fn(f64, f64) -> f64;
        let cases: [(&str, f64, Formula); 15] = [
            ("a", 0.0, |d, _| if d <= 120.0 { 265.0 + 1.3 * d } else { 3.5 * d }),
            ("b", 0.0, |d, _| if d <= 160.0 { 140.0 + 0.85 * d } else { 1.8 * d }),
            ("d", 0.0, |d, _| 16.0 * d.powf(0.44)),
            ("e", 0.0, |d, _| 11.0 * d.powf(0.41)),
            ("f", 0.0, |d, _| 5.5 * d.powf(0.41)),
            ("g", 3.0, |d, _| 2.5 * d.powf(0.34)),
            ("k", 0.0, |d, _| 0.6 * d.cbrt()),
            ("m", 3.0, |_, mm| it(7, mm) - it(6, mm)),
            ("n", 3.0, |d, _| 5.0 * d.powf(0.34)),
            ("t", 30.0, |d, mm| it(7, mm) + 0.63 * d),
            ("u", 14.0, |d, mm| it(7, mm) + d),
            ("x", 14.0, |d, mm| it(7, mm) + 1.6 * d),
            ("z", 14.0, |d, mm| it(7, mm) + 2.5 * d),
            ("za", 10.0, |d, mm| it(8, mm) + 3.15 * d),
            ("zc", 6.0, |d, mm| it(10, mm) + 5.0 * d),
        ];
        let intermediate = ["a", "b", "t", "u", "x", "z", "za", "zb", "zc"];
        for (letter, from, formula) in cases {
            for (lo, hi) in INTERMEDIATE {
                if lo < from || (letter == "b" && hi == 160.0) {
                    continue;
                }
                let (mlo, mhi) = if intermediate.contains(&letter) { (lo, hi) } else { main_of(hi) };
                let f = formula(mean(mlo, mhi), hi);
                let t = fundamental(letter, hi);
                assert!((f - t).abs() <= (0.04 * t).max(1.0), "{letter} at {hi}: table {t}, formula {f}");
            }
        }
        // zb and s from their steps on: zb = IT9 + 4 D, s = IT7 + 0.4 D above 50 mm.
        for (lo, hi) in INTERMEDIATE.iter().skip(2) {
            let d = mean(*lo, *hi);
            let (zb, t) = (it(9, *hi) + 4.0 * d, fundamental("zb", *hi));
            assert!((zb - t).abs() <= (0.04 * t).max(1.0), "zb at {hi}: table {t}, formula {zb}");
            if *lo >= 50.0 {
                let (s, t) = (it(7, *hi) + 0.4 * d, fundamental("s", *hi));
                assert!((s - t).abs() <= (0.04 * t).max(1.0), "s at {hi}: table {t}, formula {s}");
            }
        }
    }
}

#[test]
fn refusals_name_the_limit() {
    let refused = |class: &str, mm: f64| match deviations(Class::parse(class).expect("class"), mm) {
        Err(FitsError::NotInStandard { why, .. }) => why,
        other => panic!("{class} at {mm}: {other:?}"),
    };
    assert_eq!(refused("g6", 600.0), "the deviation tables here go up to 500 mm");
    assert_eq!(refused("cd7", 20.0), "cd, ef and fg are given up to 10 mm only");
    assert_eq!(refused("t6", 20.0), "the standard leaves this size empty for the letter");
    assert_eq!(refused("a11", 0.5), "a and b are not used up to 1 mm");
    assert_eq!(refused("h14", 0.5), "IT14 to IT18 are not used up to 1 mm");
    assert_eq!(refused("h01", 600.0), "IT01 and IT0 are given up to 500 mm only");
    assert_eq!(refused("j8", 25.0), "j8 is given up to 3 mm only");
    assert_eq!(refused("K9", 25.0), "K coarser than IT8 is given up to 3 mm only");
    assert_eq!(refused("P2", 25.0), "Δ is given for grades 3 to 8 only");
    assert!(matches!(standard_tolerance(Grade::It(7), 4000.0), Err(FitsError::Size { .. })));
    assert!(matches!(standard_tolerance(Grade::It(7), f64::NAN), Err(FitsError::Size { .. })));
    assert!(matches!(standard_tolerance(Grade::It(7), 0.0), Err(FitsError::Size { .. })));
}

#[test]
fn hostile_text_never_panics() {
    for text in ["", "H", "7", "Hg7", "h19", "H00", "q7", "H7/", "/g6", "g6/H7", "Ü7", "zzzzzzzzzz9", "H07", "JS-1"] {
        assert!(Class::parse(text).is_err() || parse_fit(text).is_err(), "{text}");
    }
    assert!(parse_fit("H7/g6").is_ok());
    assert!(Class::parse("ZC11").is_ok());
    assert!(Class::parse("js01").is_ok());
}
