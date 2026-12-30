//! The Engrave form's text box: grabbing it, and where a drag puts the text.

use cad_geom::det::DetMath;
use solidcraft_engine::doc::manufacture::model::{Engrave, EngraveContent};

use super::*;

fn text(t: &str, start: [f64; 2], height: f64, angle: f64) -> Engrave {
    Engrave {
        content: EngraveContent::Text { text: t.into() },
        start,
        top: 20.0,
        face: None,
        height,
        depth: 0.1,
        angle,
        clearance: 2.0,
        sharp_corners: true,
    }
}

#[test]
fn the_box_is_grabbed_inside_and_near_it_only() {
    let e = text("II", [10.0, 20.0], 6.0, 0.0);
    let length = text_length("II", 6.0);
    assert!(length > 0.0);
    assert!(on_box(&e, [10.0 + length / 2.0, 23.0]), "the middle");
    assert!(on_box(&e, [10.0 - 1.0, 19.0]), "a quarter of the height outside the corner");
    assert!(!on_box(&e, [10.0 - 2.0, 23.0]), "past the margin");
    assert!(!on_box(&e, [10.0 + length / 2.0, 20.0 + 6.0 + 2.0]), "above it");
}

#[test]
fn a_turned_box_is_grabbed_along_its_own_baseline() {
    // Turned a quarter turn: the text runs up +Y from the start, the letters stand toward -X.
    let e = text("II", [0.0, 0.0], 6.0, std::f64::consts::FRAC_PI_2);
    let length = text_length("II", 6.0);
    let [u, v] = in_text_frame(&e, [-3.0, length / 2.0]);
    assert!((u - length / 2.0).abs() < 1e-12 && (v - 3.0).abs() < 1e-12, "{u} {v}");
    assert!(on_box(&e, [-3.0, length / 2.0]));
    assert!(!on_box(&e, [3.0 + 2.0, length / 2.0]), "the other side of the baseline");
}

#[test]
fn a_drag_keeps_the_box_where_it_was_grabbed() {
    // Grabbed 4 along and 2 up from the start, let go at (30, 40): the start goes to (26, 38).
    assert_eq!(dragged_start([30.0, 40.0], [4.0, 2.0]), [26.0, 38.0]);
}

#[test]
fn an_open_engrave_form_has_a_box_in_the_wcs_or_its_picked_plane() {
    let mut app = crate::SolveApp::new(solidcraft_engine::Session::default(), crate::Services::default());
    assert!(form(&app).is_none());
    let program = serde_json::json!({"setups": [], "tools": []});
    let mut f = OperationForm::new(&app.session.doc, &program, "setup-1", StrategyChoice::Engrave);
    f.text = "A1".into();
    crate::manufacture_window::open(&mut app);
    let put = |app: &mut crate::SolveApp, f: &OperationForm| {
        if let Some(w) = app.manufacture.as_mut() {
            w.form = Some(Form::Operation(Box::new(f.clone())));
        }
    };
    put(&mut app, &f);
    assert!(form(&app).is_some_and(|f| engraving(&app, f).is_some()));
    // Tool orientation from a face, none picked yet: nothing to draw on.
    f.orientation = 1;
    put(&mut app, &f);
    assert!(form(&app).is_none(), "no plane picked yet");
    f.work_plane = Some(([0.0; 3], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0]));
    put(&mut app, &f);
    assert!(form(&app).is_some_and(|f| f.plane().is_some()), "drawn in the picked plane");
    f.strategy = StrategyChoice::Pocket;
    put(&mut app, &f);
    assert!(form(&app).is_none());
    assert!(open_form(&app).is_some_and(|f| f.plane().is_some()), "a pocket's plane still gets its axes");
}

