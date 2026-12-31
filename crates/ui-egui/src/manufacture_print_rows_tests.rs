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
    read_print(&mut h.app, &path.to_string_lossy(), None);
    let _ = std::fs::remove_file(&path);
    assert!(h.app.status.as_ref().is_some_and(|(_, _, error)| *error), "{:?}", h.app.status);
    assert_eq!(h.app.session.revision, revision);
    assert!(h.app.session.doc.manufacture.prints.is_empty());
}

/// An image-only 200 x 100 pt page drawing one gray 400 x 200 picture over the sheet.
fn scan_print() -> Vec<u8> {
    let (width, height) = (400u32, 200u32);
    let pixels = vec![200u8; (width * height) as usize];
    let mut objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << /XObject << /Im1 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
    ];
    let mut stream = |dict: String, data: &[u8]| {
        let mut o = format!("{dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        o.extend_from_slice(data);
        o.extend_from_slice(b"\nendstream");
        objects.push(o);
    };
    stream("<<".to_owned(), b"q 200 0 0 100 0 0 cm /Im1 Do Q");
    stream(format!("<< /Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace /DeviceGray /BitsPerComponent 8"), &pixels);
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (k, o) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
        pdf.extend_from_slice(o);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for at in offsets {
        pdf.extend_from_slice(format!("{at:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).as_bytes());
    pdf
}

/// A scanned print read with its spans file (on the worker thread, the window drawing meanwhile):
/// its rows say so and show their piece of the picture, cut from the PDF that was read; another
/// file in its place shows no picture.
#[test]
fn a_scanned_prints_rows_show_their_piece_of_the_picture() {
    // What is read goes on the part, one test at a time.
    let _one = crate::manufacture_print_on_part::tests::one_at_a_time();
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 60, "width": 40, "height": 20})).unwrap();
    for x in [15.0, 45.0] {
        h.app.run("solid.cylinder", json!({"radius": 5, "height": 20, "base": [x, 20, 0], "axis": [0, 0, 1], "operation": "cut"})).unwrap();
    }
    start(&mut h.app, PRINT_ROWS);
    let id = std::process::id();
    let pdf = std::env::temp_dir().join(format!("2-99993_Rev_A-{id}.pdf"));
    let spans = std::env::temp_dir().join(format!("spans-{id}.json"));
    std::fs::write(&pdf, scan_print()).unwrap();
    let span =
        |text: &str, x: f64, y: f64, callout: u32| json!({"page": 1, "text": text, "box_px": [[x, y], [x + 80.0, y + 14.0]], "callout": callout});
    std::fs::write(&spans, json!({"spans": [span("2X \u{00D8}.394 THRU", 40.0, 40.0, 1), span("2.362", 220.0, 120.0, 2)]}).to_string()).unwrap();
    let revision = h.app.session.revision;
    start_read(&mut h.app, pdf.to_string_lossy().into_owned(), Some(spans.to_string_lossy().into_owned()));
    assert!(reading(), "read on the worker");
    for _ in 0..600 {
        h.frames(1);
        if !reading() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(!reading(), "the worker never answered");
    crate::manufacture_print_on_part::tests::settle(&mut h);
    assert!(h.app.session.revision > revision, "put on the model once read");
    let _ = std::fs::remove_file(&spans);
    assert!(h.app.status.as_ref().is_some_and(|(_, _, error)| !*error), "{:?}", h.app.status);
    h.frames(2);
    let scanned: Vec<Value> = rows().into_iter().filter(|r| r["scan"] == true && !r["crop"].is_null()).collect();
    assert!(!scanned.is_empty(), "{:?}", rows());
    let pictures = || {
        CARD.with(|c| {
            c.borrow()
                .as_ref()
                .map(|k| k.pictures.values().map(|p| p.as_ref().map(egui::TextureHandle::size).map_err(Clone::clone)).collect::<Vec<_>>())
                .unwrap_or_default()
        })
    };
    // A row's picture shows under its line once it is opened.
    assert!(pictures().is_empty(), "nothing is drawn for a closed row");
    let plane = CARD.with(|c| c.borrow().as_ref().and_then(|k| k.reply.as_ref().ok()?["prints"][0]["plane"].as_u64())).unwrap();
    for row in &scanned {
        CARD.with(|c| c.borrow_mut().as_mut().unwrap().scroll_to = Some((plane, row["number"].as_u64().unwrap())));
        h.frames(2);
    }
    let shown = pictures();
    assert_eq!(shown.len(), scanned.len(), "{shown:?}");
    assert!(shown.iter().all(|p| p.as_ref().is_ok_and(|[w, hh]| *w > 0 && *w < 400 && *hh > 0 && *hh < 200)), "{shown:?}");

    // Another file where the print was: no picture, and it says why.
    std::fs::write(&pdf, b"%PDF-1.7 not the same").unwrap();
    CARD.with(|c| {
        if let Some(k) = c.borrow_mut().as_mut() {
            k.pages.clear();
            k.pictures.clear();
        }
    });
    h.frames(1);
    let shown = pictures();
    assert!(!shown.is_empty() && shown.iter().all(Result::is_err), "{shown:?}");

    // A print read with no fingerprint: no picture at all, whatever PDF is at the path.
    std::fs::write(&pdf, scan_print()).unwrap();
    std::sync::Arc::make_mut(&mut h.app.session.doc_mut().manufacture).prints[0].sha256 = None;
    CARD.with(|c| {
        if let Some(k) = c.borrow_mut().as_mut() {
            k.read = u64::MAX;
            k.pages.clear();
            k.pictures.clear();
        }
    });
    h.frames(1);
    let _ = std::fs::remove_file(&pdf);
    let shown = pictures();
    let why = tr!("ui.print_rows.no_fingerprint").to_string();
    assert!(!shown.is_empty() && shown.iter().all(|p| p.as_ref().is_err_and(|e| *e == why)), "{shown:?}");
    close(&mut h.app);
}

/// "Point at face" waiting for a face gives up on Esc, on a second press, or when another design
/// is open (Vera): a face picked after that moves nothing.
#[test]
fn point_at_face_is_given_up_by_esc_and_a_face_picked_after_does_nothing() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    let plane = block_with_print(&mut h);
    start(&mut h.app, PRINT_ROWS);
    h.frames(2);
    let pointing = || CARD.with(|c| c.borrow().as_ref().and_then(|k| k.pointing));
    let ask = |h: &mut crate::scenario::Harness, ask: Ask| {
        let mut card = CARD.with(|c| c.borrow_mut().take()).unwrap();
        run_ask(&mut h.app, &mut card, ask);
        CARD.with(|c| *c.borrow_mut() = Some(card));
    };
    h.app.session.selection.clear();
    ask(&mut h, Ask::PointAt { plane, number: 2 });
    assert_eq!(pointing(), Some((plane, 2)));
    let esc = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
    h.frame_with(vec![esc]);
    assert!(open(&h.app), "Esc gives up pointing, not the card");
    assert_eq!(pointing(), None);
    let note = h.app.session.doc.manufacture.prints[0].rows.iter().find(|r| r.number == 2).and_then(|r| r.note).unwrap();
    let anchor = |h: &crate::scenario::Harness| h.app.session.doc.notes.iter().find(|n| n.id == note).map(|n| n.anchor);
    let before = anchor(&h);
    let body = h.app.session.model.state().bodies[0].name.clone();
    h.app.session.selection = vec![Sel::Face { body: body.clone(), index: 0, point: Vec3::new(0.0, 0.0, 0.0) }];
    h.frames(2);
    assert_eq!(anchor(&h), before, "a face picked after Esc moves nothing");
    assert!(h.app.session.doc.manufacture.prints[0].rows.iter().all(|r| r.pointed.is_none()));

    // Pressed again, it gives up too.
    h.app.session.selection.clear();
    ask(&mut h, Ask::PointAt { plane, number: 2 });
    ask(&mut h, Ask::PointCancel);
    assert_eq!(pointing(), None);

    // Pointed, the status line names the face.
    h.app.session.selection = vec![Sel::Face { body: body.clone(), index: 0, point: Vec3::new(0.0, 0.0, 0.0) }];
    ask(&mut h, Ask::PointAt { plane, number: 2 });
    let status = h.app.status.as_ref().map(|(text, ..)| text.clone()).unwrap_or_default();
    assert_eq!(status, format!("F2's note is on face 0 of {body}."));
    close(&mut h.app);
}

