use super::*;
use crate::print_callouts::{CalloutKind, Place, callouts};

/// A 1000 x 500 pixel picture over a 250 x 125 mm sheet: 4 pixels a millimetre, y down.
fn picture() -> PagePicture {
    PagePicture {
        page: 1,
        picture: 1,
        format: "png",
        bytes: Vec::new(),
        width_px: 1000,
        height_px: 500,
        to_sheet_mm: [0.25, 0.0, 0.0, -0.25, 0.0, 125.0],
        width_mm: 250.0,
        height_mm: 125.0,
        short_rows: 0,
    }
}

fn span(text: &str, box_px: [[f64; 2]; 2], turned: i32) -> ScanSpan {
    ScanSpan { page: 1, picture: 1, text: text.to_owned(), box_px, turned, callout: None }
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn a_span_read_off_a_picture_sits_where_the_text_layer_would_put_it() {
    // "1.250" 100 px long, 20 px tall, its box's top-left at (200, 100).
    let page = scan_page(1, &[picture()], &[span("1.250", [[200.0, 100.0], [300.0, 120.0]], 0)]).expect("placed");
    let s = &page.spans[0];
    // 20 px = 5 mm em; the baseline a descent (1 mm) above the box's bottom (y 120 px = 95 mm).
    assert!(near(s.size, 5.0) && near(s.length, 25.0) && near(s.angle, 0.0), "{s:?}");
    assert!(near(s.at[0], 50.0) && near(s.at[1], 96.0), "{s:?}");
    assert_eq!((page.width_mm, page.height_mm, page.number), (250.0, 125.0, 1));
}

#[test]
fn turned_text_reads_up_the_sheet() {
    // Read bottom to top: a box 20 px wide and 100 px tall; the baseline is its right side.
    let page = scan_page(1, &[picture()], &[span("45\u{00B0}", [[400.0, 200.0], [420.0, 300.0]], 90)]).expect("placed");
    let s = &page.spans[0];
    assert!(near(s.angle, 90.0) && near(s.size, 5.0) && near(s.length, 25.0), "{s:?}");
    // Starts at the bottom right: x 420 px - 4 px descent = 104 mm, y 300 px = 50 mm.
    assert!(near(s.at[0], 104.0) && near(s.at[1], 50.0), "{s:?}");
}

#[test]
fn spans_read_off_a_picture_go_through_the_one_reader() {
    let page = scan_page(
        1,
        &[picture()],
        &[span("2X \u{00D8}.250 THRU", [[200.0, 100.0], [400.0, 120.0]], 0), span("1.500", [[600.0, 300.0], [700.0, 320.0]], 0)],
    )
    .expect("placed");
    let read = callouts(&page, 1);
    let hole = read.iter().find(|c| c.kind == CalloutKind::Hole).unwrap_or_else(|| panic!("{read:#?}"));
    assert_eq!((hole.count, hole.value, hole.place), (Some(2), Some(0.25), Place::Drawing), "{hole:#?}");
    assert!(read.iter().any(|c| c.kind == CalloutKind::Dimension && c.value == Some(1.5)), "{read:#?}");
}

#[test]
fn a_bad_span_refuses_the_page_by_name() {
    let pic = [picture()];
    let cases = [
        (span("1.250", [[-50.0, 100.0], [300.0, 120.0]], 0), "outside"),
        (span("1.250", [[300.0, 100.0], [200.0, 120.0]], 0), "not a box"),
        (span("1.250", [[200.0, 100.0], [300.0, f64::NAN]], 0), "not a box"),
        (span("1.250", [[200.0, 100.0], [300.0, 120.0]], 45), "turned 45"),
        (span("1.2\u{0007}50", [[200.0, 100.0], [300.0, 120.0]], 0), "control"),
        (span("  ", [[200.0, 100.0], [300.0, 120.0]], 0), "empty"),
        (span(&"9".repeat(201), [[200.0, 100.0], [300.0, 120.0]], 0), "longer"),
    ];
    for (s, why) in cases {
        let e = scan_page(1, &pic, &[span("ok", [[1.0, 1.0], [10.0, 10.0]], 0), s]).expect_err(why);
        assert!(e.to_string().contains("span 2 (page 1)") && e.to_string().contains(why), "{why}: {e}");
    }
    let mut other = span("1.250", [[200.0, 100.0], [300.0, 120.0]], 0);
    other.picture = 2;
    assert!(scan_page(1, &pic, &[other]).expect_err("picture 2").to_string().contains("picture 2"));
    assert!(scan_page(1, &[], &[]).is_err());
}

#[test]
fn a_spans_file_is_checked_before_it_is_read() {
    let one = r#"{"spans": [{"page": 1, "text": "1.250", "box_px": [[1, 1], [9, 9]]}]}"#;
    let read = parse_scan_spans(one).expect("reads");
    assert_eq!((read.spans[0].picture, read.spans[0].turned), (1, 0));
    assert!(parse_scan_spans(r#"{"spans": [], "kind": "dimension"}"#).is_err(), "no fields of its own");
    assert!(parse_scan_spans(r#"{"spans": [{"page": 1, "text": "1", "box_px": [[1, 1], [9, 9]], "value": 1}]}"#).is_err(), "no interpreting");
    let many = format!(r#"{{"spans": [{}]}}"#, vec![r#"{"page": 1, "text": "1", "box_px": [[1, 1], [9, 9]]}"#; MAX_SCAN_SPANS + 1].join(","));
    assert!(parse_scan_spans(&many).expect_err("too many").to_string().contains("more than"));
    assert!(parse_scan_spans("not json").is_err());
}

/// A handwritten note beside a printed size: by nearness they join into one wrong callout; with
/// the reader's callout numbers each is its own, and one callout's pieces join however far apart.
#[test]
fn a_note_beside_a_printed_size_stays_its_own_callout_when_numbered() {
    let near_pair = [
        span(".8469", [[120.0, 100.0], [180.0, 120.0]], 0),
        span("\u{00D8} 0.5000", [[190.0, 100.0], [290.0, 120.0]], 0),
        span("slot width", [[200.0, 300.0], [300.0, 320.0]], 0),
        span("Depth .365", [[200.0, 380.0], [300.0, 400.0]], 0),
    ];
    let joined = callouts(&scan_page(1, &[picture()], &near_pair).expect("placed"), 1);
    assert!(!joined.iter().any(|c| c.diameter_sign && c.value == Some(0.5)), "joined by nearness: {joined:#?}");

    let mut numbered = near_pair.clone();
    for (s, n) in numbered.iter_mut().zip([2, 1, 2, 3]) {
        s.callout = Some(n);
    }
    let read = callouts(&scan_page(1, &[picture()], &numbered).expect("placed"), 1);
    assert_eq!(read.len(), 3, "{read:#?}");
    assert!(read.iter().any(|c| c.diameter_sign && c.value == Some(0.5)), "{read:#?}");
    let slot = read.iter().find(|c| c.lines.iter().any(|l| l.contains("slot width"))).unwrap_or_else(|| panic!("{read:#?}"));
    assert_eq!(slot.value, Some(0.8469), "{slot:#?}");
    assert!(!slot.diameter_sign, "{slot:#?}");
    let depth = read.iter().find(|c| c.lines.iter().any(|l| l.contains("Depth"))).unwrap_or_else(|| panic!("{read:#?}"));
    assert!(depth.value == Some(0.365) || depth.depth == Some(0.365), "{depth:#?}");
}

#[test]
fn a_spans_callout_number_rides_to_its_span() {
    let mut s = span("1.250", [[200.0, 100.0], [300.0, 120.0]], 0);
    s.callout = Some(7);
    assert_eq!(scan_page(1, &[picture()], &[s]).expect("placed").spans[0].group, Some(7));
    let file = parse_scan_spans(r#"{"spans": [{"page": 1, "text": "1.0", "box_px": [[1, 1], [9, 9]], "turned": 270, "callout": 3}]}"#).expect("read");
    assert_eq!((file.spans[0].turned, file.spans[0].callout), (270, Some(3)));
}
