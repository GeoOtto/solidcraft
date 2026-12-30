//! The workholding view: which setup it draws, the library folder it reads, and the answer that
//! comes back from its thread with the vise's edges.

use serde_json::json;

use super::*;
use crate::scenario::Harness;

/// A vise of three boxes exported to STEP in `dir` and added to the library there; its id.
pub(crate) fn library_with_a_vise(dir: &Path) -> serde_json::Value {
    let mut s = solidcraft_engine::Session::default();
    for (name, corner, size) in
        [("Body", [-60, -40, 0], [120, 130, 50]), ("Fixed", [-60, -20, 50], [120, 20, 40]), ("Moving", [-60, 50, 50], [120, 20, 40])]
    {
        let p = json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "new_body", "body_name": name});
        s.execute("solid.box", &p).unwrap();
    }
    s.execute("file.export", &json!({"path": dir.join("vise.step").to_string_lossy()})).unwrap();
    let def = json!({
        "id": "vise", "name": "Test vise", "kind": "vise", "source": "test",
        "model": {"path": "vise.step", "sha256": ""},
        "parts": [
            {"name": "base", "bodies": ["Body"], "role": "base"},
            {"name": "fixed", "bodies": ["Fixed"], "role": "fixed_jaw"},
            {"name": "moving", "bodies": ["Moving"], "role": "moving_jaw"}
        ],
        "slide": {"axis": [0.0, 1.0, 0.0], "model_opening": 50.0, "open_max": 200.0},
        "jaw_sets": [],
        "seat": {"frame": {"origin": [0.0, 0.0, 50.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, 1.0]}, "jaw_height": 40.0},
        "mounts": [], "stations": [], "configs": []
    });
    s.execute("cam.fixtures.add", &json!({"folder": dir.to_string_lossy(), "fixture": def})).unwrap();
    let listed = s.execute("cam.fixtures.library", &json!({"folder": dir.to_string_lossy()})).unwrap();
    listed["fixtures"][0].clone()
}