/// A one-sheet 17 x 11 print with a text layer, each `(x pt, y pt, text)` in 10 pt Helvetica.
#[cfg(not(target_arch = "wasm32"))]
fn tiny_print(lines: &[(f32, f32, &str)]) -> Vec<u8> {
    let text: String = lines.iter().map(|(x, y, t)| format!("BT /F1 10 Tf {x} {y} Td ({t}) Tj ET\n")).collect();
    let widths = vec!["500"; 224].join(" ");
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1224 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_owned(),
        format!("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding /FirstChar 32 /LastChar 255 /Widths [{widths}] >>"),
        format!("<< /Length {} >>\nstream\n{text}endstream", text.len()),
    ];
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (n, body) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", n + 1).as_bytes());
    }
    let xref = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for at in offsets {
        pdf.extend_from_slice(format!("{at:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).as_bytes());
    pdf
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_print_shows_beside_the_list_and_a_tag_under_the_pointer_lights_its_row() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 60, "width": 40, "height": 20})).unwrap();
    for x in [15.0, 45.0] {
        h.app.run("solid.cylinder", json!({"radius": 5, "height": 20, "base": [x, 20, 0], "axis": [0, 0, 1], "operation": "cut"})).unwrap();
    }
    let folder = std::env::temp_dir().join(format!("print-view-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let pdf = folder.join("2-99996_Rev_A.pdf");
    std::fs::write(&pdf, tiny_print(&[(300.0, 500.0, "2X \\330.394 THRU"), (600.0, 300.0, "2.362")])).unwrap();
    let path = pdf.to_string_lossy().into_owned();
    let plane = h.app.run("print.read", json!({"path": path})).unwrap()["plane"].as_u64().unwrap();
    start(&mut h.app, PRINT_ROWS);
    h.frames(2);
    PDFS.with(|c| c.borrow_mut().insert((h.app.session.document_id.clone(), plane), path.clone()));
    let ask = |h: &mut crate::scenario::Harness, ask: Ask| {
        let mut card = CARD.with(|c| c.borrow_mut().take()).unwrap();
        run_ask(&mut h.app, &mut card, ask);
        CARD.with(|c| *c.borrow_mut() = Some(card));
    };
    ask(&mut h, Ask::ViewPrint { plane });
    let mut drawn = None;
    for _ in 0..500 {
        h.frames(1);
        if let Some((rect, true)) = crate::manufacture_print_view::shown() {
            drawn = Some(rect);
            break;
        }
        assert_eq!(crate::manufacture_print_view::error(), None);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let image = drawn.expect("the page is drawn");
    let frame = h.app.universal_panel_frame().expect("panels");
    let list = frame.layout.sections.iter().find(|s| s.instance.0 == "print-callouts").expect("the list is docked");
    let list = crate::panel_runtime::egui_rect(list.outer);
    assert!(image.right() <= list.left(), "the print is beside its list, not over it: {image:?} {list:?}");
    // On a laptop's screen it opens beside the list too, whatever place it had on the large one.
    h.call("ui.resize", json!({"width": 1366, "height": 768}));
    h.frames(4);
    let frame = h.app.universal_panel_frame().expect("panels");
    let small = frame.layout.sections.iter().find(|s| s.instance.0 == "print-callouts").expect("the list is docked");
    let small = crate::panel_runtime::egui_rect(small.outer);
    let (page, _) = crate::manufacture_print_view::shown().expect("the print shows");
    assert!(small.right() <= 1366.0 && page.right() <= small.left(), "on a laptop: {page:?} {small:?}");
    h.call("ui.resize", json!({"width": 1600, "height": 1000}));
    h.frames(4);
    let (image, _) = crate::manufacture_print_view::shown().expect("the print shows");
    let (pages, bytes) = crate::manufacture_print_view::kept_pages();
    assert!(pages == 1 && bytes > 0, "the drawn page is kept while the view is open");

    // The pointer on a row's tag lights that row in the list and its faces on the model.
    let row = rows().into_iter().find(|r| r["text"].as_str().is_some_and(|t| t.contains(".394"))).expect("the hole row");
    let number = row["number"].as_u64().unwrap();
    let area: Vec<f32> = row["area"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect();
    let (tag, _) = crate::manufacture_print_view::tag_place(image, [area[0], area[1], area[2], area[3]]);
    h.frame_with(vec![egui::Event::PointerMoved(tag)]);
    h.frames(1);
    assert_eq!(CARD.with(|c| c.borrow().as_ref().and_then(|k| k.linked)), Some((plane, number)));
    // The list lights them the next time it is drawn.
    let lit = (0..3).any(|_| {
        h.frames(1);
        !highlighted(&h.app).is_empty()
    });
    assert!(lit, "its faces are lit: {:?}", rows());
    let lit: Vec<usize> = highlighted(&h.app).iter().filter_map(|s| if let Sel::Face { index, .. } = s { Some(*index) } else { None }).collect();
    let round: Vec<usize> = row["sizes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["what"] == "diameter")
        .flat_map(|s| s["faces"].as_array().unwrap())
        .map(|f| f["index"].as_u64().unwrap() as usize)
        .collect();
    assert_eq!(lit, round, "both holes' own faces, and no others");
    let selection = h.app.session.selection.clone();
    let press = |pressed| egui::Event::PointerButton { pos: tag, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.frame_with(vec![press(true), press(false)]);
    assert_eq!(h.app.session.selection, selection, "a tag clicked picks nothing on the model");

    // Pressed again, the print goes; another PDF is never shown under these tags.
    ask(&mut h, Ask::ViewPrint { plane });
    assert_eq!(crate::manufacture_print_view::viewing(&h.app), None);
    assert_eq!(crate::manufacture_print_view::kept_pages().0, 0, "closed, nothing is kept");
    std::fs::write(&pdf, tiny_print(&[(600.0, 300.0, "2.362")])).unwrap();
    ask(&mut h, Ask::ViewPrint { plane });
    let mut refused = None;
    for _ in 0..500 {
        h.frames(1);
        refused = crate::manufacture_print_view::error();
        if refused.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(refused, Some(tr!("ui.print_rows.other_pdf").to_string()));
    close(&mut h.app);
    assert_eq!(crate::manufacture_print_view::viewing(&h.app), None);
    let _ = std::fs::remove_dir_all(&folder);
}

/// The Manufacture panel shows the print with the list closed, and a click on
/// a tag opens the list at its row. The wrong PDF is not shown again.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_print_shows_with_the_list_closed() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 60, "width": 40, "height": 20})).unwrap();
    let folder = std::env::temp_dir().join(format!("print-alone-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let pdf = folder.join("2-99995_Rev_A.pdf");
    std::fs::write(&pdf, tiny_print(&[(300.0, 500.0, "2.362")])).unwrap();
    let path = pdf.to_string_lossy().into_owned();
    let plane = h.app.run("print.read", json!({"path": path})).unwrap()["plane"].as_u64().unwrap();
    let drawn = |h: &mut crate::scenario::Harness| {
        for _ in 0..500 {
            h.frames(1);
            if let Some((rect, true)) = crate::manufacture_print_view::shown() {
                return rect;
            }
            assert_eq!(crate::manufacture_print_view::error(), None);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the page is not drawn");
    };
    // The file found under the name it was read by; one of another name is not taken for it.
    show_found(&mut h.app, plane, Ok((Some(path.clone()), Vec::new(), None)));
    assert!(!open(&h.app));
    let image = drawn(&mut h);
    let area = h.app.session.doc.manufacture.prints[0].rows[0].area.expect("a place on the page").map(|v| v as f32);
    let (tag, _) = crate::manufacture_print_view::tag_place(image, area);
    h.frame_with(vec![egui::Event::PointerMoved(tag)]);
    let press = |pressed| egui::Event::PointerButton { pos: tag, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.frame_with(vec![press(true), press(false)]);
    h.frames(2);
    assert!(open(&h.app), "the click opens the list");
    assert_eq!(crate::manufacture_print_view::viewing(&h.app), Some(plane), "and the print stays");
    close(&mut h.app);
    // Its docked panel goes with it a frame later.
    h.frames(2);

    // Pressed twice: shown, then gone.
    view_print(&mut h.app, plane);
    drawn(&mut h);
    view_print(&mut h.app, plane);
    assert_eq!(crate::manufacture_print_view::viewing(&h.app), None);

    // A PDF changed since is refused, and closing it forgets it.
    std::fs::write(&pdf, tiny_print(&[(600.0, 300.0, "2.300")])).unwrap();
    view_print(&mut h.app, plane);
    for _ in 0..500 {
        h.frames(1);
        if crate::manufacture_print_view::error().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let esc = |pressed| egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    h.frame_with(vec![esc(true), esc(false)]);
    h.frames(1);
    assert_eq!(crate::manufacture_print_view::viewing(&h.app), None);
    assert!(PDFS.with(|c| c.borrow().is_empty()) && WRONG_PDF.with(|w| w.borrow().is_some()));
    let _ = std::fs::remove_dir_all(&folder);
}

/// The print beside the list drags to any size and keeps it, and a row opened in the list is brought
/// into sight on it and stays lit, on the model too (George, 2026-12-24).
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_print_drags_to_any_size_and_shows_the_open_rows_callout() {
    use crate::manufacture_print_view as view;
    let folder = std::env::temp_dir().join(format!("solidcraft-print-window-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let (mut h, plane, _) = read_print_on_a_block(&folder);
    press(&mut h, Ask::ViewPrint { plane });
    let drawn = |h: &mut crate::scenario::Harness| {
        for _ in 0..500 {
            h.frames(1);
            if let Some((_, true)) = view::shown() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the page is drawn: {:?}", view::error());
    };
    drawn(&mut h);
    h.frames(3);
    let (canvas, zoom) = view::looked();
    assert_eq!(zoom, 1.0);
    let drag = |h: &mut crate::scenario::Harness, from: egui::Pos2, by: egui::Vec2| {
        let button =
            |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        h.frame_with(vec![egui::Event::PointerMoved(from)]);
        h.frame_with(vec![button(from, true)]);
        h.frame_with(vec![egui::Event::PointerMoved(from + by * 0.5)]);
        h.frame_with(vec![egui::Event::PointerMoved(from + by)]);
        h.frame_with(vec![button(from + by, false)]);
        h.frames(3);
    };
    drag(&mut h, canvas.right_bottom() - egui::vec2(8.0, 8.0), egui::vec2(-150.0, -60.0));
    let (smaller, _) = view::looked();
    assert!(
        (smaller.width() - canvas.width() + 150.0).abs() < 2.0 && (smaller.height() - canvas.height() + 60.0).abs() < 2.0,
        "{canvas:?} {smaller:?}"
    );
    assert!((smaller.left_top() - canvas.left_top()).length() < 1.0, "its other corner stays: {canvas:?} {smaller:?}");
    let kept = h.app.preferences.cam_print_window.expect("the size is kept");
    press(&mut h, Ask::ViewPrint { plane });
    press(&mut h, Ask::ViewPrint { plane });
    drawn(&mut h);
    h.frames(3);
    let (again, _) = view::looked();
    assert!((again.width() - kept[0] as f32).abs() < 1.0 && (again.height() - kept[1] as f32).abs() < 1.0, "{again:?} {kept:?}");

    // The row opened: its callout comes to the middle, larger, and its faces stay lit with the
    // pointer elsewhere.
    let row = rows().into_iter().find(|r| r["text"] == "2.362").expect("the length");
    let number = row["number"].as_u64().unwrap();
    CARD.with(|c| c.borrow_mut().as_mut().unwrap().open = Some((plane, number)));
    h.frame_with(vec![egui::Event::PointerMoved(egui::pos2(2.0, 2.0))]);
    h.frames(3);
    let area: Vec<f32> = row["area"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect();
    let (canvas, zoom) = view::looked();
    let (_, callout) = view::tag_place(view::shown().unwrap().0, [area[0], area[1], area[2], area[3]]);
    assert!(zoom > 1.5 && canvas.contains_rect(callout), "zoom {zoom}: {callout:?} in {canvas:?}");
    assert!(!highlighted(&h.app).is_empty() && lights(&h.app), "its faces stay lit");
    // The wheel zooms where the pointer is; a drag moves the page and never past its edge.
    let at = canvas.center() + egui::vec2(40.0, 20.0);
    let under = |r: egui::Rect| (at - r.min) / r.size();
    let before = under(view::shown().unwrap().0);
    h.frame_with(vec![egui::Event::PointerMoved(at)]);
    let wheel = egui::Event::MouseWheel {
        source: egui::MouseWheelSource::Unknown,
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, 60.0),
        modifiers: egui::Modifiers::NONE,
        phase: egui::TouchPhase::Move,
    };
    h.frame_with(vec![wheel]);
    h.frames(1);
    let after = view::shown().unwrap().0;
    assert!(view::looked().1 > zoom * 1.2, "{zoom} {}", view::looked().1);
    assert!((under(after) - before).length() < 0.02, "{before:?} {:?}", under(after));
    drag(&mut h, canvas.center(), egui::vec2(60.0, 0.0));
    assert!((view::shown().unwrap().0.left() - after.left() - 60.0).abs() < 2.0);
    for _ in 0..40 {
        drag(&mut h, canvas.center(), egui::vec2(100.0, 0.0));
    }
    assert!(view::shown().unwrap().0.left() <= canvas.left() + 1.0, "never past the page's edge");
    // Closed, nothing is lit.
    CARD.with(|c| c.borrow_mut().as_mut().unwrap().open = None);
    h.frame_with(vec![egui::Event::PointerMoved(egui::pos2(2.0, 2.0))]);
    h.frames(2);
    assert!(highlighted(&h.app).is_empty());
    close(&mut h.app);
    let _ = std::fs::remove_dir_all(&folder);
}

/// The panel docks right of the view like the Browser and History, so its edge drags (George,
/// 2026-12-22: "it cant be resized"), and closing it closes the list.
#[test]
fn the_callouts_dock_in_a_panel_that_resizes() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    let _ = block_with_print(&mut h);
    let placed = |h: &crate::scenario::Harness| {
        let frame = h.app.universal_panel_frame()?;
        let section = frame.layout.sections.iter().find(|s| s.instance.0 == "print-callouts")?;
        Some((section.zone, crate::panel_runtime::egui_rect(section.outer)))
    };
    assert!(placed(&h).is_none());
    start(&mut h.app, PRINT_ROWS);
    h.frames(30);
    let (zone, before) = placed(&h).expect("the panel is docked");
    assert_eq!(zone, solidcraft_engine::panels::Zone::Right);
    assert!(before.width() >= 380.0, "wide enough for a callout, its size and its buttons: {before:?}");
    for width in [560.0, 340.0] {
        let size = json!({"target": {"type": "instance", "id": "print-callouts"}, "size": {"width": width, "height": 400}, "thickness_only": true});
        h.app.run_panel_command("panel.resize", &size).unwrap();
        h.frames(30);
        let (_, now) = placed(&h).expect("still docked");
        assert!((now.width() - width as f32).abs() < 2.0, "asked {width}, got {now:?}");
        let content = CONTENT.with(std::cell::Cell::get);
        assert!(content.right() <= now.right() + 0.5, "every row ends inside the panel at {width}: {content:?} in {now:?}");
    }
    close(&mut h.app);
    h.frames(30);
    assert!(placed(&h).is_none() && !open(&h.app));
}

/// The list opens on the rows still to check, one line a row; the rows that need a look open
/// before they can be accepted, and a tag clicked on the print opens its row whatever is showing.
#[test]
fn the_list_shows_what_is_left_to_check_and_a_row_outside_its_limits_opens_first() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    let plane = block_with_print(&mut h);
    start(&mut h.app, PRINT_ROWS);
    h.frames(3);
    let len = |mm: f64| format!("{mm:.4}");
    let checks: Vec<_> = rows().iter().map(|r| list::check_of(r, false, &len)).collect();
    assert_eq!(checks, [list::Check::Accept(None), list::Check::Look, list::Check::Accept(None)]);
    let shown = |filter: list::Filter| rows().iter().filter(|r| filter.has(r)).filter_map(|r| r["number"].as_u64()).collect::<Vec<_>>();
    assert_eq!(shown(list::Filter::ToCheck), [1, 2, 3]);

    let mut card = CARD.with(|c| c.borrow_mut().take()).unwrap();
    run_ask(&mut h.app, &mut card, Ask::AcceptAll { plane });
    CARD.with(|c| *c.borrow_mut() = Some(card));
    h.frames(2);
    assert_eq!((shown(list::Filter::ToCheck), shown(list::Filter::Accepted)), (vec![2], vec![1, 3]));
    // The kinds are one joined strip with "Show:" in front, right over the list.
    let part = |name: &str| crate::scenario::rect_of(&format!("dialog:list:print_rows_{name}")).unwrap_or_else(|| panic!("{name}"));
    let (check, accepted, all) = (part("to_check"), part("accepted"), part("all"));
    assert!((check.right() - accepted.left()).abs() < 0.5 && (accepted.right() - all.left()).abs() < 0.5, "{check:?} {accepted:?} {all:?}");
    let words = h.widget("Show:").expect("the words are drawn");
    assert!(words[0] < f64::from(check.left()), "left of the strip, not under it: {words:?} {check:?}");
    assert!((words[1] - f64::from(check.center().y)).abs() < 2.0, "level with the strip: {words:?} {check:?}");
    let button = |pressed| {
        let pos = accepted.center();
        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }
    };
    h.frame_with(vec![egui::Event::PointerMoved(accepted.center())]);
    h.frame_with(vec![button(true)]);
    h.frame_with(vec![button(false)]);
    h.frames(2);
    assert!(CARD.with(|c| c.borrow().as_ref().unwrap().filter) == list::Filter::Accepted);

    CARD.with(|c| {
        let mut card = c.borrow_mut();
        let card = card.as_mut().unwrap();
        card.filter = list::Filter::ToCheck;
        card.scroll_to = Some((plane, 1));
    });
    h.frames(2);
    let (filter, opened) = CARD.with(|c| c.borrow().as_ref().map(|k| (k.filter, k.open)).unwrap());
    assert_eq!((filter, opened), (list::Filter::All, Some((plane, 1))));
    close(&mut h.app);
}

/// Every text and label on the screen, one a line.
pub(crate) fn said(h: &crate::scenario::Harness) -> String {
    let nodes = &h.output.accesskit_update.as_ref().unwrap().nodes;
    nodes.iter().flat_map(|(_, n)| [n.label(), n.value()]).flatten().map(|t| format!("{t}\n")).collect()
}

/// Each kind of row says what Accept does with it (George, 2026-12-24: "what am I actually
/// accepting?"), and only a size that was looked for and isn't there is red.
#[test]
fn a_row_says_what_accept_does_and_only_a_size_not_found_is_red() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 60, "width": 40, "height": 20})).unwrap();
    h.app.run("solid.chamfer", json!({"edges": [[0, 0, 10], [60, 0, 10], [0, 40, 10], [60, 40, 10]], "distance": 1})).unwrap();
    let chamfer = |n: u64, degrees: f64| json!({"number": n, "page": 1, "kind": "chamfer", "value": 1.0, "places": 1, "degrees": degrees, "count": 4, "deviations": [0.1, -0.1], "lines": [format!("1.0 X {degrees}\u{00B0} TYP (4)")]});
    let callouts = json!([
        chamfer(1, 45.0),
        chamfer(2, 30.0),
        {"number": 3, "page": 1, "kind": "note", "lines": ["HARDEN THIS FACE ONLY"]},
        {"number": 4, "page": 1, "kind": "dimension", "value": 60.0, "places": 1, "deviations": [0.1, -0.1], "lines": ["60.0 \u{00B1}.1"]},
    ]);
    let params = json!({
        "callouts": callouts,
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99998", "revision": "A"},
        "print": {"file": "2-99998_Rev_A.pdf"},
        "units": "mm",
    });
    let plane = h.app.run("print.to_model", params).unwrap()["plane"].as_u64().unwrap();
    start(&mut h.app, PRINT_ROWS);
    h.frames(2);
    let t = solidcraft_theme::Tokens::get();
    let colours: Vec<egui::Color32> = rows().iter().map(tag_colour).collect();
    assert_eq!(colours, [t.warning, t.error, t.warning, t.warning]);
    let says = [
        "It stays a note on the part, not a dimension.",
        "Looked on the model and found no size like this.",
        "A note, not a size.",
        "is inside the print's limits. Accept if this is the right dim.",
    ];
    for (k, words) in says.iter().enumerate() {
        CARD.with(|c| c.borrow_mut().as_mut().unwrap().scroll_to = Some((plane, k as u64 + 1)));
        h.frames(3);
        let shown = said(&h);
        assert!(shown.contains(words), "row {}: {shown}", k + 1);
        assert_eq!(shown.contains("The model has all 4 places."), k == 0, "row {}: {shown}", k + 1);
        assert_eq!(shown.contains("Keep as note"), k == 1 || k == 2, "row {}: {shown}", k + 1);
        // Picking a face stands beside Accept only where the model gave none, and says what for.
        assert_eq!(shown.contains("Pick the chamfer"), k == 1, "row {}: {shown}", k + 1);
        assert_eq!(shown.contains("Move note to a face"), k == 2, "row {}: {shown}", k + 1);
    }
    close(&mut h.app);
}

/// A TYP with no number asks how many places it covers before it can be accepted, then shows its
/// sub-numbers; a size not found is measured between two faces clicked one after the other
/// (George, 2026-12-24).
#[test]
fn a_typ_asks_how_many_and_a_distance_is_measured_between_two_faces_clicked() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 60, "width": 40, "height": 20})).unwrap();
    h.app.run("solid.chamfer", json!({"edges": [[0, 0, 10], [60, 0, 10], [0, 40, 10], [60, 40, 10]], "distance": 1})).unwrap();
    let params = json!({
        "callouts": [
            {"number": 1, "page": 1, "kind": "chamfer", "value": 1.0, "places": 1, "degrees": 45.0, "deviations": [0.1, -0.1], "lines": ["1.0 X 45\u{00B0} TYP"]},
            {"number": 2, "page": 1, "kind": "dimension", "value": 75.0, "places": 1, "deviations": [20.0, -20.0], "lines": ["75.0 \u{00B1}20"]},
        ],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99997", "revision": "A"},
        "print": {"file": "2-99997_Rev_A.pdf"},
        "units": "mm",
    });
    let plane = h.app.run("print.to_model", params).unwrap()["plane"].as_u64().unwrap();
    start(&mut h.app, PRINT_ROWS);
    h.frames(2);
    let open_row = |h: &mut crate::scenario::Harness, n: u64| {
        CARD.with(|c| c.borrow_mut().as_mut().unwrap().scroll_to = Some((plane, n)));
        h.frames(3);
        said(h)
    };
    let ask = |h: &mut crate::scenario::Harness, ask: Ask| {
        let mut card = CARD.with(|c| c.borrow_mut().take()).unwrap();
        run_ask(&mut h.app, &mut card, ask);
        CARD.with(|c| *c.borrow_mut() = Some(card));
    };
    let shown = open_row(&mut h, 1);
    assert!(shown.contains("how many places does it cover?"), "{shown}");
    assert_eq!(CARD.with(|c| c.borrow().as_ref().unwrap().counts[&(plane, 1)].clone()), "4", "it starts at what the model has");
    ask(&mut h, Ask::Places { plane, number: 1, count: 4 });
    let shown = open_row(&mut h, 1);
    assert!(!shown.contains("how many places") && ["1.1", "1.2", "1.3", "1.4"].iter().all(|l| shown.contains(l)), "{shown}");

    // The two long sides, clicked one after the other, each a plain click that drops the last one.
    let body = h.app.session.model.state().bodies[0].name.clone();
    let count = h.app.session.model.state().bodies[0].body.face_count();
    ask(&mut h, Ask::Measure { plane, number: 2, need: 2 });
    assert!(open_row(&mut h, 2).contains("Click the face or edge at one end."));
    let far: Vec<usize> = (0..count).filter(|k| {
        matches!(solidcraft_kernel::face_surface(&h.app.session.model.state().bodies[0].body, *k), Some(solidcraft_kernel::FaceSurface::Plane { normal, .. }) if Vec3::from(normal).x.abs() > 0.999)
    }).collect();
    assert_eq!(far.len(), 2, "{far:?}");
    let click = |h: &mut crate::scenario::Harness, index: usize| {
        h.app.session.selection = vec![Sel::Face { body: body.clone(), index, point: Vec3::new(0.0, 0.0, 0.0) }];
        h.frames(2);
    };
    click(&mut h, far[0]);
    assert_eq!(highlighted(&h.app).len(), 1, "the face picked stays lit");
    assert!(said(&h).contains("Now click the face or edge at the other end."));
    click(&mut h, far[1]);
    assert!(!pointing(&h.app));
    let row = rows().into_iter().find(|r| r["number"] == 2).unwrap();
    assert!(row["status"] == "matched" && (row["sizes"][0]["model_mm"].as_f64().unwrap() - 60.0).abs() < 1e-6, "{row}");
    assert_eq!(row["makes_dimension"], true);
    close(&mut h.app);
}

/// A hole's size that two holes have, on a print that isn't laid on the part: after Accept the
/// status line says to look, and the row says it is on one of the two and how to move it.
#[test]
fn a_size_in_two_places_says_it_went_on_one_of_them() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 60, "width": 40, "height": 20})).unwrap();
    for x in [15.0, 45.0] {
        h.app.run("solid.cylinder", json!({"radius": 5, "height": 20, "base": [x, 20, 0], "axis": [0, 0, 1], "operation": "cut"})).unwrap();
    }
    let params = json!({
        "callouts": [
            {"number": 1, "page": 1, "kind": "hole", "value": 10.0, "places": 1, "diameter_sign": true, "deviations": [0.1, -0.1], "lines": ["\u{00D8}10.0 \u{00B1}.1"]},
            {"number": 2, "page": 1, "kind": "dimension", "value": 60.0, "places": 1, "deviations": [0.1, -0.1], "lines": ["60.0 \u{00B1}.1"]},
            {"number": 3, "page": 1, "kind": "hole", "value": 10.0, "places": 1, "diameter_sign": true, "deviations": [0.1, -0.1], "lines": ["\u{00D8}10.0 \u{00B1}.1"]},
            {"number": 4, "page": 1, "kind": "hole", "value": 10.0, "places": 1, "diameter_sign": true, "deviations": [0.1, -0.1], "lines": ["\u{00D8}10.0 \u{00B1}.1"]},
        ],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99996", "revision": "A"},
        "print": {"file": "2-99996_Rev_A.pdf"},
        "units": "mm",
    });
    let plane = h.app.run("print.to_model", params).unwrap()["plane"].as_u64().unwrap();
    start(&mut h.app, PRINT_ROWS);
    h.frames(2);
    let mut card = CARD.with(|c| c.borrow_mut().take()).unwrap();
    for number in [1, 2] {
        h.app.status = None;
        run_ask(&mut h.app, &mut card, Ask::Accept { plane, row: json!({"number": number}) });
        let status = h.app.status.as_ref().map(|s| s.0.clone()).unwrap_or_default();
        assert_eq!(status.contains("Check where 1 went"), number == 1, "{status}");
    }
    // Accept all says the first one it left with its why, and names the others.
    run_ask(&mut h.app, &mut card, Ask::AcceptAll { plane });
    let status = h.app.status.as_ref().map(|s| s.0.clone()).unwrap_or_default();
    assert!(status.contains("F3 not accepted: ") && status.contains("Also not accepted: F4."), "{status}");
    CARD.with(|c| *c.borrow_mut() = Some(card));
    for number in [1, 2] {
        CARD.with(|c| c.borrow_mut().as_mut().unwrap().scroll_to = Some((plane, number)));
        h.frames(3);
        let shown = said(&h);
        assert_eq!(shown.contains("On 1 of 2 places with this size"), number == 1, "row {number}: {shown}");
    }
    close(&mut h.app);
}

