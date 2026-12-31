//! What stands highest over an operation, worked out by hand.

use solidcraft_derive::json;

use super::*;
use crate::cmd::manufacture_toolpath::tests::{add_op, passes, plate, run};

fn clear(s: &Session, setup: &str, before: Option<&str>, ignored: &[&str]) -> ClearHeights {
    let ignored: Vec<String> = ignored.iter().map(|n| (*n).to_string()).collect();
    clear_heights(s, setup, before, None, &ignored, &[], None, None).unwrap()
}

fn near(h: &Option<Highest>, top: f64, by: StandsHighest) {
    let h = h.as_ref().expect("a height");
    assert!((h.top - top).abs() < 1e-6 && h.by == by, "{h:?} is not {top} by {by:?}");
}

/// A clamp beside the plate, from the table up to `height`.
fn clamp(s: &mut Session, setup: &str, height: f64) {
    run(s, "solid.box", json!({"length": 6, "width": 40, "height": height, "corner": [70, 0, 0], "operation": "new", "body_name": "Clamp"}));
    run(s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
}

fn face(s: &mut Session, setup: &str) -> String {
    let mut p = passes(21.0, 20.0);
    p["stepover"] = json!(7.0);
    add_op(s, setup, json!({"kind": "three_axis", "strategy": "face", "passes": p}))
}

#[test]
fn the_first_operation_goes_over_the_raw_stock() {
    let (s, setup) = plate();
    let c = clear(&s, &setup, None, &[]);
    near(&c.clearance, 21.0, StandsHighest::Stock);
    near(&c.retract, 21.0, StandsHighest::Stock);
    assert_eq!((c.stock, c.unread.len()), (StockRead::Raw, 0), "{:?}", c.unread);
    assert_eq!((c.part_top, c.stock_top), (Some(20.0), Some(21.0)));
}

#[test]
fn after_a_face_the_retract_is_over_the_faced_part_and_the_clearance_still_over_the_raw_stock() {
    let (mut s, setup) = plate();
    let op = face(&mut s, &setup);
    let c = clear(&s, &setup, None, &[]);
    near(&c.retract, 21.0, StandsHighest::Stock);
    assert_eq!(c.stock, StockRead::RawForNow, "the face has no toolpath yet");
    assert_eq!(c.stock_top, Some(21.0));

    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let c = clear(&s, &setup, None, &[]);
    near(&c.retract, 20.0, StandsHighest::Part);
    near(&c.clearance, 21.0, StandsHighest::Stock);
    assert_eq!(c.stock, StockRead::Left);
    assert_eq!(c.stock_top, Some(20.0), "faced off: the part's own top");

    // The face itself still starts over the raw stock.
    let c = clear(&s, &setup, Some(&op), &[]);
    near(&c.retract, 21.0, StandsHighest::Stock);
    assert_eq!(c.stock, StockRead::Raw);
}

#[test]
fn a_fixture_over_the_stock_sets_both_heights_and_is_named() {
    let (mut s, setup) = plate();
    clamp(&mut s, &setup, 40.0);
    let c = clear(&s, &setup, None, &[]);
    near(&c.clearance, 40.0, StandsHighest::Fixture);
    near(&c.retract, 40.0, StandsHighest::Fixture);
    let r = c.retract.unwrap();
    assert_eq!(r.fixture.as_deref(), Some("Clamp"));
    assert!(r.at_least.is_some_and(|z| z >= 40.0), "{r:?}");
    assert!(c.ignored.is_none());
}

#[test]
fn an_ignored_fixture_counts_for_the_clearance_only_and_is_told() {
    let (mut s, setup) = plate();
    clamp(&mut s, &setup, 40.0);
    let c = clear(&s, &setup, None, &["Clamp"]);
    near(&c.clearance, 40.0, StandsHighest::Fixture);
    near(&c.retract, 21.0, StandsHighest::Stock);
    near(&c.ignored, 40.0, StandsHighest::Fixture);
}

#[test]
fn a_missing_body_is_named_and_the_rest_is_kept() {
    let (mut s, setup) = plate();
    clamp(&mut s, &setup, 40.0);
    let i = s.doc.manufacture.setups.iter().position(|x| x.id == setup).unwrap();
    let setup_i = &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[i];
    setup_i.fixture_bodies.push("Gone".into());
    setup_i.part_bodies.push("Lost".into());
    let c = clear(&s, &setup, None, &[]);
    near(&c.clearance, 40.0, StandsHighest::Fixture);
    let names: Vec<&str> = c.unread.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(names, ["Lost", "Gone"], "{:?}", c.unread);
}

#[test]
fn a_work_plane_measures_along_its_own_z() {
    let (s, setup) = plate();
    // Z along design +X: the 60 plate with 2 of stock round it ends at x = 62.
    let c = clear_heights(&s, &setup, None, Some(([0.0; 3], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0])), &[], &[], None, None).unwrap();
    near(&c.clearance, 62.0, StandsHighest::Stock);
}

