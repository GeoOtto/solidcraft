use super::*;
use crate::print_callouts::callouts;

fn span(text: &str, x: f64, y: f64) -> TextSpan {
    let length = 1.5 * text.chars().count() as f64;
    let corners = [[x, y - 0.6], [x + length, y - 0.6], [x + length, y + 2.4], [x, y + 2.4]];
    TextSpan { text: text.to_owned(), at: [x, y], angle: 0.0, size: 3.0, length, corners, group: None }
}

/// A grid of `columns` by `rows` boxes, each 30 by 8 mm, from its lower-left corner.
fn grid(x: f64, y: f64, columns: usize, rows: usize) -> Vec<[[f64; 2]; 2]> {
    let (w, h) = (30.0 * columns as f64, 8.0 * rows as f64);
    let across = (0..=rows).map(|r| y + 8.0 * r as f64).map(|v| [[x, v], [x + w, v]]);
    let up = (0..=columns).map(|c| x + 30.0 * c as f64).map(|v| [[v, y], [v, y + h]]);
    across.chain(up).collect()
}

/// A weld table in the middle of the sheet, a tolerance frame, a size boxed as basic and one inside the
/// part's outline with the lines round it.
#[test]
fn a_ruled_table_is_found_and_the_drawings_own_boxes_are_not() {
    let mut lines = grid(200.0, 150.0, 2, 5);
    // The frame: one row of three. The basic size: one box. The part: one box round all of it.
    lines.extend(grid(50.0, 60.0, 3, 1));
    lines.extend(grid(50.0, 90.0, 1, 1));
    lines.extend([
        [[20.0, 100.0], [150.0, 100.0]],
        [[20.0, 200.0], [150.0, 200.0]],
        [[20.0, 100.0], [20.0, 200.0]],
        [[150.0, 100.0], [150.0, 200.0]],
    ]);
    let rows = [("BASE METAL", "WELD"), ("T < 1/4", "1/8"), ("1/4 < T", "3/16"), ("1/2 < T", "1/4"), ("3/4 < T", "5/16")];
    let mut spans: Vec<TextSpan> = Vec::new();
    for (r, (a, b)) in rows.iter().enumerate() {
        let y = 184.0 - 8.0 * r as f64;
        spans.extend([span(a, 203.0, y), span(b, 233.0, y)]);
    }
    spans.extend([
        span("\u{2316}", 53.0, 62.0),
        span(".005", 83.0, 62.0),
        span("A", 113.0, 62.0),
        span("2.500", 55.0, 92.0),
        span("1.250", 80.0, 150.0),
    ]);
    let page = PageLines { width_mm: 431.8, height_mm: 279.4, lines, ..PageLines::default() };
    let found = tables(&page, &spans);
    assert_eq!(found, [[[200.0, 150.0], [260.0, 190.0]]]);

    let sheet = PrintPage { number: 1, width_mm: 431.8, height_mm: 279.4, rotate: 0, spans, images: 0, skipped: Vec::new() };
    let mut read = callouts(&sheet, 1);
    mark_sheet_text(&sheet, Some(&page), &mut read);
    let sizes: Vec<&str> =
        read.iter().filter(|c| c.place == Place::Drawing && c.kind == CalloutKind::Dimension).map(|c| c.lines[0].as_str()).collect();
    assert_eq!(sizes, ["1.250", "2.500", ".005"], "the drawing's own, the frame's number with them");
    assert!(read.iter().filter(|c| c.place == Place::Table).all(|c| c.kind == CalloutKind::Note));
    assert!(read.iter().any(|c| c.place == Place::Table && c.lines.concat().contains("5/16")), "{read:#?}");
}