/// A chamfer two edges have, accepted as a note: the row says the size is in more than one place.
#[test]
fn a_chamfer_in_two_places_says_so_as_a_note() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 60, "width": 40, "height": 20})).unwrap();
    h.app.run("solid.chamfer", json!({"edges": [[0, 0, 10], [60, 40, 10]], "distance": 1})).unwrap();
    let params = json!({
        "callouts": [{"number": 1, "page": 1, "kind": "chamfer", "value": 1.0, "places": 1, "degrees": 45.0, "deviations": [0.1, -0.1], "lines": ["1.0 X 45\u{00B0}"]}],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99996", "revision": "A"},
        "print": {"file": "2-99996_Rev_A.pdf"},
        "units": "mm",
    });
    let plane = h.app.run("print.to_model", params).unwrap()["plane"].as_u64().unwrap();
    start(&mut h.app, PRINT_ROWS);
    h.frames(2);
    let mut card = CARD.with(|c| c.borrow_mut().take()).unwrap();
    run_ask(&mut h.app, &mut card, Ask::Accept { plane, row: json!({"number": 1}) });
    CARD.with(|c| *c.borrow_mut() = Some(card));
    CARD.with(|c| c.borrow_mut().as_mut().unwrap().scroll_to = Some((plane, 1)));
    h.frames(3);
    let shown = said(&h);
    assert!(shown.contains("This size is in more than one place on the part") && !shown.contains("On 1 of 2"), "{shown}");
    close(&mut h.app);
}

