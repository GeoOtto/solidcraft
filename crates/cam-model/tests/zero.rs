//! A setup's zero from picks: how the picks are written and read, and where they put zero.

use cad_geom::det::DetMath;
use solidcraft_cam_model::zero::{MAX_ZERO_AWAY, moved_along, on_axes, solve, zero_moved};
use solidcraft_cam_model::{
    BoxOf, BoxSide, DatumKind, FixtureDatum, Frame, MAX_ZERO_RULES, Setup, SetupAxis, ZERO_AGREE_TOL, ZERO_MOVED_TOL, ZeroGeometry, ZeroPick,
    ZeroRule, ZeroSolve,
};

const X: [f64; 3] = [1.0, 0.0, 0.0];
const Y: [f64; 3] = [0.0, 1.0, 0.0];
const Z: [f64; 3] = [0.0, 0.0, 1.0];

fn plane(point: [f64; 3], normal: [f64; 3]) -> ZeroRule {
    ZeroRule::Plane { point, normal }
}

fn line(point: [f64; 3], direction: [f64; 3]) -> ZeroRule {
    ZeroRule::Line { point, direction }
}

fn pinned(rules: &[ZeroRule]) -> [f64; 3] {
    match solve(rules).unwrap() {
        ZeroSolve::Pinned(p) => p,
        other => panic!("not pinned: {other:?}"),
    }
}

fn near(a: [f64; 3], b: [f64; 3]) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() < 1e-9)
}

#[test]
fn three_square_faces_pin_zero_where_they_meet() {
    // A vise: the fixed jaw face (Y), the bed (Z), the middle of the jaws (X). The points picked
    // on each face are anywhere on it.
    let p = pinned(&[plane([40.0, 12.5, 7.0], Y), plane([-3.0, 90.0, 50.8], Z), plane([76.2, 1.0, 2.0], X)]);
    assert!(near(p, [76.2, 12.5, 50.8]), "{p:?}");
    // The order of the picks does not change the point.
    let q = pinned(&[plane([76.2, 1.0, 2.0], X), plane([-3.0, 90.0, 50.8], Z), plane([40.0, 12.5, 7.0], Y)]);
    assert!(near(q, p), "{q:?}");
}

#[test]
fn faces_that_are_not_square_to_each_other_still_meet_in_one_point() {
    let s = 0.5_f64.sqrt();
    // x + y = 10 (through (10, 0, 0)), y = 4, z = -2.
    let p = pinned(&[plane([10.0, 0.0, 0.0], [s, s, 0.0]), plane([0.0, 4.0, 0.0], Y), plane([0.0, 0.0, -2.0], Z)]);
    assert!(near(p, [6.0, 4.0, -2.0]), "{p:?}");
    let q = pinned(&[plane([0.0, 4.0, 0.0], Y), plane([0.0, 0.0, -2.0], Z), plane([10.0, 0.0, 0.0], [s, s, 0.0])]);
    assert!(near(q, p), "{q:?}");
}

#[test]
fn a_bore_axis_and_a_face_pin_zero() {
    // A dowel bore along Z at X25 Y-10 gives X and Y; the plate's top gives Z.
    let p = pinned(&[line([25.0, -10.0, 300.0], Z), plane([0.0, 0.0, 19.05], Z)]);
    assert!(near(p, [25.0, -10.0, 19.05]), "{p:?}");
    let q = pinned(&[plane([0.0, 0.0, 19.05], Z), line([25.0, -10.0, 300.0], [0.0, 0.0, -2.0])]);
    assert!(near(q, p), "{q:?}");
}

#[test]
fn two_axes_that_cross_pin_zero_and_two_that_miss_clash() {
    let p = pinned(&[line([5.0, 0.0, 3.0], X), line([8.0, 100.0, 3.0], Y)]);
    assert!(near(p, [8.0, 0.0, 3.0]), "{p:?}");
    // The second edge runs 0.5 above the first: they never meet.
    let got = solve(&[line([5.0, 0.0, 3.0], X), line([8.0, 100.0, 3.5], Y)]).unwrap();
    let ZeroSolve::Clash { first: 0, second: 1, by } = got else { panic!("{got:?}") };
    assert!((by - 0.5).abs() < 1e-9, "{by}");
}

