//! Compare Revs, run through the app on made-up plates.

use serde_json::json;

use super::*;

/// A 100 x 60 x 20 plate named `name`, its corner at `corner`, with a hole of `diameter` and an
/// uneven step, so that it lies on another one only one way round.
fn plate(h: &mut crate::scenario::Harness, name: &str, corner: [f64; 3], diameter: f64, second: bool) {
    let [x, y, z] = corner;
    let app = &mut h.app;
    app.run("solid.box", json!({"length": 100, "width": 60, "height": 20, "corner": corner, "body_name": name})).unwrap();
    app.run("solid.box", json!({"length": 15, "width": 60, "height": 5, "corner": [x, y, z + 15.0], "operation": "cut", "targets": [name]})).unwrap();
    let mut hole = |at: [f64; 2], d: f64| {
        app.run(
            "solid.cylinder",
            json!({"base": [x + at[0], y + at[1], z - 5.0], "diameter": d, "height": 40, "operation": "cut", "targets": [name]}),
        )
        .unwrap();
    };
    hole([40.0, 20.0], diameter);
    hole([80.0, 45.0], 6.0);
    if second {
        hole([60.0, 40.0], 8.0);
    }
}

fn harness() -> crate::scenario::Harness {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h
}

/// Run the card until its comparison is in and nothing is left to do.
fn settle(h: &mut crate::scenario::Harness) {
    for _ in 0..4 {
        h.frames(1);
        if let Some(mut card) = CARD.take() {
            poll(&mut h.app, &mut card, true);
            CARD.set(Some(card));
        }
    }
}

fn shown() -> Rc<Shown> {
    SHOWN.with_borrow(Clone::clone).expect("two views are shown")
}

fn listed() -> Vec<String> {
    CARD.with_borrow(|c| {
        let Some(Card { answer: Answer::Found(found), .. }) = c.as_ref() else { return Vec::new() };
        rows_of(found, place(found).unwrap_or(0)).iter().map(|r| words(r, &|mm| format!("{mm:.2}"))).collect()
    })
}

#[test]
fn a_new_rev_stands_beside_the_old_one_with_its_changes_colored() {
    let mut h = harness();
    plate(&mut h, "Rev A", [0.0; 3], 10.0, false);
    plate(&mut h, "Rev B", [0.0; 3], 12.0, true);
    start(&mut h.app);
    settle(&mut h);
    let mut rows = listed();
    rows.sort();
    assert_eq!(rows, ["Hole 10.00 is now 12.00", "Hole 8.00 is new"]);
    let s = shown();
    assert_eq!(s.names, ["Rev A", "Rev B"]);
    assert_eq!(crate::documents::visible_view_ids(&h.app), s.views, "the old one on the left");
    // Each view draws its own body, in the plain color but for what changed.
    for (n, (mine, other)) in [("Rev A", "Rev B"), ("Rev B", "Rev A")].into_iter().enumerate() {
        let before = h.app.viewport.compass_view.replace(s.views[n]);
        assert!(h.app.body_drawn(mine) && !h.app.body_drawn(other));
        let looks = face_looks(&h.app, mine).expect("this view colors its body");
        assert_eq!(looks.len(), [1, 2][n], "{looks:?}");
        h.app.viewport.compass_view = before;
    }
    assert_ne!(s.looks[1].values().collect::<Vec<_>>().first(), None);
    // Closing brings back the one view, with every body in it.
    start(&mut h.app);
    assert!(!open(&h.app) && side(&h.app).is_none());
    assert_eq!(crate::documents::visible_view_ids(&h.app).len(), 1);
    assert!(h.app.body_drawn("Rev A") && h.app.body_drawn("Rev B"));
}

