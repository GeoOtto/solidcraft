//! Placing workholding around fixed stock: hand-made fixtures, every frame worked out by hand.

use solidcraft_cam_fixture::joint::settle;
use solidcraft_cam_fixture::{PlaceError, Placement, hold_stock_in, jaw_points, joints, mount_place, offset_on_machine, place, place_runs};
use solidcraft_cam_model::{
    DovetailRule, FixtureConfig, FixtureDef, FixtureKind, FixturePart, FixtureUse, Frame, JawGrip, JawPoint, JawSet, JointMiss, ModelRef, Mount,
    Opening, Parallels, PartPoint, PartRole, PieceJoint, QuarterTurn, Seat, SetupFinding, Slide, Stock, StockAxis, StockJoint, Tenon, ZeroGeometry,
    ZeroPick,
};

const EPS: f64 = 1e-9;

fn f(origin: [f64; 3], x: [f64; 3], z: [f64; 3]) -> Frame {
    Frame { origin, x_axis: x, z_axis: z }
}

const X: [f64; 3] = [1.0, 0.0, 0.0];
const Y: [f64; 3] = [0.0, 1.0, 0.0];
const MX: [f64; 3] = [-1.0, 0.0, 0.0];
const Z: [f64; 3] = [0.0, 0.0, 1.0];

/// A vise made of boxes: its floor of the jaws 50 mm up, the fixed jaw face on y = 0, jaws 40 mm
/// high, the moving jaw opening along +Y, drawn at 50 mm, opening to 200 mm; a soft jaw set.
fn vise() -> FixtureDef {
    FixtureDef {
        proshop: None,
        id: "vise".into(),
        name: "Vise".into(),
        kind: FixtureKind::Vise,
        source: "hand-made test vise".into(),
        model: ModelRef { path: "vise.step".into(), sha256: "0".repeat(64) },
        parts: vec![
            FixturePart { name: "body".into(), bodies: vec!["Body".into()], role: PartRole::Base },
            FixturePart { name: "fixed".into(), bodies: vec!["Fixed".into()], role: PartRole::FixedJaw },
            FixturePart { name: "moving".into(), bodies: vec!["Moving".into()], role: PartRole::MovingJaw },
        ],
        slide: Some(Slide { axis: Y, model_opening: 50.0, open_max: 200.0, centering: false }),
        jaw_sets: vec![JawSet {
            name: "soft".into(),
            fixed_bodies: vec!["SoftFixed".into()],
            moving_bodies: vec!["SoftMoving".into()],
            seat: None,
            grips: Default::default(),
            model: None,
            frame: None,
            replaces: vec![],
            grip_inset: None,
            pair: None,
        }],
        seat: Some(Seat { frame: f([0.0, 0.0, 50.0], X, Z), jaw_height: 40.0, jaw_width: None }),
        mounts: vec![],
        stations: vec![],
        min_grip: Some(5.0),
        dovetail: None,
        configs: vec![],
        datums: vec![],
        nickname: None,
    }
}

/// A plate with four stations 100 mm apart along X, 25 mm up.
fn plate() -> FixtureDef {
    FixtureDef {
        proshop: None,
        id: "plate".into(),
        name: "Plate".into(),
        kind: FixtureKind::Plate,
        source: "hand-made test plate".into(),
        model: ModelRef { path: "plate.step".into(), sha256: "1".repeat(64) },
        parts: vec![FixturePart { name: "plate".into(), bodies: vec!["Plate".into()], role: PartRole::Base }],
        slide: None,
        jaw_sets: vec![],
        seat: None,
        mounts: vec![],
        stations: (0..4).map(|k| f([100.0 * f64::from(k), 0.0, 25.0], X, Z)).collect(),
        min_grip: None,
        dovetail: None,
        configs: vec![],
        datums: vec![],
        nickname: None,
    }
}

/// A dovetail fixture: floor 20 mm up, the fixed jaw meeting the tenon on y = 0, 4 mm jaws at 20°,
/// opening along +Y from 20 mm (drawn) to 40 mm; tenons 10 to 40 mm wide.
fn dovetail() -> FixtureDef {
    FixtureDef {
        proshop: None,
        id: "dovetail".into(),
        name: "Dovetail".into(),
        kind: FixtureKind::Dovetail,
        source: "hand-made test dovetail fixture".into(),
        model: ModelRef { path: "dovetail.step".into(), sha256: "2".repeat(64) },
        parts: vec![
            FixturePart { name: "body".into(), bodies: vec!["Body".into()], role: PartRole::FixedJaw },
            FixturePart { name: "jaw".into(), bodies: vec!["Jaw".into()], role: PartRole::MovingJaw },
        ],
        slide: Some(Slide { axis: Y, model_opening: 20.0, open_max: 40.0, centering: false }),
        jaw_sets: vec![],
        seat: Some(Seat { frame: f([0.0, 0.0, 20.0], X, Z), jaw_height: 4.0, jaw_width: None }),
        mounts: vec![],
        stations: vec![],
        min_grip: None,
        dovetail: Some(DovetailRule { angle: 20f64.to_radians(), height: 4.0, width_min: 10.0, width_max: 40.0 }),
        configs: vec![],
        datums: vec![],
        nickname: None,
    }
}

fn config(turn: QuarterTurn, grip: Option<f64>) -> FixtureConfig {
    FixtureConfig {
        name: String::new(),
        jaw_set: None,
        plain_jaws: false,
        gripper: false,
        opening: Opening::ToStock,
        grip,
        turn,
        on: None,
        parallels: None,
        cut: None,
        reversed: None,
    }
}

fn uses(def: FixtureDef, config: FixtureConfig) -> FixtureUse {
    FixtureUse {
        id: String::new(),
        def,
        config,
        at: None,
        offset: None,
        idle: false,
        group: None,
        joined: None,
        joint: None,
        piece: None,
        jaws: None,
    }
}

/// 80 x 60 x 30 stock, its top at Z 0, its corner at the WCS origin.
fn stock() -> Stock {
    Stock::Box { min: [0.0, 0.0, -30.0], max: [80.0, 60.0, 0.0], tenon: None }
}

fn near(a: [f64; 3], b: [f64; 3]) -> bool {
    (0..3).all(|k| (a[k] - b[k]).abs() <= EPS)
}

fn assert_frame(got: &Frame, origin: [f64; 3], x: [f64; 3]) {
    assert!(near(got.origin, origin) && near(got.x_axis, x) && near(got.z_axis, Z), "got {got:?}, want origin {origin:?} x {x:?}");
}

fn body<'a>(p: &'a Placement, name: &str) -> &'a Frame {
    &p.bodies.iter().find(|b| b.body == name).unwrap_or_else(|| panic!("no body {name}")).frame
}

#[test]
fn a_vise_closes_on_the_stock_from_below_and_beside_it() {
    let p = place(&[uses(vise(), config(QuarterTurn::R0, Some(20.0)))], &stock(), None).unwrap();
    // Seat origin: stock middle along X (40), its -Y side (0), its bottom less 40 - 20 of parallels (-50).
    // The model's seat is 50 mm above its origin: the vise frame is at (40, 0, -100).
    assert_frame(&p.fixtures[0].frame, [40.0, 0.0, -100.0], X);
    assert_eq!(p.fixtures[0].opening, Some(60.0));
    assert_eq!(p.fixtures[0].grip, Some(20.0));
    assert_frame(body(&p, "Body"), [40.0, 0.0, -100.0], X);
    assert_frame(body(&p, "Fixed"), [40.0, 0.0, -100.0], X);
    // The moving jaw slides 60 - 50 = 10 mm along +Y.
    assert_frame(body(&p, "Moving"), [40.0, 10.0, -100.0], X);
    assert!(p.findings.is_empty(), "{:?}", p.findings);
    // No jaw set fitted: its bodies are not placed.
    assert!(p.bodies.iter().all(|b| !b.body.starts_with("Soft")));
}

#[test]
fn a_vise_turned_90_grips_the_stock_across_its_other_side() {
    let p = place(&[uses(vise(), config(QuarterTurn::R90, Some(20.0)))], &stock(), None).unwrap();
    // Turned 90°: the slide is -X, so the fixed jaw meets the stock's +X side (x 80) and the
    // opening is the stock's 80 mm along X; the seat's middle is the stock's middle along Y (30).
    assert_frame(&p.fixtures[0].frame, [80.0, 30.0, -100.0], Y);
    assert_eq!(p.fixtures[0].opening, Some(80.0));
    // 30 mm more than drawn, along the model's +Y, which is now -X.
    assert_frame(body(&p, "Moving"), [50.0, 30.0, -100.0], Y);
}

#[test]
fn a_vise_on_station_3_of_a_plate_turned_270_places_the_plate_under_it() {
    let mut c = config(QuarterTurn::R90, Some(20.0));
    c.on = Some(Mount { fixture: "plate".into(), station: 3, turn: QuarterTurn::R270, at: None });
    let p = place(&[uses(plate(), config(QuarterTurn::R0, None)), uses(vise(), c)], &stock(), None).unwrap();
    // The vise's mount (its frame) is at (80, 30, -100), turned 90°. Station 3, at (200, 0, 25) on
    // the plate, turned 270° there, meets it: the plate is turned 180° and its origin is
    // (80, 30, -100) - Rz180 (200, 0, 25) = (280, 30, -125).
    assert_frame(&p.fixtures[0].frame, [280.0, 30.0, -125.0], MX);
    assert_frame(body(&p, "Plate"), [280.0, 30.0, -125.0], MX);
    assert_frame(&p.fixtures[1].frame, [80.0, 30.0, -100.0], Y);
}

#[test]
fn a_new_grip_opening_jaw_set_or_turn_moves_only_the_fixture() {
    let s = stock();
    let before = s.clone();
    let a = place(&[uses(vise(), config(QuarterTurn::R0, Some(20.0)))], &s, None).unwrap();
    let mut c = config(QuarterTurn::R0, Some(30.0));
    c.jaw_set = Some("soft".into());
    c.opening = Opening::Value { mm: 75.0 };
    let b = place(&[uses(vise(), c)], &s, None).unwrap();
    assert_eq!(s, before);
    // The fixed jaw still meets the stock's -Y side, the floor drops by nothing but the 10 mm grip.
    assert_frame(&b.fixtures[0].frame, [40.0, 0.0, -90.0], X);
    assert_frame(body(&b, "Moving"), [40.0, 25.0, -90.0], X);
    assert_frame(body(&b, "SoftMoving"), [40.0, 25.0, -90.0], X);
    assert_frame(body(&b, "SoftFixed"), [40.0, 0.0, -90.0], X);
    assert_ne!(a.fixtures[0].frame, b.fixtures[0].frame);
}

#[test]
fn stock_wider_than_the_vise_opens_is_a_warning_with_the_jaws_open_to_the_stock() {
    let wide = Stock::Box { min: [0.0, 0.0, -30.0], max: [80.0, 260.0, 0.0], tenon: None };
    let p = place(&[uses(vise(), config(QuarterTurn::R0, None))], &wide, None).unwrap();
    assert_eq!(p.findings, vec![SetupFinding::OpeningOutOfRange { fixture: "vise".into(), needed: 260.0, max: 200.0 }]);
    // Not limited: the moving jaw meets the stock's far side, 260 mm from the fixed jaw.
    assert_eq!(p.fixtures[0].opening, Some(260.0));
    assert_frame(body(&p, "Moving"), [40.0, 210.0, -80.0], X);
    // A typed opening past the most is not limited either.
    let mut c = config(QuarterTurn::R0, None);
    c.opening = Opening::Value { mm: 300.0 };
    let t = place(&[uses(vise(), c)], &wide, None).unwrap();
    assert_eq!(t.fixtures[0].opening, Some(300.0));
    // But a typed opening past the longest length anything may be is refused by name.
    let mut c = config(QuarterTurn::R0, None);
    c.opening = Opening::Value { mm: solidcraft_cam_fixture::MAX_LENGTH * 2.0 };
    let e = place(&[uses(vise(), c)], &wide, None).unwrap_err();
    assert!(e.0.contains("vise") && e.0.contains("opening"), "{e:?}");
}

#[test]
fn a_shallow_grip_is_a_warning() {
    let p = place(&[uses(vise(), config(QuarterTurn::R0, Some(3.0)))], &stock(), None).unwrap();
    assert_eq!(p.findings, vec![SetupFinding::GripTooShallow { fixture: "vise".into(), grip: 3.0, min: 5.0 }]);
}

fn dovetail_stock(width: f64, height: f64, angle_deg: f64, along: StockAxis) -> Stock {
    Stock::Box { min: [0.0, 0.0, -30.0], max: [80.0, 60.0, 0.0], tenon: Some(Tenon { width, height, angle: angle_deg.to_radians(), along }) }
}

#[test]
fn a_dovetail_fixture_grips_the_tenon_at_its_top() {
    let p = place(&[uses(dovetail(), config(QuarterTurn::R0, None))], &dovetail_stock(12.7, 4.0, 20.0, StockAxis::X), None).unwrap();
    assert!(p.findings.is_empty(), "{:?}", p.findings);
    // The tenon runs along X, centred across Y at 30: the fixed jaw meets it at y 30 - 6.35. The
    // floor is the stock's bottom (-30); the model's floor is 20 mm up.
    assert_frame(&p.fixtures[0].frame, [40.0, 23.65, -50.0], X);
    assert!((p.fixtures[0].opening.unwrap() - 12.7).abs() < EPS);
    assert_frame(body(&p, "Jaw"), [40.0, 23.65 - 7.3, -50.0], X);
}