#[test]
fn a_corner_pins_zero_alone_and_a_face_through_it_agrees() {
    let p = pinned(&[ZeroRule::Point([1.0, 2.0, 3.0])]);
    assert!(near(p, [1.0, 2.0, 3.0]));
    let p = pinned(&[ZeroRule::Point([1.0, 2.0, 3.0]), plane([50.0, 60.0, 3.0], Z)]);
    assert!(near(p, [1.0, 2.0, 3.0]));
    // A face 0.5 off the corner is named with the distance; nothing is averaged.
    let got = solve(&[ZeroRule::Point([1.0, 2.0, 3.0]), plane([50.0, 60.0, 3.5], Z)]).unwrap();
    let ZeroSolve::Clash { second: 1, by, .. } = got else { panic!("{got:?}") };
    assert!((by - 0.5).abs() < 1e-9, "{by}");
    // The other way round, the face is first and the corner is the one that disagrees.
    let got = solve(&[plane([50.0, 60.0, 3.5], Z), ZeroRule::Point([1.0, 2.0, 3.0])]).unwrap();
    assert!(matches!(got, ZeroSolve::Clash { first: 0, second: 1, .. }), "{got:?}");
}

#[test]
fn too_few_picks_say_which_way_zero_can_still_slide() {
    assert_eq!(solve(&[]).unwrap(), ZeroSolve::Free(vec![X, Y, Z]));
    let ZeroSolve::Free(free) = solve(&[plane([0.0, 5.0, 0.0], Y), plane([0.0, 0.0, 9.0], Z)]).unwrap() else { panic!() };
    assert_eq!(free.len(), 1);
    assert!(free[0][0].abs() > 1.0 - 1e-12 && free[0][1].abs() < 1e-12 && free[0][2].abs() < 1e-12, "slides along X: {free:?}");
    let ZeroSolve::Free(free) = solve(&[plane([0.0, 5.0, 0.0], Y)]).unwrap() else { panic!() };
    assert_eq!(free.len(), 2);
    assert!(free.iter().all(|d| d[1].abs() < 1e-12), "slides in the face: {free:?}");
    // Two faces of the same plane are one pick's worth.
    let ZeroSolve::Free(free) = solve(&[plane([0.0, 5.0, 0.0], Y), plane([30.0, 5.0, 2.0], [0.0, -1.0, 0.0])]).unwrap() else { panic!() };
    assert_eq!(free.len(), 2);
}

#[test]
fn two_parallel_faces_apart_clash_and_nearly_parallel_faces_are_refused() {
    let got = solve(&[plane([0.0, 5.0, 0.0], Y), plane([0.0, 6.0, 0.0], Y)]).unwrap();
    let ZeroSolve::Clash { first: 0, second: 1, by } = got else { panic!("{got:?}") };
    assert!((by - 1.0).abs() < 1e-9);
    // Within the agreement tolerance they are the same face.
    assert!(matches!(solve(&[plane([0.0, 5.0, 0.0], Y), plane([0.0, 5.0 + ZERO_AGREE_TOL * 0.5, 0.0], Y)]).unwrap(), ZeroSolve::Free(_)));
    // 0.3 degrees apart: the same direction, judged where the second face was picked.
    let a = 0.3_f64.to_radians();
    let tilted = [0.0, a.det_cos(), a.det_sin()];
    assert!(matches!(solve(&[plane([0.0, 5.0, 0.0], Y), plane([0.0, 5.0, 0.0], tilted)]).unwrap(), ZeroSolve::Free(f) if f.len() == 2));
    assert!(matches!(solve(&[plane([0.0, 5.0, 0.0], Y), plane([0.0, 5.2, 0.0], tilted)]).unwrap(), ZeroSolve::Clash { .. }));
    // 2 degrees apart: together they would put zero far away.
    let a = 2.0_f64.to_radians();
    let got = solve(&[plane([0.0, 5.0, 0.0], Y), plane([0.0, 5.0, 0.0], [0.0, a.det_cos(), a.det_sin()]), plane([1.0, 0.0, 0.0], X)]).unwrap();
    assert_eq!(got, ZeroSolve::NearlyParallel { first: 0, second: 1 });
    // A bore 2 degrees off a picked face's normal pins X and Y; its line never agrees with the
    // face, and is not treated as square to it by accident.
    let got = solve(&[plane([0.0, 0.0, 9.0], Z), line([1.0, 2.0, 0.0], [a.det_sin(), 0.0, a.det_cos()])]).unwrap();
    assert!(matches!(got, ZeroSolve::Pinned(_)), "{got:?}");
    // An edge lying 2 degrees out of a picked face is nearly parallel to it.
    let got = solve(&[plane([0.0, 0.0, 9.0], Z), line([1.0, 2.0, 9.0], [a.det_cos(), 0.0, a.det_sin()])]).unwrap();
    assert_eq!(got, ZeroSolve::NearlyParallel { first: 0, second: 1 });
}

