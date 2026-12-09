use super::*;
use crate::print_read::TextSpan;

/// A span at `x, y` millimetres reading along `angle`, `size` mm, half an em a character.
fn span(text: &str, x: f64, y: f64, size: f64, angle: f64) -> TextSpan {
    let length = 0.5 * size * text.chars().count() as f64;
    let (c, s) = (angle.to_radians().cos(), angle.to_radians().sin());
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
        read(vec![span("2X", 100.0, 200.0, 3.0, 0.0), span(".177 THRU", 105.0, 200.0, 3.0, 0.0), span(".390 X 90\u{00B0}", 101.0, 195.5, 3.0, 0.0)]);
    assert_eq!(c.len(), 1, "{c:#?}");
    let h = &c[0];
    assert_eq!(h.kind, CalloutKind::Hole);
    assert_eq!(h.lines, ["2X .177 THRU", ".390 X 90\u{00B0}"]);
    assert_eq!(h.count, Some(2));
    assert_eq!(h.value, Some(0.177));
    assert_eq!(h.places, Some(3));
    assert!(h.thru);
    assert_eq!(h.countersink, Some([Some(0.390), Some(90.0)]));
    assert!(!h.diameter_sign);
}

#[test]
fn values_stacked_one_under_another_stay_apart() {
    // Ordinate dimensions: values alone on lines close together are separate callouts.
    let c = read(vec![
        span("4.887", 50.0, 100.0, 3.0, 90.0),
        span(".196", 55.0, 100.0, 3.0, 90.0),
        span("1.500", 200.0, 50.0, 3.0, 0.0),
        span(".750", 200.0, 45.0, 3.0, 0.0),
    ]);
    assert_eq!(c.len(), 4, "{c:#?}");
    assert!(c.iter().all(|c| c.kind == CalloutKind::Dimension));
    let turned: Vec<f64> = c.iter().filter(|c| c.angle == 90.0).filter_map(|c| c.value).collect();
    assert_eq!(turned.len(), 2);
}

#[test]
fn a_stacked_tolerance_joins_its_value() {
    // " 1.251" + "+" + "-" + ".001" + ".000", the deviations smaller, above and below the baseline.
    let c = read(vec![
        span("1.251", 100.0, 100.0, 3.0, 0.0),
        span("+", 108.0, 101.6, 2.0, 0.0),
        span(".001", 109.0, 101.6, 2.0, 0.0),
        span("-", 108.0, 99.0, 2.0, 0.0),
        span(".000", 109.0, 99.0, 2.0, 0.0),
    ]);
    assert_eq!(c.len(), 1, "{c:#?}");
    assert_eq!(c[0].kind, CalloutKind::Dimension);
    assert_eq!(c[0].value, Some(1.251));
    assert_eq!(c[0].deviations, Some([0.001, -0.0]));
}

#[test]
fn dual_units_symbols_from_a_symbol_font_and_threads_are_read() {
    let c = read(vec![
        span("\u{2300}69.0 [\u{2300}2.72]", 40.0, 150.0, 3.0, 0.0),
        span("M6x1 TAP THRU", 200.0, 150.0, 3.0, 0.0),
        span("(2) HOLES", 200.0, 145.5, 3.0, 0.0),
    ]);
    assert_eq!(c.len(), 2, "{c:#?}");
    let d = c.iter().find(|c| c.kind == CalloutKind::Dimension).expect("dimension");
    assert!(d.diameter_sign);
    assert_eq!(d.value, Some(69.0));
    assert_eq!(d.bracketed, Some(2.72));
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
    let c = read(vec![span("1.251", 100.0, 100.0, 3.0, 0.0), span("+.001", 108.0, 101.5, 3.0, 0.0), span("-.000", 108.0, 98.5, 3.0, 0.0)]);
    assert_eq!(c.len(), 1, "{c:#?}");
    assert_eq!(c[0].value, Some(1.251));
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

#[test]
fn a_sentence_is_a_note() {
    let c = read(vec![span("BREAK ALL SHARP EDGES .010 MAX", 100.0, 100.0, 3.0, 0.0)]);
    assert_eq!(c[0].kind, CalloutKind::Note, "{c:#?}");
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
