//! Jaws turned end for end on a made-up vise: read off its faces and holes, and placed.
use solidcraft_cam_fixture::edit::{FlatFace, HoleAxis};
use solidcraft_cam_fixture::reversed::{JawBody, JawHole, across_from, looks_away, sides, turn_of, turned_away, words};
use solidcraft_cam_fixture::{Placement, jaw_points, place};
use solidcraft_cam_model::{
    DatumKind, FixtureConfig, FixtureDatum, FixtureDef, FixtureKind, FixturePart, FixtureUse, Frame, JawTurn, JawsTurned, ModelRef, PartRole,
    ReversedJaws, Seat, SetupFinding, Slide, Stock,
};

type P = [f64; 3];

fn near(a: P, b: P) -> bool {
    (0..3).all(|k| (a[k] - b[k]).abs() < 1e-9)
}

fn flat(corners: [P; 4], normal: P) -> FlatFace {
    FlatFace { point: corners[0], normal, corners: corners.to_vec() }
}

/// An upright wall across X from -50 to 50 at `y`, `z` up, facing along Y as `way` says.
fn wall(y: f64, z: (f64, f64), way: f64) -> FlatFace {
    flat([[-50.0, y, z.0], [50.0, y, z.0], [50.0, y, z.1], [-50.0, y, z.1]], [0.0, way, 0.0])
}

fn hole(x: f64, y: f64) -> JawHole {
    JawHole { axis: HoleAxis { origin: [x, y, 0.0], axis: [0.0, 0.0, 1.0] }, corners: vec![[x + 3.0, y, 50.0], [x + 3.0, y, 60.0]] }
}

/// A jaw 100 long: its grip face at `face`, faced along Y by `way`; the middle of its bolts 25
/// behind that; its back low at 45 behind, and from Z 66 up only 20 behind.
fn jaw(name: &str, face: f64, way: f64) -> JawBody {
    let y = |behind: f64| face - way * behind;
    let under = flat([[-50.0, y(0.0), 50.0], [50.0, y(0.0), 50.0], [50.0, y(45.0), 50.0], [-50.0, y(45.0), 50.0]], [0.0, 0.0, -1.0]);
    JawBody {
        name: name.into(),
        flats: vec![under, wall(y(0.0), (50.0, 90.0), way), wall(y(45.0), (50.0, 62.0), -way), wall(y(20.0), (66.0, 90.0), -way)],
        // Two bolts in line, two pins corner to corner.
        holes: vec![hole(-20.0, y(25.0)), hole(20.0, y(25.0)), hole(-20.0, y(15.0)), hole(20.0, y(35.0))],
    }
}

/// The nut the jaw is bolted to, lower than the jaw's top.
fn nut(face: f64, way: f64) -> JawBody {
    JawBody { name: "Nut".into(), flats: vec![wall(face + way * 5.0, (30.0, 52.0), way)], holes: vec![] }
}

fn vise(centering: bool) -> FixtureDef {
    let part = |name: &str, bodies: &[&str], role| FixturePart { name: name.into(), bodies: bodies.iter().map(|b| (*b).to_string()).collect(), role };
    FixtureDef {
        id: "vise".into(),
        name: "vise".into(),
        kind: FixtureKind::Vise,
        source: String::new(),
        model: ModelRef { path: "vise.step".into(), sha256: String::new() },
        parts: vec![
            part("Base", &["Base"], PartRole::Base),
            part("Fixed", &["Jaw 1", "Nut"], PartRole::FixedJaw),
            part("Moving", &["Jaw 2"], PartRole::MovingJaw),
        ],
        slide: Some(Slide { axis: [0.0, 1.0, 0.0], model_opening: 50.0, open_max: 80.0, centering }),
        jaw_sets: vec![],
        seat: Some(seat(centering)),
        mounts: vec![],
        stations: vec![],
        min_grip: None,
        dovetail: None,
        configs: vec![],
        proshop: None,
        datums: vec![],
        nickname: None,
    }
}