#[test]
fn hostile_rules_are_refused_in_words_and_never_panic() {
    let many = vec![plane([0.0; 3], Z); MAX_ZERO_RULES + 1];
    assert!(solve(&many).unwrap_err().contains("at most"));
    for bad in [
        plane([0.0; 3], [0.0; 3]),
        plane([f64::NAN, 0.0, 0.0], Z),
        plane([0.0; 3], [f64::INFINITY, 0.0, 0.0]),
        line([0.0; 3], [0.0; 3]),
        line([0.0, f64::NEG_INFINITY, 0.0], X),
        ZeroRule::Point([f64::NAN; 3]),
    ] {
        assert!(solve(&[bad]).unwrap_err().contains("pick 1"), "{bad:?}");
        // After zero is pinned, a bad pick is still refused.
        assert!(solve(&[ZeroRule::Point([0.0; 3]), bad]).unwrap_err().contains("pick 2"), "{bad:?}");
    }
    // Huge but finite values give an answer or a refusal, not a panic.
    let _ = solve(&[plane([1e300, 0.0, 0.0], X), plane([0.0, 1e300, 0.0], Y), plane([0.0, 0.0, -1e300], Z)]);
}

#[test]
fn a_stored_zero_has_moved_only_past_the_stated_tolerance() {
    assert_eq!(zero_moved([1.0, 2.0, 3.0], [1.0, 2.0, 3.0]), None);
    assert_eq!(zero_moved([1.0, 2.0, 3.0], [1.0, 2.0, 3.0 + ZERO_MOVED_TOL * 0.5]), None);
    let by = zero_moved([1.0, 2.0, 3.0], [1.0, 2.0, 3.25]).unwrap();
    assert!((by - 0.25).abs() < 1e-12);
    assert!(zero_moved([1.0, 2.0, 3.0], [f64::NAN, 2.0, 3.0]).is_some(), "a point that is not a number never counts as unmoved");
}

