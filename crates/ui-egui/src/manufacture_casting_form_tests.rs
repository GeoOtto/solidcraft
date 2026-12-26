//! The "Casting or weldment" stock in the setup form: clicks fill holes and pick faces on the
//! part's copy, a typed size moves the face, and the setup takes the copy as its stock.

use serde_json::{Value, json};

use super::*;
use crate::manufacture_stock::{STOCK_TYPES, StockType};
use crate::manufacture_window::setup_params;
use crate::scenario::Harness;

const IN: f64 = 25.4;

/// A 4 x 3 x 1 in block with a 1 in bore and a 0.25 in hole through it, and the new setup's form
/// open on a casting stock.
fn harness() -> Harness {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.preferences.default_units = "in".into();
    let run = |h: &mut Harness, id: &str, p: Value| h.app.run(id, p).unwrap_or_else(|e| panic!("{id}: {e}"));
    run(&mut h, "document.units", json!({"units": "in"}));
    run(&mut h, "solid.box", json!({"length": "4 in", "width": "3 in", "height": "1 in", "corner": [0, 0, 0], "body_name": "Part"}));
    run(&mut h, "solid.hole", json!({"position": [2.0 * IN, 1.5 * IN, IN], "diameter": "1 in"}));
    run(&mut h, "solid.hole", json!({"position": [0.5 * IN, 0.5 * IN, IN], "diameter": "0.25 in"}));
    h.app.start("cam.setup.create");
    h.frames(2);
    let kind = STOCK_TYPES.iter().position(|(t, _)| *t == StockType::Casting).unwrap();
    change(&mut h, |f| f.stock.kind = kind);
    h.frames(1);
    h
}

fn change(h: &mut Harness, f: impl FnOnce(&mut crate::manufacture_window::SetupForm)) {
    match h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
        Some(Form::Setup(form)) => f(form),
        other => panic!("a setup form: {other:?}"),
    }
}

fn form(h: &Harness) -> crate::manufacture_window::SetupForm {
    match h.app.manufacture.as_ref().and_then(|w| w.form.clone()) {
        Some(Form::Setup(f)) => *f,
        other => panic!("a setup form: {other:?}"),
    }
}

/// Frames until the work in hand is done and shown.
fn settle(h: &mut Harness) {
    for _ in 0..1500 {
        h.frames(1);
        if !busy() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    h.frames(2);
}

fn copy_part(h: &mut Harness, tool: Tool) {
    let part = form(h).stock.casting.part;
    assert_eq!(part, ["Part"]);
    let ctx = egui::Context::default();
    start(&mut h.app, &ctx, "cam.stock.copy_part", json!({ "bodies": part }), Doing::Copy);
    // The button lets go of the placement's pick as it turns the tool on.
    change(h, |f| {
        f.place.pick = None;
        f.stock.casting.arm(Some(tool));
    });
    settle(h);
    assert_eq!(form(h).stock.casting.copies, ["Part casting"]);
}

fn click(h: &mut Harness, body: &str, want: impl Fn(FaceSurface) -> bool) {
    let index = {
        let st = h.app.session.model.state();
        let b = st.body(body).unwrap();
        (0..b.body.face_count()).find(|i| face_surface(&b.body, *i).is_some_and(&want)).unwrap()
    };
    h.app.session.selection = vec![Sel::Face { body: body.into(), index, point: cad_values::Vec3::ZERO }];
    settle(h);
}

fn round(radius_in: f64) -> impl Fn(FaceSurface) -> bool {
    move |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - radius_in * IN).abs() < 1e-6)
}

fn volume(h: &Harness, body: &str) -> f64 {
    solidcraft_engine::kernel::measure(&h.app.session.model.state().body(body).unwrap().body).unwrap().volume / (IN * IN * IN)
}