/// The second part of an op stands on the tenon the first was held by.
#[test]
fn what_an_earlier_setup_left_on_its_tenon_is_held_like_the_blank() {
    let blank = dovetail_stock(12.7, 4.0, 20.0, StockAxis::X);
    let Stock::Box { min, max, tenon } = blank else { panic!("a box") };
    let held = [uses(dovetail(), config(QuarterTurn::R0, None))];
    let first = place(&held, &blank, None).unwrap();
    let next = |tenon| place(&held, &Stock::FromSetup { setup: "op50".into(), cuts: vec![], tenon }, Some((min, max)));
    let second = next(tenon).unwrap();
    assert_eq!((&second.fixtures, &second.findings), (&first.fixtures, &first.findings));
    // Without it the fixture has nothing to hold.
    assert!(next(None).map_or(true, |p| p.fixtures != first.fixtures));
}

#[test]
fn dovetail_stock_sits_on_its_step_whatever_grip_was_typed() {
    // George (2026-12-09): with dovetail stock, the step is what it sits on. A grip or parallels
    // typed (they are for plain jaws) don't move it, and the grip is the tenon.
    let p = place(&[uses(dovetail(), config(QuarterTurn::R0, Some(1.5)))], &dovetail_stock(12.7, 4.0, 20.0, StockAxis::X), None).unwrap();
    assert_frame(&p.fixtures[0].frame, [40.0, 23.65, -50.0], X);
    assert_eq!(p.fixtures[0].grip, Some(4.0));
    let mut on_parallels = config(QuarterTurn::R0, None);
    on_parallels.parallels = Some(Parallels { height: 2.0, fixed_thickness: 3.0, moving_thickness: 3.0, length: None });
    let p = place(&[uses(dovetail(), on_parallels)], &dovetail_stock(12.7, 4.0, 20.0, StockAxis::X), None).unwrap();
    assert_frame(&p.fixtures[0].frame, [40.0, 23.65, -50.0], X);
    assert!(p.parallels.is_empty());
    // Said, as a plain line: the parallels typed were left out.
    assert!(p.findings.contains(&SetupFinding::ParallelsLeftOut { fixture: "dovetail".into() }), "{:?}", p.findings);
    assert!(!SetupFinding::ParallelsLeftOut { fixture: "dovetail".into() }.is_red());
    // Parallels taller than the jaws, or a grip typed beside them, never stop the placement: the
    // stock is on its step and the plain line says the parallels were left out.
    let mut tall = config(QuarterTurn::R0, Some(1.0));
    tall.parallels = Some(Parallels { height: 10.0, fixed_thickness: 3.0, moving_thickness: 3.0, length: None });
    let p = place(&[uses(dovetail(), tall)], &dovetail_stock(12.7, 4.0, 20.0, StockAxis::X), None).unwrap();
    assert_frame(&p.fixtures[0].frame, [40.0, 23.65, -50.0], X);
    assert!(p.findings.contains(&SetupFinding::ParallelsLeftOut { fixture: "dovetail".into() }), "{:?}", p.findings);
    // A tenon shorter than the jaws still has its step on the jaws' top (named as not matching):
    // the stock 1 mm lower than a 4 mm tenon's.
    let p = place(&[uses(dovetail(), config(QuarterTurn::R0, None))], &dovetail_stock(12.7, 3.0, 20.0, StockAxis::X), None).unwrap();
    assert!(p.findings.iter().any(|f| matches!(f, SetupFinding::TenonDoesNotFit { .. })), "{:?}", p.findings);
    assert_frame(&p.fixtures[0].frame, [40.0, 23.65, -51.0], X);
    // A tenon taller than the jaws (6 in 4 mm jaws) stands on their floor, never inside the
    // fixture: the stock's bottom (-30) on the floor, the step 2 mm above the jaws, said.
    let p = place(&[uses(dovetail(), config(QuarterTurn::R0, None))], &dovetail_stock(12.7, 6.0, 20.0, StockAxis::X), None).unwrap();
    assert_frame(&p.fixtures[0].frame, [40.0, 23.65, -50.0], X);
    assert_eq!(p.fixtures[0].grip, Some(4.0));
    assert!(
        p.findings.iter().any(|f| matches!(f, SetupFinding::TenonDoesNotFit { reason, .. } if reason.contains("0.0787\" above"))),
        "{:?}",
        p.findings
    );
}

#[test]
fn dovetail_stock_in_plain_jaws_is_held_by_its_tenon_on_its_step() {
    // The vise's dovetail jaws are not in the library: the plain jaws close on the tenon's far
    // face (its widest) and the step sits on their top, never the whole blank deep in the jaws.
    let mut v = vise();
    v.min_grip = None;
    let t = Tenon { width: 12.7, height: 4.0, angle: 20f64.to_radians(), along: StockAxis::X };
    let p = place(&[uses(v, config(QuarterTurn::R0, Some(25.0)))], &dovetail_stock(12.7, 4.0, 20.0, StockAxis::X), None).unwrap();
    assert!((p.fixtures[0].opening.unwrap() - t.far_width()).abs() < EPS, "{:?}", p.fixtures[0].opening);
    assert_eq!(p.fixtures[0].grip, Some(4.0));
    // The step (-30 + 4) on the jaws' top (40 above their floor, which is 50 up the model).
    let z = p.fixtures[0].frame.origin[2];
    assert!((z - (-30.0 + 4.0 - 40.0 - 50.0)).abs() < EPS, "{z}");
}

#[test]
fn a_tenon_that_does_not_match_the_fixture_is_named() {
    let reasons = |s: Stock, turn| -> Vec<String> {
        place(&[uses(dovetail(), config(turn, None))], &s, None)
            .unwrap()
            .findings
            .into_iter()
            .filter_map(|f| match f {
                SetupFinding::TenonDoesNotFit { reason, .. } => Some(reason),
                _ => None,
            })
            .collect()
    };
    assert!(reasons(dovetail_stock(12.7, 4.0, 20.0, StockAxis::Y), QuarterTurn::R0)[0].contains("across the jaws"));
    // The same tenon fits once the fixture is turned to run along it.
    assert!(reasons(dovetail_stock(12.7, 4.0, 20.0, StockAxis::Y), QuarterTurn::R90).is_empty());
    assert!(reasons(dovetail_stock(45.0, 4.0, 20.0, StockAxis::X), QuarterTurn::R0)[0].contains("wide"));
    assert!(reasons(dovetail_stock(12.7, 5.0, 20.0, StockAxis::X), QuarterTurn::R0)[0].contains("high"));
    assert!(reasons(dovetail_stock(12.7, 4.0, 30.0, StockAxis::X), QuarterTurn::R0)[0].contains("flanks"));
    assert!(reasons(stock(), QuarterTurn::R0)[0].contains("no dovetail tenon"));
}

#[test]
fn round_stock_is_gripped_across_its_diameter() {
    let round = Stock::Cylinder { center: [10.0, 20.0, 0.0], radius: 25.0, z_min: -40.0, z_max: 0.0 };
    let p = place(&[uses(vise(), config(QuarterTurn::R0, None))], &round, None).unwrap();
    assert_eq!(p.fixtures[0].opening, Some(50.0));
    assert_frame(&p.fixtures[0].frame, [10.0, -5.0, -90.0], X);
}

#[test]
fn a_tube_is_gripped_across_its_outer_diameter() {
    let tube = Stock::Tube { center: [10.0, 20.0, 0.0], outer_radius: 25.0, inner_radius: 15.0, z_min: -40.0, z_max: 0.0 };
    let p = place(&[uses(vise(), config(QuarterTurn::R0, None))], &tube, None).unwrap();
    assert_eq!(p.fixtures[0].opening, Some(50.0));
    assert_frame(&p.fixtures[0].frame, [10.0, -5.0, -90.0], X);
}

#[test]
fn a_body_stock_needs_its_box() {
    let body_stock = Stock::Body { body: "Casting".into(), also: Vec::new(), tenon: None };
    assert!(place(&[uses(vise(), config(QuarterTurn::R0, None))], &body_stock, None).is_err());
    let p = place(&[uses(vise(), config(QuarterTurn::R0, None))], &body_stock, Some(([0.0, 0.0, -30.0], [80.0, 60.0, 0.0]))).unwrap();
    assert_frame(&p.fixtures[0].frame, [40.0, 0.0, -80.0], X);
}

#[test]
fn a_plate_picked_first_is_under_the_stock_until_a_vise_is_on_it() {
    // Its first joint point (0, 0, 25 up on the plate) meets the middle of the stock's bottom.
    let p = place(&[uses(plate(), config(QuarterTurn::R0, None))], &stock(), None).unwrap();
    let (min, max) = solidcraft_cam_fixture::stock_bounds(&stock(), None).unwrap();
    let joint = joints(&[uses(plate(), config(QuarterTurn::R0, None))], &p)[0].frame.origin;
    let want = [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0, min[2]];
    assert!((0..3).all(|k| (joint[k] - want[k]).abs() < 1e-9), "{joint:?}, not {want:?}");
    assert!(p.fixtures[0].grip.is_none(), "it holds nothing");
    assert_eq!(p.findings, [SetupFinding::PlaceGuessed { fixture: "plate".into() }]);
}

/// A riser with only a clamp or a plate on it, and no vise yet, is still drawn, with what stands on
/// it where its joint point is (it was refused, and the whole setup went undrawn).
#[test]
fn what_a_plate_carries_before_a_vise_is_drawn_with_it() {
    let (min, max) = solidcraft_cam_fixture::stock_bounds(&stock(), None).unwrap();
    let under = [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0, min[2]];
    let near = |a: [f64; 3], b: [f64; 3]| assert!((0..3).all(|k| (a[k] - b[k]).abs() < 1e-9), "{a:?}, not {b:?}");
    let on = |fixture: &str, station: u32| {
        let mut c = config(QuarterTurn::R0, None);
        c.on = Some(Mount { fixture: fixture.into(), station, turn: QuarterTurn::R0, at: None });
        c
    };
    let clamp = |fixture: &str| {
        let mut def = plate();
        (def.id, def.stations) = ("clamp".into(), Vec::new());
        uses(def, on(fixture, 2))
    };
    let riser = || uses(plate(), config(QuarterTurn::R0, None));
    let guessed = [SetupFinding::PlaceGuessed { fixture: "plate".into() }];

    let set = [riser(), clamp("plate")];
    let p = place(&set, &stock(), None).unwrap();
    let at = joints(&set, &p);
    near(at[0].frame.origin, under);
    near(p.fixtures[1].frame.origin, at[1].frame.origin);
    assert_eq!(p.findings, guessed);

    // A plate on the riser: the stock sits on the plate, not inside it, and the clamp follows.
    let second = FixtureUse { id: "plate-2".into(), ..uses(plate(), on("plate", 1)) };
    let set = [riser(), second, clamp("plate-2")];
    let p = place(&set, &stock(), None).unwrap();
    let at = joints(&set, &p);
    let first_on = |id: &str| at.iter().find(|j| j.on == id).unwrap().frame.origin;
    near(first_on("plate-2"), under);
    near(p.fixtures[1].frame.origin, first_on("plate"));
    assert_eq!(p.findings, guessed);
}

#[test]
fn two_plates_picked_first_stand_side_by_side() {
    let second = || FixtureUse { id: "plate-2".into(), ..uses(plate(), config(QuarterTurn::R0, None)) };
    let set = [uses(plate(), config(QuarterTurn::R0, None)), second()];
    let p = place(&set, &stock(), None).unwrap();
    // The first's last joint point is 300 along, the second's first 5 in + 5 in past that.
    let at = |k: usize| p.fixtures[k].frame.origin;
    assert!((at(1)[0] - at(0)[0] - 554.0).abs() < 1e-9 && at(1)[1] == at(0)[1] && at(1)[2] == at(0)[2], "{:?} {:?}", at(0), at(1));
    assert_eq!(p.findings.len(), 2);

    // A vise on the first holds the stock: that plate's place is real, the second still beside it.
    let mut on = config(QuarterTurn::R0, None);
    on.on = Some(Mount { fixture: "plate".into(), station: 1, turn: QuarterTurn::R0, at: None });
    let p = place(&[uses(plate(), config(QuarterTurn::R0, None)), second(), uses(vise(), on)], &stock(), None).unwrap();
    assert!((p.fixtures[1].frame.origin[0] - p.fixtures[0].frame.origin[0] - 554.0).abs() < 1e-9);
    assert_eq!(p.findings, [SetupFinding::PlaceGuessed { fixture: "plate-2".into() }]);

    // One added after it on a place of its own leaves the first where it was.
    let mut placed = second();
    placed.at = Some(f([600.0, 0.0, -25.0], X, Z));
    let p2 = place(&[uses(plate(), config(QuarterTurn::R0, None)), placed], &stock(), None).unwrap();
    assert_eq!(p2.fixtures[0].frame.origin, at(0));

    // A typed place is no guess.
    let mut typed = uses(plate(), config(QuarterTurn::R0, None));
    typed.at = Some(f([5.0, 6.0, -200.0], X, Z));
    assert!(place(&[typed], &stock(), None).unwrap().findings.is_empty());
}