#[test]
fn picks_and_datums_are_written_and_read_by_name() {
    let picks = vec![
        ZeroPick::Datum { fixture: "kurt-dx6".into(), datum: "fixed-jaw".into() },
        ZeroPick::Fixture { fixture: "kurt-dx6".into(), body: "Stationary/Body3".into(), geometry: ZeroGeometry::Face { name: "f12".into() } },
        ZeroPick::Part { body: "Plate".into(), geometry: ZeroGeometry::Axis { name: "bore1".into() } },
        ZeroPick::Stock { geometry: ZeroGeometry::MidFaces { a: "-x".into(), b: "+x".into() } },
        ZeroPick::DesignFixture { body: "Nest".into(), geometry: ZeroGeometry::Point { name: "v3".into() } },
        ZeroPick::Construction { feature: 42, name: "Point1".into() },
        ZeroPick::Sketch { sketch: 7, id: "c3".into() },
    ];
    let text = serde_json::to_string(&picks).unwrap();
    assert!(text.starts_with(r#"[{"on":"datum","fixture":"kurt-dx6","datum":"fixed-jaw"},{"on":"fixture","fixture":"kurt-dx6","body":"Stationary/Body3","geometry":{"kind":"face","name":"f12"}}"#), "{text}");
    assert_eq!(serde_json::from_str::<Vec<ZeroPick>>(&text).unwrap(), picks);
    assert!(text.ends_with(r#"{"on":"construction","feature":42,"name":"Point1"},{"on":"sketch","sketch":7,"id":"c3"}]"#), "{text}");
    assert!(ZeroPick::Sketch { sketch: 7, id: String::new() }.check().is_err());
    // A kind of pick from a newer version reads as unknown (so the zero is not checked), not as
    // an error that loses the setup.
    let newer: Vec<ZeroPick> = serde_json::from_str(r#"[{"on":"probe_result","cycle":"p1"}]"#).unwrap();
    assert_eq!(newer, [ZeroPick::Unknown]);

    let datum = FixtureDatum {
        id: "fixed-jaw".into(),
        name: "Fixed jaw face".into(),
        kind: DatumKind::Plane,
        frame: Frame { origin: [0.0, 0.0, 50.0], x_axis: X, z_axis: Y },
        moves_with_jaw: false,
        on_fixed_jaw: false,
    };
    let text = serde_json::to_string(&datum).unwrap();
    assert!(text.contains(r#""kind":"plane""#) && !text.contains("moves_with_jaw"), "{text}");
    assert_eq!(serde_json::from_str::<FixtureDatum>(&text).unwrap(), datum);
}

#[test]
fn a_setup_saved_before_zero_picks_reads_with_none_and_writes_none() {
    let old = r#"{"id":"s1","name":"OP10","op_number":10,"machine":null,
        "wcs":{"origin":[0,0,0],"x_axis":[1,0,0],"z_axis":[0,0,1],"offset":{"kind":"standard","number":54}},
        "stock":{"kind":"box","min":[0,0,0],"max":[1,1,1]},"fixture_bodies":[],"part_bodies":["Part"],"operations":[]}"#;
    let mut s: Setup = serde_json::from_str(old).unwrap();
    assert_eq!(s.zero_from, None);
    assert!(!serde_json::to_string(&s).unwrap().contains("zero_from"));
    s.zero_from = Some(vec![ZeroPick::Datum { fixture: "kurt-dx6".into(), datum: "bed".into() }]);
    let text = serde_json::to_string(&s).unwrap();
    assert!(text.contains(r#""zero_from":[{"on":"datum","fixture":"kurt-dx6","datum":"bed"}]"#), "{text}");
    assert_eq!(serde_json::from_str::<Setup>(&text).unwrap(), s);
}

#[test]
fn a_face_taken_as_agreeing_is_still_held_to_the_zero_far_along_it() {
    // Two faces 0.4 degrees apart that meet where they were picked count as one direction. With
    // zero pinned 150 mm along them, the second face is about 1 mm from it: that is named, not
    // passed over (Verify Vera, review of #277).
    let a = 0.4_f64.to_radians();
    let tilted = plane([0.0, 5.0, 0.0], [0.0, a.det_cos(), a.det_sin()]);
    let near = [plane([0.0, 5.0, 0.0], Y), tilted, plane([0.0, 0.0, 0.0], X), plane([0.0, 0.0, 0.0], Z)];
    assert!(matches!(solve(&near).unwrap(), ZeroSolve::Pinned(p) if p == [0.0, 5.0, 0.0]));
    let far = [plane([0.0, 5.0, 0.0], Y), tilted, plane([0.0, 0.0, 0.0], X), plane([0.0, 0.0, 150.0], Z)];
    let got = solve(&far).unwrap();
    let ZeroSolve::Clash { first: 0, second: 1, by } = got else { panic!("{got:?}") };
    assert!((by - 150.0 * a.det_sin()).abs() < 1e-9, "{by}");
    // An edge taken as lying in a pinned face, but leaving it by 0.3 degrees: the same.
    let b = 0.3_f64.to_radians();
    let edge = ZeroRule::Line { point: [0.0, 5.0, 0.0], direction: [0.0, b.det_sin(), b.det_cos()] };
    let got = solve(&[plane([0.0, 5.0, 0.0], Y), plane([0.0, 0.0, 0.0], X), edge, plane([0.0, 0.0, 150.0], Z)]).unwrap();
    assert!(matches!(got, ZeroSolve::Clash { second: 2, by, .. } if by > 0.5), "{got:?}");
}

#[test]
fn a_clicked_spot_sets_x_and_y_and_a_face_sets_z() {
    // George, 2026-12-21: click a spot for X and Y, then Z from the stock bottom.
    let mut rules = on_axes(ZeroRule::Point([2.0, 3.0, 7.0]), &[X, Y]).unwrap();
    rules.extend(on_axes(plane([9.0, 9.0, -1.0], Z), &[Z]).unwrap());
    assert!(near(pinned(&rules), [2.0, 3.0, -1.0]));
    // One axis from a clicked spot, the other two from the front and bottom faces.
    let mut rules = on_axes(ZeroRule::Point([4.0, 8.0, 8.0]), &[X]).unwrap();
    rules.extend(on_axes(plane([0.0, -2.0, 0.0], Y), &[Y]).unwrap());
    rules.extend(on_axes(plane([0.0, 0.0, -1.0], Z), &[Z]).unwrap());
    assert!(near(pinned(&rules), [4.0, -2.0, -1.0]));
    // A bore axis along Z sets X and Y.
    let rules = on_axes(line([1.0, 1.0, 5.0], Z), &[X, Y]).unwrap();
    assert_eq!(rules.len(), 2);
}

#[test]
fn a_pick_that_can_not_set_its_axes_is_refused_in_words() {
    assert!(on_axes(plane([0.0, 0.0, 0.0], Z), &[X]).unwrap_err().contains("square"));
    assert!(on_axes(plane([0.0, 0.0, 0.0], Z), &[Z, X]).is_err());
    assert!(on_axes(line([0.0, 0.0, 0.0], Z), &[Z]).is_err());
    assert!(on_axes(ZeroRule::Point([0.0; 3]), &[]).is_err());
    let stock = ZeroPick::Stock { geometry: ZeroGeometry::Point { name: "corner".into() } };
    let ok = ZeroPick::Axes { axes: vec![SetupAxis::X, SetupAxis::Y], pick: Box::new(stock.clone()) };
    assert_eq!(ok.check(), Ok(()));
    let twice = ZeroPick::Axes { axes: vec![SetupAxis::X, SetupAxis::X], pick: Box::new(stock.clone()) };
    assert!(twice.check().is_err());
    let none = ZeroPick::Axes { axes: vec![], pick: Box::new(stock.clone()) };
    assert!(none.check().is_err());
    let nested = ZeroPick::Axes { axes: vec![SetupAxis::Z], pick: Box::new(ok.clone()) };
    assert!(nested.check().is_err());
    // A box side names its own axis: wrapping it to set another one is refused (Verify Vera, #633).
    let side = ZeroPick::Side { of: BoxOf::Stock, axis: SetupAxis::Y, side: BoxSide::Min };
    assert_eq!(side.check(), Ok(()));
    let wrapped = ZeroPick::Axes { axes: vec![SetupAxis::X], pick: Box::new(side) };
    assert!(wrapped.check().unwrap_err().contains("own axis"));
}

#[test]
fn axis_picks_box_sides_and_face_spots_are_written_and_read_by_name() {
    let picks = vec![
        ZeroPick::Axes {
            axes: vec![SetupAxis::X, SetupAxis::Y],
            pick: Box::new(ZeroPick::Part { body: "Part".into(), geometry: ZeroGeometry::OnFace { name: "Face12".into(), at: [1.0, 2.0, 3.0] } }),
        },
        ZeroPick::Side { of: BoxOf::Stock, axis: SetupAxis::Z, side: BoxSide::Min },
    ];
    let text = serde_json::to_string(&picks).unwrap();
    assert!(text.contains(r#"{"on":"side","of":"stock","axis":"z","side":"min"}"#), "{text}");
    assert!(text.contains(r#""axes":["x","y"]"#) && text.contains(r#""kind":"on_face""#), "{text}");
    assert_eq!(serde_json::from_str::<Vec<ZeroPick>>(&text).unwrap(), picks);
}

#[test]
fn a_pick_kind_from_a_newer_version_reads_as_unknown_and_a_point_may_set_z_alone() {
    // Verify Vera on #630: a design with a kind this build does not know still opens.
    let picks: Vec<ZeroPick> = serde_json::from_str(r#"[{"on":"some_later_kind","x":1},{"on":"side","of":"part","axis":"x","side":"mid"}]"#).unwrap();
    assert_eq!(picks[0], ZeroPick::Unknown);
    // A later geometry kind inside a pick this build knows reads too (Verify Vera on #633).
    let later: ZeroPick = serde_json::from_str(r#"{"on":"part","body":"Part","geometry":{"kind":"some_later_geometry","u":0.5}}"#).unwrap();
    assert_eq!(later, ZeroPick::Part { body: "Part".into(), geometry: ZeroGeometry::Unknown });
    assert_eq!(picks[1], ZeroPick::Side { of: BoxOf::Part, axis: SetupAxis::X, side: BoxSide::Mid });
    let rules = on_axes(ZeroRule::Point([4.0, 5.0, 6.0]), &[Z]).unwrap();
    assert_eq!(rules, vec![plane([4.0, 5.0, 6.0], Z)]);
}

#[test]
fn an_earlier_setups_zero_is_written_and_read_by_its_id() {
    // George, 2026-12-21: "being able to select same origin as previous setup".
    let picks = vec![
        ZeroPick::Axes { axes: vec![SetupAxis::X, SetupAxis::Y], pick: Box::new(ZeroPick::Setup { setup: "setup-1".into() }) },
        ZeroPick::Side { of: BoxOf::Stock, axis: SetupAxis::Z, side: BoxSide::Min },
    ];
    let text = serde_json::to_string(&picks).unwrap();
    assert!(text.contains(r#"{"on":"setup","setup":"setup-1"}"#), "{text}");
    assert_eq!(serde_json::from_str::<Vec<ZeroPick>>(&text).unwrap(), picks);
    assert!(picks.iter().all(|p| p.check().is_ok()));
    assert!(ZeroPick::Setup { setup: String::new() }.check().is_err());
    // The pick inside an axes pick is checked too (Verify Vera on #633).
    let inner = ZeroPick::Axes { axes: vec![SetupAxis::X], pick: Box::new(ZeroPick::Setup { setup: String::new() }) };
    assert!(inner.check().is_err());
}

#[test]
fn a_zero_followed_note_is_written_and_read_by_name() {
    let f = solidcraft_cam_model::SetupFinding::ZeroFollowed { from: "OP 50".into(), by: 0.254 };
    let text = serde_json::to_string(&f).unwrap();
    assert_eq!(text, r#"{"kind":"zero_followed","from":"OP 50","by":0.254}"#);
    assert_eq!(serde_json::from_str::<solidcraft_cam_model::SetupFinding>(&text).unwrap(), f);
}

#[test]
fn a_typed_distance_from_a_pick_is_written_checked_and_moves_its_axis() {
    let bed = ZeroPick::Datum { fixture: "v1".into(), datum: "vise:bed".into() };
    let away = |by: f64, pick: ZeroPick| ZeroPick::Away { axis: SetupAxis::Z, by, pick: Box::new(pick) };
    let text = serde_json::to_string(&away(25.4, bed.clone())).unwrap();
    assert_eq!(text, r#"{"on":"away","axis":"z","by":25.4,"pick":{"on":"datum","fixture":"v1","datum":"vise:bed"}}"#);
    assert_eq!(serde_json::from_str::<ZeroPick>(&text).unwrap(), away(25.4, bed.clone()));
    assert!(away(-25.4, bed.clone()).check().is_ok());
    let side = |axis| ZeroPick::Side { of: BoxOf::Stock, axis, side: BoxSide::Max };
    assert!(away(1.0, side(SetupAxis::Z)).check().is_ok());
    for bad in [
        away(f64::NAN, bed.clone()),
        away(MAX_ZERO_AWAY * 2.0, bed.clone()),
        away(1.0, side(SetupAxis::X)),
        away(1.0, away(1.0, bed.clone())),
        away(1.0, ZeroPick::Axes { axes: vec![SetupAxis::Z], pick: Box::new(bed.clone()) }),
        ZeroPick::Axes { axes: vec![SetupAxis::Z], pick: Box::new(away(1.0, bed)) },
    ] {
        assert!(bad.check().is_err(), "{bad:?}");
    }
    assert_eq!(moved_along(plane([1.0, 2.0, 3.0], Z), Z, -2.0).unwrap(), plane([1.0, 2.0, 1.0], Z));
    assert!(moved_along(plane([0.0; 3], Z), [0.0; 3], 1.0).is_err());
}
