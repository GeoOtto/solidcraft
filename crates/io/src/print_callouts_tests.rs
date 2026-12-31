use super::*;
use crate::print_read::TextSpan;

/// A span at `x, y` millimetres reading along `angle`, `size` mm, half an em a character.
fn span(text: &str, x: f64, y: f64, size: f64, angle: f64) -> TextSpan {
    let length = 0.5 * size * text.chars().count() as f64;
    let (s, c) = cad_geom::det::sin_cos(angle.to_radians());
    let end = [x + length * c, y + length * s];
    let (nx, ny) = (-s, c);
    TextSpan {
        text: text.to_owned(),
        at: [x, y],
        angle,
        size,
        length,
        corners: [
            [x - 0.2 * size * nx, y - 0.2 * size * ny],
            [end[0] - 0.2 * size * nx, end[1] - 0.2 * size * ny],
            [end[0] + 0.8 * size * nx, end[1] + 0.8 * size * ny],
            [x + 0.8 * size * nx, y + 0.8 * size * ny],
        ],
        group: None,
    }
}

fn page(spans: Vec<TextSpan>) -> PrintPage {
    PrintPage { number: 1, width_mm: 431.8, height_mm: 279.4, rotate: 0, spans, images: 0, skipped: Vec::new() }
}

fn read(spans: Vec<TextSpan>) -> Vec<Callout> {
    callouts(&page(spans), 1)
}

#[test]
fn a_hole_note_over_two_lines_with_its_count_is_one_callout() {
    // As a SolidWorks print gives it: the diameter and countersink signs are drawn as lines.
    let c =
        read(vec![span("2X", 100.0, 200.0, 3.0, 0.0), span(".182 THRU", 105.0, 200.0, 3.0, 0.0), span(".400 X 90\u{00B0}", 101.0, 195.5, 3.0, 0.0)]);
    assert_eq!(c.len(), 1, "{c:#?}");
    let h = &c[0];
    assert_eq!(h.kind, CalloutKind::Hole);
    assert_eq!(h.lines, ["2X .182 THRU", ".400 X 90\u{00B0}"]);
    assert_eq!(h.count, Some(2));
    assert_eq!(h.value, Some(0.182));
    assert_eq!(h.places, Some(3));
    assert!(h.thru);
    assert_eq!(h.countersink, Some([Some(0.400), Some(90.0)]));
    assert!(!h.diameter_sign);
}

#[test]
fn values_stacked_one_under_another_stay_apart() {
    // Ordinate dimensions: values alone on lines close together are separate callouts.
    let c = read(vec![
        span("4.625", 50.0, 100.0, 3.0, 90.0),
        span(".210", 55.0, 100.0, 3.0, 90.0),
        span("1.500", 200.0, 50.0, 3.0, 0.0),
        span(".750", 200.0, 45.0, 3.0, 0.0),
    ]);
    assert_eq!(c.len(), 4, "{c:#?}");
    assert!(c.iter().all(|c| c.kind == CalloutKind::Dimension));
    let turned: Vec<f64> = c.iter().filter(|c| c.angle == 90.0).filter_map(|c| c.value).collect();
    assert_eq!(turned.len(), 2);
}

#[test]
fn a_tolerance_written_on_the_sizes_own_line_is_read() {
    let one = |text: &str| {
        let c = read(vec![span(text, 100.0, 100.0, 3.0, 0.0)]);
        assert_eq!(c.len(), 1, "{text}: {c:#?}");
        (c[0].kind, c[0].value, c[0].places, c[0].deviations)
    };
    let size = |value, places, deviations| (CalloutKind::Dimension, Some(value), Some(places), Some(deviations));
    assert_eq!(one("1.575 +.005 -.002"), size(1.575, 3, [0.005, -0.002]));
    assert_eq!(one("1.575 -.002 +.005"), size(1.575, 3, [0.005, -0.002]));
    assert_eq!(one("1.575+.005/-.002"), size(1.575, 3, [0.005, -0.002]));
    // Both on one side of the size.
    assert_eq!(one("1.575 +.005 +.002"), size(1.575, 3, [0.005, 0.002]));
    for text in ["2.362 \u{00B1}.005", "2.362\u{00B1}.005", "2.362 \u{00B1} .005", "2.362 +/-.005", "2.362+/- .005"] {
        assert_eq!(one(text), size(2.362, 3, [0.005, -0.005]), "{text}");
    }
    // A dash is no sign on its own, and one signed number is not a tolerance.
    assert_eq!((one("1-1/2").1, one("1-1/2").3), (Some(1.5), None));
    assert_eq!(one("1/4-20 UNC-2B").3, None);
    assert_eq!((one("2.362 +.005").1, one("2.362 +.005").3), (Some(2.362), None));
    // Past a mixed fraction's second half, the value in the other unit, or TYP.
    assert_eq!((one("1 3/4 \u{00B1}.01").1, one("1 3/4 \u{00B1}.01").3), (Some(1.75), Some([0.01, -0.01])));
    assert_eq!(one("2.362 [60.0] \u{00B1}.005"), size(2.362, 3, [0.005, -0.005]));
    assert_eq!(one("2.362 TYP \u{00B1}.005"), size(2.362, 3, [0.005, -0.005]));
    // The other unit's own tolerance is not this one's.
    assert_eq!(one("2.362 [60.0\u{00B1}0.1]").3, None);
}