#[test]
fn a_plate_with_nothing_on_it_stands_where_its_place_says() {
    let mut u = uses(plate(), config(QuarterTurn::R0, None));
    u.at = Some(f([5.0, 6.0, -200.0], Y, Z));
    let p = place(&[u], &stock(), None).unwrap();
    assert_frame(&p.fixtures[0].frame, [5.0, 6.0, -200.0], Y);
}

#[test]
fn wrong_references_are_refused_by_name() {
    let refused = |w: Vec<FixtureUse>| -> String { place(&w, &stock(), None).map(|_| ()).unwrap_err().0 };
    let mut c = config(QuarterTurn::R0, None);
    c.jaw_set = Some("hard".into());
    assert!(refused(vec![uses(vise(), c)]).contains("no jaw set `hard`"));
    let mut c = config(QuarterTurn::R0, None);
    c.on = Some(Mount { fixture: "plate".into(), station: 5, turn: QuarterTurn::R0, at: None });
    assert!(refused(vec![uses(plate(), config(QuarterTurn::R0, None)), uses(vise(), c)]).contains("the joint point `vise` stands on is not on"));
    let mut c = config(QuarterTurn::R0, None);
    c.on = Some(Mount { fixture: "vise".into(), station: 1, turn: QuarterTurn::R0, at: None });
    assert!(refused(vec![uses(vise(), c)]).contains("itself"));
    // One that says it holds nothing has no place without one.
    let mut idle = uses(plate(), config(QuarterTurn::R0, None));
    idle.idle = true;
    assert!(refused(vec![idle]).contains("no place on the table"));
    assert!(refused(vec![uses(vise(), config(QuarterTurn::R0, None)), uses(vise(), config(QuarterTurn::R0, None))]).contains("twice"));
    // Two vises on one plate that would put it in two places.
    let mut a = uses(vise(), config(QuarterTurn::R0, None));
    a.config.on = Some(Mount { fixture: "plate".into(), station: 1, turn: QuarterTurn::R0, at: None });
    let mut b = uses(vise(), config(QuarterTurn::R0, None));
    b.def.id = "vise2".into();
    b.config.on = Some(Mount { fixture: "plate".into(), station: 2, turn: QuarterTurn::R0, at: None });
    assert!(refused(vec![uses(plate(), config(QuarterTurn::R0, None)), a, b]).contains("two different ways"));
    let mut skew = vise();
    skew.seat = Some(Seat { frame: f([0.0, 0.0, 50.0], [1.0, 0.0, 0.1], Z), jaw_height: 40.0, jaw_width: None });
    let e: PlaceError = place(&[uses(skew, config(QuarterTurn::R0, None))], &stock(), None).unwrap_err();
    assert!(e.0.contains("unit"), "{e}");
}

#[test]
fn hostile_values_never_panic() {
    let bad = [f64::NAN, f64::INFINITY, -f64::INFINITY, -1.0, 0.0, 1e308, -1e308, f64::MIN_POSITIVE];
    for &v in &bad {
        let mut d = vise();
        d.seat = Some(Seat { frame: f([v, 0.0, v], [v, 0.0, 0.0], Z), jaw_height: v, jaw_width: None });
        d.slide = Some(Slide { axis: [0.0, v, 0.0], model_opening: v, open_max: v, centering: false });
        d.min_grip = Some(v);
        let mut c = config(QuarterTurn::R90, Some(v));
        c.opening = Opening::Value { mm: v };
        let s = Stock::Box { min: [v, 0.0, v], max: [80.0, v, 0.0], tenon: Some(Tenon { width: v, height: v, angle: v, along: StockAxis::X }) };
        let mut t = dovetail();
        t.dovetail = Some(DovetailRule { angle: v, height: v, width_min: v, width_max: v });
        let _ = place(&[uses(d, c.clone())], &s, None);
        let _ = place(&[uses(t, c)], &s, Some(([v; 3], [v; 3])));
        let _ = place(&[uses(vise(), config(QuarterTurn::R0, None))], &Stock::Cylinder { center: [v; 3], radius: v, z_min: v, z_max: -v }, None);
    }
}

fn with_parallels(turn: QuarterTurn, height: f64, fixed: f64, moving: f64) -> FixtureConfig {
    FixtureConfig { parallels: Some(Parallels { height, fixed_thickness: fixed, moving_thickness: moving, length: None }), ..config(turn, None) }
}

#[test]
fn parallels_set_the_grip_and_stand_against_each_jaw() {
    let p = place(&[uses(vise(), with_parallels(QuarterTurn::R0, 20.0, 3.0, 5.0))], &stock(), None).unwrap();
    // 20 mm parallels in 40 mm jaws: a 20 mm grip, so the vise sits as in the first test.
    assert_eq!(p.fixtures[0].grip, Some(20.0));
    assert_frame(&p.fixtures[0].frame, [40.0, 0.0, -100.0], X);
    // On the jaw floor (z -50) up to the stock's bottom (-30), the stock's 80 mm along the jaws;
    // the fixed one 3 mm from y 0, the moving one 5 mm back from the moving jaw at y 60.
    assert_eq!(p.parallels.len(), 2);
    assert!(p.parallels.iter().all(|b| b.fixture == "vise"));
    assert!(near(p.parallels[0].min, [0.0, 0.0, -50.0]) && near(p.parallels[0].max, [80.0, 3.0, -30.0]), "{:?}", p.parallels);
    assert!(near(p.parallels[1].min, [0.0, 55.0, -50.0]) && near(p.parallels[1].max, [80.0, 60.0, -30.0]), "{:?}", p.parallels);
}

#[test]
fn parallels_turn_with_the_vise() {
    let p = place(&[uses(vise(), with_parallels(QuarterTurn::R90, 20.0, 3.0, 5.0))], &stock(), None).unwrap();
    // Turned 90°: the fixed jaw meets the stock's +X side, the moving jaw its -X side; the
    // parallels run along Y, the stock's 60 mm.
    assert!(near(p.parallels[0].min, [77.0, 0.0, -50.0]) && near(p.parallels[0].max, [80.0, 60.0, -30.0]), "{:?}", p.parallels);
    assert!(near(p.parallels[1].min, [0.0, 0.0, -50.0]) && near(p.parallels[1].max, [5.0, 60.0, -30.0]), "{:?}", p.parallels);
}

#[test]
fn parallels_that_cannot_be_are_refused() {
    let mut both = with_parallels(QuarterTurn::R0, 20.0, 3.0, 5.0);
    both.grip = Some(20.0);
    for c in [
        with_parallels(QuarterTurn::R0, 0.0, 3.0, 5.0),
        with_parallels(QuarterTurn::R0, 20.0, -3.0, 5.0),
        with_parallels(QuarterTurn::R0, 20.0, 3.0, f64::NAN),
        with_parallels(QuarterTurn::R0, 20.0, 31.0, 30.0),
        both,
    ] {
        assert!(place(&[uses(vise(), c.clone())], &stock(), None).is_err(), "{c:?}");
    }
    // A saved configuration is checked the same way.
    let mut v = vise();
    v.configs = vec![FixtureConfig { name: "both".into(), grip: Some(10.0), ..with_parallels(QuarterTurn::R0, 20.0, 3.0, 5.0) }];
    assert!(solidcraft_cam_fixture::check_fixture(&v).is_err());
    v.configs[0].grip = None;
    assert!(solidcraft_cam_fixture::check_fixture(&v).is_ok());
}

/// George, 2026-12-23: a grip deeper than the jaws draws the vise at the deepest it can hold, and
/// says so; parallels as high as the jaws or higher lift the stock off them, and say so.
#[test]
fn a_grip_or_parallels_the_jaws_have_no_room_for_are_placed_and_said() {
    let full = place(&[uses(vise(), config(QuarterTurn::R0, None))], &stock(), None).unwrap();
    let deep = place(&[uses(vise(), config(QuarterTurn::R0, Some(41.5)))], &stock(), None).unwrap();
    assert_eq!((&deep.bodies, deep.fixtures[0].grip), (&full.bodies, Some(40.0)));
    assert_eq!(deep.findings, vec![SetupFinding::GripTooDeep { fixture: "vise".into(), grip: 41.5, max: 40.0 }]);
    let at_most = place(&[uses(vise(), config(QuarterTurn::R0, Some(40.0)))], &stock(), None).unwrap();
    assert!(at_most.findings.is_empty(), "{:?}", at_most.findings);
    // One rounded up to the shop's tenth is as deep as they go, not deeper.
    let rounded = place(&[uses(vise(), config(QuarterTurn::R0, Some(40.001)))], &stock(), None).unwrap();
    assert_eq!((&rounded.bodies, rounded.findings), (&full.bodies, vec![]));
    for (high, by) in [(40.0, 0.0), (45.0, 5.0)] {
        let p = place(&[uses(vise(), with_parallels(QuarterTurn::R0, high, 3.0, 5.0))], &stock(), None).unwrap();
        assert_eq!(p.findings, vec![SetupFinding::ParallelsAboveJaws { fixture: "vise".into(), by }]);
        assert!((p.parallels[0].max[2] - solidcraft_cam_fixture::stock_bounds(&stock(), None).unwrap().0[2]).abs() < EPS, "under the stock");
    }
}

#[test]
fn parallels_run_the_jaws_width_past_a_short_stock() {
    // A 30 mm long stock in a vise with 150 mm jaws: the parallels run the jaws, centred on them
    // (the stock's middle, x 15), from x -60 to 90.
    let short = Stock::Box { min: [0.0, 0.0, -30.0], max: [30.0, 60.0, 0.0], tenon: None };
    let mut v = vise();
    if let Some(seat) = v.seat.as_mut() {
        seat.jaw_width = Some(150.0);
    }
    let p = place(&[uses(v.clone(), with_parallels(QuarterTurn::R0, 20.0, 3.0, 5.0))], &short, None).unwrap();
    assert!(near(p.parallels[0].min, [-60.0, 0.0, -50.0]) && near(p.parallels[0].max, [90.0, 3.0, -30.0]), "{:?}", p.parallels);
    assert!(near(p.parallels[1].min, [-60.0, 55.0, -50.0]) && near(p.parallels[1].max, [90.0, 60.0, -30.0]), "{:?}", p.parallels);
    // A length given wins: 6 in parallels.
    let mut c = with_parallels(QuarterTurn::R0, 20.0, 3.0, 5.0);
    if let Some(par) = c.parallels.as_mut() {
        par.length = Some(152.4);
    }
    let p = place(&[uses(v.clone(), c)], &short, None).unwrap();
    assert!(near(p.parallels[0].min, [15.0 - 76.2, 0.0, -50.0]) && near(p.parallels[0].max, [15.0 + 76.2, 3.0, -30.0]), "{:?}", p.parallels);
    // Turned 90°, they run along Y, centred on the stock's middle there (y 30).
    let p = place(&[uses(v.clone(), with_parallels(QuarterTurn::R90, 20.0, 3.0, 5.0))], &short, None).unwrap();
    assert!(near(p.parallels[0].min, [27.0, -45.0, -50.0]) && near(p.parallels[0].max, [30.0, 105.0, -30.0]), "{:?}", p.parallels);
    // A jaw width or length that is not a length is refused.
    let mut bad = v.clone();
    if let Some(seat) = bad.seat.as_mut() {
        seat.jaw_width = Some(-1.0);
    }
    assert!(solidcraft_cam_fixture::check_fixture(&bad).is_err());
    let mut c = with_parallels(QuarterTurn::R0, 20.0, 3.0, 5.0);
    if let Some(par) = c.parallels.as_mut() {
        par.length = Some(f64::NAN);
    }
    assert!(place(&[uses(v, c)], &short, None).is_err());
}

fn used_as(id: &str, def: FixtureDef, config: FixtureConfig, at: Option<Frame>) -> FixtureUse {
    FixtureUse { id: id.into(), def, config, at, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None }
}