#[test]
fn measure_answers_it_only_when_asked() {
    let (mut s, setup) = plate();
    assert!(run(&mut s, "cam.geometry.measure", json!({"setup": setup})).get("clear").is_none());
    let m = run(&mut s, "cam.geometry.measure", json!({"setup": setup, "clear": true}));
    assert_eq!((&m["clear"]["retract"]["by"], &m["clear"]["stock"]), (&json!("stock"), &json!("raw")), "{m}");
}

#[test]
fn a_set_stop_ends_it() {
    let (s, setup) = plate();
    assert!(clear_heights(&s, &setup, None, None, &[], &[], None, Some(&AtomicBool::new(true))).is_err());
}

/// A vise whose place is a guess is still gone over, so it is not among what the heights leave out.
#[test]
fn a_vise_at_a_guessed_place_is_gone_over_and_named_as_a_guess() {
    use super::super::manufacture_fixture_solids::tests::{folder, plain, vise, write_vise};
    use solidcraft_doc::manufacture::model::FixtureUse;
    let dir = folder();
    let mut def = vise(&write_vise(dir.path()));
    def.seat = None;
    let (mut s, setup) = plate();
    s.cam_fixture_folder = Some(dir.path().to_string_lossy().into_owned());
    let i = s.doc.manufacture.setups.iter().position(|x| x.id == setup).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[i].workholding =
        vec![FixtureUse { id: String::new(), def, config: plain(), at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None }];
    let c = clear(&s, &setup, None, &[]);
    assert!(c.unread.is_empty(), "{:?}", c.unread);
    let names: Vec<&str> = c.guessed.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(names, ["vise"], "{:?}", c.guessed);
}

/// A 60 x 40 flange 5 high with a boss to 30 at one end and a pocket down to 2 at (30..50, 10..30), its
/// stock taken down to the flange. The setup and the pocket's floor and mouth edges.
fn flange() -> (Session, String, String, Vec<String>) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 5, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 20, "width": 40, "height": 25, "corner": [0, 0, 5], "operation": "join", "targets": ["Part"]}));
    run(&mut s, "solid.box", json!({"length": 20, "width": 20, "height": 3, "corner": [30, 10, 2], "operation": "cut", "targets": ["Part"]}));
    let mill = crate::cmd::manufacture_toolpath::tests::end_mill("T1");
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let around = json!({"side": 2.0, "top": 1.0, "bottom": 0.0});
    let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": around}));
    let setup = setup["setup"].as_str().unwrap().to_string();
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let name = |n: &str| crate::cmd::manufacture_toolpath::format_geometry_ref("Part", n);
    let at =
        |pts: &[solidcraft_math::Vec3], z: f64| pts.iter().all(|p| (p.z - z).abs() < 1e-6 && p.x > 29.0 && p.x < 51.0 && p.y > 9.0 && p.y < 31.0);
    let names = solidcraft_doc::naming::edge_names(b);
    let mouth: Vec<String> = b.edge_points().iter().zip(&names).filter(|((_, pts), _)| at(pts, 5.0)).map(|(_, n)| name(n)).collect();
    assert_eq!(mouth.len(), 4);
    let floor = crate::cmd::manufacture_toolpath::tests::face_named(
        &s,
        |f| matches!(f, solidcraft_kernel::FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 2.0).abs() < 1e-6),
    );
    (s, setup, floor, mouth)
}

/// Takes the stock down to the flange, boss and all: only the stock matters here.
fn down_to_the_flange(s: &mut Session, setup: &str) {
    let mut p = passes(31.0, 5.0);
    p["stepover"] = json!(7.0);
    let op = add_op(s, setup, json!({"kind": "three_axis", "strategy": "face", "passes": p}));
    run(s, "cam.operation.generate", json!({"operation": op}));
}

#[test]
fn the_stock_inside_the_picks_is_read_beside_a_boss_far_over_it() {
    let (mut s, setup, floor, mouth) = flange();
    let inside = |s: &Session, picks: &[String]| clear_heights(s, &setup, None, None, &[], picks, None, None).unwrap().picked_top;
    assert_eq!(inside(&s, &mouth), None, "nothing cut yet: the raw stock stands over all of it");
    down_to_the_flange(&mut s, &setup);
    for picks in [&mouth[..], std::slice::from_ref(&floor)] {
        let top = inside(&s, picks).expect("the stock there");
        assert!((top - 5.0).abs() < 1e-6, "{top}: at the flange, not at the boss's 30");
    }
    // One edge closes nothing, and nothing picked says nothing.
    assert_eq!((inside(&s, &mouth[..1]), inside(&s, &[])), (None, None));
}