/// A tolerance after a second number is that number's: never put on the first, where a wide one
/// would pass a size that is out.
#[test]
fn a_tolerance_belongs_to_the_number_before_it() {
    let one = |text: &str| {
        let c = read(vec![span(text, 100.0, 100.0, 3.0, 0.0)]);
        assert_eq!(c.len(), 1, "{text}: {c:#?}");
        c.into_iter().next().unwrap()
    };
    for text in [".03 X 45\u{00B0}\u{00B1}1\u{00B0}", ".03 X 45\u{00B0} \u{00B1}1\u{00B0}"] {
        let c = one(text);
        assert_eq!((c.kind, c.value, c.degrees, c.deviations), (CalloutKind::Chamfer, Some(0.03), Some(45.0), None), "{text}");
    }
    let holes = [
        "\u{00D8}.250 .50\u{00B1}.01 DEEP",
        "\u{00D8}.250 .50 \u{00B1}.01 DEEP",
        "\u{00D8}.250 .50 +.01 -.00 DEEP",
        "\u{00D8}.250 \u{21A7}.50\u{00B1}.01",
        "\u{00D8}.250 \u{21A7} .50 \u{00B1}.01",
    ];
    for text in holes {
        let c = one(text);
        assert_eq!((c.kind, c.value, c.depth, c.deviations), (CalloutKind::Hole, Some(0.25), Some(0.5), None), "{text}");
    }
    let c = one("\u{00D8}.250\u{00B1}.002 .50\u{00B1}.01 DEEP");
    assert_eq!((c.value, c.depth, c.deviations), (Some(0.25), Some(0.5), Some([0.002, -0.002])));
    let c = one("CBORE \u{00D8}.500\u{00B1}.005 .25 \u{00B1}.01 DEEP");
    assert_eq!(c.counterbore, Some([Some(0.5), Some(0.25)]));
    for text in ["45\u{00B0}\u{00B1}1\u{00B0}", "45\u{00B0} \u{00B1}1\u{00B0}"] {
        let c = one(text);
        assert_eq!((c.kind, c.value, c.deviations), (CalloutKind::Angle, Some(45.0), Some([1.0, -1.0])), "{text}");
    }
}

/// A bore's size with a frame under it is still the bore's size: the frame, and a tolerance given in
/// words, are kept as printed for a person to check. A frame alone, or by a length, is a frame.
#[test]
fn a_frame_with_a_holes_size_leaves_it_a_size() {
    let one = |text: &str| {
        let c = read(vec![span(text, 40.0, 100.0, 3.0, 0.0)]);
        assert_eq!(c.len(), 1, "{text}: {c:#?}");
        c[0].clone()
    };
    let c = one("\u{2300}14.00 [.551] TO DEPTH SHOWN (2) HOLES INLINE W/IN 0.10 [.004] \u{27C2} 0.08 [.003] -A-");
    assert_eq!((c.kind, c.value, c.bracketed, c.count), (CalloutKind::Hole, Some(14.0), Some(0.551), Some(2)));
    assert_eq!((c.deviations, c.depth), (None, None));
    assert_eq!(c.tolerances_left, ["INLINE W/IN 0.10 [.004]", "\u{27C2} 0.08 [.003] -A-"]);
    let c = one("4X \u{2300}.281 THRU \u{2316} \u{2300}.014 A B C");
    assert_eq!((c.kind, c.value, c.count), (CalloutKind::Hole, Some(0.281), Some(4)));
    assert_eq!(c.tolerances_left, ["\u{2316} \u{2300}.014 A B C"]);
    let c = one("\u{2300}.500 \u{00B1}.001 \u{232D} .0005");
    assert_eq!((c.kind, c.value, c.deviations), (CalloutKind::Dimension, Some(0.5), Some([0.001, -0.001])));
    assert_eq!(c.tolerances_left, ["\u{232D} .0005"]);
    for text in ["\u{2316} \u{2300}.014 A B C", "2X \u{2316} \u{2300}.014 A", "1.500 \u{27C2} .002 A"] {
        assert_eq!(one(text).kind, CalloutKind::Gdt, "{text}");
        assert!(one(text).tolerances_left.is_empty(), "{text}");
    }
    assert!(one("\u{2300}.250 WITHIN THE POCKET").tolerances_left.is_empty());
    // A counterbore under the frame is the hole's, and no part of it.
    let under = |k: f64, text: &str| span(text, 100.0, 200.0 - 4.5 * k, 3.0, 0.0);
    let c =
        read(vec![under(0.0, "4X \u{2300}.281 THRU"), under(1.0, "\u{2316} \u{2300}.014 A B C"), under(2.0, "\u{2334} \u{2300}.438 \u{21A7}.250")]);
    assert_eq!(c.len(), 1, "{c:#?}");
    assert_eq!(c[0].tolerances_left, ["\u{2316} \u{2300}.014 A B C"]);
    assert_eq!(c[0].counterbore, Some([Some(0.438), Some(0.25)]));
}

/// A printed tolerance that is not the size's own is kept as printed, so the row can say so.
#[test]
fn a_tolerance_that_is_not_the_sizes_is_kept_as_printed() {
    let left = |text: &str| {
        let c = read(vec![span(text, 100.0, 100.0, 3.0, 0.0)]);
        assert_eq!(c.len(), 1, "{text}: {c:#?}");
        (c[0].deviations, c[0].tolerances_left.clone())
    };
    assert_eq!(left(".03 X 45\u{00B0}\u{00B1}1\u{00B0}"), (None, vec!["\u{00B1}1\u{00B0}".to_owned()]));
    assert_eq!(left("\u{00D8}.250\u{00B1}.002 .50 \u{00B1}.01 DEEP"), (Some([0.002, -0.002]), vec!["\u{00B1}.01".to_owned()]));
    assert_eq!(left("\u{00D8}.250 .50 +.01 -.00 DEEP"), (None, vec!["+.01 -.00".to_owned()]));
    // Half of a pair.
    assert_eq!(left("2.362 +.005"), (None, vec!["+.005".to_owned()]));
    // A zero needs no sign.
    assert_eq!(left("1.575 +.005 .000"), (Some([0.005, 0.0]), vec![]));
    assert_eq!(left("1.575 +.005/.000"), (Some([0.005, 0.0]), vec![]));
    assert_eq!(left("30 0 -0.1"), (Some([0.0, -0.1]), vec![]));
    // The size's own, and the other unit's in brackets, are not left over.
    assert_eq!(left("2.362 \u{00B1}.005 [60.0 \u{00B1}0.1]"), (Some([0.005, -0.005]), vec![]));
    assert_eq!(left("4X \u{00D8}.250 THRU"), (None, vec![]));
}

#[test]
fn a_stacked_tolerance_joins_its_value() {
    // " 1.376" + "+" + "-" + ".001" + ".000", the deviations smaller, above and below the baseline.
    let c = read(vec![
        span("1.376", 100.0, 100.0, 3.0, 0.0),
        span("+", 108.0, 101.6, 2.0, 0.0),
        span(".001", 109.0, 101.6, 2.0, 0.0),
        span("-", 108.0, 99.0, 2.0, 0.0),
        span(".000", 109.0, 99.0, 2.0, 0.0),
    ]);
    assert_eq!(c.len(), 1, "{c:#?}");
    assert_eq!(c[0].kind, CalloutKind::Dimension);
    assert_eq!(c[0].value, Some(1.376));
    assert_eq!(c[0].deviations, Some([0.001, -0.0]));
}