/// A print whose 0 is on a bore: the list and the line after the press name it, and the line names a
/// body the print's sizes are not on (a weldment's other piece) as left where it was. Two rows with
/// their 0s at different places say so.
#[test]
fn the_print_zero_names_the_bore_and_what_stayed_behind() {
    let shown = |second: &[(&str, f64)]| {
        let mut h = crate::scenario::Harness::new();
        h.app.home.open = false;
        h.app.run("solid.box", json!({"length": 150, "width": 40, "height": 20, "body_name": "Plate"})).unwrap();
        h.app
            .run("solid.box", json!({"length": 150, "width": 10, "height": 60, "corner": [0, 40, 0], "operation": "new", "body_name": "Rib"}))
            .unwrap();
        for (x, r) in [(32.0, 3.0), (70.0, 8.0), (81.0, 2.0), (95.0, 3.0)] {
            h.app.run("solid.cylinder", json!({"radius": r, "height": 20, "base": [x, 13, 0], "axis": [0, 0, 1], "operation": "cut"})).unwrap();
        }
        let row = [("38.0", 62.0), (".0", 100.0), ("11.0", 111.0), ("25.0", 125.0)].map(|(t, x)| (t, x, 50.0));
        let callouts: Vec<Value> = row
            .into_iter()
            .chain(second.iter().map(|(t, x)| (*t, *x, 90.0)))
            .zip(1..)
            .map(|((text, x, y), n)| {
                // A printed 0 has no tolerance of its own.
                let deviations = if text == ".0" { Value::Null } else { json!([0.1, -0.1]) };
                json!({"number": n, "page": 1, "kind": "dimension", "value": text.parse::<f64>().unwrap(), "places": 1, "deviations": deviations,
                    "lines": [text], "box_mm": [[x - 2.0, y - 4.0], [x + 2.0, y + 4.0]]})
            })
            .collect();
        let params = json!({"callouts": callouts, "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
            "part": {"number": "2-99996", "revision": "A"}, "print": {"file": "2-99996_Rev_A.pdf"}, "units": "mm"});
        let plane = h.app.run("print.to_model", params).unwrap()["plane"].as_u64().unwrap();
        start(&mut h.app, PRINT_ROWS);
        h.frames(3);
        (h, plane)
    };
    let (mut h, plane) = shown(&[]);
    let words = said(&h);
    assert!(words.contains("(the center of the ") && words.contains(" diameter)"), "{words}");
    let mut card = CARD.with(|c| c.borrow_mut().take()).unwrap();
    run_ask(&mut h.app, &mut card, Ask::ZeroMove { plane });
    let status = h.app.status.as_ref().map(|s| s.0.clone()).unwrap_or_default();
    assert!(status.contains("(the center of the ") && status.contains("Left where they were: Rib."), "{status}");
    CARD.with(|c| *c.borrow_mut() = Some(card));
    close(&mut h.app);

    let (mut h, _) = shown(&[(".0", 60.0), ("32.0", 92.0), ("70.0", 130.0), ("81.0", 141.0)]);
    let words = said(&h);
    assert!(words.contains("Two rows of dimensions give X a different zero"), "{words}");
    close(&mut h.app);
}