#[test]
fn holes_fill_faces_move_and_the_setup_takes_the_copy() {
    let mut h = harness();
    assert!(setup_params(&h.app.session.doc, &form(&h)).is_err(), "no change made yet: said, not saved as a plain part");
    copy_part(&mut h, Tool::Fill);
    // The copy shows alone while it is worked on; the placement's pick lets go of the clicks.
    assert!(h.app.session.body_visible("Part casting") && !h.app.session.body_visible("Part"));
    assert_eq!(form(&h).place.pick, None);
    let part = volume(&h, "Part");
    // Clicked on its rim, where a click on a small hole mostly lands.
    let rim = {
        let st = h.app.session.model.state();
        let b = &st.body("Part casting").unwrap().body;
        let wall = (0..b.face_count()).find(|i| face_surface(b, *i).is_some_and(round(0.125))).unwrap();
        let t = Query::of(b);
        (0..b.edge_count()).find(|e| !t.edge_is_line(*e) && t.edge_faces(*e).contains(&wall)).unwrap()
    };
    h.app.session.selection = vec![Sel::Edge { body: "Part casting".into(), index: rim, point: cad_values::Vec3::ZERO }];
    settle(&mut h);
    let f = form(&h);
    assert_eq!(f.stock.casting.error, None);
    assert_eq!(f.stock.casting.changes.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Filled 0.250 in hole"]);
    assert!(volume(&h, "Part casting") > part + 0.04);

    // The top, measured 1.120 over a 1.000 model.
    change(&mut h, |f| f.stock.casting.arm(Some(Tool::Face)));
    click(&mut h, "Part casting", |f| matches!(f, FaceSurface::Plane { normal, .. } if normal.z > 0.99));
    let mut m = form(&h).stock.casting.moving.unwrap();
    assert_eq!((m.kind.as_str(), m.measured.as_str(), m.extra.as_str()), ("flat", "1 in", "0 in"), "nothing blank");
    m.measured = "1.12".into();
    crate::length_input::with_unit("in", || link(&h.app, &mut m, true)).unwrap();
    assert_eq!(m.extra, "0.12 in");
    // A bore: 1.000 on the model, cast at 0.800, is 0.100 a side.
    click(&mut h, "Part casting", round(0.5));
    let mut m = form(&h).stock.casting.moving.unwrap();
    assert_eq!((m.kind.as_str(), m.measured.as_str()), ("hole", "1 in"));
    m.measured = "0.8".into();
    crate::length_input::with_unit("in", || link(&h.app, &mut m, true)).unwrap();
    assert_eq!(m.extra, "0.1 in");
    m.extra = "0.05".into();
    crate::length_input::with_unit("in", || link(&h.app, &mut m, false)).unwrap();
    assert_eq!(m.measured, "0.9 in");

    // The setup is made on the copy, which hides again once the form is done with it.
    let mut f = form(&h);
    f.machine = Some("haas-vf-2ss".into());
    let p = setup_params(&h.app.session.doc, &f).unwrap();
    assert_eq!(p["stock"], json!({"kind": "body", "body": "Part casting"}));
    assert_eq!(p["part_bodies"], json!(["Part"]), "the copy is never the part to machine: {p}");
    crate::manufacture_window::close_form(&mut h.app);
    h.frames(2);
    assert!(!h.app.session.body_visible("Part casting") && h.app.session.body_visible("Part"));
    // Picked as a body like any other, the changed copy is as good; one with nothing changed says
    // there is nothing to cut.
    let mut f = form(&h);
    f.stock.kind = crate::manufacture_stock::index_of(crate::manufacture_stock::StockType::Body);
    f.stock.picked = vec!["Part casting".into()];
    f.stock.read_still_part(&h.app.session);
    assert!(!f.stock.nothing_to_cut());
    let bare = h.app.run("cam.stock.copy_part", json!({"bodies": ["Part"]})).unwrap();
    f.stock.picked = vec![bare["bodies"][0].as_str().unwrap().to_string()];
    assert!(!f.stock.nothing_to_cut(), "not read yet");
    f.stock.read_still_part(&h.app.session);
    assert!(f.stock.nothing_to_cut());
    let (checks, lines) = crate::manufacture_window::setup_checks(&h.app.session.doc, &f);
    assert!(lines.iter().any(|l| l.text == tr!("ui.cam.stock_still_part")), "{}", checks.line);
    // Opened again, the setup shows the casting and its changes.
    let made = h.app.run("cam.setup.create", p).unwrap();
    let stock = serde_json::to_value(h.app.session.doc.manufacture.setup(made["setup"].as_str().unwrap()).unwrap()).unwrap();
    let again =
        crate::manufacture_stock::edit_fields(&h.app.session.doc, &stock, vec!["Part".into(), "Part casting".into()], vec![]).with_casting(&h.app);
    assert!(again.is_casting());
    assert_eq!(again.casting.changes.len(), 1);
    assert_eq!(crate::manufacture_stock::stock_param(&h.app.session.doc, &again).unwrap(), None, "opened and saved with nothing changed");
}

#[test]
fn a_click_on_the_part_is_refused_in_words() {
    let mut h = harness();
    copy_part(&mut h, Tool::Fill);
    click(&mut h, "Part", round(0.125));
    assert!(form(&h).stock.casting.error.is_some());
    assert!(form(&h).stock.casting.changes.is_empty());
}

/// George, 2026-12-23: a small part's casting copy in the self-centering vise, Z along the model's
/// X. Its gripper jaws picked, the vise must draw with nothing typed: the grip is theirs.
#[test]
fn a_castings_vise_draws_with_any_jaws_and_nothing_typed() {
    use solidcraft_engine::doc::manufacture::model::{JawGrip, JawSet, Seat};
    let mut h = harness();
    copy_part(&mut h, Tool::Fill);
    let mut vise = crate::manufacture_fixture_build::tests::vise();
    vise.slide = vise.slide.map(|s| solidcraft_engine::doc::manufacture::model::Slide { centering: true, ..s });
    vise.jaw_sets.push(JawSet {
        name: "Gripper".into(),
        fixed_bodies: vec![],
        moving_bodies: vec!["Jaw".into()],
        seat: vise.seat.map(|s| Seat { jaw_height: 2.5, ..s }),
        grips: JawGrip::Gripper,
        model: None,
        frame: None,
        replaces: vec![],
        grip_inset: Some(2.5),
    });
    let doc = h.app.session.doc.clone();
    change(&mut h, |f| crate::manufacture_fixture_build::add(&doc, &mut f.workholding, &vise));
    let grip = |h: &mut Harness, jaws: usize| {
        change(h, |f| f.workholding.uses[0].jaw_set = jaws);
        for _ in 0..200 {
            h.frames(1);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let f = form(h);
        assert_eq!(f.workholding.build.not_drawn, None, "jaws {jaws}");
        let (_, p) = f.preview.as_ref().expect("a preview");
        assert!(p.as_ref().is_some_and(|p| p.made.is_some()), "jaws {jaws}: the vise is there to draw");
        crate::length_input::eval(&h.app.session.doc, &f.workholding.uses[0].grip, solidcraft_engine::doc::expr::Kind::Length).unwrap()
    };
    let near = |a: f64, b: f64| (a - b).abs() < 1e-2;
    let plain = grip(&mut h, 0);
    assert!(near(plain, 0.75 * IN), "1 in tall: 1/4 in over the jaws, {plain}");
    let lips = grip(&mut h, 1);
    assert!(near(lips, 2.5), "{lips}");
    // The model's X up: 4 in tall.
    let dir = |k: &str| crate::manufacture_setup::DIRECTIONS.iter().position(|(key, _)| solidcraft_ui_text::tr_by_id(key) == k);
    change(&mut h, |f| (f.place.z, f.place.x) = (dir("+X"), dir("+Y")));
    assert!(near(grip(&mut h, 1), 2.5));
    assert!(near(grip(&mut h, 0), 40.0), "the plain jaws' full height");
    assert!(near(grip(&mut h, 1), 2.5));
}

/// Faces picked one by one: each click adds a face or lets go of it, and nothing goes until Remove.
#[test]
fn faces_picked_by_hand_go_together() {
    let mut h = harness();
    copy_part(&mut h, Tool::Fill);
    change(&mut h, |f| f.stock.casting.by_hand = true);
    let part = volume(&h, "Part casting");
    let bore = round(0.5);
    click(&mut h, "Part casting", &bore);
    click(&mut h, "Part casting", round(0.125));
    assert_eq!(form(&h).stock.casting.picked.len(), 2);
    assert!(lights(&h.app) && highlighted(&h.app).len() == 2, "both stay lit");
    click(&mut h, "Part casting", round(0.125));
    let picked = form(&h).stock.casting;
    assert!(picked.picked.len() == 1 && picked.changes.is_empty() && volume(&h, "Part casting") == part, "nothing gone yet");
    let ctx = egui::Context::default();
    remove_picked(&mut h.app, &ctx, &picked);
    settle(&mut h);
    let after = form(&h).stock.casting;
    assert_eq!(after.error, None);
    assert!(after.picked.is_empty() && after.changes.len() == 1, "{:?}", after.changes);
    assert!((volume(&h, "Part casting") - part - std::f64::consts::PI * 0.25).abs() < 1e-6, "the bore only");
}

/// The whole feature under the pointer lights once the copy is read, off the window's thread; until
/// then the face itself does.
#[test]
fn the_feature_under_the_pointer_lights_whole() {
    let mut h = harness();
    // A slot 2 in long, 0.5 in wide and 0.25 in deep: four walls and a floor.
    let slot = json!({"length": "2 in", "width": "0.5 in", "height": "0.25 in", "corner": [IN, 2.25 * IN, 0.75 * IN], "operation": "cut", "targets": ["Part"]});
    h.app.run("solid.box", slot).unwrap();
    copy_part(&mut h, Tool::Fill);
    let (index, point) = {
        let st = h.app.session.model.state();
        let b = &st.body("Part casting").unwrap().body;
        let at = |i: usize| match face_surface(b, i) {
            Some(FaceSurface::Plane { point, normal }) if normal.vec().z.abs() > 0.9 && (point.z - 0.75 * IN).abs() < 1e-6 => Some((i, point)),
            _ => None,
        };
        (0..b.face_count()).find_map(at).expect("the slot's floor")
    };
    for k in 0..500 {
        h.app.viewport.hover = Some(Hit::Face { body: "Part casting".into(), index, point });
        let lit = highlighted(&h.app);
        assert!(lights(&h.app) && lit.iter().any(|s| matches!(s, Sel::Face { index: i, .. } if *i == index)));
        if lit.len() == 5 {
            return;
        }
        assert!(lit.len() == 1 && k < 499, "{lit:?}");
        h.frames(1);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}