#[test]
fn dual_units_symbols_from_a_symbol_font_and_threads_are_read() {
    let c = read(vec![
        span("\u{2300}72.0 [\u{2300}2.83]", 40.0, 150.0, 3.0, 0.0),
        span("M6x1 TAP THRU", 200.0, 150.0, 3.0, 0.0),
        span("(2) HOLES", 200.0, 145.5, 3.0, 0.0),
    ]);
    assert_eq!(c.len(), 2, "{c:#?}");
    let d = c.iter().find(|c| c.kind == CalloutKind::Dimension).expect("dimension");
    assert!(d.diameter_sign);
    assert_eq!(d.value, Some(72.0));
    assert_eq!(d.bracketed, Some(2.83));
    let t = c.iter().find(|c| c.kind == CalloutKind::Thread).expect("thread");
    assert_eq!(t.thread.as_deref(), Some("M6x1"));
    assert_eq!(t.count, Some(2));
    assert!(t.thru);
}

#[test]
fn radius_chamfer_and_angle_callouts() {
    let c = read(vec![
        span("4X R.06", 20.0, 250.0, 3.0, 0.0),
        span("4X C.13", 120.0, 250.0, 3.0, 0.0),
        span("60\u{00B0}", 220.0, 250.0, 3.0, 0.0),
        span("4X 1/8\" X 45\u{00B0}", 300.0, 250.0, 3.0, 0.0),
    ]);
    let kinds: Vec<CalloutKind> = c.iter().map(|c| c.kind).collect();
    assert_eq!(kinds, [CalloutKind::Radius, CalloutKind::Chamfer, CalloutKind::Angle, CalloutKind::Chamfer], "{c:#?}");
    assert_eq!(c[0].radius, Some(0.06));
    assert_eq!(c[3].value, Some(0.125));
    assert!(c[3].fraction && c[3].places.is_none());
}

/// A chamfer with its inch size in brackets and its count after TYP (George, 2026-12-24).
#[test]
fn a_typical_chamfer_keeps_its_count() {
    for text in ["1.0 [.04] x 45\u{00B0} TYP (4)", "4X 1.0 [.04] X 45\u{00B0}"] {
        let c = read(vec![span(text, 100.0, 100.0, 3.0, 0.0)]);
        assert_eq!(c.len(), 1, "{text}: {c:#?}");
        assert_eq!((c[0].kind, c[0].value, c[0].degrees, c[0].count), (CalloutKind::Chamfer, Some(1.0), Some(45.0), Some(4)), "{text}");
    }
}

#[test]
fn title_block_tolerances_are_read_as_defaults() {
    let c = read(vec![
        span("TOLERANCES:", 330.0, 40.0, 2.0, 0.0),
        span("ANGULAR: 1", 330.0, 37.0, 2.0, 0.0),
        span("FRACTIONAL: 1/64", 330.0, 34.0, 2.0, 0.0),
        span("TWO PLACE DECIMAL: .01", 330.0, 31.0, 2.0, 0.0),
        span("THREE PLACE DECIMAL: .005", 330.0, 28.0, 2.0, 0.0),
    ]);
    let notes: Vec<&Callout> = c.iter().filter(|c| c.kind == CalloutKind::ToleranceNote).collect();
    let defaults: Vec<&DefaultTolerance> = notes.iter().flat_map(|c| &c.defaults).collect();
    assert!(defaults.iter().any(|d| d.places == Some(3) && d.tolerance == 0.005), "{c:#?}");
    assert!(defaults.iter().any(|d| d.places == Some(2) && d.tolerance == 0.01));
    assert!(defaults.iter().any(|d| d.fractional && (d.tolerance - 1.0 / 64.0).abs() < 1e-12));
    assert!(defaults.iter().any(|d| d.angular && d.tolerance == 1.0));
}

#[test]
fn callouts_are_numbered_top_to_bottom_then_left_to_right() {
    let c = read(vec![span("1.000", 300.0, 100.0, 3.0, 0.0), span("2.000", 10.0, 100.0, 3.0, 0.0), span("3.000", 10.0, 250.0, 3.0, 0.0)]);
    let order: Vec<(usize, Option<f64>)> = c.iter().map(|c| (c.number, c.value)).collect();
    assert_eq!(order, [(1, Some(3.0)), (2, Some(2.0)), (3, Some(1.0))]);
}

#[test]
fn odd_text_never_panics() {
    let odd = [
        "",
        "(",
        "()",
        "X",
        "R",
        "C",
        "\u{2300}",
        "[",
        "]",
        "1/0",
        "1-/2",
        "M",
        "#-",
        "--",
        "+-",
        "\u{00B0}",
        "DEEP",
        "\u{21A7}",
        "(9999999999999999999)",
        "ÅX",
        "CÅ",
    ];
    for t in odd {
        let _ = read(vec![span(t, 10.0, 10.0, 3.0, 0.0), span(t, 12.0, 6.0, 2.0, 0.0)]);
    }
}

#[test]
fn a_depth_is_read_in_the_unit_it_leads_with() {
    let c = read(vec![span("\u{00D8}0.236 [6.00] x 0.315 [8.00] DEEP", 10.0, 10.0, 3.0, 0.0)]);
    assert_eq!(c[0].kind, CalloutKind::Hole);
    assert_eq!(c[0].value, Some(0.236));
    assert_eq!(c[0].bracketed, Some(6.0));
    assert_eq!(c[0].depth, Some(0.315));
    assert!(c[0].diameter_sign && !c[0].thru);
}

#[test]
fn a_stacked_tolerance_the_same_size_as_its_value_joins_it() {
    // SolidWorks writes the deviations as big as the value, just above and below its baseline.
    let c = read(vec![span("1.376", 100.0, 100.0, 3.0, 0.0), span("+.001", 108.0, 101.5, 3.0, 0.0), span("-.000", 108.0, 98.5, 3.0, 0.0)]);
    assert_eq!(c.len(), 1, "{c:#?}");
    assert_eq!(c[0].value, Some(1.376));
    assert_eq!(c[0].deviations, Some([0.001, 0.0]));
}