/// Several model sizes: each shown once, the ones outside the print's limits apart; one left
/// inside is accepted by the check with its own place in the list.
#[test]
fn sizes_outside_the_limits_are_kept_apart_and_a_repeated_size_shows_once() {
    let len = |mm: f64| format!("{mm:.3}");
    let sizes = |all: &[f64]| all.iter().map(|mm| json!({"model_mm": mm, "faces": []})).collect::<Vec<_>>();
    let row = |all: &[f64]| {
        json!({"state": "waiting", "status": "several", "kind": "linear", "print_mm": 36.83, "upper_mm": 0.13, "lower_mm": -0.13,
               "tolerance_from": "title_block", "sizes": sizes(all)})
    };
    let two = row(&[37.04, 36.835, 36.835, 36.74, 36.56]);
    let (fits, outside) = list::sizes_of(&two, &len);
    assert_eq!(fits, [(1, 36.835), (3, 36.74)]);
    assert_eq!(outside, [(0, 37.04), (4, 36.56)]);
    assert_eq!(list::check_of(&two, false, &len), list::Check::Look);
    // Told by the print's dimensions together, the check takes it with no size picked.
    let mut told = two.clone();
    told["confirmed"] = json!(true);
    assert_eq!(list::check_of(&told, false, &len), list::Check::Accept(None));
    // What a line lights on the model is what it shows and accepts, not whichever size is first.
    assert_eq!(list::sizes_shown(&two, &len), [1, 3]);
    assert_eq!(list::sizes_shown(&row(&[37.04, 36.835, 36.835]), &len), [1]);
    assert_eq!(list::sizes_shown(&row(&[37.04, 36.56]), &len), [0, 1], "none fits: the ones it says are outside");
    let limits = |lower: Value, upper: Value| {
        let mut row = row(&[36.835]);
        (row["lower_mm"], row["upper_mm"]) = (lower, upper);
        list::limits_text(&row, &len)
    };
    assert_eq!(limits(Value::Null, json!(0.13)).as_deref(), Some("At most 36.960"));
    assert_eq!(limits(json!(-0.13), Value::Null).as_deref(), Some("At least 36.700"));
    assert_eq!(limits(Value::Null, Value::Null), None);
    assert_eq!(list::check_of(&row(&[37.04, 36.835, 36.835]), false, &len), list::Check::Accept(Some(1)));
    let mut bare = row(&[36.835]);
    bare["tolerance_from"] = Value::Null;
    assert_eq!(list::check_of(&bare, false, &len), list::Check::Look, "no tolerance: a person types one or accepts it as a note");
    assert_eq!(list::check_of(&bare, true, &len), list::Check::Accept(Some(0)));
}

