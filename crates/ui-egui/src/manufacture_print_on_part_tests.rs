//! The print laid over the part, run through the app, on a made-up plate and its print.

use serde_json::json;

use super::*;
use crate::scenario::Harness;

/// A one-page print of `content`, in the page's own drawing operators.
fn pdf(content: &str) -> Vec<u8> {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1224 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_owned(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_owned(),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
    ];
    let (mut out, mut offsets) = (String::from("%PDF-1.7\n"), Vec::new());
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out += &format!("{} 0 obj\n{o}\nendobj\n", i + 1);
    }
    let start = out.len();
    out += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for o in offsets {
        out += &format!("{o:010} 00000 n \n");
    }
    out += &format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n", objects.len() + 1);
    out.into_bytes()
}

/// The app with a 3.000 x 2.000 x .750 plate and its print read: the top and front views at 1:1,
/// a size beside each.
pub(crate) fn plate_with_print(name: &str) -> (Harness, u64, std::path::PathBuf) {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 76.2, "width": 50.8, "height": 19.05})).unwrap();
    let folder = std::env::temp_dir().join(format!("print-on-part-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("TEST-1_Rev_A.pdf");
    let content = "1 w 200 380 216 144 re S 200 230 216 54 re S 200 370 m 200 340 l S 416 370 m 416 340 l S 200 348 m 416 348 l S \
                   BT /F1 10 Tf 292 332 Td (3.000) Tj ET BT /F1 10 Tf 426 253 Td (.750) Tj ET";
    std::fs::write(&path, pdf(content)).unwrap();
    let path = path.to_string_lossy().to_string();
    let plane = h.app.run("print.read", json!({"path": &path})).unwrap()["plane"].as_u64().unwrap();
    manufacture_print_rows::keep_print_pdf(&h.app, plane, path);
    (h, plane, folder)
}

/// One test lays a print at a time: the views found ahead are kept in one place for the program.
pub(crate) fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static LAYS: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LAYS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) fn settle(h: &mut Harness) {
    for _ in 0..600 {
        h.frames(1);
        if LAYING.with(|l| l.borrow().is_none()) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("the views were never laid");
}

#[test]
fn the_button_lays_the_views_and_the_slider_moves_them_before_it_lets_go() {
    let _one = one_at_a_time();
    let (mut h, plane, folder) = plate_with_print("slide");
    manufacture_print_rows::start(&mut h.app, manufacture_print_rows::PRINT_ROWS);
    h.frames(2);
    let says_to_lay = |h: &Harness| manufacture_print_rows::tests::said(h).contains("To see the dims on the part, press \"Lay print on part\".");
    assert!(says_to_lay(&h));
    ask(Ask::Lay { plane });
    settle(&mut h);
    assert!(!says_to_lay(&h));
    let sides: Vec<String> = laid(&h.app, plane).iter().map(|(s, _, _)| (*s).to_owned()).collect();
    assert_eq!(sides.len(), 2, "{sides:?} {:?}", h.app.status);
    assert!(sides.contains(&"top".to_owned()) && sides.contains(&"front".to_owned()), "{sides:?}");

    // Dragging moves the top view on screen only: up, off the plate.
    let revision = h.app.session.revision;
    let top = laid(&h.app, plane).iter().find(|(s, _, _)| *s == "top").unwrap().2.clone();
    let zero = [cad_values::Vec3::ZERO; 4];
    SLIDING.with(|s| *s.borrow_mut() = Some((h.app.session.document_id.clone(), plane, 25.4)));
    assert!(slid(&h.app, &top, zero).iter().all(|p| (p.z - 25.4).abs() < 1e-9 && p.x == 0.0 && p.y == 0.0));
    assert_eq!(h.app.session.revision, revision);
    // Letting go is one command; then the views stand there and nothing is sliding.
    ask(Ask::Edit { params: json!({"plane": plane, "stand_off_mm": 25.4}) });
    h.frames(2);
    assert!(SLIDING.with(|s| s.borrow().is_none()));
    let top = laid(&h.app, plane).iter().find(|(s, _, _)| *s == "top").unwrap().2.clone();
    assert_eq!(solidcraft_engine::cmd::print_view_stands_off(&top.plane), Some(25.4));

    // Taken off, the button is back.
    ask(Ask::Edit { params: json!({"plane": plane, "remove": true}) });
    h.frames(2);
    assert!(laid(&h.app, plane).is_empty() && says_to_lay(&h));
    let _ = std::fs::remove_dir_all(folder);
    manufacture_print_rows::close(&mut h.app);
}

#[test]
fn a_print_just_read_goes_on_the_part_by_itself() {
    let _one = one_at_a_time();
    let (mut h, plane, folder) = plate_with_print("read");
    h.app.set_localized_status("Read.".to_owned(), false);
    just_read(&mut h.app, plane);
    settle(&mut h);
    assert_eq!(laid(&h.app, plane).len(), 2, "{:?}", h.app.status);
    let said = h.app.status.clone().unwrap();
    assert!(said.0.starts_with("Read. ") && !said.2, "what the read said stays: {said:?}");
    // Once all of it is OK'd nothing is drawn until something is pointed at: no picture of a view,
    // and no callout.
    for row in &mut std::sync::Arc::make_mut(&mut h.app.session.doc_mut().manufacture).prints[0].rows {
        row.accepted = true;
    }
    h.app.session.revision += 1;
    h.frames(2);
    for (_, _, canvas) in laid(&h.app, plane) {
        let id = canvas.id.number().unwrap();
        let corners = h.app.session.doc.canvas_corners(&h.app.session.doc.evaluation_values(), canvas, &h.app.session.model.state()).unwrap();
        assert!(!crate::manufacture_print_dims::picture_reads(&h.app, id, corners.map(cad_values::Vec3::from)), "{id}");
    }
    assert!(crate::manufacture_print_labels::faces_meant(&h.app).is_empty());
    // With no solid shown there is nothing to lay it on, and nobody asked.
    ask(Ask::Edit { params: json!({"plane": plane, "remove": true}) });
    h.frames(2);
    let body = h.app.session.model.state().bodies[0].name.clone();
    h.app.session.visibility.hidden_bodies.push(body);
    let before = h.app.status.clone().map(|s| s.0);
    just_read(&mut h.app, plane);
    assert!(LAYING.with(|l| l.borrow().is_none()) && h.app.status.clone().map(|s| s.0) == before);
    // Stop ends the laying alone: the print stays read, and that is what is said.
    h.app.session.visibility.hidden_bodies.clear();
    let rows = record(&h.app, plane).unwrap().rows.len();
    h.app.set_localized_status("Read.".to_owned(), false);
    just_read(&mut h.app, plane);
    assert!(LAYING.with(|l| l.borrow().is_some()) && manufacture_print_rows::working());
    manufacture_print_rows::stop_work(&mut h.app);
    settle(&mut h);
    assert!(laid(&h.app, plane).is_empty() && !manufacture_print_rows::working());
    assert_eq!((record(&h.app, plane).unwrap().rows.len(), h.app.status.clone().unwrap().0.as_str()), (rows, "Read."));
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn a_print_being_worked_on_is_not_laid_until_that_is_done() {
    let _one = one_at_a_time();
    let (mut h, plane, folder) = plate_with_print("busy");
    // Something else is being done to it, with the step box's Stop its own.
    let other = manufacture_print_rows::start_work(PrintStep::Tagging);
    ask(Ask::Lay { plane });
    h.frames(2);
    assert!(LAYING.with(|l| l.borrow().is_none()) && laid(&h.app, plane).is_empty());
    assert!(manufacture_print_rows::working() && other.step() == PrintStep::Tagging && !other.stopped());
    manufacture_print_rows::end_work();
    ask(Ask::Lay { plane });
    settle(&mut h);
    assert_eq!(laid(&h.app, plane).len(), 2, "{:?}", h.app.status);
    assert!(!manufacture_print_rows::working());
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn a_part_changed_while_its_views_are_found_has_them_found_again_off_the_window() {
    let _one = one_at_a_time();
    let (mut h, plane, folder) = plate_with_print("changed");
    ask(Ask::Lay { plane });
    h.frames(1);
    assert!(LAYING.with(|l| l.borrow().is_some()));
    // The answer for the plate as it was is in, not taken yet, when a hole is cut.
    let pdf = manufacture_print_rows::print_pdf(&h.app, plane).unwrap();
    for _ in 0..600 {
        if solidcraft_engine::cmd::print_lay_is_ready(&h.app.session, plane, &pdf) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(solidcraft_engine::cmd::print_lay_is_ready(&h.app.session, plane, &pdf));
    let hole = json!({"radius": 3, "height": 40, "base": [20, 20, -5], "axis": [0, 0, 1], "operation": "cut"});
    h.app.run("solid.cylinder", hole).unwrap();
    assert!(!solidcraft_engine::cmd::print_lay_is_ready(&h.app.session, plane, &pdf));
    h.frames(1);
    assert!(LAYING.with(|l| l.borrow().is_some()) && laid(&h.app, plane).is_empty(), "found again on a worker, nothing laid yet");
    settle(&mut h);
    assert_eq!(laid(&h.app, plane).len(), 2, "{:?}", h.app.status);
    let _ = std::fs::remove_dir_all(folder);
}