#[test]
fn a_limit_dimension_is_one_callout_but_ordinates_stay_apart() {
    let c = read(vec![span(".130", 100.0, 100.0, 3.0, 0.0), span(".125", 100.0, 96.4, 3.0, 0.0)]);
    assert_eq!(c.len(), 1, "{c:#?}");
    assert_eq!(c[0].limits, Some([0.125, 0.130]));
    // Far apart in size: two ordinates, not limits.
    let c = read(vec![span("1.500", 100.0, 100.0, 3.0, 0.0), span(".750", 100.0, 96.4, 3.0, 0.0)]);
    assert_eq!(c.len(), 2, "{c:#?}");
    assert!(c.iter().all(|c| c.limits.is_none()));
}

#[test]
fn a_mixed_fraction_keeps_its_fraction() {
    let c = read(vec![span("1 3/4", 100.0, 100.0, 3.0, 0.0)]);
    assert_eq!(c.len(), 1, "{c:#?}");
    assert_eq!(c[0].value, Some(1.75));
    assert!(c[0].fraction);
}

#[test]
fn a_counterbore_depth_is_not_the_holes_depth() {
    let c = read(vec![span("4X \u{00D8}11.0 THRU", 100.0, 100.0, 3.0, 0.0), span("\u{2334}\u{00D8}20.0 \u{21A7}12.0", 100.0, 95.5, 3.0, 0.0)]);
    assert_eq!(c.len(), 1, "{c:#?}");
    let h = &c[0];
    assert_eq!(h.kind, CalloutKind::Hole);
    assert_eq!(h.value, Some(11.0));
    assert!(h.thru);
    assert_eq!(h.depth, None);
    assert_eq!(h.counterbore, Some([Some(20.0), Some(12.0)]));
}

#[test]
fn counts_on_each_side_add_up() {
    let c = read(vec![
        span("\u{00D8}.250 THRU", 100.0, 100.0, 3.0, 0.0),
        span("(2) NEARSIDE", 100.0, 95.5, 3.0, 0.0),
        span("(2) OPP. SIDE", 100.0, 91.0, 3.0, 0.0),
    ]);
    assert_eq!(c.len(), 1, "{c:#?}");
    assert_eq!(c[0].count, Some(4));
}

/// "NEAR & FAR SIDE" with no number is one on each side; it was read as one place.
#[test]
fn near_and_far_side_with_no_number_is_two() {
    for (text, count) in [("NEARSIDE & FARSIDE", Some(2)), ("NEAR & FAR SIDE", Some(2)), ("FAR SIDE", None), ("(4) NEAR AND FAR SIDE", Some(4))] {
        let c = read(vec![span("\u{00D8}.250 \u{21A7}.50", 100.0, 100.0, 3.0, 0.0), span(text, 100.0, 95.5, 3.0, 0.0)]);
        assert_eq!((c.len(), c[0].value, c[0].count), (1, Some(0.25), count), "{text}: {c:#?}");
    }
    let c = read(vec![span("\u{00D8}.250 THRU", 100.0, 100.0, 3.0, 0.0), span("C'SINK NEAR & FAR SIDE", 100.0, 95.5, 3.0, 0.0)]);
    assert_eq!(c[0].count, None, "{c:#?}");
}

#[test]
fn a_sentence_is_a_note() {
    let c = read(vec![span("BREAK ALL SHARP EDGES .010 MAX", 100.0, 100.0, 3.0, 0.0)]);
    assert_eq!(c[0].kind, CalloutKind::Note, "{c:#?}");
}

/// A section's or a view's title with its scale is never a size (George, 2026-12-24: "SECTION B-B
/// SCALE 1 : 1" was a 1 mm dimension), and takes no callout beside it with it.
#[test]
fn a_views_title_and_its_scale_are_not_a_size() {
    for text in [
        "SECTION B-B",
        "SECTION B - B",
        "SECTION B-B SCALE 1 : 1",
        "SECT. B-B (1:2)",
        "DETAIL C SCALE 4:1 (2 PLACES)",
        "DETAIL C1 2 : 1",
        "VIEW A-A SCALE: 1/2",
        "VIEW A ROTATED 90\u{00B0} CCW",
        "A-A SCALE 2:1",
        "SCALE 1 : 1",
        "SCALE:2:1",
        "SCALE 4X",
        "SCALE NTS",
    ] {
        assert!(is_view_title(text), "{text}");
        let c = read(vec![span(text, 100.0, 100.0, 3.0, 0.0)]);
        assert_eq!((c.len(), c[0].kind, c[0].value, c[0].degrees), (1, CalloutKind::Note, None, None), "{text}: {c:#?}");
    }
    for text in [
        "2.000",
        "1/2",
        "4X 1/8\" X 45\u{00B0}",
        "C.13",
        "R1/2",
        "M6 X 1",
        "A-B",
        "1.0 X 45\u{00B0} TYP (4)",
        "SEE DETAIL A",
        "SCALE FREE SURFACE",
        "VIEW .250",
    ] {
        assert!(!is_view_title(text), "{text}");
    }
    // Centered over its scale, and a hole note under both stays its own callout.
    let c = read(vec![
        span("SECTION B-B", 100.0, 100.0, 3.0, 0.0),
        span("SCALE 1 : 1", 100.0, 95.5, 3.0, 0.0),
        span("\u{00D8}.250 THRU", 100.0, 91.0, 3.0, 0.0),
    ]);
    let kinds: Vec<(CalloutKind, Option<f64>, usize)> = c.iter().map(|c| (c.kind, c.value, c.lines.len())).collect();
    assert_eq!(kinds, [(CalloutKind::Note, None, 2), (CalloutKind::Hole, Some(0.25), 1)], "{c:#?}");
}