#[test]
fn a_picked_setup_draws_its_vise_once_the_thread_has_read_it() {
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-fixture-view-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let def = library_with_a_vise(&root);
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.preferences.cam_fixture_library = root.to_string_lossy().into_owned();
    assert_eq!(library_folder(&h.app, false), root.to_string_lossy());
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    let made = h
        .app
        .run(
            "cam.setup.create",
            json!({"stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]}, "workholding": [{"def": def, "config": {}}]}),
        )
        .unwrap();
    let id = made["setup"].as_str().unwrap().to_string();
    // Nothing picked: nothing drawn.
    assert!(shown_setup(&h.app).is_none());
    crate::manufacture_window::open(&mut h.app);
    if let Some(w) = h.app.manufacture.as_mut() {
        w.pick = Some(Pick::Setup(id.clone()));
    }
    let drawn = shown_setup(&h.app).unwrap();
    assert_eq!(drawn.0.id, id);
    let ctx = egui::Context::default();
    let mut got = None;
    for _ in 0..600 {
        // Until its own is ready the last drawing stays, here one of another test's with no folder.
        let own = |a: &Arc<Result<ShownFixtures, String>>| a.as_ref().as_ref().is_ok_and(|s| s.unchecked.is_empty() && !s.meshes.is_empty());
        got = answer(&h.app, &ctx, drawn.clone(), library_folder(&h.app, false)).filter(own);
        if got.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let shown = got.expect("the thread answers");
    let shown = shown.as_ref().as_ref().unwrap();
    assert!(shown.unchecked.is_empty(), "{:?}", shown.unchecked);
    assert!(!shown.meshes.is_empty());
    // The model scene takes the vise as shaded triangles once it is in, and none while hidden.
    let mut sc = GpuScene::default();
    add_to_scene(&h.app, &mut sc);
    assert!(!sc.glass.is_empty() && sc.tris.is_empty(), "the vise is see-through in the scene");
    let shown_key = scene_key(&h.app);
    // At 100% it is an opaque solid, and the slider draws the scene again.
    // Kept in Preferences, so it comes back on the next start.
    assert_eq!(h.app.preferences.cam_fixture_opacity, DEFAULT_OPACITY);
    h.app.preferences.cam_fixture_opacity = 100;
    let mut opaque = GpuScene::default();
    add_to_scene(&h.app, &mut opaque);
    assert!(!opaque.tris.is_empty() && opaque.glass.is_empty(), "opaque at 100%");
    assert_ne!(scene_key(&h.app), shown_key, "the slider draws the scene again");
    h.app.preferences.cam_fixture_opacity = DEFAULT_OPACITY;
    drawing().hidden.store(true, Ordering::Release);
    let mut hidden = GpuScene::default();
    add_to_scene(&h.app, &mut hidden);
    assert!(hidden.tris.is_empty() && hidden.glass.is_empty(), "the eye hides it");
    assert_ne!(scene_key(&h.app), shown_key, "hiding draws the scene again");
    drawing().hidden.store(false, Ordering::Release);
    // The eye on its card in the open setup form hides that piece alone.
    let program = h.app.run("cam.program", json!({})).unwrap()["program"].clone();
    let form = crate::manufacture_window::edit_setup_form(&h.app, &program, &program["setups"][0]);
    h.app.manufacture.as_mut().unwrap().form = Some(Form::Setup(Box::new(form)));
    let edited = shown_setup(&h.app).unwrap();
    for _ in 0..600 {
        let _ = answer(&h.app, &ctx, edited.clone(), library_folder(&h.app, false));
        if !drawing().busy.load(Ordering::Acquire) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    for (pieces, seen) in [(vec!["another".to_string()], true), (vec!["vise".to_string()], false)] {
        if let Some(Form::Setup(f)) = h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
            f.workholding.hidden = pieces;
        }
        let mut sc = GpuScene::default();
        add_to_scene(&h.app, &mut sc);
        assert_eq!(!sc.glass.is_empty(), seen);
    }
    h.app.manufacture.as_mut().unwrap().form = None;
    // Asked again for the same setup, the kept answer comes straight back.
    assert!(answer(&h.app, &ctx, drawn, library_folder(&h.app, false)).is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn what_is_not_drawn_is_said_in_words() {
    use solidcraft_engine::cmd::manufacture_fixture_solids::Unchecked;
    assert!(missing(&ShownFixtures::default()).is_empty(), "all drawn: nothing to say");
    let shown = ShownFixtures {
        unchecked: vec![Unchecked { fixture: "kurt-dx6".into(), reason: "its model is missing".into() }],
        cut_short: true,
        ..ShownFixtures::default()
    };
    let said = missing(&shown);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].contains("kurt-dx6") && said[0].contains("its model is missing"), "{said:?}");
    assert_eq!(said[1], tr!("ui.cam.fix_view_part").to_string(), "{said:?}");
}

/// The words over the view stop at the panel beside them and at the window's edge, and never run
/// past either on a small screen (Bill, 2026-12-24, at 1366 by 768).
#[test]
fn the_words_over_the_view_keep_to_their_room() {
    let r = |x0: f32, y0: f32, x1: f32, y1: f32| egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1));
    let (view, row) = (r(0.0, 0.0, 1366.0, 700.0), r(1008.0, 660.0, 1336.0, 688.0));
    assert!(row.left() + notes_width(view, &[], row) < view.right());
    let panel = r(1200.0, 80.0, 1366.0, 640.0);
    let left = r(640.0, 660.0, 968.0, 688.0);
    assert_eq!(notes_width(view, &[], left), NOTES_WIDEST);
    assert!(left.left() + notes_width(r(0.0, 0.0, 1366.0, 700.0), &[panel], left) < panel.left());
    let near = r(1000.0, 80.0, 1366.0, 640.0);
    assert!(left.left() + notes_width(view, &[near], left) < near.left());
    // What lies under the words, or left of them, takes no room.
    assert_eq!(notes_width(view, &[r(700.0, 670.0, 900.0, 700.0), r(0.0, 0.0, 600.0, 700.0)], left), NOTES_WIDEST);
}

/// What to know of the soft jaws is behind the mark, red only where the person must act; what is
/// not drawn is not in it.
#[test]
fn soft_jaw_notes_are_lines_for_the_list() {
    use solidcraft_engine::doc::manufacture::model::{SetupFinding, SoftJawNote};
    let say = |what| SetupFinding::SoftJaws { fixture: "Vise".into(), what };
    let shown = ShownFixtures { soft_jaws: vec![say(SoftJawNote::FinishedPart), say(SoftJawNote::PartChanged)], ..ShownFixtures::default() };
    assert!(missing(&shown).is_empty());
    let lines = jaw_lines(&shown, &Document::default());
    assert_eq!(lines.iter().map(|l| l.red).collect::<Vec<_>>(), [false, true], "{lines:?}");
    assert!(lines[0].text.contains("finished part"), "{lines:?}");
}

#[test]
fn fixtures_are_see_through_by_default_and_never_vanish_on_the_slider() {
    const { assert!(DEFAULT_OPACITY < 100, "see-through at the start") };
    let (face, edge) = alphas(DEFAULT_OPACITY);
    // Plainly there at the start (35 % read too faint): faces past half, edges near solid.
    assert!(face > 128 && face < 255 && edge > face, "{face} {edge}");
    // The outline stays clear however far the slider goes down.
    for o in [0, LEAST_OPACITY, 20, 35, 60, 99] {
        assert!(alphas(o).1 >= 216, "{o}: {:?}", alphas(o));
    }
    assert_eq!(alphas(100), (255, 255));
    assert_eq!(alphas(0), alphas(LEAST_OPACITY), "the eye hides them, not the slider");
    assert!(alphas(LEAST_OPACITY).0 > 0);
}

#[test]
fn the_row_in_the_corner_keeps_clear_of_what_lies_over_the_view() {
    let r = |x0: f32, y0: f32, x1: f32, y1: f32| egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1));
    let (view, size) = (r(0.0, 160.0, 1600.0, 1000.0), egui::vec2(296.0, 28.0));
    assert_eq!(row_spot(view, &[], size), r(8.0, 964.0, 304.0, 992.0));
    // The left panel, the History bar and the navigation bar, as the window opens: the row goes
    // over the History bar, between the other two.
    let (left, history, navigation) = (r(8.0, 166.0, 257.0, 941.0), r(8.0, 949.0, 1592.0, 992.0), r(610.0, 906.0, 990.0, 944.0));
    assert_eq!(row_spot(view, &[left, history, navigation], size), r(265.0, 913.0, 561.0, 941.0));
    // No room between them: past the navigation bar, and over it when it runs to the edge.
    let to = |right: f32| r(400.0, 906.0, right, 944.0);
    assert_eq!(row_spot(view, &[left, history, to(990.0)], size), r(998.0, 913.0, 1294.0, 941.0));
    assert_eq!(row_spot(view, &[left, history, to(1592.0)], size), r(265.0, 870.0, 561.0, 898.0));
}