/// A drilled block with its two-callout print read onto it, the list open and its PDF known.
#[cfg(not(target_arch = "wasm32"))]
fn read_print_on_a_block(folder: &std::path::Path) -> (crate::scenario::Harness, u64, String) {
    read_lines_on_a_block(folder, &[(300.0, 500.0, "1.575"), (600.0, 300.0, "2.362")])
}

/// The same block, 60 x 40 x 20 mm, with a print of these lines.
#[cfg(not(target_arch = "wasm32"))]
fn read_lines_on_a_block(folder: &std::path::Path, lines: &[(f32, f32, &str)]) -> (crate::scenario::Harness, u64, String) {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 60, "width": 40, "height": 20})).unwrap();
    std::fs::create_dir_all(folder).unwrap();
    let path = folder.join("2-99995_Rev_A.pdf").to_string_lossy().into_owned();
    std::fs::write(&path, tiny_print(lines)).unwrap();
    let plane = h.app.run("print.read", json!({"path": path})).unwrap()["plane"].as_u64().unwrap();
    start(&mut h.app, PRINT_ROWS);
    h.frames(2);
    PDFS.with(|c| c.borrow_mut().insert((h.app.session.document_id.clone(), plane), path.clone()));
    (h, plane, path)
}

#[cfg(not(target_arch = "wasm32"))]
fn press(h: &mut crate::scenario::Harness, ask: Ask) {
    let mut card = CARD.with(|c| c.borrow_mut().take()).unwrap();
    run_ask(&mut h.app, &mut card, ask);
    CARD.with(|c| *c.borrow_mut() = Some(card));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_page_waits_for_other_drawings_and_then_appears() {
    use solidcraft_engine::io::print_render::{MAX_RUNNING, Running};
    let folder = std::env::temp_dir().join(format!("print-view-busy-{}", std::process::id()));
    let (mut h, plane, _) = read_print_on_a_block(&folder);
    // Every place for a drawing taken, as when pages are turned quickly.
    let mut held = Vec::new();
    while held.len() < MAX_RUNNING {
        match Running::start() {
            Some(place) => held.push(place),
            None => std::thread::sleep(std::time::Duration::from_millis(10)),
        }
    }
    press(&mut h, Ask::ViewPrint { plane });
    for _ in 0..40 {
        h.frames(1);
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert_eq!(crate::manufacture_print_view::error(), None, "waiting is not a failure");
        assert!(crate::manufacture_print_view::shown().is_none(), "nothing to show yet");
    }
    drop(held);
    let drawn = (0..1000).any(|_| {
        h.frames(1);
        std::thread::sleep(std::time::Duration::from_millis(10));
        matches!(crate::manufacture_print_view::shown(), Some((_, true)))
    });
    assert!(drawn, "the page appears once the others are done: {:?}", crate::manufacture_print_view::error());
    close(&mut h.app);
    let _ = std::fs::remove_dir_all(&folder);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_tagged_copy_starts_outside_the_approved_prints_and_is_written_on_a_worker() {
    let part = std::env::temp_dir().join(format!("print-tagged-{}", std::process::id()));
    let approved = part.join("Approved_Prints");
    let name = |pdf: std::path::PathBuf| std::path::PathBuf::from(tagged_name(&pdf.to_string_lossy()));
    assert_eq!(name(approved.join("a.pdf")), part.join("a_Tagged.pdf"), "the part's folder, not the approved prints");
    assert_eq!(name(part.join("a.pdf")), part.join("a_Tagged.pdf"));

    let (mut h, plane, path) = read_print_on_a_block(&approved);
    let out = tagged_name(&path);
    write_tagged(&mut h.app, plane, &path, &out);
    // The list closed early: how the copy went is still said.
    close(&mut h.app);
    let done = (0..1000).any(|_| {
        h.frames(1);
        std::thread::sleep(std::time::Duration::from_millis(10));
        TAGGING.with(|t| t.borrow().is_none())
    });
    assert!(done, "the worker's answer is taken");
    assert!(std::path::Path::new(&out).is_file(), "written: {out}");
    let _ = std::fs::remove_dir_all(&part);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_print_says_the_unit_it_was_read_in_and_is_read_in_the_other_when_asked() {
    // What is read goes on the part, one test at a time.
    let _one = crate::manufacture_print_on_part::tests::one_at_a_time();
    let folder = std::env::temp_dir().join(format!("print-units-{}", std::process::id()));
    let (mut h, plane, _) = read_lines_on_a_block(&folder, &[(200.0, 500.0, "60.0"), (400.0, 400.0, "40.0"), (600.0, 300.0, "20.0")]);
    let read = |h: &mut crate::scenario::Harness| h.app.run(PRINT_ROWS, json!({})).unwrap()["prints"][0].clone();
    let print = read(&mut h);
    assert_eq!((&print["units"], &print["units_from"]), (&json!("mm"), &json!("model")), "no unit on it, and its sizes are the block's in mm");
    let mut press_and_wait = |units| {
        press(&mut h, Ask::ReadIn { plane, units });
        let done = (0..1000).any(|_| {
            h.frames(1);
            std::thread::sleep(std::time::Duration::from_millis(10));
            !reading()
        });
        assert!(done, "read again");
        assert!(!working(), "what isn't on the part, taken off say, stays off when it is read again");
        h.frames(1);
        let prints = h.app.run(PRINT_ROWS, json!({})).unwrap()["prints"].clone();
        assert_eq!(prints.as_array().map(Vec::len), Some(1), "the same print, not a second one");
        prints[0].clone()
    };
    let inches = press_and_wait("in");
    assert_eq!((&inches["units"], &inches["units_from"]), (&json!("in"), &json!("given")));
    assert!(inches["rows"].as_array().unwrap().iter().all(|r| r["status"] != "matched"), "nothing on the block is 60 inches: {inches}");
    let metric = press_and_wait("mm");
    assert_eq!((&metric["units"], &metric["units_from"]), (&json!("mm"), &json!("given")));
    assert!(metric["rows"].as_array().unwrap().iter().all(|r| r["status"] == "matched"), "{metric}");
    close(&mut h.app);
    let _ = std::fs::remove_dir_all(&folder);
}

/// "A newer print may be there" is said about the print Read print took: it stays while that one
/// is read again, and goes when another is read or that one can't be read.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_newer_print_may_be_there_goes_with_the_print_it_was_said_of() {
    // What is read goes on the part, one test at a time.
    let _one = crate::manufacture_print_on_part::tests::one_at_a_time();
    let folder = std::env::temp_dir().join(format!("print-unsure-{}", std::process::id()));
    let (mut h, plane, path) = read_print_on_a_block(&folder);
    let other = folder.join("2-99995_Rev_B.pdf").to_string_lossy().into_owned();
    std::fs::write(&other, tiny_print(&[(300.0, 500.0, "2.362")])).unwrap();
    let broken = folder.join("2-99995_Rev_C.pdf").to_string_lossy().into_owned();
    std::fs::write(&broken, b"not a print").unwrap();
    let mut said_after = |said_of: &str, read: &str| {
        CARD.with(|c| {
            let mut card = c.borrow_mut();
            let card = card.as_mut().unwrap();
            card.unsure = Some((said_of.to_owned(), "a newer print may be there".to_owned()));
            card.pages.insert((plane, 1), Ok(Vec::new()));
        });
        press(&mut h, Ask::ReadChoice(read.to_owned()));
        let done = (0..1000).any(|_| {
            h.frames(1);
            std::thread::sleep(std::time::Duration::from_millis(10));
            !reading()
        });
        assert!(done, "{read} is done with");
        crate::manufacture_print_on_part::tests::settle(&mut h);
        h.frames(1);
        CARD.with(|c| c.borrow().as_ref().map(|card| (card.unsure.is_some(), card.pages.contains_key(&(plane, 1))))).unwrap()
    };
    assert_eq!(said_after(&path, &path), (true, false), "the same print read again: still said, its pictures cut afresh");
    assert!(!said_after(&path, &other).0, "another print was read");
    assert!(!said_after(&broken, &broken).0, "that print couldn't be read");
    close(&mut h.app);
    let _ = std::fs::remove_dir_all(&folder);
}

/// In the narrowest panel a line's sizes and its X are whole: "Look" is a press on the line there.
#[test]
fn the_narrowest_list_shows_a_lines_sizes_whole() {
    let (mut h, _, folder) = crate::manufacture_print_on_part::tests::plate_with_print("narrowest");
    crate::manufacture_print_rows::start(&mut h.app, crate::manufacture_print_rows::PRINT_ROWS);
    let ctx = crate::fonts::test_context();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(250.0, 900.0));
    let mut texts = Vec::new();
    for _ in 0..4 {
        let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| crate::manufacture_print_rows::panel_content(&mut h.app, ui));
        out.textures_delta.clear();
        texts = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some((t.galley.job.text.clone(), t.galley.elided)),
                _ => None,
            })
            .collect();
    }
    let sizes: Vec<_> = texts.iter().filter(|(text, _)| text.starts_with("76.2") || text.starts_with("19.05")).collect();
    assert_eq!(sizes.len(), 2, "{texts:?}");
    assert!(sizes.iter().all(|(_, elided)| !elided), "{sizes:?}");
    let _ = std::fs::remove_dir_all(folder);
}