#[test]
fn a_size_on_a_view_titles_line_is_kept() {
    let sizes = |c: &[Callout]| c.iter().filter(|c| c.kind != CalloutKind::Note).map(|c| (c.kind, c.value, c.count)).collect::<Vec<_>>();
    let hole = |count| (CalloutKind::Hole, Some(0.25), count);
    for (title, size, want) in [
        ("DETAIL C SCALE 2:1", ".250 THRU", hole(None)),
        ("DETAIL C SCALE 2:1", "4X \u{00D8}.250 THRU", hole(Some(4))),
        ("SECTION A-A (2 : 1)", "\u{00D8}.250 THRU", hole(None)),
        ("SCALE 1 : 1", "2.000", (CalloutKind::Dimension, Some(2.0), None)),
        ("VIEW A ROTATED 90\u{00B0} CCW", "2.000", (CalloutKind::Dimension, Some(2.0), None)),
    ] {
        let line = format!("{title} {size}");
        assert!(is_view_title(title) && !is_view_title(&line), "{line}");
        // As one piece, along the sheet and up it.
        for angle in [0.0, 90.0] {
            let c = read(vec![span(&line, 100.0, 100.0, 3.0, angle)]);
            assert_eq!((c.len(), sizes(&c)), (2, vec![want]), "{line}: {c:#?}");
            let (title, size) = if c[0].kind == CalloutKind::Note { (&c[0], &c[1]) } else { (&c[1], &c[0]) };
            let k = usize::from(angle > 0.0);
            assert!(title.box_mm[1][k] <= size.box_mm[0][k] + 1e-9, "each where its words are: {c:#?}");
        }
        // As two pieces, the size either side of the title.
        let long = 3.0 * title.chars().count() as f64;
        for x in [100.0 + long, 100.0 - 0.7 * 3.0 * size.chars().count() as f64] {
            let c = read(vec![span(title, 100.0, 100.0, 3.0, 0.0), span(size, x, 100.0, 3.0, 0.0)]);
            assert_eq!((c.len(), sizes(&c)), (2, vec![want]), "{line} at {x}: {c:#?}");
        }
    }
    // A scale printed in pieces is still one title.
    let pieces = [("DETAIL C", 100.0), ("SCALE", 114.0), (".5", 123.0), (":", 127.5), ("1", 130.5)];
    let c = read(pieces.iter().map(|(t, x)| span(t, *x, 100.0, 3.0, 0.0)).collect());
    assert_eq!((c.len(), c[0].kind), (1, CalloutKind::Note), "{c:#?}");
}

#[test]
fn title_block_and_border_text_is_not_a_size() {
    let mut spans = vec![span("2.000", 150.0, 150.0, 3.0, 0.0)];
    // A title block in the lower right corner.
    for (i, t) in ["DRAWN", "CHECKED", "SCALE 1:1", "SHEET 1 OF 1", "MATERIAL", "AISI 1020", "WEIGHT", "1.25"].iter().enumerate() {
        spans.push(span(t, 340.0, 10.0 + 5.0 * i as f64, 2.5, 0.0));
    }
    // Zone marks on the border.
    spans.push(span("4", 100.0, 3.0, 3.0, 0.0));
    spans.push(span("B", 3.0, 120.0, 3.0, 0.0));
    let c = read(spans);
    let dims: Vec<&Callout> = c.iter().filter(|c| c.place == Place::Drawing).collect();
    assert_eq!(dims.len(), 1, "{c:#?}");
    assert_eq!(dims[0].value, Some(2.0));
    assert!(c.iter().any(|c| c.place == Place::Border));
    assert!(c.iter().filter(|c| c.place != Place::Drawing).all(|c| c.kind == CalloutKind::Note));
}

#[test]
fn tags_are_names_not_sizes() {
    for t in ["A1", "X0 Y0", "B12"] {
        let c = read(vec![span(t, 100.0, 100.0, 3.0, 0.0)]);
        assert_eq!(c[0].kind, CalloutKind::Note, "{c:#?}");
        assert_eq!(c[0].value, None);
    }
}

#[test]
fn inch_and_metric_tolerance_columns_on_one_line_stay_apart() {
    let lines = [
        "THREE PL. DEC. \u{00B1} .005 THREE PL. DEC. \u{00B1} .025 PART NUMBER",
        "FRACTIONAL \u{00B1} 1/16 ONE PL. DEC. \u{00B1} .3 STAMP OR ETCH",
        "FOUR PL. DEC. \u{00B1} .001 DWL POSITION \u{00B1} .015",
        "ANGULAR \u{00B1} .5\u{00B0} 3mm HIGH MIN",
    ];
    let d: Vec<DefaultTolerance> = lines.iter().flat_map(|l| default_tolerances(l)).collect();
    let find = |places: Option<u8>, angular: bool, fractional: bool| {
        d.iter().filter(|x| x.places == places && x.angular == angular && x.fractional == fractional).map(|x| x.tolerance).collect::<Vec<f64>>()
    };
    assert_eq!(find(Some(3), false, false), [0.005, 0.025], "{d:#?}");
    assert_eq!(find(Some(1), false, false), [0.3]);
    assert_eq!(find(Some(0), false, true), [1.0 / 16.0]);
    assert_eq!(find(Some(4), false, false), [0.001]);
    assert_eq!(find(None, true, false), [0.5]);
    assert_eq!(d.len(), 6);
}

#[test]
fn a_revision_table_in_a_corner_is_not_on_the_views() {
    let mut spans = vec![span("2.000", 150.0, 150.0, 3.0, 0.0)];
    for (i, t) in ["ECN", "REV.", "DESCRIPTION", "DATE", "APPROVED"].iter().enumerate() {
        spans.push(span(t, 300.0 + 20.0 * i as f64, 260.0, 2.5, 0.0));
    }
    spans.push(span("A", 300.0, 254.0, 2.5, 0.0));
    spans.push(span("12345", 320.0, 254.0, 2.5, 0.0));
    let c = read(spans);
    let on_views: Vec<&Callout> = c.iter().filter(|c| c.place == Place::Drawing).collect();
    assert_eq!(on_views.len(), 1, "{c:#?}");
}

/// A span with its measured length, as the reader gives it.
fn span_len(text: &str, x: f64, y: f64, size: f64, length: f64) -> TextSpan {
    let mut s = span(text, x, y, size, 0.0);
    s.length = length;
    s.corners = [[x, y - 0.2 * size], [x + length, y - 0.2 * size], [x + length, y + 0.8 * size], [x, y + 0.8 * size]];
    s
}