/// Rules drawn in short pieces, one a cell, make the same table.
#[test]
fn a_table_ruled_in_pieces_is_one() {
    let mut lines = Vec::new();
    for c in 0..2 {
        for r in 0..3 {
            lines.extend(grid(100.0 + 30.0 * f64::from(c), 100.0 + 8.0 * f64::from(r), 1, 1));
        }
    }
    let spans: Vec<TextSpan> = (0..6).map(|i| span("1", 110.0 + 30.0 * f64::from(i % 2), 102.0 + 8.0 * f64::from(i / 2))).collect();
    let page = PageLines { width_mm: 431.8, height_mm: 279.4, lines, ..PageLines::default() };
    assert_eq!(tables(&page, &spans), [[[100.0, 100.0], [160.0, 124.0]]]);
}

fn sheet_of(spans: Vec<TextSpan>) -> PrintPage {
    PrintPage { number: 1, width_mm: 431.8, height_mm: 279.4, rotate: 0, spans, images: 0, skipped: Vec::new() }
}

fn place_of(read: &[Callout], text: &str) -> Vec<Place> {
    read.iter().filter(|c| c.lines.join(" ") == text).map(|c| c.place).collect()
}

/// With no rules read, a column of conditions takes the sizes beside it, row by row. A dimension
/// at the same height with its other unit or a decimal stays a size.
#[test]
fn a_table_with_no_rules_is_told_by_its_column_of_conditions() {
    let mut spans = Vec::new();
    for (r, (a, b)) in [("T < 1/4", "1/8"), ("1/4 < T < 1/2", "3/16"), ("1/2 < T < 3/4", "1/4")].iter().enumerate() {
        let y = 180.0 - 4.0 * r as f64;
        spans.extend([span(a, 250.0, y), span(b, 290.0, y)]);
    }
    spans.extend([span("1.250", 220.0, 176.0), span("19.0 [.75]", 310.0, 176.0), span("1/2", 60.0, 176.0)]);
    let sheet = sheet_of(spans);
    let mut read = callouts(&sheet, 1);
    mark_sheet_text(&sheet, None, &mut read);
    assert_eq!(place_of(&read, "T < 1/4 1/8 1/4 < T < 1/2 3/16 1/2 < T < 3/4 1/4"), [Place::Table], "one note, row by row: {read:#?}");
    for t in ["1.250", "19.0 [.75]", "1/2"] {
        assert_eq!(place_of(&read, t), [Place::Drawing], "{t}: {read:#?}");
    }
}

/// A letter the revision table has a row for is that revision's flag; a datum's letter in its box,
/// a letter of no revision and a number with nothing round it are not.
#[test]
fn a_revision_flag_is_told_from_a_datum() {
    let spans = vec![
        span("REV", 300.0, 268.0),
        span("DESCRIPTION", 312.0, 268.0),
        span("DATE", 380.0, 268.0),
        span("A", 300.0, 262.0),
        span("HOLES ADDED", 312.0, 262.0),
        span("B", 300.0, 256.0),
        span("NOTE CHANGED", 312.0, 256.0),
        span("A", 100.0, 150.0),
        span("B", 150.0, 100.0),
        span("C", 200.0, 100.0),
        span("2", 60.0, 60.0),
    ];
    let mut lines = grid(0.0, 0.0, 0, 0);
    // The datum's box round B.
    lines.extend([
        [[147.0, 97.0], [155.0, 97.0]],
        [[147.0, 105.0], [155.0, 105.0]],
        [[147.0, 97.0], [147.0, 105.0]],
        [[155.0, 97.0], [155.0, 105.0]],
    ]);
    let page = PageLines { width_mm: 431.8, height_mm: 279.4, lines, circles: vec![([100.8, 150.9], 3.5)], ..PageLines::default() };
    let sheet = sheet_of(spans);
    let mut read = callouts(&sheet, 1);
    mark_sheet_text(&sheet, Some(&page), &mut read);
    let on_part = |c: &&Callout| c.box_mm[1][1] < 200.0;
    let places: Vec<(String, Place)> = read.iter().filter(on_part).map(|c| (c.lines.concat(), c.place)).collect();
    let said = |t: &str, p: Place| assert!(places.contains(&(t.to_owned(), p)), "{t}: {read:#?}");
    said("A", Place::Revision);
    said("B", Place::Drawing);
    said("C", Place::Drawing);
    said("2", Place::Drawing);
}