#[test]
fn three_of_one_vise_stand_in_a_setup_each_by_its_own_id() {
    // The job sits in the first; the second and third stand idle on the table 200 and 400 mm
    // along X, the third with its jaws set to 120 mm.
    let idle = |x: f64| Some(f([x, 0.0, -100.0], X, Z));
    let wide = FixtureConfig { opening: Opening::Value { mm: 120.0 }, ..config(QuarterTurn::R0, None) };
    let three = [
        used_as("vise", vise(), config(QuarterTurn::R0, Some(20.0)), None),
        used_as("vise-2", vise(), config(QuarterTurn::R0, None), idle(240.0)),
        used_as("vise-3", vise(), wide, idle(440.0)),
    ];
    let p = place(&three, &stock(), None).unwrap();
    assert_eq!(p.fixtures.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["vise", "vise-2", "vise-3"]);
    // The first is where one vise alone would be.
    let alone = place(&three[..1], &stock(), None).unwrap();
    assert_eq!(p.fixtures[0], alone.fixtures[0]);
    // The idle ones stand where their place says, hold nothing, and are drawn as the model is
    // (50 mm open) unless an opening is given.
    assert_frame(&p.fixtures[1].frame, [240.0, 0.0, -100.0], X);
    assert_eq!((p.fixtures[1].opening, p.fixtures[1].grip), (Some(50.0), None));
    assert_frame(&p.fixtures[2].frame, [440.0, 0.0, -100.0], X);
    assert_eq!((p.fixtures[2].opening, p.fixtures[2].grip), (Some(120.0), None));
    let of =
        |id: &str, name: &str| p.bodies.iter().find(|b| b.fixture == id && b.body == name).map(|b| b.frame).unwrap_or_else(|| panic!("{id} {name}"));
    assert_frame(&of("vise-2", "Moving"), [240.0, 0.0, -100.0], X);
    assert_frame(&of("vise-3", "Fixed"), [440.0, 0.0, -100.0], X);
    assert_frame(&of("vise-3", "Moving"), [440.0, 70.0, -100.0], X);
    assert_eq!(p.bodies.iter().filter(|b| b.body == "Body").count(), 3, "every vise's bodies are placed, to draw and to check");
    assert!(p.findings.is_empty(), "{:?}", p.findings);

    // The second without a place of its own would hold the same stock: it is named, not stacked
    // in silence, and a finding of its own names it too.
    let mut stacked = three.clone();
    stacked[1].at = None;
    stacked[1].config.grip = Some(1.0);
    let p = place(&stacked, &stock(), None).unwrap();
    assert!(p.findings.contains(&SetupFinding::StockHeldTwice { fixture: "vise-2".into(), first: "vise".into() }), "{:?}", p.findings);
    assert!(p.findings.contains(&SetupFinding::GripTooShallow { fixture: "vise-2".into(), grip: 1.0, min: 5.0 }), "{:?}", p.findings);
    assert!(!p.findings.iter().any(|x| matches!(x, SetupFinding::GripTooShallow { fixture, .. } if fixture != "vise-2")));

    // Two uses with one id are refused; a use with no id is known by its fixture's.
    let mut doubled = three.clone();
    doubled[2].id = "vise-2".into();
    assert!(place(&doubled, &stock(), None).unwrap_err().0.contains("`vise-2` is in the workholding twice"));
    let mut old = three.clone();
    old[1].id = String::new();
    assert!(place(&old, &stock(), None).unwrap_err().0.contains("`vise` is in the workholding twice"));
}

#[test]
fn what_a_fixture_stands_on_is_named_by_its_use() {
    // Two of one plate: the vise stands on the second, which follows it; the first stands where
    // its place says.
    let on_second = FixtureConfig {
        on: Some(Mount { fixture: "plate-2".into(), station: 1, turn: QuarterTurn::R0, at: None }),
        ..config(QuarterTurn::R0, Some(20.0))
    };
    let set = [
        used_as("plate", plate(), config(QuarterTurn::R0, None), Some(f([500.0, 0.0, -200.0], X, Z))),
        used_as("plate-2", plate(), config(QuarterTurn::R0, None), None),
        used_as("vise", vise(), on_second.clone(), None),
    ];
    let p = place(&set, &stock(), None).unwrap();
    let one =
        place(&[used_as("plate-2", plate(), config(QuarterTurn::R0, None), None), used_as("vise", vise(), on_second, None)], &stock(), None).unwrap();
    assert_eq!(p.fixtures[1].frame, one.fixtures[0].frame, "the second plate is under the vise");
    assert_frame(&p.fixtures[0].frame, [500.0, 0.0, -200.0], X);
    // An idle vise on a plate carries the plate with it.
    let idle = [
        used_as("plate", plate(), config(QuarterTurn::R0, None), None),
        used_as(
            "vise",
            vise(),
            FixtureConfig {
                on: Some(Mount { fixture: "plate".into(), station: 1, turn: QuarterTurn::R0, at: None }),
                ..config(QuarterTurn::R0, None)
            },
            Some(f([300.0, 0.0, -100.0], X, Z)),
        ),
    ];
    let p = place(&idle, &stock(), None).unwrap();
    assert_frame(&p.fixtures[1].frame, [300.0, 0.0, -100.0], X);
    assert!(p.fixtures[0].frame.origin[0] > 100.0, "the plate went with the idle vise: {:?}", p.fixtures[0].frame);
}

#[test]
fn another_use_of_a_fixture_gets_the_next_id_never_one_given_before() {
    let next_use_id = FixtureUse::next_id;
    assert_eq!(next_use_id("kurt", &[]), "kurt");
    assert_eq!(next_use_id("kurt", &["plate", "kurt-dx"]), "kurt");
    assert_eq!(next_use_id("kurt", &["kurt"]), "kurt-2");
    // The second was taken out: the next is still the fourth.
    assert_eq!(next_use_id("kurt", &["kurt", "kurt-3"]), "kurt-4");
    assert_eq!(next_use_id("kurt", &["kurt-2"]), "kurt-3");
    assert_eq!(next_use_id("kurt", &["kurt-x", "kurt-1", "kurt-02x"]), "kurt");
}

/// The test vise made to center itself: its seat on the middle line between the jaws.
fn centering_vise() -> FixtureDef {
    let mut v = vise();
    v.slide = Some(Slide { axis: Y, model_opening: 50.0, open_max: 200.0, centering: true });
    v
}

#[test]
fn a_centering_vise_moves_both_jaws_half_each_and_centers_the_stock() {
    // To the stock's 60 mm: the seat is on the stock's middle line (y 30), 10 mm wider than drawn,
    // so each jaw moves 5 mm out; the fixed jaw against the slide.
    let p = place(&[uses(centering_vise(), config(QuarterTurn::R0, Some(20.0)))], &stock(), None).unwrap();
    assert_frame(&p.fixtures[0].frame, [40.0, 30.0, -100.0], X);
    assert_eq!(p.fixtures[0].opening, Some(60.0));
    assert_frame(body(&p, "Body"), [40.0, 30.0, -100.0], X);
    assert_frame(body(&p, "Fixed"), [40.0, 25.0, -100.0], X);
    assert_frame(body(&p, "Moving"), [40.0, 35.0, -100.0], X);
    assert!(p.findings.is_empty(), "{:?}", p.findings);
    // Opened to 100 mm with a jaw set and parallels: 25 mm out each, the set's bodies with their
    // jaws, the stock still centered, the parallels against each jaw face (y -20 and 80).
    let mut c = with_parallels(QuarterTurn::R0, 20.0, 5.0, 5.0);
    c.jaw_set = Some("soft".into());
    c.opening = Opening::Value { mm: 100.0 };
    let q = place(&[uses(centering_vise(), c)], &stock(), None).unwrap();
    assert_frame(&q.fixtures[0].frame, [40.0, 30.0, -100.0], X);
    assert_frame(body(&q, "Fixed"), [40.0, 5.0, -100.0], X);
    assert_frame(body(&q, "SoftFixed"), [40.0, 5.0, -100.0], X);
    assert_frame(body(&q, "Moving"), [40.0, 55.0, -100.0], X);
    assert_frame(body(&q, "SoftMoving"), [40.0, 55.0, -100.0], X);
    assert!(near(q.parallels[0].min, [0.0, -20.0, -50.0]) && near(q.parallels[0].max, [80.0, -15.0, -30.0]), "{:?}", q.parallels);
    assert!(near(q.parallels[1].min, [0.0, 75.0, -50.0]) && near(q.parallels[1].max, [80.0, 80.0, -30.0]), "{:?}", q.parallels);
    // Standing idle on the table at 100 mm: both jaws out 25 mm from where its place puts it.
    let mut c = config(QuarterTurn::R0, None);
    c.opening = Opening::Value { mm: 100.0 };
    let idle = FixtureUse {
        id: String::new(),
        def: centering_vise(),
        config: c,
        at: Some(f([0.0, 0.0, 0.0], X, Z)),
        offset: None,
        idle: false,
        group: None,
        joined: None,
        joint: None,
        piece: None,
        jaws: None,
    };
    let r = place(&[idle], &stock(), None).unwrap();
    assert_frame(body(&r, "Body"), [0.0, 0.0, 0.0], X);
    assert_frame(body(&r, "Fixed"), [0.0, -25.0, 0.0], X);
    assert_frame(body(&r, "Moving"), [0.0, 25.0, 0.0], X);
}

/// The test vise with dovetail jaws (4 mm at 20°, their floor 46 mm up) and gripper jaws (6 mm
/// bite, their floor 45 mm up), no least grip.
fn vise_with_jaws(dt_seat: bool) -> FixtureDef {
    let mut v = vise();
    v.min_grip = None;
    let rule = DovetailRule { angle: 20f64.to_radians(), height: 4.0, width_min: 10.0, width_max: 40.0 };
    v.jaw_sets.push(JawSet {
        name: "dt".into(),
        fixed_bodies: vec!["DtFixed".into()],
        moving_bodies: vec!["DtMoving".into()],
        seat: dt_seat.then(|| Seat { frame: f([0.0, 0.0, 46.0], X, Z), jaw_height: 4.0, jaw_width: None }),
        grips: JawGrip::Dovetail { rule },
        model: None,
        frame: None,
        replaces: vec![],
        grip_inset: None,
        pair: None,
    });
    v.jaw_sets.push(JawSet {
        name: "gripper".into(),
        fixed_bodies: vec!["GripFixed".into()],
        moving_bodies: vec!["GripMoving".into()],
        seat: Some(Seat { frame: f([0.0, 0.0, 45.0], X, Z), jaw_height: 6.0, jaw_width: None }),
        grips: JawGrip::Gripper,
        model: None,
        frame: None,
        replaces: vec![],
        grip_inset: None,
        pair: None,
    });
    v
}

#[test]
fn dovetail_stock_fits_the_dovetail_jaws_by_itself_and_sits_on_their_seat() {
    let p = place(&[uses(vise_with_jaws(true), config(QuarterTurn::R0, None))], &dovetail_stock(12.7, 4.0, 20.0, StockAxis::X), None).unwrap();
    assert_eq!(p.findings, vec![SetupFinding::JawSetPicked { fixture: "vise".into(), set: "dt".into() }]);
    assert_eq!(p.fixtures[0].jaw_set.as_deref(), Some("dt"));
    // The tenon (centered across Y at 30, 12.7 wide) meets the fixed jaw at y 23.65; the stock's
    // bottom on the dovetail jaws' floor, 46 mm up the model.
    assert_frame(&p.fixtures[0].frame, [40.0, 23.65, -76.0], X);
    assert!((p.fixtures[0].opening.unwrap() - 12.7).abs() < EPS);
    assert_frame(body(&p, "DtFixed"), [40.0, 23.65, -76.0], X);
    assert_frame(body(&p, "DtMoving"), [40.0, 23.65 - 37.3, -76.0], X);
    assert!(p.bodies.iter().all(|b| !b.body.starts_with("Grip") && !b.body.starts_with("Soft")));
    // A tenon the dovetail jaws don't take is named as for a dovetail fixture.
    let q = place(&[uses(vise_with_jaws(true), config(QuarterTurn::R0, None))], &dovetail_stock(12.7, 3.0, 20.0, StockAxis::X), None).unwrap();
    assert!(q.findings.iter().any(|f| matches!(f, SetupFinding::TenonDoesNotFit { .. })), "{:?}", q.findings);
    // On a centering vise the tenon is held on the middle line.
    let mut c = vise_with_jaws(true);
    c.slide = Some(Slide { axis: Y, model_opening: 50.0, open_max: 200.0, centering: true });
    let r = place(&[uses(c, config(QuarterTurn::R0, None))], &dovetail_stock(12.7, 4.0, 20.0, StockAxis::X), None).unwrap();
    assert_frame(&r.fixtures[0].frame, [40.0, 30.0, -76.0], X);
    assert_frame(body(&r, "DtFixed"), [40.0, 30.0 + 18.65, -76.0], X);
    assert_frame(body(&r, "DtMoving"), [40.0, 30.0 - 18.65, -76.0], X);
}

#[test]
fn dovetail_stock_touches_the_slants_of_jaws_that_are_gripper_and_dovetail_in_one() {
    // Made up: a lip 2.5 mm deep, its 45 degree undercut ending in a flat nose 0.8 mm high. The
    // nose stands 2.9 mm behind the jaw's face, so the slant carried up to the jaw's top is at 2.1.
    let (nose, flat, width, height) = (2.9, 0.8, 50.0, 2.0);
    let vise = |centering: bool| {
        let mut v = vise_with_jaws(true);
        v.slide = Some(Slide { axis: Y, model_opening: 50.0, open_max: 200.0, centering });
        let mut grip = v.jaw_sets.iter().find(|s| s.name == "gripper").cloned().unwrap();
        grip.seat = Some(Seat { frame: f([0.0, 0.0, 47.5], X, Z), jaw_height: 2.5, jaw_width: None });
        grip.grip_inset = Some(nose);
        let rule = DovetailRule { angle: std::f64::consts::FRAC_PI_4, height, width_min: 5.0, width_max: 200.0 };
        let slants = JawSet { name: "slants".into(), grips: JawGrip::Dovetail { rule }, grip_inset: Some(nose - flat), ..grip.clone() };
        v.jaw_sets = vec![grip, slants];
        v
    };
    let stock = dovetail_stock(width, height, 45.0, StockAxis::X);
    for centering in [false, true] {
        for picked in [None, Some("gripper"), Some("slants")] {
            let mut c = config(QuarterTurn::R0, None);
            c.jaw_set = picked.map(Into::into);
            let p = place(&[uses(vise(centering), c)], &stock, None).unwrap();
            assert_eq!(p.fixtures[0].jaw_set.as_deref(), Some("slants"), "{picked:?}");
            assert!(p.findings.iter().all(|f| matches!(f, SetupFinding::JawSetPicked { .. })), "{:?}", p.findings);
            // Between the noses, less the flat on each side, is the tenon at its top.
            let between = p.fixtures[0].opening.unwrap() + 2.0 * nose;
            assert!((between - 2.0 * flat - width).abs() < EPS, "{picked:?} {between}");
            // The fixed jaw's own slant, where the tenon's is: the stock's middle is at y 30.
            let face = p.fixtures[0].frame.origin[1] + if centering { p.fixtures[0].opening.unwrap() / 2.0 } else { 0.0 };
            assert!(((face - 30.0).abs() + nose - flat - width / 2.0).abs() < EPS, "{picked:?} {face}");
        }
    }
    // Square stock stays in the gripper picked.
    let mut c = config(QuarterTurn::R0, None);
    c.jaw_set = Some("gripper".into());
    let p = place(&[uses(vise(false), c.clone())], &self::stock(), None).unwrap();
    assert_eq!(p.fixtures[0].jaw_set.as_deref(), Some("gripper"));
    // Another pair of jaws than the gripper picked is never put in its place.
    let mut v = vise(false);
    v.jaw_sets[1].fixed_bodies = vec!["DtFixed".into()];
    let p = place(&[uses(v, c)], &stock, None).unwrap();
    assert_eq!(p.fixtures[0].jaw_set.as_deref(), Some("gripper"));
    assert!(p.findings.iter().any(|f| matches!(f, SetupFinding::TenonDoesNotFit { .. })), "{:?}", p.findings);
}