#[test]
fn a_rev_that_came_in_elsewhere_is_moved_onto_the_old_one_once() {
    let mut h = harness();
    plate(&mut h, "Rev A", [0.0; 3], 10.0, true);
    plate(&mut h, "Rev B", [150.0, 30.0, -7.0], 10.0, false);
    start(&mut h.app);
    settle(&mut h);
    assert_eq!(listed(), ["Hole 8.00 is gone"]);
    let s = shown();
    assert!(!s.ghost.is_empty(), "the place of the hole is shown on the new side");
    let low =
        |app: &SolveApp| crate::open_meshing::shown_world(app).body("Rev B").map(|b| b.mesh().positions.iter().fold(f64::MAX, |m, p| m.min(p.x)));
    assert!(low(&h.app).is_some_and(|x| x.abs() < 1e-6), "{:?}", low(&h.app));
    // Undo puts it back, and it stays there.
    h.app.run("edit.undo", json!({})).unwrap();
    settle(&mut h);
    assert!(low(&h.app).is_some_and(|x| (x - 150.0).abs() < 1e-6), "{:?}", low(&h.app));
    assert_eq!(listed(), ["Hole 8.00 is gone"]);
}

#[test]
fn a_body_a_setup_uses_is_moved_only_by_a_press() {
    let mut h = harness();
    plate(&mut h, "Rev A", [0.0; 3], 10.0, true);
    plate(&mut h, "Rev B", [150.0, 30.0, -7.0], 10.0, false);
    h.app.run("cam.setup.create", json!({"part_bodies": ["Rev B"]})).unwrap();
    assert!(in_a_setup(&h.app, "Rev B") && !in_a_setup(&h.app, "Rev A") && !in_a_setup(&h.app, "Rev"));
    let low =
        |app: &SolveApp| crate::open_meshing::shown_world(app).body("Rev B").map(|b| b.mesh().positions.iter().fold(f64::MAX, |m, p| m.min(p.x)));
    start(&mut h.app);
    settle(&mut h);
    assert_eq!(listed(), ["Hole 8.00 is gone"]);
    assert!(low(&h.app).is_some_and(|x| (x - 150.0).abs() < 1e-6), "{:?}", low(&h.app));
    // Each view looks at its own body, as large as if they lay on each other.
    h.frames(6);
    let [a, b] = shown().views.map(|id| crate::documents::visible_camera(&h.app, id).expect("the view is shown"));
    assert!((b.target - a.target - Vec3::new(150.0, 30.0, -7.0)).length() < 1e-6 && a.distance == b.distance, "{a:?} {b:?}");
    h.app.cam.target.x += 5.0;
    h.frames(3);
    let [c, d] = shown().views.map(|id| crate::documents::visible_camera(&h.app, id).expect("the view is shown"));
    assert!((c.target.x - a.target.x - 5.0).abs() < 1e-6 && (d.target.x - b.target.x - 5.0).abs() < 1e-6, "{c:?} {d:?}");
    let mut card = CARD.take().expect("the card is open");
    assert!(bring(&mut h.app, &card, 0));
    assert!(low(&h.app).is_some_and(|x| x.abs() < 1e-6), "{:?}", low(&h.app));
    // Another new rev in the same card, which no setup uses, is lined up by itself.
    plate(&mut h, "Rev C", [0.0, 200.0, 0.0], 10.0, false);
    card.picks[1] = Some("Rev C".into());
    CARD.set(Some(card));
    settle(&mut h);
    assert!(CARD.with_borrow(|c| c.as_ref().is_some_and(|c| !c.used)));
    let c = crate::open_meshing::shown_world(&h.app).body("Rev C").map(|b| b.mesh().bounds().min);
    assert!(c.is_some_and(|c| c.length() < 1e-6), "{c:?}");
}