/// General notes and the ruled table under them are one note, a tolerance of the shop's among them
/// still there to read, and the sizes beside them stay sizes. A lone sentence is its own.
#[test]
fn notes_over_a_table_are_one_note() {
    let notes = [
        "-ALL JOINTS SHALL HAVE A SEAL",
        "GROOVE PER THE CHART BELOW AND",
        "BE CLEANED UNLESS NOTED BY ____.",
        "-ALL SHOP SIZES TO BE HELD TO \u{b1} 1.2 MM [.05 IN]",
        "UNLESS OTHERWISE NOTED",
        "-CAP ALL OPEN ENDS UNLESS NOTED",
    ];
    let mut spans: Vec<TextSpan> = notes.iter().enumerate().map(|(i, t)| span(t, 200.0, 220.0 - 4.5 * i as f64)).collect();
    for r in 0..5 {
        let y = 184.0 - 8.0 * f64::from(r);
        spans.extend([span("T < 1/4", 203.0, y), span("3/16", 233.0, y)]);
    }
    spans.extend([span("1.250", 80.0, 210.0), span("2.500", 80.0, 170.0), span("-PAINT ALL OUTSIDE FACES GRAY", 60.0, 90.0)]);
    let page = PageLines { width_mm: 431.8, height_mm: 279.4, lines: grid(200.0, 150.0, 2, 5), ..PageLines::default() };
    let sheet = sheet_of(spans);
    let mut read = callouts(&sheet, 1);
    mark_sheet_text(&sheet, Some(&page), &mut read);
    let said: Vec<String> = read.iter().map(|c| c.lines.join(" / ")).collect();
    assert_eq!(read.len(), 4, "{said:#?}");
    let note = read.iter().find(|c| c.lines.len() > 3).expect("the notes");
    assert_eq!((note.kind, note.value, note.lines.len()), (CalloutKind::Note, None, 11), "{said:#?}");
    assert!(note.lines[3].contains("\u{b1} 1.2 MM [.05 IN]") && note.lines[6] == "T < 1/4 3/16", "{said:#?}");
    assert_eq!(read.iter().map(|c| c.number).collect::<Vec<_>>(), [1, 2, 3, 4]);
}

/// The print's default tolerances standing in the list stay a callout of their own, defaults and all.
#[test]
fn default_tolerances_in_a_list_of_notes_are_not_joined_to_it() {
    let notes = ["-BREAK ALL SHARP EDGES UNLESS NOTED", "-CAP ALL OPEN ENDS UNLESS NOTED", "-PAINT ALL OUTSIDE FACES GRAY"];
    let mut spans: Vec<TextSpan> = notes.iter().enumerate().map(|(i, t)| span(t, 200.0, 220.0 - 8.0 * i as f64)).collect();
    let mut read = callouts(&sheet_of(spans.clone()), 1);
    let own = span("THREE PLACE DECIMAL \u{b1}.005", 206.0, 216.0);
    read.extend(callouts(&sheet_of(vec![own.clone()]), 1));
    spans.push(own);
    assert!(matches!(read.last(), Some(c) if c.kind == CalloutKind::ToleranceNote && c.defaults.len() == 1), "{read:?}");
    mark_sheet_text(&sheet_of(spans), None, &mut read);
    let said: Vec<(CalloutKind, usize, usize)> = read.iter().map(|c| (c.kind, c.lines.len(), c.defaults.len())).collect();
    assert_eq!(said, [(CalloutKind::Note, 3, 0), (CalloutKind::ToleranceNote, 1, 1)], "{read:?}");
}
