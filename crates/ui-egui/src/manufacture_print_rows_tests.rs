//! The Print Callouts card, run through the app as the ribbon runs it, on a synthetic print.

use serde_json::json;

use super::*;

/// A 60 x 40 x 20 block with two Ø10 holes through it, and a print put on it: 2X Ø.394 THRU and
/// 2.362 inside their title-block limits, 1.5752 +.0001/-.0000 that the 40 mm block is under.
fn block_with_print(h: &mut crate::scenario::Harness) -> u64 {
    h.app.run("solid.box", json!({"length": 60, "width": 40, "height": 20})).unwrap();
    for x in [15.0, 45.0] {
        h.app.run("solid.cylinder", json!({"radius": 5, "height": 20, "base": [x, 20, 0], "axis": [0, 0, 1], "operation": "cut"})).unwrap();
    }
    let put = h
        .app
        .run(
            "print.to_model",
            json!({
                "callouts": [
                    {"number": 1, "page": 1, "kind": "tolerance_note", "place": "title_block", "lines": ["THREE PLACE DECIMAL: .005"], "defaults": [{"places": 3, "tolerance": 0.005}]},
                    {"number": 2, "page": 1, "kind": "hole", "count": 2, "value": 0.394, "places": 3, "diameter_sign": true, "thru": true, "lines": ["2X \u{00D8}.394 THRU"]},
                    {"number": 3, "page": 1, "kind": "dimension", "value": 1.5752, "places": 4, "deviations": [0.0001, 0.0], "lines": ["1.5752 +.0001 -.0000"]},
                    {"number": 4, "page": 1, "kind": "dimension", "value": 2.362, "places": 3, "lines": ["2.362"]},
                ],
                "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
                "part": {"number": "2-99999", "revision": "B"},
                "print": {"file": "2-99999_Rev_B.pdf"},
                "units": "in",
            }),
        )
        .unwrap();
    put["plane"].as_u64().unwrap()
}

fn rows() -> Vec<Value> {
    CARD.with(|c| {
        c.borrow().as_ref().and_then(|k| k.reply.as_ref().ok()).and_then(|r| r["prints"][0]["rows"].as_array().cloned()).unwrap_or_default()
    })
}

fn states() -> Vec<String> {
    rows().iter().map(|r| format!("F{} {}", r["number"], r["state"].as_str().unwrap_or_default())).collect()
}

#[test]
fn the_card_lists_every_balloon_as_printed_and_accept_all_takes_only_the_confirmed() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    let plane = block_with_print(&mut h);
    start(&mut h.app, PRINT_ROWS);
    assert!(open(&h.app) && crate::toolbar::shows_pressed(&h.app, PRINT_ROWS));
    h.frames(2);
    let listed = rows();
    let texts: Vec<&str> = listed.iter().filter_map(|r| r["text"].as_str()).collect();
    assert_eq!(texts, ["2X \u{00D8}.394 THRU", "1.5752 +.0001 -.0000", "2.362"]);
    assert_eq!(states(), ["F1 waiting", "F2 waiting", "F3 waiting"]);

    // Hovering a row lights the faces it was matched to, and picks nothing.
    let before = h.app.session.selection.clone();
    CARD.with(|c| {
        if let Some(k) = c.borrow_mut().as_mut() {
            k.hovered = faces(&listed[1]["sizes"][0]);
        }
    });
    assert!(lights(&h.app) && !highlighted(&h.app).is_empty());
    assert_eq!(h.app.session.selection, before);

    // Accept all: F1 and F3; F2 (the block is under its limits) waits.
    let mut card = CARD.with(|c| c.borrow_mut().take()).unwrap();
    run_ask(&mut h.app, &mut card, Ask::AcceptAll { plane });
    CARD.with(|c| *c.borrow_mut() = Some(card));
    assert_eq!(states(), ["F1 accepted", "F2 waiting", "F3 accepted"]);

    // Leave off F2: its note goes.
    let mut card = CARD.with(|c| c.borrow_mut().take()).unwrap();
    run_ask(&mut h.app, &mut card, Ask::LeaveOff { plane, number: 2 });
    CARD.with(|c| *c.borrow_mut() = Some(card));
    assert_eq!(states(), ["F1 accepted", "F2 left_off", "F3 accepted"]);
    assert!(h.app.session.doc.notes.is_empty());

    // Accept anyway, by itself: both values are shown first; then it is on the model.
    let mut card = CARD.with(|c| c.borrow_mut().take()).unwrap();
    run_ask(&mut h.app, &mut card, Ask::Accept { plane, row: json!({"number": 2, "outside_ok": true}) });
    CARD.with(|c| *c.borrow_mut() = Some(card));
    assert_eq!(states(), ["F1 accepted", "F2 accepted", "F3 accepted"]);
    h.frames(1);

    // The button again closes it.
    start(&mut h.app, PRINT_ROWS);
    assert!(!open(&h.app));
}

#[test]
fn with_no_print_on_the_model_the_card_says_so() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 10, "width": 10, "height": 10})).unwrap();
    start(&mut h.app, PRINT_ROWS);
    h.frames(1);
    assert!(rows().is_empty());
    let prints = CARD.with(|c| c.borrow().as_ref().and_then(|k| k.reply.as_ref().ok()).map(|r| r["prints"].clone()));
    assert_eq!(prints, Some(json!([])));
    close(&mut h.app);
}

#[test]
fn a_file_that_is_not_a_print_is_refused_in_the_status_line_and_changes_nothing() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 60, "width": 40, "height": 20})).unwrap();
    start(&mut h.app, PRINT_ROWS);
    let path = std::env::temp_dir().join(format!("not-a-print-{}.pdf", std::process::id()));
    std::fs::write(&path, b"not a pdf").unwrap();
    let revision = h.app.session.revision;
    read_print(&mut h.app, &path.to_string_lossy());
    let _ = std::fs::remove_file(&path);
    assert!(h.app.status.as_ref().is_some_and(|(_, _, error)| *error), "{:?}", h.app.status);
    assert_eq!(h.app.session.revision, revision);
    assert!(h.app.session.doc.manufacture.prints.is_empty());
}