#[test]
fn both_parts_stand_in_the_room_above_the_card_and_move_together() {
    let mut h = harness();
    plate(&mut h, "Rev A", [0.0; 3], 10.0, false);
    plate(&mut h, "Rev B", [0.0; 3], 12.0, false);
    start(&mut h.app);
    settle(&mut h);
    h.frames(6);
    let ids = shown().views;
    let both = |app: &SolveApp| ids.map(|id| crate::documents::visible_camera(app, id).expect("the view is shown"));
    let [a, b] = both(&h.app);
    assert_eq!(a, b);
    let ([left, right], card) = CARD.with_borrow(|c| c.as_ref().and_then(|k| k.framed.done)).expect("framed").0;
    let mut covers = crate::shell::covered_rects(&h.app);
    covers.push(card);
    for (view, name) in [(left, "Rev A"), (right, "Rev B")] {
        let cam = Camera { fov: h.app.view_fov(), ..a };
        let proj = Proj { cam, vp: cam.view_proj(f64::from(view.aspect_ratio()), 200.0), rect: view, bounds: None };
        for p in &crate::open_meshing::shown_world(&h.app).body(name).unwrap().mesh().positions {
            let at = proj.to_screen(*p).expect("in front of the camera");
            assert!(view.contains(at) && !covers.iter().any(|c| c.contains(at)), "{name}: {at:?} in {view:?} under {covers:?}");
        }
    }
    // A pan of one view takes the other along.
    h.app.cam.target.x += 5.0;
    h.frames(3);
    let [a, b] = both(&h.app);
    assert!(a == b && (a.target.x - h.app.cam.target.x).abs() < 1e-9);
}

#[test]
fn a_design_opened_in_its_place_has_one_view() {
    let mut h = harness();
    plate(&mut h, "Rev A", [0.0; 3], 10.0, false);
    plate(&mut h, "Rev B", [0.0; 3], 12.0, false);
    start(&mut h.app);
    settle(&mut h);
    assert_eq!(crate::documents::visible_view_ids(&h.app).len(), 2);
    let (before, tab) = (h.app.session.document_id.clone(), (h.app.docs.active, h.app.docs.count()));
    h.app.run("file.new", json!({"name": "Other"})).unwrap();
    h.frames(3);
    assert!(h.app.session.document_id != before && (h.app.docs.active, h.app.docs.count()) == tab, "it took the place");
    assert_eq!(crate::documents::visible_view_ids(&h.app).len(), 1);
    assert!(CARD.with_borrow(Option::is_none) && side(&h.app).is_none());
}