fn seat(centering: bool) -> Seat {
    let y = if centering { 25.0 } else { 0.0 };
    Seat { frame: Frame { origin: [0.0, y, 50.0], ..Frame::IDENTITY }, jaw_height: 40.0, jaw_width: Some(100.0) }
}

fn turns() -> JawsTurned {
    let fixed = turn_of(&[nut(0.0, 1.0), jaw("Jaw 1", 0.0, 1.0)], &seat(false), [0.0, 1.0, 0.0]).unwrap();
    let moving = turn_of(&[jaw("Jaw 2", 50.0, -1.0)], &seat(false), [0.0, -1.0, 0.0]).unwrap();
    JawsTurned { set: None, fixed: Some(fixed), moving: Some(moving) }
}

fn held(centering: bool, fixed: bool, moving: bool, wide: f64) -> (Vec<FixtureUse>, Placement) {
    let config: FixtureConfig = serde_json::from_value(serde_json::json!({})).unwrap();
    let config = FixtureConfig { reversed: Some(ReversedJaws { fixed, moving, turns: vec![turns()] }), ..config };
    let u = FixtureUse { id: String::new(), def: vise(centering), config, at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None };
    let uses = vec![u];
    let p = place(&uses, &Stock::Box { min: [0.0, 0.0, -30.0], max: [80.0, wide, 0.0], tenon: None }, None).unwrap();
    (uses, p)
}

/// Where the point `at` of body `name`'s model is, as placed.
fn put(p: &Placement, name: &str, at: P) -> P {
    let f = &p.bodies.iter().find(|b| b.body == name).unwrap().frame;
    let (x, z) = (f.x_axis, f.z_axis);
    let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
    std::array::from_fn(|k| f.origin[k] + x[k] * at[0] + y[k] * at[1] + z[k] * at[2])
}

#[test]
fn a_jaw_turns_about_the_middle_of_its_bolts_and_grips_with_its_raised_back() {
    let t = turns();
    // The line is 25 behind the grip face and the raised back 20 behind it, so 5 in front of the
    // line: turned, it stands 5 behind the line, 30 back from where the grip face was. The jaw
    // turns, not its nut. The stock sits where that wall starts, 66 up, 16 over the floor.
    assert_eq!(t.fixed, Some(JawTurn { bodies: vec!["Jaw 1".into()], about: [0.0, -25.0, 0.0], back: 30.0, rise: 16.0 }));
    assert_eq!(t.moving, Some(JawTurn { bodies: vec!["Jaw 2".into()], about: [0.0, 75.0, 0.0], back: 30.0, rise: 16.0 }));
}

#[test]
fn a_jaw_whose_holes_do_not_line_up_again_is_not_turned() {
    let mut one = jaw("Jaw 1", 0.0, 1.0);
    one.holes.pop();
    assert!(turn_of(&[one.clone()], &seat(false), [0.0, 1.0, 0.0]).is_err(), "three holes, one without a partner");
    one.holes.truncate(1);
    assert!(turn_of(&[one.clone()], &seat(false), [0.0, 1.0, 0.0]).is_err(), "one bolt");
    // A hole that does not come out underneath is no bolt's.
    let mut stop = jaw("Jaw 1", 0.0, 1.0);
    stop.holes.push(JawHole { corners: vec![[40.0, -5.0, 80.0], [40.0, -5.0, 90.0]], ..hole(40.0, -5.0) });
    assert!(turn_of(&[stop], &seat(false), [0.0, 1.0, 0.0]).is_ok());
}

