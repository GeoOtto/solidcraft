//! Section Analysis' plane clicked on the vise and on the stock, over and beside the part.

use super::*;
use crate::scenario::Harness;

/// A part and a setup in the test vise, drawn with its stock, and Section Analysis open.
fn sectioning(root: &std::path::Path) -> Harness {
    let _ = std::fs::remove_dir_all(root);
    std::fs::create_dir_all(root).unwrap();
    let def = crate::manufacture_fixture_view::tests::library_with_a_vise(root);
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.preferences.cam_fixture_library = root.to_string_lossy().into_owned();
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "corner": [0, 0, -20], "body_name": "Part"})).unwrap();
    let stock = json!({"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]});
    let made = h.app.run("cam.setup.create", json!({"part_bodies": ["Part"], "stock": stock, "workholding": [{"def": def, "config": {}}]})).unwrap();
    crate::manufacture_window::open(&mut h.app);
    h.app.ui.tab = crate::manufacture_window::TAB.into();
    h.app.manufacture.as_mut().unwrap().pick = Some(crate::manufacture_window::Pick::Setup(made["setup"].as_str().unwrap().into()));
    h.app.start("inspect.section");
    for _ in 0..600 {
        h.frames(1);
        let vise = !crate::manufacture_fixture_view::met(&h.app, &mut |_, _| Some(())).is_empty();
        if vise && crate::manufacture_stock_view::still(&h.app, &h.ctx).is_some() {
            return h;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("the vise and the stock are drawn");
}

/// A click at `at`, seen from over the front: the plane it leaves the dialog with.
fn click(h: &mut Harness, at: [f64; 3]) -> Option<([f64; 3], [f64; 3])> {
    if let Some(d) = h.app.dialog.as_mut() {
        d.extra.remove("plane");
    }
    let proj = crate::viewport::projection(&h.app, egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)));
    let spot = proj.to_screen(at.into()).expect("in view");
    let ctx = h.ctx.clone();
    view(&mut h.app, &ctx, &proj, Some(spot));
    let plane = h.app.dialog.as_ref()?.extra.get("plane")?.clone();
    let v = |k: &str| serde_json::from_value(plane[k].clone()).unwrap();
    Some((v("origin"), v("normal")))
}

#[track_caller]
fn flat_at(met: Option<([f64; 3], [f64; 3])>, z: f64) {
    let (o, n) = met.expect("a plane");
    assert!((o[2] - z).abs() < 1e-3 && (n[2] - 1.0).abs() < 1e-6, "{o:?} {n:?}: the level face at {z}");
}

#[test]
fn a_section_starts_from_a_face_of_the_vise_or_the_stock() {
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-section-pick-{}", std::process::id()));
    let mut h = sectioning(&root);
    h.app.preferences.cam_stock_opacity = 20;
    // The fixed jaw's top, off the end of the part, and the cut an offset into it leaves.
    flat_at(click(&mut h, [75.0, -10.0, 10.0]), 10.0);
    if let Some(Kind::Section { offset, .. }) = h.app.dialog.as_mut().map(|d| &mut d.kind) {
        *offset = "5 mm".into();
    }
    let cut = crate::viewport::section_planes(&h.app);
    assert!(matches!(cut[..], [c] if (c.origin.z - 5.0).abs() < 1e-6), "{cut:?}");
    // What the section takes away takes no click: the jaw's top is gone, and what shows is its cut.
    assert!(click(&mut h, [75.0, -10.0, 10.0]).is_some_and(|(o, _)| o[2] > 9.0), "the plane goes before the click, and its cut with it");
    if let Some(Kind::Section { offset, .. }) = h.app.dialog.as_mut().map(|d| &mut d.kind) {
        *offset = "0 mm".into();
    }
    // The stock's top with no part under the click; over the part a see-through stock leaves it that.
    flat_at(click(&mut h, [10.0, 45.0, 0.0]), 0.0);
    assert_eq!(click(&mut h, [20.0, 10.0, 0.0]), None);
    // A solid one hides it, and takes the click.
    h.app.preferences.cam_stock_opacity = 100;
    flat_at(click(&mut h, [20.0, 10.0, 0.0]), 0.0);
    // Beside everything the dialog goes on waiting.
    assert_eq!(click(&mut h, [500.0, 300.0, 0.0]), None);
    // With another section on, what that one hides is let by, and its cut face is no face to start from.
    h.app.dialog = None;
    h.app.session.execute("inspect.section", &json!({"plane": "XY", "offset": 5})).unwrap();
    h.app.start("inspect.section");
    assert_eq!(click(&mut h, [75.0, -10.0, 5.0]), None);
    let _ = std::fs::remove_dir_all(&root);
}