/// Press Bring in new rev, pick `path`, and wait until the file is in or given up.
fn bring_file(h: &mut crate::scenario::Harness, path: &str) {
    let picked = path.to_string();
    h.app.services.pick_open = Some(Box::new(move |_| Box::pin(std::future::ready(Some(picked.clone())))));
    bring_in(&mut h.app);
    for _ in 0..500 {
        h.frames(1);
        if h.app.import_options.is_some() && crate::scenario::handle_at("import_options:ok").is_some() {
            h.step(&json!({"click": {"handle": "import_options:ok"}})).unwrap();
        }
        if h.app.file_load.idle() && !h.app.file_picker_busy() && CARD.with_borrow(|c| c.as_ref().unwrap().coming.is_none()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    settle(h);
}

/// The body a picked file brings in is the new rev and is compared at once, also when it is called
/// the same as the old one and with other bodies in the design. The ribbon stays on its tab.
#[test]
fn a_new_rev_that_is_brought_in_is_compared() {
    let mut h = harness();
    plate(&mut h, "Part", [0.0; 3], 12.0, true);
    let file = std::env::temp_dir().join(format!("rev_b_{}.step", std::process::id()));
    let path = file.to_string_lossy().to_string();
    h.app.run("file.export_step", json!({"path": path})).unwrap();
    let mut h = harness();
    plate(&mut h, "Part", [0.0; 3], 10.0, false);
    for (name, x) in [("Pin", 300), ("Clamp", 400)] {
        h.app.run("solid.box", json!({"length": 5, "width": 5, "height": 5, "corner": [x, 0, 0], "body_name": name})).unwrap();
    }
    h.app.ui.tab = "INSPECT".into();
    start(&mut h.app);
    h.frames(2);
    CARD.with_borrow_mut(|c| c.as_mut().unwrap().picks = [Some("Part".into()), None]);
    bring_file(&mut h, &path);
    let _ = std::fs::remove_file(&file);
    let new = CARD.with_borrow(|c| c.as_ref().unwrap().picks[1].clone()).unwrap();
    assert!(!["Part", "Pin", "Clamp"].contains(&new.as_str()), "{new}");
    let mut rows = listed();
    rows.sort();
    assert_eq!(rows, ["Hole 10.00 is now 12.00", "Hole 8.00 is new"]);
    assert_eq!(h.app.ui.tab, "INSPECT");
}

/// A file that can't be read ends the wait: the next body that is drawn is not taken for the rev.
#[test]
fn a_new_rev_that_does_not_come_in_is_not_waited_for() {
    let mut h = harness();
    plate(&mut h, "Part", [0.0; 3], 10.0, false);
    start(&mut h.app);
    let file = std::env::temp_dir().join(format!("rev_bad_{}.step", std::process::id()));
    std::fs::write(&file, "not a part").unwrap();
    bring_file(&mut h, &file.to_string_lossy());
    let _ = std::fs::remove_file(&file);
    plate(&mut h, "Drawn", [0.0, 200.0, 0.0], 10.0, false);
    settle(&mut h);
    let (picks, coming) = CARD.with_borrow(|c| c.as_ref().map(|k| (k.picks.clone(), k.coming.is_some())).unwrap());
    assert_eq!((picks, coming), ([Some("Part".to_owned()), None], false));
}

/// A comparison that is stopped says so and can be run again.
#[test]
fn a_stopped_comparison_runs_again_on_a_press() {
    let mut h = harness();
    plate(&mut h, "Rev A", [0.0; 3], 10.0, false);
    plate(&mut h, "Rev B", [0.0; 3], 12.0, false);
    start(&mut h.app);
    let mut card = CARD.take().unwrap();
    refresh(&h.app, &mut card);
    let told = card.job.as_ref().unwrap().stop.clone();
    (card.job, card.answer) = (None, Answer::Stopped);
    assert!(told.load(Ordering::Relaxed), "the work is told to stop");
    CARD.set(Some(card));
    settle(&mut h);
    assert!(listed().is_empty() && CARD.with_borrow(|c| matches!(c.as_ref().unwrap().answer, Answer::Stopped)));
    CARD.with_borrow_mut(|c| c.as_mut().unwrap().read = None);
    settle(&mut h);
    assert_eq!(listed(), ["Hole 10.00 is now 12.00"]);
}

#[test]
fn a_rev_in_a_component_goes_by_the_name_of_its_file() {
    let mut h = harness();
    plate(&mut h, "Part", [0.0; 3], 10.0, false);
    let id = h.app.run("component.create", json!({"name": "plate_B"})).unwrap()["component"].clone();
    h.app.run("component.activate", json!({"component": id})).unwrap();
    plate(&mut h, "Part (2)", [0.0; 3], 12.0, false);
    let names = ["Part", "Part (2)"].map(String::from);
    assert_eq!(labels(&h.app, &names), ["Part", "plate_B"]);
    h.app.run("solid.box", json!({"length": 5, "width": 5, "height": 5, "corner": [300, 0, 0], "body_name": "Pin"})).unwrap();
    assert_eq!(labels(&h.app, &names), ["Part", "plate_B: Part (2)"]);
}

#[test]
fn a_row_lights_its_faces_on_both() {
    let mut h = harness();
    plate(&mut h, "Rev A", [0.0; 3], 10.0, false);
    plate(&mut h, "Rev B", [0.0; 3], 12.0, false);
    start(&mut h.app);
    settle(&mut h);
    assert!(highlighted(&h.app).is_empty() && !lights(&h.app));
    CARD.with_borrow_mut(|c| c.as_mut().unwrap().lit = Some(Lit::Row(0)));
    let mut on: Vec<String> =
        highlighted(&h.app).iter().filter_map(|s| if let Sel::Face { body, .. } = s { Some(body.clone()) } else { None }).collect();
    on.dedup();
    assert_eq!(on, ["Rev A", "Rev B"]);
    assert!(lights(&h.app));
}

#[test]
fn the_two_picked_bodies_are_compared_else_the_only_two() {
    let names = ["A", "B", "C"].map(String::from);
    let body = |b: &str| Sel::Face { body: b.into(), index: 0, point: Vec3::ZERO };
    let some = |a: &str, b: &str| [Some(a.to_string()), Some(b.to_string())];
    assert_eq!(first_picks(&[body("C"), body("C"), body("B")], &names), some("C", "B"));
    assert_eq!(first_picks(&[body("B")], &names), [Some("B".into()), None]);
    assert_eq!(first_picks(&[], &names), [Some("A".into()), None]);
    assert_eq!(first_picks(&[body("B")], &names[..2]), some("A", "B"));
    assert_eq!(first_picks(&[], &names[..1]), [Some("A".into()), None]);
}

#[test]
fn rows_read_in_shop_words() {
    let part = |kind| Some(RevPart { kind, faces: vec![0], at: [0.0; 3] });
    let hole = |diameter| part(RevKind::Hole { diameter });
    let row = |what, old, new| words(&RevChange { what, also: Vec::new(), old, new }, &|mm| format_length(mm, "in", PLACES));
    let pocket = || part(RevKind::Pocket { width: 25.4, length: 50.8 });
    let flat = || part(RevKind::Flat);
    assert_eq!(row(RevWhat::Resized { from_mm: 25.4, to_mm: 28.575 }, hole(25.4), hole(28.575)), "Hole 1.0000 in is now 1.1250 in");
    assert_eq!(row(RevWhat::Moved { by: [3.81, 0.0, 0.0] }, pocket(), pocket()), "Pocket moved 0.1500 in +X");
    let pad = || part(RevKind::Pad { width: 12.7, length: 19.05 });
    assert_eq!(row(RevWhat::Moved { by: [3.81, 0.0, 0.0] }, pad(), pad()), "Pad moved 0.1500 in +X");
    assert_eq!(row(RevWhat::Moved { by: [3.81, -1.27, 0.001] }, hole(6.35), hole(6.35)), "Hole moved 0.1500 in +X, 0.0500 in -Y");
    // A floor that went down is lower, whichever way its metal lies.
    assert_eq!(row(RevWhat::Offset { out_mm: -1.27, by: [0.0, 0.0, -1.27] }, flat(), flat()), "Face is 0.0500 in lower");
    assert_eq!(row(RevWhat::Offset { out_mm: 1.27, by: [0.0, -1.27, 0.0] }, flat(), flat()), "Face moved 0.0500 in -Y");
    // A hole's floor says how deep it is, whichever way it stands.
    assert_eq!(row(RevWhat::Offset { out_mm: -1.27, by: [1.27, 0.0, 0.0] }, hole(6.35), hole(6.35)), "Hole is 0.0500 in deeper");
    assert_eq!(row(RevWhat::Offset { out_mm: 1.27, by: [0.0, 0.0, 1.27] }, hole(6.35), hole(6.35)), "Hole is 0.0500 in shallower");
    let also = vec![RevAlso::Size { from_mm: 6.35, to_mm: 6.858 }, RevAlso::Depth { deeper_mm: None }, RevAlso::Shape];
    let moved = RevChange { what: RevWhat::Moved { by: [3.81, 0.0, 0.0] }, also, old: hole(6.35), new: hole(6.858) };
    assert_eq!(words(&moved, &|mm| format_length(mm, "in", PLACES)), "Hole moved 0.1500 in +X, now 0.2700 in, depth changed, shape changed");
    // A slot longer, deeper and elsewhere: all of it, in one row.
    let slot = |length| part(RevKind::Slot { width: 9.525, length });
    let many = |what, also, old, new| words(&RevChange { what, also, old, new }, &|mm| format_length(mm, "in", PLACES));
    let deeper = |mm| RevAlso::Depth { deeper_mm: Some(mm) };
    assert_eq!(
        many(RevWhat::Moved { by: [0.0, 1.27, 0.0] }, vec![RevAlso::Sides, deeper(2.54)], slot(38.1), slot(44.45)),
        "Slot moved 0.0500 in +Y, now Slot 0.3750 in x 1.7500 in, 0.1000 in deeper"
    );
    assert_eq!(
        many(RevWhat::Reshaped, vec![deeper(-2.54)], slot(38.1), slot(44.45)),
        "Slot 0.3750 in x 1.5000 in is now Slot 0.3750 in x 1.7500 in, 0.1000 in shallower"
    );
    assert_eq!(row(RevWhat::Offset { out_mm: -2.54, by: [0.0, 0.0, -2.54] }, slot(38.1), slot(38.1)), "Slot is 0.1000 in deeper");
    assert_eq!(row(RevWhat::Through { through: true }, hole(9.525), hole(9.525)), "Hole goes through now");
    assert_eq!(row(RevWhat::Through { through: false }, hole(9.525), hole(9.525)), "Hole no longer goes through");
    let size = RevAlso::Size { from_mm: 9.525, to_mm: 10.287 };
    assert_eq!(
        many(RevWhat::Moved { by: [1.5875, 0.0, 0.0] }, vec![size, RevAlso::Through { through: true }], hole(9.525), hole(10.287)),
        "Hole moved 0.0625 in +X, now 0.4050 in, goes through now"
    );
    assert_eq!(row(RevWhat::Moved { by: [0.0024, 0.0024, 0.0] }, hole(9.525), hole(9.525)), "Hole moved 0.0001 in");
    assert_eq!(row(RevWhat::New, None, hole(12.7)), "Hole 0.5000 in is new");
    assert_eq!(row(RevWhat::Gone, part(RevKind::Slot { width: 6.35, length: 25.4 }), None), "Slot 0.2500 in x 1.0000 in is gone");
}

/// However many numbers crowd one place, they stay in their own view and never lie on each other.
#[test]
fn numbers_stay_in_their_view() {
    let view = Rect::from_min_max(egui::pos2(100.0, 100.0), egui::pos2(300.0, 200.0));
    let mut taken = Vec::new();
    for i in 0..400u16 {
        let at = egui::pos2(290.0 - f32::from(i % 20), 150.0 + f32::from(i / 20));
        taken.extend(tag_spot(at, &taken, view));
    }
    assert!(taken.len() >= 6, "{}", taken.len());
    for (i, p) in taken.iter().enumerate() {
        assert!(view.shrink(TAG).contains(*p), "{p}");
        assert!(taken.iter().skip(i + 1).all(|q| q.distance(*p) >= 2.0 * TAG - 0.02), "{p}");
    }
    assert_eq!(tag_spot(egui::pos2(301.0, 150.0), &[], view), None);
    // Every place right beside a taken one is free, wherever that is.
    for i in 0..200u16 {
        let at = egui::pos2(130.0 + f32::from(i) * 0.37, 140.0 + f32::from(i) * 0.13);
        assert_eq!(tag_spot(at, &[at], view), Some(at + egui::vec2(2.0 * TAG, 0.0)));
    }
}

/// A message is shown clear of the card.
#[test]
fn a_message_stands_clear_of_the_card() {
    let mut h = harness();
    plate(&mut h, "Rev A", [0.0; 3], 10.0, false);
    plate(&mut h, "Rev B", [0.0; 3], 12.0, false);
    start(&mut h.app);
    settle(&mut h);
    h.app.set_status("not a part".to_owned(), true);
    h.frames(4);
    let ctx = h.ctx.clone();
    let card = card_rect(&h.app, &ctx).unwrap();
    let note = crate::scenario::rect_of("toast").unwrap();
    assert!(!card.intersects(note), "{note} behind {card}");
}

/// With no face the same all over, the line says so and gives no count of 0.
#[test]
fn no_face_the_same_is_said_in_words() {
    assert_eq!(super::lined_up_words(3), "Lined up on 3 faces that are the same. Point here to see them.");
    assert_eq!(super::lined_up_words(0), "No face is the same all over. Lined up on the ones still in the same place.");
}