#[test]
fn square_stock_in_gripper_mode_fits_the_gripper_jaws_and_sits_on_their_seat() {
    let mut c = config(QuarterTurn::R0, None);
    c.gripper = true;
    let p = place(&[uses(vise_with_jaws(true), c)], &stock(), None).unwrap();
    assert_eq!(p.findings, vec![SetupFinding::JawSetPicked { fixture: "vise".into(), set: "gripper".into() }]);
    assert_eq!(p.fixtures[0].jaw_set.as_deref(), Some("gripper"));
    assert_eq!(p.fixtures[0].grip, Some(6.0));
    // The stock's bottom (-30) on the gripper jaws' floor, 45 mm up the model.
    assert_frame(&p.fixtures[0].frame, [40.0, 0.0, -75.0], X);
    assert_frame(body(&p, "GripMoving"), [40.0, 10.0, -75.0], X);
}

#[test]
fn gripper_lips_set_back_from_the_jaw_faces_close_on_the_stock() {
    // George's centering vises (2026-12-10): the gripper lips stand 2.5 mm behind the jaw faces,
    // so the lips touch the stock's sides and the jaw faces sit inside it.
    let lipped = |centering: bool| {
        let mut v = vise_with_jaws(true);
        v.min_grip = Some(10.0);
        v.slide = Some(Slide { axis: Y, model_opening: 50.0, open_max: 200.0, centering });
        if let Some(g) = v.jaw_sets.iter_mut().find(|s| s.name == "gripper") {
            g.grip_inset = Some(2.5);
        }
        v
    };
    let mut c = config(QuarterTurn::R0, None);
    c.gripper = true;
    // Plain vise: the fixed jaw's face 2.5 mm inside the stock's side (y 0), 55 mm open (the
    // stock's 60 less both lips), the moving jaw 5 mm past where the model draws it.
    let p = place(&[uses(lipped(false), c.clone())], &stock(), None).unwrap();
    assert_eq!(p.fixtures[0].opening, Some(55.0));
    assert_frame(&p.fixtures[0].frame, [40.0, 2.5, -75.0], X);
    assert_frame(body(&p, "GripMoving"), [40.0, 7.5, -75.0], X);
    // The gripper's 6 mm lip is the bite it was made for: the vise's 10 mm least grip is for its
    // plain jaws, so nothing is said of it.
    assert_eq!(p.findings, vec![SetupFinding::JawSetPicked { fixture: "vise".into(), set: "gripper".into() }]);
    // Centering vise: still on the stock's middle line, each jaw 2.5 mm out from drawn.
    let q = place(&[uses(lipped(true), c)], &stock(), None).unwrap();
    assert_eq!(q.fixtures[0].opening, Some(55.0));
    assert_frame(&q.fixtures[0].frame, [40.0, 30.0, -75.0], X);
    assert_frame(body(&q, "GripMoving"), [40.0, 32.5, -75.0], X);
    assert_frame(body(&q, "GripFixed"), [40.0, 27.5, -75.0], X);
    // The plain jaws keep the least grip: 5 mm is less than 10.
    let plain = place(&[uses(lipped(false), config(QuarterTurn::R0, Some(5.0)))], &stock(), None).unwrap();
    assert!(plain.findings.iter().any(|f| matches!(f, SetupFinding::GripTooShallow { .. })), "{:?}", plain.findings);
    // Stepped soft jaws whose grip faces stand 4 mm forward of the plain jaw faces (2026-12-20):
    // the jaws open 8 mm wider than the stock, still centered on it.
    let mut soft = lipped(true);
    if let Some(g) = soft.jaw_sets.iter_mut().find(|s| s.name == "gripper") {
        g.grip_inset = Some(-4.0);
    }
    assert!(solidcraft_cam_fixture::check_fixture(&soft).is_ok());
    let mut c = config(QuarterTurn::R0, None);
    c.gripper = true;
    let r = place(&[uses(soft, c)], &stock(), None).unwrap();
    assert!((r.fixtures[0].opening.unwrap() - 68.0).abs() < EPS);
    assert_frame(&r.fixtures[0].frame, [40.0, 30.0, -75.0], X);
    assert_frame(body(&r, "GripFixed"), [40.0, 30.0 - 9.0, -75.0], X);
    let mut far = lipped(true);
    if let Some(g) = far.jaw_sets.iter_mut().find(|s| s.name == "gripper") {
        g.grip_inset = Some(-80.0);
    }
    let mut c = config(QuarterTurn::R0, None);
    c.gripper = true;
    let w = place(&[uses(far, c)], &stock(), None).unwrap();
    assert!(w.findings.iter().any(|f| matches!(f, SetupFinding::OpeningOutOfRange { .. })), "{:?}", w.findings);
    // A set-back that is not a number, or past any jaw, is refused in the library.
    for bad in [f64::NAN, 1.0e9] {
        let mut v = lipped(false);
        if let Some(g) = v.jaw_sets.iter_mut().find(|s| s.name == "gripper") {
            g.grip_inset = Some(bad);
        }
        assert!(solidcraft_cam_fixture::check_fixture(&v).is_err(), "{bad}");
    }
}

#[test]
fn jaws_wanted_but_missing_or_without_a_seat_leave_the_plain_jaws_and_say_so() {
    let plain = place(&[uses(vise(), config(QuarterTurn::R0, None))], &stock(), None).unwrap();
    let mut c = config(QuarterTurn::R0, None);
    c.gripper = true;
    let p = place(&[uses(vise(), c)], &stock(), None).unwrap();
    assert_eq!(p.findings, vec![SetupFinding::JawSetMissing { fixture: "vise".into(), wanted: "gripper".into(), why: String::new() }]);
    assert_eq!(p.fixtures, plain.fixtures);
    assert_eq!(p.bodies, plain.bodies);
    // Dovetail jaws with no seat of their own: their bite is never guessed.
    let tenon = dovetail_stock(12.7, 4.0, 20.0, StockAxis::X);
    let q = place(&[uses(vise_with_jaws(false), config(QuarterTurn::R0, None))], &tenon, None).unwrap();
    assert_eq!(
        q.findings,
        vec![SetupFinding::JawSetMissing { fixture: "vise".into(), wanted: "dovetail".into(), why: "the dt jaws have no seat set".into() }]
    );
    assert_eq!(q.fixtures[0].jaw_set, None);
    // The plain jaws hold the tenon by its far face (15.61 wide, centred on y 30), the step
    // (-30 + 4) on their top (40 above their floor, 50 up the model).
    let far = Tenon { width: 12.7, height: 4.0, angle: 20f64.to_radians(), along: StockAxis::X }.far_width();
    assert_frame(&q.fixtures[0].frame, [40.0, 30.0 - far / 2.0, -116.0], X);
}

#[test]
fn a_jaw_set_named_in_the_config_wins_over_the_pick() {
    let mut c = config(QuarterTurn::R0, None);
    c.gripper = true;
    c.jaw_set = Some("soft".into());
    let p = place(&[uses(vise_with_jaws(true), c)], &dovetail_stock(12.7, 4.0, 20.0, StockAxis::X), None).unwrap();
    // Never swapped for the dovetail set, and said in red: soft jaws don't hold dovetail stock.
    assert!(matches!(&p.findings[..], [f @ SetupFinding::TenonDoesNotFit { .. }] if f.is_red()), "{:?}", p.findings);
    assert_eq!(p.fixtures[0].jaw_set.as_deref(), Some("soft"));
    // A vise standing idle on the table picks nothing.
    let mut c = config(QuarterTurn::R0, None);
    c.gripper = true;
    let idle = FixtureUse {
        id: String::new(),
        def: vise_with_jaws(true),
        config: c,
        at: Some(f([500.0, 0.0, 0.0], X, Z)),
        offset: None,
        idle: false,
        group: None,
        joined: None,
        joint: None,
        piece: None,
        jaws: None,
    };
    let q = place(&[idle], &stock(), None).unwrap();
    assert!(q.findings.is_empty() && q.fixtures[0].jaw_set.is_none(), "{q:?}");
}

#[test]
fn a_seat_outside_the_jaws_band_is_never_used() {
    // A gripper set whose bite is 0, or not a number: the stock would float on the jaws' top or
    // sink below their floor. The plain jaws stay, and the finding says why.
    for h in [0.0, -6.0, f64::NAN] {
        let mut v = vise_with_jaws(true);
        if let Some(seat) = v.jaw_sets.iter_mut().find(|s| s.name == "gripper").and_then(|s| s.seat.as_mut()) {
            seat.jaw_height = h;
        }
        let mut c = config(QuarterTurn::R0, None);
        c.gripper = true;
        let p = place(&[uses(v, c)], &stock(), None).unwrap();
        assert!(
            matches!(&p.findings[..], [SetupFinding::JawSetMissing { wanted, why, .. }] if wanted == "gripper" && why.contains("jaw height")),
            "{h}: {:?}",
            p.findings
        );
        assert_eq!(p.fixtures[0].jaw_set, None);
    }
    // A picked set holds the stock at its own whole bite: the grip and parallels typed for the
    // plain jaws are not used (they would not fit 6 mm jaws).
    let mut c = with_parallels(QuarterTurn::R0, 20.0, 5.0, 5.0);
    c.gripper = true;
    let p = place(&[uses(vise_with_jaws(true), c)], &stock(), None).unwrap();
    assert_eq!(p.fixtures[0].grip, Some(6.0));
    assert!(p.parallels.is_empty());
    assert_frame(&p.fixtures[0].frame, [40.0, 0.0, -75.0], X);
}

#[test]
fn a_typed_opening_that_does_not_hold_the_stock_is_said() {
    // The stock is 60 mm across the jaws. On a centering vise and on a plain one: 40 mm puts the
    // jaws inside it, 100 mm grips nothing; 60.05 mm is within the clamp margin.
    for def in [centering_vise(), vise()] {
        for (mm, said) in [(40.0, true), (100.0, true), (60.05, false), (60.0, false)] {
            let mut c = config(QuarterTurn::R0, Some(20.0));
            c.opening = Opening::Value { mm };
            let p = place(&[uses(def.clone(), c)], &stock(), None).unwrap();
            let want = SetupFinding::OpeningNotOnStock { fixture: "vise".into(), opening: mm, stock: 60.0 };
            assert_eq!(p.findings.contains(&want), said, "{mm}: {:?}", p.findings);
            assert_eq!(p.findings.iter().any(SetupFinding::is_red), said);
        }
    }
    // Opened to the stock (the default) says nothing.
    let p = place(&[uses(centering_vise(), config(QuarterTurn::R0, Some(20.0)))], &stock(), None).unwrap();
    assert!(p.findings.is_empty(), "{:?}", p.findings);
}