/// A SolidWorks revision table at the top right: its rows under the header are table text, not
/// balloons.
#[test]
fn a_revision_tables_rows_are_table_text() {
    let mut spans = vec![
        span_len("ECN", 253.21, 264.95, 2.82, 6.0),
        span_len("REV.", 268.18, 264.95, 2.82, 7.0),
        span_len("DESCRIPTION", 308.04, 264.95, 2.82, 20.0),
        span_len("DATE", 366.78, 264.95, 2.82, 8.0),
        span_len("APPROVED", 393.12, 264.95, 2.82, 15.0),
        span_len("A+", 269.28, 257.73, 2.82, 4.0),
        span_len("ONE TWO THREE", 298.59, 257.73, 2.82, 36.61),
        span_len("1/2/20", 364.31, 257.73, 2.82, 10.0),
        span_len("XX", 399.05, 257.73, 2.82, 4.0),
        span_len("B+", 269.51, 251.88, 2.82, 4.0),
        span_len("ONE TWO THREE FOUR", 298.16, 251.88, 2.82, 37.47),
        span_len("3/4/21", 363.53, 251.88, 2.82, 10.0),
        span_len("XX", 398.42, 251.88, 2.82, 4.0),
    ];
    // A drawing dimension in its own size close under the table stays a size.
    spans.push(span_len("1.438", 300.0, 240.0, 4.67, 11.6));
    let c = read(spans);
    for x in c.iter().filter(|x| x.lines != ["1.438"]) {
        assert_eq!(x.place, Place::TitleBlock, "{x:#?}");
    }
    let dim = c.iter().find(|x| x.lines == ["1.438"]).unwrap_or_else(|| panic!("{c:#?}"));
    assert_eq!(dim.place, Place::Drawing);
}

/// A hole note in the table's own size, close under it, is the drawing's.
#[test]
fn a_hole_note_under_a_revision_table_stays_on_the_drawing() {
    let mut spans = vec![
        span_len("ECN", 253.21, 264.95, 2.82, 6.0),
        span_len("REV.", 268.18, 264.95, 2.82, 7.0),
        span_len("DESCRIPTION", 308.04, 264.95, 2.82, 20.0),
        span_len("DATE", 366.78, 264.95, 2.82, 8.0),
        span_len("APPROVED", 393.12, 264.95, 2.82, 15.0),
        span_len("A+", 269.28, 257.73, 2.82, 4.0),
        span_len("ONE TWO THREE", 298.59, 257.73, 2.82, 36.61),
        span_len("1/2/20", 364.31, 257.73, 2.82, 10.0),
        span_len("XX", 399.05, 257.73, 2.82, 4.0),
    ];
    spans.push(span_len("\u{2300}15.0 THRU", 300.0, 249.0, 2.82, 22.0));
    let c = read(spans);
    let hole = c.iter().find(|x| x.lines.concat().contains("THRU")).unwrap_or_else(|| panic!("{c:#?}"));
    assert_eq!((hole.kind, hole.place), (CalloutKind::Hole, Place::Drawing), "{c:#?}");
}

/// A hole note beside a column the revision table grows down (a routing list under it) is the drawing's, though the grown table reaches past it.
#[test]
fn a_hole_note_beside_a_table_grown_down_a_column_stays_on_the_drawing() {
    let mut spans = vec![
        span_len("ECN", 253.21, 264.95, 2.82, 6.0),
        span_len("REV.", 268.18, 264.95, 2.82, 7.0),
        span_len("DESCRIPTION", 308.04, 264.95, 2.82, 20.0),
        span_len("DATE", 366.78, 264.95, 2.82, 8.0),
        span_len("APPROVED", 393.12, 264.95, 2.82, 15.0),
    ];
    for (k, word) in ["SAW", "MILL", "DRILL", "TAP", "DEBURR", "INSPECT", "PACK"].iter().enumerate() {
        spans.push(span_len(word, 380.0, 258.0 - 5.0 * k as f64, 2.82, 12.0));
    }
    spans.push(span_len("\u{2300}15.0 THRU", 290.0, 236.0, 2.82, 22.0));
    let c = read(spans);
    let hole = c.iter().find(|x| x.lines.concat().contains("THRU")).unwrap_or_else(|| panic!("{c:#?}"));
    assert_eq!((hole.kind, hole.place), (CalloutKind::Hole, Place::Drawing), "{c:#?}");
    assert!(c.iter().filter(|x| !x.lines.concat().contains("THRU")).all(|x| x.place == Place::TitleBlock), "{c:#?}");
}

/// Stacked tolerances as two CAD programs draw them.
#[test]
fn stacked_tolerances_as_two_cad_programs_draw_them() {
    // SolidWorks: "1.376 +.001/-.000", the pieces as big as the value (one a hair bigger).
    let c = read(vec![
        span_len("1.376", 139.38, 156.68, 4.67, 12.93),
        span_len("+", 152.31, 159.19, 4.670_001, 2.83),
        span_len(".001", 155.14, 159.19, 4.670_001, 9.05),
        span_len("-", 152.95, 154.66, 4.670_001, 1.55),
        span_len(".000", 155.14, 154.66, 4.670_001, 9.05),
    ]);
    assert_eq!(c.len(), 1, "{c:#?}");
    assert_eq!((c[0].value, c[0].deviations), (Some(1.376), Some([0.001, 0.0])), "{c:#?}");
    // Autodesk: "54.90 +.00/-.03 [2.161 +.000/-.001]", smaller pieces set mostly above the line,
    // the minus and its value one span.
    let c = read(vec![
        span_len("54.90", 13.72, 135.95, 4.13, 10.42),
        span_len("+", 24.83, 137.79, 2.73, 1.59),
        span_len("- .03", 25.15, 135.32, 2.73, 5.33),
        span_len(".00", 26.61, 137.79, 2.73, 3.87),
        span_len("[", 32.0, 135.06, 9.21, 1.47),
        span_len("2.161", 33.46, 135.95, 4.13, 10.42),
        span_len("+", 44.58, 137.79, 2.73, 1.59),
        span_len("-.001", 44.96, 135.32, 2.73, 6.79),
        span_len(".000", 46.35, 137.79, 2.73, 5.39),
        span_len("]", 51.82, 135.06, 9.21, 1.47),
    ]);
    assert_eq!(c.len(), 1, "{c:#?}");
    assert_eq!((c[0].value, c[0].deviations, c[0].bracketed), (Some(54.9), Some([0.0, -0.03]), Some(2.161)), "{c:#?}");
}