#[test]
fn only_a_drive_that_never_was_there_says_this_is_not_a_shop_computer() {
    let now = Instant::now();
    let mut d = ShopDrive::default();
    assert!(d.is_shop() && d.ask(), "not asked yet: the first Generate keeps off the vise");
    // No K: on this computer: none, and asked again later.
    d.answered(now, false);
    assert!(!d.is_shop() && !d.ask());
    // K: mounted late.
    d.answered(now, true);
    assert!(d.is_shop() && !d.ask(), "there: never asked again");
    // Away for a moment (an answer that was on its way): still the shop's folder.
    d.answered(now, false);
    assert!(d.is_shop() && !d.ask());
}

/// A second setup, cut from what the first one left, draws its vise once it is saved (Bill's
/// hands-on, 2026-12-24: "Workholding not drawn: the stock is a body or an earlier setup's
/// result"). A body as the stock does too.
#[test]
fn a_saved_later_setup_draws_its_vise() {
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-fixture-later-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let def = library_with_a_vise(&root);
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.preferences.cam_fixture_library = root.to_string_lossy().into_owned();
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    let first = h.app.run("cam.setup.create", json!({})).unwrap()["setup"].as_str().unwrap().to_string();
    crate::manufacture_window::open(&mut h.app);
    for stock in [json!({"kind": "from_setup", "setup": first}), json!({"kind": "body", "body": "Part"})] {
        let made = h.app.run("cam.setup.create", json!({"stock": stock, "workholding": [{"def": def, "config": {}}]})).unwrap();
        let id = made["setup"].as_str().unwrap().to_string();
        if let Some(w) = h.app.manufacture.as_mut() {
            w.pick = Some(Pick::Setup(id.clone()));
        }
        let (setup, stock_box) = shown_setup(&h.app).unwrap();
        assert_eq!(setup.id, id);
        assert!(stock_box.is_some(), "{stock}");
        let drawn = shown_with_part(&setup, &Default::default(), Some(root.as_path()), stock_box, &|| false).unwrap();
        assert!(drawn.unchecked.is_empty() && !drawn.meshes.is_empty(), "{stock}: {:?}", drawn.unchecked);
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// A new setup's form, open, with the library's vise added and waiting for a click for zero.
fn zero_waits_for_a_click(root: &Path) -> Harness {
    use crate::manufacture_window::Form;
    let _ = std::fs::remove_dir_all(root);
    std::fs::create_dir_all(root).unwrap();
    let def = serde_json::from_value(library_with_a_vise(root)).unwrap();
    let mut h = crate::manufacture_fixture_build::tests::setup_open(false);
    h.app.preferences.cam_fixture_library = root.to_string_lossy().into_owned();
    crate::manufacture_fixture_build::tests::typed(&mut h, |doc, f| {
        crate::manufacture_fixture_build::add(doc, &mut f.workholding, &def);
    });
    h.frames(3);
    let Some(Form::Setup(f)) = h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) else { panic!("the setup form") };
    f.place.pick = Some(crate::manufacture_setup::PickFor::Spot);
    f.place.spot_axes = [true, false, false];
    h
}

/// George, 2026-12-24: zero wouldn't go on the vise's bed, and nothing said why. A click
/// on the bed sets Z there whichever axes are ticked, one on a jaw takes the jaws' top, and one on
/// the vise's front puts Y there (George, 2026-12-29: "allow selecting fixture components").
#[test]
fn a_click_on_the_vises_bed_sets_zs_zero() {
    use crate::manufacture_setup::{AxisFrom, Origin, datum_pick};
    use crate::manufacture_window::Form;
    crate::i18n::install();
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-zero-click-{}", std::process::id()));
    let mut h = zero_waits_for_a_click(&root);
    // The view fits the part: from this far the whole vise is in it.
    let look = |h: &mut Harness, view: &str| {
        h.step(&json!({"call": "ui.view", "params": {"view": view}})).unwrap();
        h.frames(60);
        h.app.cam.distance = 700.0;
        h.frames(2);
    };
    look(&mut h, "top");
    let form = |h: &Harness| {
        let Some(Form::Setup(f)) = h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else { panic!("the setup form") };
        (f.place.clone(), f.preview.clone().and_then(|(_, p)| p).expect("the setup reads"))
    };
    let (_, drawn) = form(&h);
    let vise = drawn.zero_places.iter().find(|p| p.place == "vise:bed").expect("the bed").clone();
    let made = drawn.made.clone().unwrap();
    let solidcraft_engine::doc::manufacture::model::Stock::Box { min, max, .. } = &made.0.stock else { panic!("{:?}", made.0.stock) };
    // The setup's axes are the design's; the bed is known in the design.
    let o = made.0.wcs.origin;
    let middle = [0, 1].map(|k| o[k] + f64::midpoint(min[k], max[k]));
    let bed_z = vise.point[2];
    // Beside the stock, between the jaws.
    h.step(&json!({"click": {"world": [o[0] + max[0] + 8.0, middle[1], bed_z]}})).unwrap();
    h.frames(3);
    let (place, _) = form(&h);
    let bed = datum_pick(&vise.fixture, "vise:bed");
    assert_eq!(place.missed, None);
    let Origin::Axes(rows) = &place.origin else { panic!("{:?}", place.origin) };
    assert_eq!(rows[2], AxisFrom::Spot(Some(bed)), "{rows:?}");
    // The jaws hold the stock clear of the bed, and zero went down to it.
    let read = form(&h).1.made.unwrap().0.wcs.origin;
    assert!(bed_z < o[2] + min[2] - 1.0 && (read[2] - bed_z).abs() < 1e-6, "{read:?} {vise:?}");
    // The moving jaw's top, well behind its face.
    h.step(&json!({"click": {"world": [middle[0], o[1] + max[1] + 15.0, bed_z + 40.0]}})).unwrap();
    h.frames(3);
    let (on_jaw, _) = form(&h);
    let Origin::Axes(rows) = &on_jaw.origin else { panic!("{:?}", on_jaw.origin) };
    assert_eq!(rows[2], AxisFrom::Spot(Some(datum_pick(&vise.fixture, "vise:jaw_top"))), "{rows:?} {:?}", on_jaw.missed);
    // The vise's front, under the bed: none of its places, so Y goes on that face itself.
    look(&mut h, "front");
    h.step(&json!({"click": {"world": [middle[0], middle[1], bed_z - 25.0]}})).unwrap();
    h.frames(3);
    let (after, _) = form(&h);
    let (Origin::Axes(was), Origin::Axes(rows)) = (&on_jaw.origin, &after.origin) else { panic!("{:?}", after.origin) };
    assert_eq!((&rows[0], &rows[2], &after.missed), (&was[0], &was[2], &None), "only Y moved");
    assert!(matches!(&rows[1], AxisFrom::Spot(Some(p)) if p["on"] == "fixture" && p["fixture"] == vise.fixture.as_str()), "{rows:?}");
    let _ = std::fs::remove_dir_all(&root);
}

/// Two spots of the 40 x 30 x 20 part to point at, on faces that turn the tool axis two ways, with
/// the view turned so that both are in sight. The jaws stand in front of its other sides.
fn two_faces(h: &mut Harness) -> [[f64; 3]; 2] {
    h.step(&json!({"call": "ui.view", "params": {"view": "iso"}})).unwrap();
    h.frames(60);
    h.app.cam.distance = 400.0;
    h.frames(2);
    let world = h.app.session.world_state().unwrap();
    let part = world.bodies[0].body.exact_bounds().unwrap();
    let (lo, hi) = (part.min, part.max);
    let mid = [0, 1, 2].map(|k| f64::midpoint([lo.x, lo.y, lo.z][k], [hi.x, hi.y, hi.z][k]));
    [[mid[0], mid[1], hi.z], [hi.x, mid[1], mid[2]]]
}

/// With a fixture in, moving the mouse over the part to pick the orientation
/// slowed everything down. The zero and the stock follow the pointer; the fixtures stay as drawn,
/// and with them the whole model scene, until the click.
#[test]
fn pointing_at_faces_for_the_orientation_leaves_the_fixtures_as_drawn() {
    use crate::manufacture_setup::PickFor;
    crate::i18n::install();
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-orient-hover-{}", std::process::id()));
    let mut h = zero_waits_for_a_click(&root);
    fn form(h: &mut Harness) -> &mut crate::manufacture_window::SetupForm {
        let Some(Form::Setup(f)) = h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) else { panic!("the setup form") };
        f
    }
    form(&mut h).place.pick = Some(PickFor::ToolAxis);
    let faces = two_faces(&mut h);
    for _ in 0..600 {
        h.frames(1);
        if !drawing().busy.load(Ordering::Acquire) && current(&h.app).is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    h.frames(2);
    let made = |h: &mut Harness| form(h).preview.as_ref().and_then(|(_, p)| p.as_ref()?.made.clone()).expect("the setup reads");
    let (as_set, scene) = (made(&mut h), scene_key(&h.app));
    assert_ne!(scene.1, 0, "the vise is drawn");
    let mut ways = Vec::new();
    for at in faces.iter().chain(&faces) {
        h.step(&json!({"move": {"world": at}})).unwrap();
        h.frames(2);
        ways.push(form(&mut h).drawn().expect("drawn").z);
        assert!(Arc::ptr_eq(&made(&mut h), &as_set), "the fixtures are not placed again at {at:?}");
        assert_eq!(scene_key(&h.app), scene, "nor is the scene built again");
    }
    assert!(ways[0] != ways[1] && ways[2..] == ways[..2], "zero follows the pointer: {ways:?}");
    // The click takes what was shown, and the vise goes with it.
    h.step(&json!({"click": {"world": faces[1]}})).unwrap();
    h.frames(3);
    let now = made(&mut h);
    assert_eq!(now.0.wcs.z_axis, ways[1]);
    assert_eq!(now.0.workholding.len(), 1);
    let _ = std::fs::remove_dir_all(&root);
}