#[test]
fn turned_jaws_open_wider_and_close_on_the_stock() {
    for centering in [false, true] {
        // 130 wide: more than the 80 the vise opens as made, and 140 with both jaws turned.
        let (uses, p) = held(centering, true, true, 130.0);
        assert!(p.findings.is_empty(), "{centering}: {:?}", p.findings);
        assert_eq!(p.fixtures[0].opening, Some(130.0));
        // The raised backs meet the stock's sides, the wall's foot at the stock's bottom.
        assert!(near(put(&p, "Jaw 1", [0.0, -20.0, 66.0]), [40.0, 0.0, -30.0]), "{centering}: {:?}", put(&p, "Jaw 1", [0.0, -20.0, 66.0]));
        assert!(near(put(&p, "Jaw 2", [0.0, 70.0, 66.0]), [40.0, 130.0, -30.0]), "{centering}: {:?}", put(&p, "Jaw 2", [0.0, 70.0, 66.0]));
        // Each bolt over its own nut's still: the nut slides with the jaw and does not turn.
        let (nut, bolt) = (put(&p, "Nut", [-20.0, -25.0, 50.0]), put(&p, "Jaw 1", [20.0, -25.0, 50.0]));
        assert!(near(nut, bolt), "{centering}: {nut:?} {bolt:?}");
        // The points to join by are on the jaws as they hold now: their top 24 over the bottom.
        let top = jaw_points(&uses, &p, "vise").into_iter().find(|(j, _)| j.end == 0 && !j.floor).unwrap().1;
        assert!(near(top, [40.0, if centering { 65.0 } else { 0.0 }, -6.0]), "{centering}: {top:?}");
    }
}

#[test]
fn one_jaw_turned_still_closes_on_both_sides() {
    for (centering, fixed) in [(false, true), (false, false), (true, true), (true, false)] {
        let (_, p) = held(centering, fixed, !fixed, 100.0);
        assert!(p.findings.is_empty(), "{centering} {fixed}: {:?}", p.findings);
        let (one, two) = if fixed { (-20.0, 50.0) } else { (0.0, 70.0) };
        let (a, b) = (put(&p, "Jaw 1", [0.0, one, 66.0]), put(&p, "Jaw 2", [0.0, two, 66.0]));
        assert!(near(a, [40.0, 0.0, -30.0]) && near(b, [40.0, 100.0, -30.0]), "{centering} {fixed}: {a:?} {b:?}");
    }
}

#[test]
fn what_turned_jaws_can_not_do_is_said() {
    let (_, p) = held(false, true, true, 150.0);
    assert_eq!(p.findings, vec![SetupFinding::OpeningOutOfRange { fixture: "vise".into(), needed: 150.0, max: 140.0 }]);
    let (_, p) = held(false, true, true, 40.0);
    assert_eq!(p.findings, vec![SetupFinding::OpeningTooSmall { fixture: "vise".into(), needed: 40.0, least: 60.0 }]);
    // Not read off the model: as drawn, and said.
    let (mut uses, _) = held(false, true, true, 60.0);
    uses[0].config.reversed = Some(ReversedJaws { fixed: true, moving: true, turns: vec![] });
    let p = place(&uses, &Stock::Box { min: [0.0, 0.0, -30.0], max: [80.0, 60.0, 0.0], tenon: None }, None).unwrap();
    assert_eq!(p.findings, vec![SetupFinding::JawsNotReversed { fixture: "vise".into() }]);
    assert!(near(put(&p, "Jaw 1", [0.0, 0.0, 50.0]), [40.0, 0.0, -30.0]));
}

#[test]
fn the_jaws_are_told_apart_by_the_side_they_stand_on() {
    let (mut uses, _) = held(false, true, true, 60.0);
    assert_eq!(sides(&uses[0].def, uses[0].config.turn), Some(["-Y", "+Y"]));
    assert_eq!(words(&uses[0], None).as_deref(), Some("both jaws reversed"));
    uses[0].config.turn = solidcraft_cam_model::QuarterTurn::R90;
    assert_eq!(sides(&uses[0].def, uses[0].config.turn), Some(["+X", "-X"]));
    let (one, _) = held(false, false, true, 60.0);
    assert_eq!(words(&one[0], None).as_deref(), Some("+Y jaw reversed"));
}