#[test]
fn a_jaw_version_from_its_own_file_must_name_the_jaws_it_replaces_and_only_ones_the_vise_has() {
    let mut v = vise();
    v.jaw_sets.push(JawSet {
        name: "DT jaws".into(),
        fixed_bodies: vec!["DT fixed".into()],
        moving_bodies: vec!["DT moving".into()],
        seat: None,
        grips: Default::default(),
        model: Some(ModelRef { path: "jaws/dt.step".into(), sha256: "a".repeat(64) }),
        frame: Some(f([0.0, 0.0, 10.0], X, Z)),
        replaces: vec![],
        grip_inset: None,
        pair: None,
    });
    let err = solidcraft_cam_fixture::check_fixture(&v).unwrap_err();
    assert!(err.contains("must name the fixture's jaw bodies it replaces"), "{err}");
    v.jaw_sets[1].replaces = vec!["Fixed".into(), "Nope".into()];
    let err = solidcraft_cam_fixture::check_fixture(&v).unwrap_err();
    assert!(err.contains("`Nope`"), "{err}");
    v.jaw_sets[1].replaces = vec!["Fixed".into(), "Moving".into()];
    assert_eq!(solidcraft_cam_fixture::check_fixture(&v), Ok(()));
    // Its file is held to the same rules as the fixture's own.
    let mut bad = v.clone();
    bad.jaw_sets[1].model = Some(ModelRef { path: "../dt.step".into(), sha256: "a".repeat(64) });
    assert!(solidcraft_cam_fixture::check_fixture(&bad).is_err());
    let mut bad = v.clone();
    bad.jaw_sets[1].model = Some(ModelRef { path: "jaws/dt.step".into(), sha256: "A".repeat(64) });
    assert!(solidcraft_cam_fixture::check_fixture(&bad).is_err());
    // A fixture with no jaw parts (a part fixture with a set of its own) needs no `replaces`.
    let mut no_jaws = v.clone();
    no_jaws.parts.retain(|p| p.role == PartRole::Base);
    no_jaws.kind = FixtureKind::Custom;
    no_jaws.slide = None;
    no_jaws.jaw_sets[1].replaces.clear();
    no_jaws.jaw_sets[0].moving_bodies.clear();
    assert_eq!(solidcraft_cam_fixture::check_fixture(&no_jaws), Ok(()));
}

#[test]
fn plain_jaws_on_purpose_keep_the_dovetail_jaws_off_a_tenon_and_say_nothing() {
    let mut c = config(QuarterTurn::R0, None);
    c.plain_jaws = true;
    let p = place(&[uses(vise_with_jaws(true), c.clone())], &dovetail_stock(12.7, 4.0, 20.0, StockAxis::X), None).unwrap();
    assert_eq!(p.fixtures[0].jaw_set, None);
    assert!(!p.findings.iter().any(|f| matches!(f, SetupFinding::JawSetPicked { .. } | SetupFinding::JawSetMissing { .. })), "{:?}", p.findings);
    assert!(p.bodies.iter().all(|b| !b.body.starts_with("Dt")));
    // Gripper mode too.
    c.gripper = true;
    let q = place(&[uses(vise_with_jaws(true), c.clone())], &stock(), None).unwrap();
    assert_eq!(q.fixtures[0].jaw_set, None);
    // Never with a set named beside it.
    let mut v = vise_with_jaws(true);
    v.configs = vec![FixtureConfig { name: "both".into(), jaw_set: Some("dt".into()), ..c }];
    assert!(solidcraft_cam_fixture::check_fixture(&v).unwrap_err().contains("plain jaws"));
}

#[test]
fn a_jaw_version_from_its_own_file_stands_in_for_the_jaws_it_replaces_at_its_own_frame() {
    let mut v = vise();
    v.jaw_sets = vec![JawSet {
        name: "DT jaws".into(),
        fixed_bodies: vec!["DT fixed".into()],
        moving_bodies: vec!["DT moving".into()],
        seat: None,
        grips: Default::default(),
        model: Some(ModelRef { path: "jaws/dt.step".into(), sha256: "a".repeat(64) }),
        frame: Some(f([0.0, 0.0, 10.0], X, Z)),
        replaces: vec!["Fixed".into(), "Moving".into()],
        grip_inset: None,
        pair: None,
    }];
    let mut c = config(QuarterTurn::R0, None);
    c.jaw_set = Some("DT jaws".into());
    let with = place(&[uses(v.clone(), c)], &stock(), None).unwrap();
    let without = place(&[uses(vise(), config(QuarterTurn::R0, None))], &stock(), None).unwrap();
    assert!(with.bodies.iter().all(|b| b.body != "Fixed" && b.body != "Moving"));
    let fixed = with.bodies.iter().find(|b| b.body == "DT fixed").unwrap();
    assert_eq!(fixed.model.as_ref().map(|m| m.path.as_str()), Some("jaws/dt.step"));
    assert!(with.bodies.iter().filter(|b| b.body == "Body").all(|b| b.model.is_none()));
    // The set's file sits 10 mm up the fixture model's frame, on the jaw it rides.
    let jaw = body(&without, "Fixed");
    assert_frame(&fixed.frame, [jaw.origin[0], jaw.origin[1], jaw.origin[2] + 10.0], X);
    let moving = with.bodies.iter().find(|b| b.body == "DT moving").unwrap();
    let mjaw = body(&without, "Moving");
    assert_frame(&moving.frame, [mjaw.origin[0], mjaw.origin[1], mjaw.origin[2] + 10.0], X);
}

#[test]
fn a_centering_vises_jaws_go_past_closed_when_flipped_and_a_plain_vises_never_do() {
    // George (2026-12-09): jaws flipped 180° are drawn as the jaws past closed. At -20 mm on the
    // 50 mm drawn centering vise each jaw moves 35 mm in, crossing the middle line (y 30); the
    // stock stays centered and nothing is said about the grip.
    let mut c = config(QuarterTurn::R0, Some(20.0));
    c.opening = Opening::Value { mm: -20.0 };
    let p = place(&[uses(centering_vise(), c.clone())], &stock(), None).unwrap();
    assert_frame(&p.fixtures[0].frame, [40.0, 30.0, -100.0], X);
    assert_eq!(p.fixtures[0].opening, Some(-20.0));
    assert_frame(body(&p, "Fixed"), [40.0, 65.0, -100.0], X);
    assert_frame(body(&p, "Moving"), [40.0, -5.0, -100.0], X);
    assert!(!p.findings.iter().any(|f| matches!(f, SetupFinding::OpeningNotOnStock { .. })), "{:?}", p.findings);
    // Parallels in flipped jaws stand at the stock's own width.
    let mut cp = with_parallels(QuarterTurn::R0, 20.0, 5.0, 5.0);
    cp.opening = Opening::Value { mm: -20.0 };
    let q = place(&[uses(centering_vise(), cp)], &stock(), None).unwrap();
    assert!(near(q.parallels[0].min, [0.0, 0.0, -50.0]) && near(q.parallels[1].max, [80.0, 60.0, -30.0]), "{:?}", q.parallels);
    // Standing idle: the same.
    let idle = FixtureUse {
        id: String::new(),
        def: centering_vise(),
        config: FixtureConfig { grip: None, ..c.clone() },
        at: Some(f([0.0; 3], X, Z)),
        offset: None,
        idle: false,
        group: None,
        joined: None,
        joint: None,
        piece: None,
        jaws: None,
    };
    let r = place(&[idle], &stock(), None).unwrap();
    assert_frame(body(&r, "Fixed"), [0.0, 35.0, 0.0], X);
    assert_frame(body(&r, "Moving"), [0.0, -35.0, 0.0], X);
    // A plain vise's moving jaw never passes the fixed one: refused by name, and so is the
    // configuration in the library.
    let e = place(&[uses(vise(), c.clone())], &stock(), None).unwrap_err();
    assert!(e.to_string().contains("centering"), "{e}");
    let mut plain = vise();
    plain.configs = vec![FixtureConfig { name: "flipped".into(), ..c.clone() }];
    assert!(solidcraft_cam_fixture::check_fixture(&plain).is_err());
    let mut centred = centering_vise();
    centred.configs = vec![FixtureConfig { name: "flipped".into(), ..c }];
    assert!(solidcraft_cam_fixture::check_fixture(&centred).is_ok(), "{:?}", solidcraft_cam_fixture::check_fixture(&centred));
}