/// A 4 x 3 x 1 in plate seen from above, its zero at a corner of the top, with an Engrave form
/// open.
fn plate() -> crate::scenario::Harness {
    use serde_json::json;
    let mut h = crate::scenario::Harness::new();
    let app = &mut h.app;
    let run = |app: &mut SolveApp, id: &str, p: serde_json::Value| app.run(id, p).unwrap_or_else(|e| panic!("{id}: {e}"));
    run(app, "solid.box", json!({"length": 101.6, "width": 76.2, "height": 25.4, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(app, "solid.cylinder", json!({"radius": 5, "height": 30, "base": [80, 60, 26], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}));
    let wcs = json!({"origin": [0, 0, 25.4], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]});
    let setup = run(app, "cam.setup.create", json!({"part_bodies": ["Part"], "wcs": wcs}))["setup"].as_str().unwrap().to_string();
    let program = run(app, "cam.program", json!({}))["program"].clone();
    let mut f = OperationForm::new(&app.session.doc, &program, &setup, StrategyChoice::Engrave);
    f.letter_height = "0.25 in".into();
    crate::manufacture_window::open(app);
    if let Some(w) = app.manufacture.as_mut() {
        w.form = Some(Form::Operation(Box::new(f)));
    }
    h.app.home.open = false;
    h.call("ui.view", json!({"view": "top"}));
    h.app.cam.distance = 300.0;
    h.frames(5);
    h
}

fn the_form(h: &crate::scenario::Harness) -> &OperationForm {
    form(&h.app).expect("the engrave form")
}

/// The middle of the text's box, in the setup's X and Y.
fn middle(h: &crate::scenario::Harness) -> [f64; 2] {
    let f = the_form(h);
    let e = engraving(&h.app, f).expect("an engraving");
    let c = text_box(&e.content, e.start, e.height, e.angle);
    [(c[0][0] + c[2][0]) / 2.0, (c[0][1] + c[2][1]) / 2.0]
}

fn click_top(h: &mut crate::scenario::Harness, at: [f64; 2]) {
    use solidcraft_engine::kernel::{FaceSurface, face_surface};
    let index = {
        let st = h.app.session.world_state().unwrap();
        let b = st.body("Part").unwrap();
        (0..b.body.face_count())
            .find(|i| matches!(face_surface(&b.body, *i), Some(FaceSurface::Plane { normal, .. }) if normal.vec().z > 0.99))
            .unwrap()
    };
    h.app.session.selection = vec![solidcraft_engine::Sel::Face { body: "Part".into(), index, point: cad_values::Vec3::new(at[0], at[1], 25.4) }];
    h.frames(3);
}

fn change(h: &mut crate::scenario::Harness, f: impl FnOnce(&mut OperationForm)) {
    f(form_mut(&mut h.app).unwrap());
    h.frames(2);
}

fn is_near(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).det_hypot(a[1] - b[1]) < 1e-3
}

/// Drags the box so its middle would go to `to`, a little off by `off` screen points, holding
/// `modifiers`, and lets go.
fn drag_middle(h: &mut crate::scenario::Harness, to: [f64; 2], off: egui::Vec2, modifiers: egui::Modifiers) {
    let from = middle(h);
    let mut screen = |p: [f64; 2]| {
        let [x, y] = h.at(&serde_json::json!({"world": [p[0], p[1], 25.4]})).expect("on screen");
        egui::pos2(x as f32, y as f32)
    };
    let (a, b) = (screen(from), screen(to) + off);
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
    h.frame_with_modifiers(vec![egui::Event::PointerMoved(a)], modifiers);
    h.frame_with_modifiers(vec![button(a, true)], modifiers);
    for i in 1..=8 {
        h.frame_with_modifiers(vec![egui::Event::PointerMoved(a + (b - a) * (i as f32 / 8.0))], modifiers);
        assert!(h.app.viewport.boxsel.is_none(), "a drag on the text draws no selection box");
    }
    h.frame_with_modifiers(vec![button(b, false)], modifiers);
    h.frames(3);
}

/// George, 2026-12-23: picking a face puts the text on its middle; and it stays there while the
/// text is typed, sized or turned, until a start is typed.
#[test]
fn picking_a_face_centers_the_text_and_keeps_it_centered() {
    let mut h = plate();
    click_top(&mut h, [20.0, 20.0]);
    change(&mut h, |f| f.text = "7312-07".into());
    assert!(is_near(middle(&h), [50.8, 38.1]), "{:?}", middle(&h));
    change(&mut h, |f| f.text = "7312-07 REV A".into());
    change(&mut h, |f| f.letter_height = "0.5 in".into());
    assert!(is_near(middle(&h), [50.8, 38.1]), "{:?}", middle(&h));
    change(&mut h, |f| f.angle = "90".into());
    assert!(is_near(middle(&h), [50.8, 38.1]), "{:?}", middle(&h));
    change(&mut h, |f| f.start_x = "1 in".into());
    change(&mut h, |f| f.text = "7312".into());
    assert!((the_form(&h).engrave(&h.app.session.doc).unwrap().start[0] - 25.4).abs() < 1e-6, "a typed start stays");
    // Picking the face again puts it back.
    click_top(&mut h, [90.0, 5.0]);
    assert!(is_near(middle(&h), [50.8, 38.1]), "{:?}", middle(&h));
}

#[test]
fn a_dragged_text_snaps_to_the_face_and_ctrl_moves_it_freely() {
    let mut h = plate();
    click_top(&mut h, [20.0, 20.0]);
    change(&mut h, |f| f.text = "7312-07".into());
    let off = egui::vec2(4.0, -3.0);
    // Away from everything: it goes where it is put.
    drag_middle(&mut h, [28.0, 20.0], egui::Vec2::ZERO, Default::default());
    let free = middle(&h);
    assert!((free[0] - 28.0).abs() < 1.0 && (free[1] - 20.0).abs() < 1.0, "{free:?}");
    assert!(the_form(&h).text_held.is_none() && the_form(&h).drag_grab.is_none());
    // Near the middle: on it.
    drag_middle(&mut h, [50.8, 38.1], off, Default::default());
    assert!(is_near(middle(&h), [50.8, 38.1]), "{:?}", middle(&h));
    // Below the hole: centered on it, wherever it is up and down.
    drag_middle(&mut h, [80.0, 47.0], egui::vec2(4.0, 0.0), Default::default());
    assert!((middle(&h)[0] - 80.0).abs() < 1e-3, "{:?}", middle(&h));
    // With Ctrl held it does not snap.
    drag_middle(&mut h, [50.8, 38.1], off, egui::Modifiers { ctrl: true, command: true, ..Default::default() });
    let free = middle(&h);
    assert!(!is_near(free, [50.8, 38.1]) && (free[0] - 50.8).abs() < 5.0, "{free:?}");
    // A click on the text does not put it back on the middle; one beside it does.
    click_top(&mut h, free);
    assert!(is_near(middle(&h), free), "{:?}", middle(&h));
    click_top(&mut h, [90.0, 5.0]);
    assert!(is_near(middle(&h), [50.8, 38.1]), "{:?}", middle(&h));
}

/// Dashes pasted from a print are engraved, not dropped.
#[test]
fn a_pasted_dash_stays_in_the_part_number() {
    let mut h = plate();
    change(&mut h, |f| f.text = "7312\u{2013}07".into());
    assert_eq!(the_form(&h).text, "7312-07");
}