/// A zero named on a jaw's grip face is not where the stock is held once that jaw is turned (Verify
/// Vera, 2026-12-24); the bed, the middle and the top of a jaw are where they were.
#[test]
fn a_zero_on_a_turned_jaws_face_is_known() {
    let at = |origin: P, z: P, kind: DatumKind, fixed: bool, moving: bool| FixtureDatum {
        id: "d".into(),
        name: "d".into(),
        kind,
        frame: Frame { origin, x_axis: if z[0] == 0.0 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }, z_axis: z },
        on_fixed_jaw: fixed,
        moves_with_jaw: moving,
    };
    let (up, out, side) = ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]);
    let said = |centering: bool, (fixed, moving): (bool, bool), d: &FixtureDatum| turned_away(&held(centering, fixed, moving, 60.0).0[0], d);
    let (fixed_face, moving_face) = (at([0.0; 3], out, DatumKind::Plane, true, false), at([0.0, 50.0, 60.0], out, DatumKind::Plane, false, true));
    // As the library's older vises say it: with the vise, on the face of its still jaw.
    let plain_face = at([0.0, 0.0, 50.0], out, DatumKind::Plane, false, false);
    for (turned, on_fixed, on_moving) in [((false, false), None, None), ((true, false), Some("fixed"), None), ((false, true), None, Some("moving")), ((true, true), Some("fixed"), Some("moving"))] {
        for centering in [false, true] {
            assert_eq!(said(centering, turned, &fixed_face), on_fixed, "{turned:?}");
            assert_eq!(said(centering, turned, &moving_face), on_moving, "{turned:?}");
        }
        assert_eq!(said(false, turned, &plain_face), on_fixed, "{turned:?}");
    }
    let both = (true, true);
    assert_eq!(said(false, both, &at([0.0, 0.0, 50.0], out, DatumKind::Point, false, false)), Some("fixed"), "a point on it");
    assert_eq!(said(true, both, &at([0.0, 25.0, 50.0], out, DatumKind::Plane, false, false)), None, "the middle of a centering vise");
    for z in [up, side] {
        assert_eq!(said(false, both, &at([0.0, 0.0, 50.0], z, DatumKind::Plane, false, false)), None, "the bed, the middle along the jaws");
    }
    assert_eq!(said(false, both, &at([0.0, 0.0, 90.0], up, DatumKind::Plane, true, false)), None, "the top of the jaw");
    assert_eq!(said(false, both, &at([50.0, 0.0, 60.0], side, DatumKind::Plane, true, false)), Some("fixed"), "the end of the jaw");
}

#[test]
fn a_wall_of_a_turned_jaw_that_looks_away_from_the_other_jaw_is_known() {
    let use_of = |fixed: bool, moving: bool| held(false, fixed, moving, 60.0).0.remove(0);
    let across = |fixed: bool, moving: bool, body: &str| across_from(&use_of(fixed, moving), None, body).map(|b| b.iter().map(|b| (*b).to_string()).collect::<Vec<_>>());
    // Only a jaw that is turned has one across from it.
    assert_eq!(across(false, false, "Jaw 2"), None);
    assert_eq!(across(true, false, "Jaw 2"), None);
    assert!(across(false, true, "Jaw 2").is_some_and(|b| b.contains(&"Jaw 1".to_string())));
    assert!(across(true, true, "Jaw 1").is_some_and(|b| b.contains(&"Jaw 2".to_string())));
    let (here, there) = ([0.0, -10.0, 5.0], [8.0, 90.0, 0.0]);
    assert!(looks_away([0.0, -1.0, 0.0], here, there) && !looks_away([0.0, 1.0, 0.0], here, there));
    // The jaw's ends are neither.
    assert!(!looks_away([1.0, 0.0, 0.0], here, there) && !looks_away([-1.0, 0.0, 0.0], here, there));
}