#[test]
fn moving_the_stock_to_another_vise_leaves_the_table_as_it_stood() {
    // Three vises on the table (G54, G55, G56); the job moves from the first to the second.
    let idle = |x: f64| Some(f([x, 0.0, -100.0], X, Z));
    let three = vec![
        used_as("vise", vise(), config(QuarterTurn::R0, Some(20.0)), None),
        used_as("vise-2", vise(), config(QuarterTurn::R0, None), idle(240.0)),
        used_as("vise-3", vise(), config(QuarterTurn::R0, None), idle(440.0)),
    ];
    let before = place(&three, &stock(), None).unwrap();
    let mount = |w: &[FixtureUse], p: &Placement, id: &str| mount_place(w, p, id).unwrap().origin;
    let first_was = mount(&three, &before, "vise");
    let moved = hold_stock_in(&three, &stock(), None, "vise-2").unwrap();
    assert_eq!(moved[1].at, None, "the second holds the stock now");
    assert!(moved[0].at.is_some(), "the first stands idle where it was");
    let after = place(&moved, &stock(), None).unwrap();
    assert!(after.findings.is_empty(), "{:?}", after.findings);
    // The second sits around the stock as a vise alone would.
    let alone = place(&[used_as("vise-2", vise(), config(QuarterTurn::R0, None), None)], &stock(), None).unwrap();
    assert_frame(&after.fixtures[1].frame, alone.fixtures[0].frame.origin, X);
    // Every vise keeps its place against the others.
    let gap = |a: [f64; 3], b: [f64; 3]| [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let second_now = mount(&moved, &after, "vise-2");
    for (k, v) in gap([240.0, 0.0, -100.0], first_was).into_iter().zip(gap(second_now, mount(&moved, &after, "vise"))) {
        assert!((k - v).abs() < 1e-9, "{k} {v}");
    }
    for (k, v) in [200.0, 0.0, 0.0].into_iter().zip(gap(second_now, mount(&moved, &after, "vise-3"))) {
        assert!((k - v).abs() < 1e-9, "{k} {v}");
    }
    // Already holding, or no seat, or not there.
    assert_eq!(hold_stock_in(&three, &stock(), None, "vise").unwrap(), three);
    assert!(hold_stock_in(&three, &stock(), None, "nothing").is_err());
}

/// A use standing on `station` of `plate`, holding no stock.
fn idle_on(id: &str, station: u32) -> FixtureUse {
    let on = Some(Mount { fixture: "plate".into(), station, turn: QuarterTurn::R0, at: None });
    FixtureUse { idle: true, ..used_as(id, vise(), FixtureConfig { on, ..config(QuarterTurn::R0, None) }, None) }
}

/// Two vises on one plate, the first holding the stock.
fn two_on_a_plate() -> Vec<FixtureUse> {
    let holds = FixtureUse { idle: false, ..idle_on("vise", 1) };
    vec![used_as("plate", plate(), config(QuarterTurn::R0, None), None), holds, idle_on("vise-2", 2)]
}

/// `b`'s origin less `a`'s.
fn apart(p: &Placement, a: usize, b: usize) -> [f64; 3] {
    let (a, b) = (p.fixtures[a].frame.origin, p.fixtures[b].frame.origin);
    [b[0] - a[0], b[1] - a[1], b[2] - a[2]]
}

#[test]
fn a_second_vise_on_a_riser_stands_on_its_own_station() {
    let set = two_on_a_plate();
    let p = place(&set, &stock(), None).unwrap();
    assert!(p.findings.is_empty(), "{:?}", p.findings);
    let (one, two) = (plate().stations[0], plate().stations[1]);
    let want = [two.origin[0] - one.origin[0], two.origin[1] - one.origin[1], two.origin[2] - one.origin[2]];
    assert!(near(apart(&p, 1, 2), want), "{:?} for {want:?}", apart(&p, 1, 2));
    // It grips nothing: its jaws stand as the model is drawn.
    assert_eq!(p.fixtures[2].grip, None);
    assert_eq!(p.fixtures[2].opening, vise().slide.map(|s| s.model_opening));
    // The first is where it is without the second.
    let alone = place(&set[..2], &stock(), None).unwrap();
    assert_eq!(alone.fixtures[..], p.fixtures[..2]);
}

#[test]
fn a_built_stack_holding_no_stock_stands_where_its_bottom_piece_does() {
    let mut set = two_on_a_plate();
    set[1].idle = true;
    // With no place given it is drawn under the stock, and said to be a guess.
    let p = place(&set, &stock(), None).unwrap();
    assert_eq!(p.findings, [SetupFinding::PlaceGuessed { fixture: "plate".into() }]);
    set[0].at = Some(f([500.0, 0.0, -200.0], X, Z));
    let p = place(&set, &stock(), None).unwrap();
    assert_frame(&p.fixtures[0].frame, [500.0, 0.0, -200.0], X);
    let held = place(&two_on_a_plate(), &stock(), None).unwrap();
    assert!(near(apart(&p, 0, 1), apart(&held, 0, 1)));
    assert!(near(apart(&p, 1, 2), apart(&held, 1, 2)));
}

#[test]
fn the_stock_moves_to_a_vise_on_another_riser_and_both_risers_stay_on_the_table() {
    let mut set = two_on_a_plate();
    let far = FixtureUse { id: "plate-2".into(), ..used_as("plate", plate(), config(QuarterTurn::R0, None), Some(f([700.0, 50.0, -200.0], X, Z))) };
    let mut third = idle_on("vise-3", 1);
    third.config.on.as_mut().unwrap().fixture = "plate-2".into();
    set.extend([far, third]);
    let before = place(&set, &stock(), None).unwrap();
    let moved = hold_stock_in(&set, &stock(), None, "vise-3").unwrap();
    let after = place(&moved, &stock(), None).unwrap();
    // The third vise holds the stock now, on its riser, and the first stands empty on its own.
    assert_eq!(solidcraft_cam_model::holding_use(&moved).map(|u| u.use_id()), Some("vise-3"));
    assert!(moved[1].idle && moved[1].at.is_none() && moved[0].at.is_some() && moved[3].at.is_none());
    // Nothing on the table moved against anything else.
    for k in 1..5 {
        assert!(near(apart(&before, 0, k), apart(&after, 0, k)), "{k}: {:?} {:?}", apart(&before, 0, k), apart(&after, 0, k));
    }
}

#[test]
fn joint_points_are_where_what_stands_on_them_is_mounted() {
    let set = two_on_a_plate();
    let p = place(&set, &stock(), None).unwrap();
    let found = joints(&set, &p);
    assert_eq!(found.len(), plate().stations.len(), "only the plate has any");
    let held: Vec<Option<&str>> = found.iter().map(|j| j.holds.as_deref()).collect();
    assert_eq!(held[..2], [Some("vise"), Some("vise-2")]);
    assert!(held[2..].iter().all(Option::is_none));
    for (j, id) in found.iter().zip(["vise", "vise-2"]) {
        assert!(near(j.frame.origin, mount_place(&set, &p, id).unwrap().origin), "{id}");
    }
    // One standing free on the riser covers no joint point.
    let mut free = set;
    free[2].config.on.as_mut().unwrap().at = Some(f([12.0, 0.0, 5.0], X, Z));
    assert_eq!(joints(&free, &place(&free, &stock(), None).unwrap())[1].holds, None);
}

#[test]
fn a_clamp_stands_at_a_free_place_on_the_riser() {
    let mut set = two_on_a_plate();
    let on = Some(Mount { fixture: "plate".into(), station: 1, turn: QuarterTurn::R0, at: Some(f([12.0, -34.0, 5.0], X, Z)) });
    let clamp = FixtureDef { id: "clamp".into(), seat: None, slide: None, mounts: vec![], stations: vec![], ..plate() };
    set.push(used_as("clamp", clamp, FixtureConfig { on, ..config(QuarterTurn::R0, None) }, None));
    let p = place(&set, &stock(), None).unwrap();
    assert!(near(apart(&p, 0, 3), [12.0, -34.0, 5.0]), "{:?}", apart(&p, 0, 3));
    // A place that is not a frame is refused, not placed.
    if let Some(m) = &mut set[3].config.on {
        m.at = Some(f([f64::NAN, 0.0, 0.0], X, Z));
    }
    assert!(place(&set, &stock(), None).is_err());
}

#[test]
fn the_stock_moves_to_the_other_vise_on_the_riser_and_the_riser_stays() {
    let set = two_on_a_plate();
    let before = place(&set, &stock(), None).unwrap();
    let moved = hold_stock_in(&set, &stock(), None, "vise-2").unwrap();
    assert_eq!((moved[1].idle, moved[1].at, moved[2].idle, moved[2].at), (true, None, false, None));
    assert_eq!(solidcraft_cam_model::holding_use(&moved).map(FixtureUse::use_id), Some("vise-2"));
    let after = place(&moved, &stock(), None).unwrap();
    assert!(after.findings.is_empty(), "{:?}", after.findings);
    assert!(near(apart(&before, 0, 1), apart(&after, 0, 1)), "the first vise is still on its station");
    // And back again gives the setup it started as.
    assert_eq!(hold_stock_in(&moved, &stock(), None, "vise").unwrap(), set);
}

#[test]
fn a_vise_turned_on_the_riser_takes_the_stock_without_turning_the_riser() {
    for turn in [QuarterTurn::R90, QuarterTurn::R180] {
        let mut set = two_on_a_plate();
        if let Some(m) = &mut set[2].config.on {
            m.turn = turn;
        }
        let before = place(&set, &stock(), None).unwrap();
        let moved = hold_stock_in(&set, &stock(), None, "vise-2").unwrap();
        let after = place(&moved, &stock(), None).unwrap();
        for (a, b) in
            [(before.fixtures[0].frame.x_axis, after.fixtures[0].frame.x_axis), (before.fixtures[0].frame.z_axis, after.fixtures[0].frame.z_axis)]
        {
            assert!(near(a, b), "{turn:?}: {a:?} {b:?}");
        }
        assert!(near(apart(&before, 0, 1), apart(&after, 0, 1)) && near(apart(&before, 0, 2), apart(&after, 0, 2)), "{turn:?}");
    }
}

#[test]
fn vises_that_stand_on_each_other_are_refused_by_name() {
    let on = |id: &str| Some(Mount { fixture: id.into(), station: 1, turn: QuarterTurn::R0, at: None });
    let mut a = idle_on("a", 1);
    let mut b = idle_on("b", 1);
    a.config.on = on("b");
    b.config.on = on("a");
    assert!(place(&[a, b], &stock(), None).unwrap_err().0.contains("`a` holds no stock"));
    let mut alone = idle_on("a", 1);
    assert!(place(std::slice::from_ref(&alone), &stock(), None).unwrap_err().0.contains("not in the workholding"));
    alone.config.on = on("a");
    assert!(place(&[alone], &stock(), None).unwrap_err().0.contains("stands on itself"));
}

fn joined(end: i8, floor: bool, at: [f64; 3], offset: [f64; 2]) -> StockJoint {
    let to = ZeroPick::Stock { geometry: ZeroGeometry::OnFace { name: "+z".into(), at } };
    StockJoint { point: JawPoint { end, floor }, to, at, near: None, offset, keep_grip: false, across: None }
}

/// A vise with jaws 100 mm wide.
fn wide_vise() -> FixtureDef {
    let mut d = vise();
    d.seat.as_mut().unwrap().jaw_width = Some(100.0);
    d
}

/// 400 x 60 x 30, its top at Z 0.
fn long_stock() -> Stock {
    Stock::Box { min: [0.0, 0.0, -30.0], max: [400.0, 60.0, 0.0], tenon: None }
}

#[test]
fn a_joined_vise_lines_up_with_its_point_and_the_jaws_still_close_on_the_stock() {
    let plain = uses(wide_vise(), config(QuarterTurn::R0, None));
    let auto = place(std::slice::from_ref(&plain), &long_stock(), None).unwrap();
    let was = &auto.fixtures[0];
    // The middle of the jaws' top, 60 mm from the left end and 12 mm above the stock's bottom.
    let there = |j: StockJoint| place(&[FixtureUse { joined: Some(j), ..plain.clone() }], &long_stock(), None).unwrap();
    let p = there(joined(0, false, [60.0, 0.0, -18.0], [0.0; 2]));
    let f = &p.fixtures[0];
    assert!((f.frame.origin[0] - (was.frame.origin[0] - 140.0)).abs() < 1e-9, "{f:?}");
    assert!((f.frame.origin[1] - was.frame.origin[1]).abs() < 1e-9 && f.opening == was.opening, "across the jaws nothing changes: {f:?} {was:?}");
    assert!((f.grip.unwrap() - 12.0).abs() < 1e-9 && p.findings.is_empty(), "{p:?}");
    let points = jaw_points(std::slice::from_ref(&plain), &p, plain.use_id());
    assert_eq!(points.len(), 6);
    let at = |end, floor| points.iter().find(|(q, _)| *q == JawPoint { end, floor }).unwrap().1;
    assert!((at(0, false)[0] - 60.0).abs() < 1e-9 && (at(0, false)[2] + 18.0).abs() < 1e-9, "{points:?}");
    assert!((at(1, false)[0] - 110.0).abs() < 1e-9 && (at(-1, true)[0] - 10.0).abs() < 1e-9 && (at(0, true)[2] + 58.0).abs() < 1e-9, "{points:?}");
    // The left end of the jaws on the stock's left end, 5 mm in and 2 mm up.
    let p = there(joined(-1, false, [0.0, 0.0, -18.0], [5.0, 2.0]));
    let points = jaw_points(std::slice::from_ref(&plain), &p, plain.use_id());
    let left = points.iter().find(|(q, _)| *q == JawPoint { end: -1, floor: false }).unwrap().1;
    assert!((left[0] - 5.0).abs() < 1e-9 && (left[2] + 16.0).abs() < 1e-9, "{points:?}");
    // The floor on the stock's bottom: a full grip.
    let p = there(joined(0, true, [60.0, 0.0, -30.0], [0.0; 2]));
    assert!((p.fixtures[0].grip.unwrap() - 40.0).abs() < 1e-9 && p.findings.is_empty(), "{p:?}");
    // The height left to the grip.
    let p = there(StockJoint { keep_grip: true, ..joined(0, false, [60.0, 30.0, 0.0], [0.0; 2]) });
    assert_eq!(p.fixtures[0].grip, was.grip);
    assert!((p.fixtures[0].frame.origin[0] - f.frame.origin[0]).abs() < 1e-9);
}

#[test]
fn jaws_joined_where_they_miss_the_stock_are_said_and_still_placed() {
    let plain = uses(wide_vise(), config(QuarterTurn::R0, None));
    let miss = |at: [f64; 3], floor| {
        let u = FixtureUse { joined: Some(joined(0, floor, at, [0.0; 2])), ..plain.clone() };
        let p = place(&[u], &long_stock(), None).unwrap();
        assert_eq!(p.fixtures.len(), 1);
        let of = |f: &SetupFinding| if let SetupFinding::JointMisses { miss, .. } = f { Some(*miss) } else { None };
        p.findings.iter().find_map(of).unwrap_or_else(|| panic!("{:?}", p.findings))
    };
    assert_eq!(miss([-70.0, 0.0, -20.0], false), JointMiss::PastEnd { by: 20.0 });
    assert_eq!(miss([470.0, 0.0, -20.0], false), JointMiss::PastEnd { by: 20.0 });
    assert_eq!(miss([60.0, 0.0, -35.0], false), JointMiss::Above { by: 5.0 });
    assert_eq!(miss([60.0, 0.0, -25.0], true), JointMiss::UnderFloor { by: 5.0 });
}

#[test]
fn two_vises_joined_to_one_long_part_both_hold_it_on_the_table_and_on_a_plate() {
    let at = |id: &str, x: f64| FixtureUse {
        joined: Some(joined(0, false, [x, 0.0, -20.0], [0.0; 2])),
        ..used_as(id, wide_vise(), config(QuarterTurn::R0, None), None)
    };
    let p = place(&[at("a", 80.0), at("b", 320.0)], &long_stock(), None).unwrap();
    assert!(p.findings.is_empty(), "{:?}", p.findings);
    let (a, b) = (&p.fixtures[0].frame.origin, &p.fixtures[1].frame.origin);
    assert!((b[0] - a[0] - 240.0).abs() < 1e-9 && a[1] == b[1] && a[2] == b[2], "{a:?} {b:?}");
    // One placed by itself and one joined: nothing said either, whichever comes first.
    let auto = used_as("c", wide_vise(), config(QuarterTurn::R0, None), None);
    for both in [[auto.clone(), at("a", 80.0)], [at("a", 80.0), auto.clone()]] {
        let p = place(&both, &long_stock(), None).unwrap();
        assert!(!p.findings.iter().any(|f| matches!(f, SetupFinding::StockHeldTwice { .. })), "{:?}", p.findings);
    }
    // Two placed by themselves are still said.
    let p = place(&[auto.clone(), FixtureUse { id: "d".into(), ..auto }], &long_stock(), None).unwrap();
    assert!(p.findings.iter().any(|f| matches!(f, SetupFinding::StockHeldTwice { .. })), "{:?}", p.findings);

    // Both standing on one plate, joined where its spots are not: said, and both stay joined.
    let on = |mut u: FixtureUse, station| {
        u.def.mounts = vec![f([0.0; 3], X, Z)];
        u.config.on = Some(Mount { fixture: "plate".into(), station, turn: QuarterTurn::R0, at: None });
        u
    };
    let plate = used_as("plate", plate(), config(QuarterTurn::R0, None), None);
    let p = place(&[on(at("a", 80.0), 1), on(at("b", 320.0), 2), plate], &long_stock(), None).unwrap();
    assert!((p.fixtures[1].frame.origin[0] - p.fixtures[0].frame.origin[0] - 240.0).abs() < 1e-9, "{p:?}");
    let off = |f: &SetupFinding| matches!(f, SetupFinding::JointOffStation { fixture, on, by } if fixture == "b" && on == "plate" && *by > 1.0);
    assert!(p.findings.iter().any(off), "{:?}", p.findings);
}

/// The line a vise slides on, and how far along it a click's ray passes.
#[test]
fn a_ray_says_how_far_along_the_jaws_it_passes() {
    use solidcraft_cam_fixture::along_line;
    let line = ([10.0, 5.0, 0.0], [1.0, 0.0, 0.0]);
    // Straight down 25 mm past the point, beside the line; and slanted through it at 40 mm.
    assert!((along_line(line, [35.0, 9.0, 100.0], [0.0, 0.0, -2.0]).unwrap() - 25.0).abs() < 1e-9);
    assert!((along_line(line, [150.0, 5.0, 100.0], [-1.0, 0.0, -1.0]).unwrap() - 40.0).abs() < 1e-9);
    assert_eq!(along_line(line, [0.0, 0.0, 9.0], [1.0, 0.0, 0.0]), None, "along the line itself");
}

/// Soft jaws standing 15 mm forward of the plain jaws touch the
/// stock with their own faces, and cut to the part go in from there.
#[test]
fn soft_jaws_standing_forward_are_cut_from_their_own_faces() {
    let mut v = vise();
    v.jaw_sets[0].grip_inset = Some(-15.0);
    let mut c = FixtureConfig { jaw_set: Some("soft".into()), ..config(QuarterTurn::R0, None) };
    let opening = |c: &FixtureConfig| place(&[uses(v.clone(), c.clone())], &stock(), None).unwrap().fixtures[0].opening.unwrap();
    assert!((opening(&c) - 90.0).abs() < EPS, "60 wide stock and 15 a side");
    c.cut = Some(solidcraft_cam_model::JawCut { into: 5.0, clearance: 0.0, to: None });
    assert!((opening(&c) - 80.0).abs() < EPS, "5 further in on each side");
    // The jaws meet when what stands inside the stock takes up its width: their set-back faces
    // and the cut together, and never less for faces standing forward.
    let meet = |inset: f64, into: f64| {
        let mut v = vise();
        v.jaw_sets[0].grip_inset = Some(inset);
        let cut = Some(solidcraft_cam_model::JawCut { into, clearance: 0.0, to: None });
        let p = place(&[uses(v, FixtureConfig { cut, ..c.clone() })], &stock(), None).unwrap();
        p.findings.iter().any(|f| matches!(f, SetupFinding::SoftJaws { what: solidcraft_cam_model::SoftJawNote::TooFarIn { .. }, .. }))
    };
    assert!(!meet(10.0, 15.0) && meet(10.0, 25.0) && meet(-15.0, 35.0));
}

#[test]
fn a_joint_can_say_where_the_vise_stands_across_its_jaws_too() {
    // The stock's sides across the jaws are Y 0 and 60, the fixed jaw's at 60 (its slide runs -Y).
    let at = |def: FixtureDef, y: f64, across: f64, opening: Opening, stock: &Stock| {
        let mut config = config(QuarterTurn::R0, None);
        config.opening = opening;
        let joined = Some(StockJoint { keep_grip: true, across: Some(across), ..joined(0, false, [200.0, y, 0.0], [0.0; 2]) });
        let u = FixtureUse { joined, ..uses(def, config) };
        let p = place(&[u], stock, None).unwrap();
        let misses =
            p.findings.iter().filter_map(|f| if let SetupFinding::JointMisses { miss, .. } = f { Some(*miss) } else { None }).collect::<Vec<_>>();
        (p.fixtures[0].frame.origin[1], p.fixtures[0].opening.unwrap(), misses)
    };
    let auto = place(&[uses(wide_vise(), config(QuarterTurn::R0, None))], &long_stock(), None).unwrap().fixtures[0].clone();
    let (was, width) = (auto.frame.origin[1], auto.opening.unwrap());
    let sigma = vise().slide.unwrap().axis[1].signum();
    let fixed = if sigma > 0.0 { 0.0 } else { 60.0 };
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    // On the fixed jaw's own side: just as it is placed by itself.
    let (y, open, misses) = at(wide_vise(), fixed, 0.0, Opening::ToStock, &long_stock());
    assert!(near(y, was) && near(open, width) && misses.is_empty(), "{y} {open} {misses:?}");
    // 10 mm further from the fixed jaw: the vise moves that way, and its jaw is inside a box.
    let (y, open, misses) = at(wide_vise(), fixed, 10.0, Opening::ToStock, &long_stock());
    assert!(near(y, was + 10.0 * sigma) && near(open, width - 10.0), "{y} {open}");
    assert!(matches!(misses[..], [JointMiss::InStock { by }] if near(by, 10.0)), "{misses:?}");
    // Back off it, and wholly past it: drawn, and said.
    let (_, _, misses) = at(wide_vise(), fixed, -5.0, Opening::ToStock, &long_stock());
    assert!(matches!(misses[..], [JointMiss::OffJaw { by }] if near(by, 5.0)), "{misses:?}");
    let (_, open, misses) = at(wide_vise(), fixed, 80.0, Opening::ToStock, &long_stock());
    assert!(near(open, width) && matches!(misses[..], [JointMiss::OffJaw { by }] if near(by, 20.0)), "{open} {misses:?}");
    // A casting narrower where the jaws are: the opening typed for it is taken as it is.
    let body = Stock::Body { body: "Casting".into(), also: vec![], tenon: None };
    let sized = |across: f64, def: FixtureDef| {
        let mut config = config(QuarterTurn::R0, None);
        config.opening = Opening::Value { mm: 20.0 };
        let j = StockJoint { keep_grip: true, across: Some(across), ..joined(0, false, [200.0, fixed, 0.0], [0.0; 2]) };
        place(&[FixtureUse { joined: Some(j), ..uses(def, config) }], &body, Some(([0.0, 0.0, -30.0], [400.0, 60.0, 0.0]))).unwrap()
    };
    let p = sized(15.0, wide_vise());
    assert!(p.findings.is_empty() && near(p.fixtures[0].opening.unwrap(), 20.0), "{:?}", p.findings);
    assert!(near(p.fixtures[0].frame.origin[1], was + 15.0 * sigma));
    // A self-centering vise: its middle goes there, the jaws close until the far side stops them.
    let mut centering = wide_vise();
    centering.slide.as_mut().unwrap().centering = true;
    let (_, open, misses) = at(centering.clone(), 30.0, 0.0, Opening::ToStock, &long_stock());
    assert!(near(open, width) && misses.is_empty(), "{open} {misses:?}");
    let (_, open, misses) = at(centering.clone(), 30.0, 4.0, Opening::ToStock, &long_stock());
    assert!(near(open, width + 8.0) && matches!(misses[..], [JointMiss::OffJaw { by }] if near(by, 8.0)), "{open} {misses:?}");
    assert!(sized(25.0, centering).findings.is_empty());
}

#[test]
fn each_vise_of_a_run_holds_a_copy_closed_like_the_one_holding_the_stock() {
    // The stock sits in the first vise; the second stands 200 mm along X, the third 400 mm along
    // X turned half round. Both run a copy of the part, so each is closed on its copy just as the
    // first is: same opening, same grip, same parallels, moved to where it stands.
    let c = with_parallels(QuarterTurn::R0, 20.0, 3.0, 5.0);
    let three = [
        used_as("vise", vise(), c.clone(), None),
        used_as("vise-2", vise(), c.clone(), Some(f([240.0, 0.0, -100.0], X, Z))),
        used_as("vise-3", vise(), c, Some(f([440.0, 0.0, -100.0], MX, Z))),
    ];
    let p = place_runs(&three, &stock(), None, &["vise-2".into(), "vise-3".into()]).unwrap();
    // The holder is where it is alone.
    let alone = place(&three[..1], &stock(), None).unwrap();
    assert_eq!(p.fixtures[0], alone.fixtures[0]);
    // Each copy stands at its own place, closed to 60 mm with a 20 mm grip.
    assert_frame(&p.fixtures[1].frame, [240.0, 0.0, -100.0], X);
    assert_frame(&p.fixtures[2].frame, [440.0, 0.0, -100.0], MX);
    for k in 1..3 {
        assert_eq!((p.fixtures[k].opening, p.fixtures[k].grip), (Some(60.0), Some(20.0)), "{}", p.fixtures[k].id);
    }
    let of =
        |id: &str, name: &str| p.bodies.iter().find(|b| b.fixture == id && b.body == name).map(|b| b.frame).unwrap_or_else(|| panic!("{id} {name}"));
    // The moving jaw is 10 mm out along the vise's own +Y, as on the holder at (40, 10, -100).
    assert_frame(&of("vise-2", "Moving"), [240.0, 10.0, -100.0], X);
    assert_frame(&of("vise-3", "Moving"), [440.0, -10.0, -100.0], MX);
    assert_frame(&of("vise-3", "Fixed"), [440.0, 0.0, -100.0], MX);
    assert_eq!(p.bodies.iter().filter(|b| b.body == "Moving").count(), 3, "one moving jaw each, never two");
    // The runs say how each copy of the stock is moved from the one in the first vise.
    assert_eq!(p.runs.iter().map(|r| r.fixture.as_str()).collect::<Vec<_>>(), ["vise-2", "vise-3"]);
    assert_frame(&p.runs[0].motion, [200.0, 0.0, 0.0], X);
    // Half round about the holder's (40, 0): the stock's corner (0, 0) lands on (480, 0).
    assert_frame(&p.runs[1].motion, [480.0, 0.0, 0.0], MX);
    // The parallels go with each copy: the holder's 3 mm one at y 0..3 is at y -3..0 turned.
    let par = |id: &str| p.parallels.iter().filter(|q| q.fixture == id).map(|q| (q.min, q.max)).collect::<Vec<_>>();
    assert_eq!(par("vise").len(), 2);
    let two = par("vise-2");
    assert!(near(two[0].0, [200.0, 0.0, -50.0]) && near(two[0].1, [280.0, 3.0, -30.0]), "{two:?}");
    let three_par = par("vise-3");
    assert!(near(three_par[0].0, [400.0, -3.0, -50.0]) && near(three_par[0].1, [480.0, 0.0, -30.0]), "{three_par:?}");
    assert!(near(three_par[1].0, [400.0, -60.0, -50.0]) && near(three_par[1].1, [480.0, -55.0, -30.0]), "{three_par:?}");
    // Nothing is held twice: each copy has its own stock.
    assert!(!p.findings.iter().any(|x| matches!(x, SetupFinding::StockHeldTwice { .. })), "{:?}", p.findings);

    // Not listed in the run, a vise stands idle as before, at the model's opening.
    let idle = place_runs(&three, &stock(), None, &["vise-3".into()]).unwrap();
    assert_eq!((idle.fixtures[1].opening, idle.fixtures[1].grip), (Some(50.0), None));
    assert_eq!(idle.runs.len(), 1);
    // The holder, an id twice or an id not in the workholding adds nothing.
    let odd = place_runs(&three, &stock(), None, &["vise".into(), "nope".into(), "vise-2".into(), "vise-2".into()]).unwrap();
    assert_eq!(odd.runs.iter().map(|r| r.fixture.as_str()).collect::<Vec<_>>(), ["vise-2"]);
}

#[test]
fn a_run_in_the_vise_on_the_next_station_of_a_riser_is_its_part_moved_there() {
    let set = two_on_a_plate();
    let p = place_runs(&set, &stock(), None, &["vise-2".into()]).unwrap();
    assert!(p.findings.is_empty(), "{:?}", p.findings);
    let (one, two) = (plate().stations[0].origin, plate().stations[1].origin);
    assert_frame(&p.runs[0].motion, [two[0] - one[0], two[1] - one[1], two[2] - one[2]], X);
    assert_eq!((p.fixtures[2].opening, p.fixtures[2].grip), (p.fixtures[1].opening, p.fixtures[1].grip));
}

/// A joint of a fixture's bottom to `target`; `to_stock` to the stock, else to the fixture under it.
fn bottom_to(target: Frame, to_stock: bool) -> PieceJoint {
    let face = || ZeroPick::Stock { geometry: ZeroGeometry::Face { name: "+z".into() } };
    let to = to_stock.then(|| PartPoint { to: face(), facing: face(), near: None, along: X, out: Z });
    PieceJoint { own: f([0.0; 3], X, [0.0, 0.0, -1.0]), to, target, offset: [0.0; 3], angle: 0.0, flip: false }
}

#[test]
fn a_clamp_on_the_part_stays_there_when_another_vise_takes_the_stock() {
    let mut clamp = used_as("clamp", plate(), config(QuarterTurn::R0, None), None);
    clamp.idle = true;
    clamp.joint = Some(bottom_to(f([20.0, 10.0, 0.0], X, Z), true));
    let mut set = vec![
        used_as("vise", vise(), config(QuarterTurn::R0, Some(20.0)), None),
        used_as("vise-2", vise(), config(QuarterTurn::R0, None), Some(f([240.0, 0.0, -100.0], X, Z))),
        clamp,
    ];
    settle(&mut set);
    let moved = hold_stock_in(&set, &stock(), None, "vise-2").unwrap();
    assert_eq!(moved[2], set[2]);
    // What the stock ends up in can't hang on the stock.
    set[1].joint = Some(bottom_to(f([240.0, 0.0, -100.0], X, Z), true));
    settle(&mut set);
    let moved = hold_stock_in(&set, &stock(), None, "vise-2").unwrap();
    assert_eq!((moved[1].at, &moved[1].joint), (None, &None));
}

#[test]
fn a_vise_joined_at_an_odd_angle_gives_its_plate_no_place_on_the_machine() {
    let on = Mount { fixture: "plate".into(), station: 1, turn: QuarterTurn::R0, at: None };
    let mut held = used_as("vise", vise(), FixtureConfig { on: Some(on), ..config(QuarterTurn::R0, Some(20.0)) }, None);
    held.joint = Some(bottom_to(f([10.0, 10.0, 50.0], X, Z), false));
    let mut base = used_as("plate", plate(), config(QuarterTurn::R0, None), None);
    base.idle = true;
    let mut set = vec![base, held];
    for (angle, tilts) in [(0.0, false), (90.0, false), (30.0, true)] {
        if let Some(j) = set[1].joint.as_mut() {
            j.angle = angle;
        }
        settle(&mut set);
        let placed = place(&set, &stock(), None).unwrap();
        assert_eq!(placed.findings.contains(&SetupFinding::JointTiltsTable { fixture: "plate".into() }), tilts, "{angle}: {:?}", placed.findings);
        assert_eq!(offset_on_machine(&set, &placed, "plate", [0.0; 3]).is_none(), tilts, "{angle}");
    }
}