/// A keyway's width under a plain size, both in two units and the width with its tolerances.
#[test]
fn a_keyways_size_under_a_plain_one_is_a_callout_of_its_own() {
    let c = read(vec![
        span("101.60 [4.000]", 100.0, 100.0, 3.0, 0.0),
        span("12.70", 100.8, 94.0, 3.0, 0.0),
        span("+.05", 108.6, 95.4, 2.0, 0.0),
        span("-.00", 108.6, 93.2, 2.0, 0.0),
        span("[.500] K'WAY", 114.0, 94.0, 3.0, 0.0),
    ]);
    let read_as: Vec<_> = c.iter().map(|c| (c.lines.join("/"), c.value, c.bracketed, c.deviations)).collect();
    let want = [
        ("101.60 [4.000]".to_owned(), Some(101.6), Some(4.0), None),
        ("12.70 +.05/-.00 [.500] K'WAY".to_owned(), Some(12.7), Some(0.5), Some([0.05, 0.0])),
    ];
    assert_eq!(read_as, want);
    // A depth under a hole's size is still the hole's, and so is a keyway a bore's note goes on with;
    // the two limits of a keyway's width are one size.
    for (over, under) in [("69.00 [2.717]", "12.00 [.472] DEEP"), ("BORE 25.40", "6.35 K'WAY"), (".377", ".375 KEYWAY")] {
        let c = read(vec![span(over, 100.0, 100.0, 3.0, 0.0), span(under, 100.0, 95.0, 3.0, 0.0)]);
        assert_eq!(c.len(), 1, "{c:#?}");
    }
}

/// A routing list and a stock list on the sheet are not balloons; general notes are.
#[test]
fn routing_and_stock_lists_are_sheet_text() {
    let mut spans: Vec<TextSpan> =
        ["REC", "SAW", "WELD", "HAND MILL", "GRIND", "LATHE", "V. MILL", "H. MILL", "BORE", "HEAT TREAT", "O.S.", "O.S.", "PREP", "BLACK"]
            .iter()
            .enumerate()
            .map(|(i, t)| span_len(t, 360.81, 196.15 - 6.0 * i as f64, 4.25, 4.0 * t.len() as f64))
            .collect();
    spans.extend([
        span_len("STOCK LIST", 359.85, 213.49 + 30.0, 4.25, 30.0),
        span_len("STOCK NUMBER", 337.63, 207.77 + 30.0, 4.25, 35.0),
        span_len("MATERIAL", 391.67, 207.77 + 30.0, 4.25, 22.0),
        span_len("5\" x 2\" x 1/4\" x 80.0 mm LG.", 328.10, 201.99 + 30.0, 4.25, 60.0),
        span_len("Steel Angle", 391.41, 201.99 + 30.0, 4.25, 25.0),
        // General notes: sentences, kept.
        span_len("1. BREAK SHARP EDGES", 30.0, 60.0, 3.0, 50.0),
        span_len("2. REMOVE ALL BURRS", 30.0, 55.0, 3.0, 50.0),
        span_len("3. DEBURR ALL HOLES", 30.0, 50.0, 3.0, 50.0),
        span_len("4. CLEAN BEFORE SHIPPING", 30.0, 45.0, 3.0, 50.0),
        span_len("5. MARK PART NUMBER", 30.0, 40.0, 3.0, 50.0),
    ]);
    let c = read(spans);
    let routing = c.iter().find(|x| x.lines.first().is_some_and(|l| l == "REC")).unwrap_or_else(|| panic!("{c:#?}"));
    assert_eq!(routing.place, Place::TitleBlock, "{routing:#?}");
    let stock = c.iter().find(|x| x.lines.first().is_some_and(|l| l == "STOCK LIST")).unwrap_or_else(|| panic!("{c:#?}"));
    assert_eq!(stock.place, Place::TitleBlock, "{stock:#?}");
    let notes = c.iter().find(|x| x.lines.first().is_some_and(|l| l.contains("BREAK"))).unwrap_or_else(|| panic!("{c:#?}"));
    assert_eq!(notes.place, Place::Drawing, "{notes:#?}");
}

#[test]
fn a_right_aligned_hole_count_under_its_note_joins_it() {
    // "(3) HOLES" set right-aligned under a longer, smaller line, its start further right than
    // four ems: both end at 122.9 mm.
    let mut note = span("\u{2300}11.0 DRILL THRU", 85.6, 448.6, 3.87, 0.0);
    note.length = 37.3;
    let mut count = span("(3) HOLES", 102.4, 443.4, 4.13, 0.0);
    count.length = 20.5;
    let c = read(vec![note, count]);
    assert_eq!(c.len(), 1, "{c:#?}");
    assert_eq!(c[0].count, Some(3));
    assert_eq!(c[0].value, Some(11.0));
    // A right-aligned line with a value of its own stays its own callout.
    let mut long = span("12.0 [.47] START HERE", 50.0, 100.0, 3.0, 0.0);
    long.length = 40.0;
    let mut short = span("8.0 REF", 75.0, 95.0, 3.0, 0.0);
    short.length = 15.0;
    let c = read(vec![long, short]);
    assert_eq!(c.len(), 2, "{c:#?}");
    // A free note set right-aligned under a dimension is no count of it: it stays apart (Vera).
    let mut size = span("2.362", 80.0, 100.0, 3.0, 0.0);
    size.length = 10.0;
    let mut note = span("BREAK ALL EDGES", 62.0, 95.0, 3.0, 0.0);
    note.length = 28.0;
    let c = read(vec![size, note]);
    assert_eq!(c.len(), 2, "{c:#?}");
    assert!(c.iter().any(|k| k.value == Some(2.362)), "{c:#?}");
}