/// A bore starts over its own hole's or boss's top, or over the stock still standing there: the raw
/// stock's top until a toolpath before it takes that down.
#[test]
fn a_bore_starts_at_the_hole_s_top_or_the_stock_standing_over_it() {
    let (mut s, setup, ..) = flange();
    run(&mut s, "solid.cylinder", json!({"diameter": 8, "height": 2, "base": [40, 20, 0], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "solid.cylinder", json!({"diameter": 6, "height": 5, "base": [55, 8, 0], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "solid.cylinder", json!({"diameter": 5, "height": 4, "base": [55, 32, 5], "operation": "join", "targets": ["Part"]}));
    let wall = |s: &Session, radius: f64| {
        let of = |f: &solidcraft_kernel::FaceSurface| matches!(f, solidcraft_kernel::FaceSurface::Cylinder { radius: r, .. } if (r - radius).abs() < 1e-6);
        crate::cmd::manufacture_toolpath::tests::face_named(s, of)
    };
    let (deep, flat, boss) = (wall(&s, 4.0), wall(&s, 3.0), wall(&s, 2.5));
    let top = |s: &Session, picks: &[&String], outside: f64| {
        let picks: Vec<String> = picks.iter().map(|p| (*p).clone()).collect();
        clear_heights(s, &setup, None, None, &[], &picks, Some(outside), None).unwrap().picked_top.unwrap()
    };
    for (picks, outside) in [(&[&deep][..], 0.0), (&[&flat], 0.0), (&[&boss], 8.0)] {
        assert!((top(&s, picks, outside) - 31.0).abs() < 1e-6, "under the raw stock");
    }
    down_to_the_flange(&mut s, &setup);
    // The pocket over the deep one is not cut yet; the boss's own top is over the stock left round it.
    for (picks, outside, want) in [(&[&deep][..], 0.0, 5.0), (&[&flat], 0.0, 5.0), (&[&flat, &deep], 0.0, 5.0), (&[&boss], 8.0, 9.0)] {
        let z = top(&s, picks, outside);
        assert!((z - want).abs() < 1e-6, "{z}, not {want}");
    }
    let mut p = passes(5.0, 2.0);
    p["stepover"] = json!(2.0);
    let floor = crate::cmd::manufacture_toolpath::tests::face_named(
        &s,
        |f| matches!(f, solidcraft_kernel::FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 2.0).abs() < 1e-6),
    );
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": p}));
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let z = top(&s, &[&deep], 0.0);
    assert!((z - 2.0).abs() < 1e-6, "{z}: the pocket over it is cut");
}

/// The Top left at the boss: the ramp still starts just over the stock at the flange, by edges or by the
/// floor, in every toolpath that ramps in.
#[test]
fn a_ramp_starts_at_the_stock_under_it_not_at_the_top_height() {
    use solidcraft_doc::manufacture::model::{MoveKind, MoveRole};
    let (mut s, setup, floor, mouth) = flange();
    down_to_the_flange(&mut s, &setup);
    let mut p = passes(30.0, 2.0);
    (p["stepdown"], p["ramp_angle"]) = (json!(28.0), json!(3f64.to_radians()));
    let pocket = json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": p});
    let mut adaptive = pocket.clone();
    (adaptive["strategy"], adaptive["optimal_load"], adaptive["from_outside"]) = (json!("adaptive2d"), json!(2.0), json!(false));
    let mut by_edges = adaptive.clone();
    by_edges["faces"] = json!(mouth);
    for op in [pocket, adaptive, by_edges] {
        let id = add_op(&mut s, &setup, op.clone());
        run(&mut s, "cam.operation.generate", json!({"operation": id}));
        let t = run(&mut s, "cam.toolpath", json!({"operation": id, "moves": true}));
        let moves: Vec<solidcraft_doc::manufacture::model::Move> = serde_json::from_value(t["toolpath"]["moves"].clone()).unwrap();
        let k = moves.iter().position(|m| m.role == MoveRole::Ramp).expect("a ramp");
        let start = moves[k - 1].to[2];
        assert!(start > 5.0 + 0.5 && start < 5.0 + 1.5, "{op}: the ramp starts at {start}");
        assert!(moves[..k - 1].iter().all(|m| m.kind.is_marker() || m.kind == MoveKind::Rapid), "fast down to over it");
        assert!((moves[k - 2].to[2] - start - 2.54).abs() < 1e-6, "{:?}", moves[k - 2]);
        assert!(moves.iter().any(|m| m.to[2] < 2.0 + 1e-6), "still down to the floor");
        run(&mut s, "cam.operation.delete", json!({"operation": id}));
    }
}

/// With the stock not cut yet, the ramp starts where the Top says.
#[test]
fn a_ramp_into_raw_stock_starts_at_the_top_height() {
    use solidcraft_doc::manufacture::model::MoveRole;
    let (mut s, setup, floor, _) = flange();
    let mut p = passes(30.0, 2.0);
    (p["stepdown"], p["ramp_angle"]) = (json!(28.0), json!(3f64.to_radians()));
    let id = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": p}));
    run(&mut s, "cam.operation.generate", json!({"operation": id}));
    let t = run(&mut s, "cam.toolpath", json!({"operation": id, "moves": true}));
    let moves: Vec<solidcraft_doc::manufacture::model::Move> = serde_json::from_value(t["toolpath"]["moves"].clone()).unwrap();
    let k = moves.iter().position(|m| m.role == MoveRole::Ramp).expect("a ramp");
    assert!((moves[k - 1].to[2] - 30.0).abs() < 1e-6, "{:?}", moves[k - 1]);
}
