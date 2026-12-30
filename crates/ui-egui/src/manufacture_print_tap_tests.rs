use serde_json::json;

use super::*;

/// A callout's row, matched to a hole of `modeled` mm.
fn row(text: &str, modeled: Option<(f64, &str)>) -> PrintRow {
    let mut row: PrintRow = serde_json::from_value(json!({"number": 79, "text": text})).unwrap();
    if let Some((size, status)) = modeled {
        let of =
            json!({"kind": "thread", "status": status, "count": 3, "candidates": [{"what": "hole", "size": size}, {"what": "hole", "size": 7.0}]});
        row.size = Some(serde_json::from_value(of).unwrap());
    }
    row
}

#[test]
fn a_tapped_holes_callout_gives_its_tap_drill_in_inches_and_mm() {
    crate::i18n::install();
    let says = |text: &str, modeled| line(&row(text, modeled));
    // The hole is modeled at the drill, to four places in inches.
    let m10 = Some("Tap drill .3346 [8.50 mm]".to_owned());
    for text in ["3X M10X1.5 TAP THRU", "M10x1.5-6H", "3X M10 X 1.5 TAP", "M10 TAP THRU"] {
        assert_eq!(says(text, Some((0.3346 * 25.4, "matched"))), m10, "{text}");
    }
    // Modeled at another size: both, each by its name.
    let differs = Some("Hole in the model .3937 [10.00 mm], usual tap drill .3346 [8.50 mm]".to_owned());
    assert_eq!(says("M10X1.5", Some((10.0, "matched"))), differs);
    // Which hole is meant isn't settled, or none was found: only the thread is known.
    for modeled in [None, Some((8.5, "several"))] {
        assert_eq!(says("M10X1.5", modeled), Some("Usual tap drill .3346 [8.50 mm]".to_owned()));
    }
    // 1/4-20's No. 7 drill.
    for text in ["4X 1/4-20 UNC-2B", "1/4-20 TAP .50 DEEP"] {
        assert_eq!(says(text, Some((0.201 * 25.4, "matched"))), Some("Tap drill .2010 [5.11 mm]".to_owned()), "{text}");
    }
    // An insert's hole is bigger than the plain thread's drill, so no usual one is given.
    for text in ["M10X1.5 HELICOIL", "M10X1.5 HELI-COIL 2D", "M10X1.5 STI TAP", "M10X1.5 KEENSERT", "M10X1.5 THD INSERT"] {
        assert_eq!(says(text, Some((10.4, "matched"))), Some("Hole in the model .4094 [10.40 mm]".to_owned()), "{text}");
        assert_eq!(says(text, None), None, "{text}");
    }
    assert!(says("M10X1.5 STILL TAP", None).is_some(), "a word that only starts like one");
    assert_eq!(says("8-32 UNC-2B", None).map(|l| l.starts_with("Usual tap drill .13")), Some(true), "a No. 8 written without its #");
}

#[test]
fn any_other_callout_gives_none() {
    for text in ["", "3X .257 THRU", "MATL: 6061-T6", "MAX", "M", "R.25", "1/4", "Ø.500 ±.001", "- X -"] {
        assert_eq!(line(&row(text, None)), None, "{text}");
    }
    let mut limits = row("2.500-12", Some((2.5, "matched")));
    limits.size.as_mut().unwrap().kind = "linear".to_owned();
    assert_eq!(line(&limits), None, "read as a length");
}