/// A metric title block with its tolerances as a table, each ± under its pattern, and zone letters
/// 15 mm in from the sheet's edge: the limits were the written decimals', and D, C and B came on
/// the list as callouts.
#[test]
fn a_tolerance_table_of_patterns_and_a_wide_borders_letters_are_read() {
    let mut spans = vec![
        span("METRIC LIMITS", 353.8, 84.1, 4.2, 0.0),
        span("(UNLESS OTHERWISE NOTED)", 344.7, 79.7, 3.5, 0.0),
        span("X.X", 399.9, 83.8, 4.2, 0.0),
        span("\u{00B1}0.3", 399.3, 79.4, 3.5, 0.0),
        span("X.XX", 416.7, 83.8, 4.2, 0.0),
        span("\u{00B1}0.13", 416.3, 79.4, 3.5, 0.0),
        span("X.XXX", 433.4, 83.8, 4.2, 0.0),
        span("\u{00B1}0.013", 433.4, 79.4, 3.5, 0.0),
        span("45.0", 200.0, 200.0, 4.2, 0.0),
        // A lone datum letter on a view, with no twin at the border.
        span("A", 250.0, 210.0, 4.2, 0.0),
    ];
    for (letter, y) in [("D", 376.3), ("C", 268.4), ("B", 160.4)] {
        spans.push(span(letter, 15.2, y, 4.2, 0.0));
        spans.push(span(letter, 541.0, y, 4.2, 0.0));
    }
    let sheet = PrintPage { width_mm: 558.8, height_mm: 431.8, ..page(spans) };
    let c = callouts(&sheet, 1);
    let mut defaults: Vec<(Option<u8>, f64)> = c.iter().flat_map(|c| &c.defaults).map(|d| (d.places, d.tolerance)).collect();
    defaults.sort_by_key(|d| d.0);
    assert_eq!(defaults, [(Some(1), 0.3), (Some(2), 0.13), (Some(3), 0.013)], "{c:#?}");
    let named = |t: &str| c.iter().filter(|c| c.lines == [t]).map(|c| (c.kind, c.place)).collect::<Vec<_>>();
    for letter in ["D", "C", "B"] {
        assert_eq!(named(letter), [(CalloutKind::Note, Place::Border); 2], "{letter}");
    }
    assert_eq!(named("A"), [(CalloutKind::Note, Place::Drawing)]);
    assert_eq!(named("45.0"), [(CalloutKind::Dimension, Place::Drawing)]);
}

/// The same table with each tolerance beside its pattern, or in one text with it; one pattern
/// alone is not a table.
#[test]
fn a_tolerance_beside_its_pattern_is_read_and_one_pattern_alone_is_not() {
    let defaults = |spans: Vec<TextSpan>| -> Vec<(Option<u8>, f64)> {
        let mut d: Vec<_> = read(spans).iter().flat_map(|c| &c.defaults).map(|d| (d.places, d.tolerance)).collect();
        d.sort_by_key(|d| d.0);
        d
    };
    let rows = vec![
        span(".XX", 330.0, 40.0, 2.0, 0.0),
        span("\u{00B1}.01", 340.0, 40.0, 2.0, 0.0),
        span(".XXX", 330.0, 36.0, 2.0, 0.0),
        span("\u{00B1}.005", 340.0, 36.0, 2.0, 0.0),
        span(".XXXX \u{00B1}.0005", 330.0, 32.0, 2.0, 0.0),
    ];
    assert_eq!(defaults(rows), [(Some(2), 0.01), (Some(3), 0.005), (Some(4), 0.0005)]);
    assert!(defaults(vec![span("X.X", 100.0, 100.0, 3.0, 0.0), span("\u{00B1}0.3", 110.0, 100.0, 3.0, 0.0)]).is_empty());
    // A sheet number or a scale beside the patterns is not a tolerance (Verify Vera).
    let numbers = vec![
        span(".XX", 330.0, 40.0, 2.0, 0.0),
        span("2", 340.0, 40.0, 2.0, 0.0),
        span(".XXX", 330.0, 36.0, 2.0, 0.0),
        span("1", 340.0, 36.0, 2.0, 0.0),
    ];
    assert!(defaults(numbers).is_empty());
}

/// A tolerance stacked in both units, with the note's words under it: read, and said where it stands.
#[test]
fn a_stacked_tolerance_is_in_the_callouts_words() {
    let c = read(vec![
        span_len("\u{2300}30.00", 100.0, 100.0, 4.0, 13.0),
        span_len("+", 113.6, 101.8, 2.6, 1.5),
        span_len(".05", 115.1, 101.8, 2.6, 3.8),
        span_len("-", 113.8, 99.0, 2.6, 1.0),
        span_len(".02", 115.1, 99.0, 2.6, 3.8),
        span_len("[", 121.0, 99.2, 8.0, 1.4),
        span_len("1.181", 122.6, 100.0, 4.0, 10.0),
        span_len("+", 133.2, 101.8, 2.6, 1.5),
        span_len(".002", 134.7, 101.8, 2.6, 5.0),
        span_len("-", 133.4, 99.0, 2.6, 1.0),
        span_len(".001", 134.7, 99.0, 2.6, 5.0),
        span_len("]", 140.2, 99.2, 8.0, 1.4),
        span_len("TO DEPTH SHN.", 100.0, 94.0, 4.0, 30.0),
        span_len("FARSIDE", 100.0, 88.5, 4.0, 16.0),
    ]);
    assert_eq!(c.len(), 1, "{c:#?}");
    assert_eq!((c[0].value, c[0].deviations, c[0].bracketed), (Some(30.0), Some([0.05, -0.02]), Some(1.181)), "{c:#?}");
    assert_eq!(c[0].lines, ["\u{2300}30.00 +.05/-.02 [1.181 +.002/-.001]", "TO DEPTH SHN.", "FARSIDE"]);
}

/// A general note is no size, whatever marks it in its list and whatever numbers are in it.
#[test]
fn a_general_note_behind_a_bullet_is_a_note() {
    for text in ["-ALL FAB SIZES TO BE HELD WITHIN .06 IN", "1. BREAK ALL SHARP EDGES .010 MAX", "* CAP ALL OPEN TUBES 1.5 MM"] {
        let c = read(vec![span(text, 60.0, 120.0, 3.0, 0.0)]);
        assert_eq!(c.iter().map(|c| c.kind).collect::<Vec<_>>(), [CalloutKind::Note], "{text}");
    }
    for text in ["1.5 DRILL THRU", "4. X .250 THRU"] {
        let c = read(vec![span(text, 60.0, 120.0, 3.0, 0.0)]);
        assert!(c.iter().all(|c| c.kind != CalloutKind::Note), "{text}: {c:#?}");
    }
}
