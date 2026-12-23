//! Placing workholding around fixed stock: hand-made fixtures, every frame worked out by hand.

use solidcraft_cam_fixture::{PlaceError, Placement, place};
use solidcraft_cam_model::{
    DovetailRule, FixtureConfig, FixtureDef, FixtureKind, FixturePart, FixtureUse, Frame, JawSet, ModelRef, Mount, Opening, Parallels, PartRole,
    QuarterTurn, Seat, SetupFinding, Slide, Stock, StockAxis, Tenon,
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
        slide: Some(Slide { axis: Y, model_opening: 50.0, open_max: 200.0 }),
        jaw_sets: vec![JawSet { name: "soft".into(), fixed_bodies: vec!["SoftFixed".into()], moving_bodies: vec!["SoftMoving".into()], seat: None }],
        seat: Some(Seat { frame: f([0.0, 0.0, 50.0], X, Z), jaw_height: 40.0, jaw_width: None }),
        mounts: vec![],
        stations: vec![],
        min_grip: Some(5.0),
        dovetail: None,
        configs: vec![],
        datums: vec![],
    }
}

/// A plate with four stations 100 mm apart along X, 25 mm up.
fn plate() -> FixtureDef {
    FixtureDef {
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
    }
}

/// A dovetail fixture: floor 20 mm up, the fixed jaw meeting the tenon on y = 0, 4 mm jaws at 20°,
/// opening along +Y from 20 mm (drawn) to 40 mm; tenons 10 to 40 mm wide.
fn dovetail() -> FixtureDef {
    FixtureDef {
        id: "dovetail".into(),
        name: "Dovetail".into(),
        kind: FixtureKind::Dovetail,
        source: "hand-made test dovetail fixture".into(),
        model: ModelRef { path: "dovetail.step".into(), sha256: "2".repeat(64) },
        parts: vec![
            FixturePart { name: "body".into(), bodies: vec!["Body".into()], role: PartRole::FixedJaw },
            FixturePart { name: "jaw".into(), bodies: vec!["Jaw".into()], role: PartRole::MovingJaw },
        ],
        slide: Some(Slide { axis: Y, model_opening: 20.0, open_max: 40.0 }),
        jaw_sets: vec![],
        seat: Some(Seat { frame: f([0.0, 0.0, 20.0], X, Z), jaw_height: 4.0, jaw_width: None }),
        mounts: vec![],
        stations: vec![],
        min_grip: None,
        dovetail: Some(DovetailRule { angle: 20f64.to_radians(), height: 4.0, width_min: 10.0, width_max: 40.0 }),
        configs: vec![],
        datums: vec![],
    }
}

fn config(turn: QuarterTurn, grip: Option<f64>) -> FixtureConfig {
    FixtureConfig { name: String::new(), jaw_set: None, opening: Opening::ToStock, grip, turn, on: None, parallels: None }
}

fn uses(def: FixtureDef, config: FixtureConfig) -> FixtureUse {
    FixtureUse { id: String::new(), def, config, at: None }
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
    c.on = Some(Mount { fixture: "plate".into(), station: 3, turn: QuarterTurn::R270 });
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
    let body_stock = Stock::Body { body: "Casting".into() };
    assert!(place(&[uses(vise(), config(QuarterTurn::R0, None))], &body_stock, None).is_err());
    let p = place(&[uses(vise(), config(QuarterTurn::R0, None))], &body_stock, Some(([0.0, 0.0, -30.0], [80.0, 60.0, 0.0]))).unwrap();
    assert_frame(&p.fixtures[0].frame, [40.0, 0.0, -80.0], X);
}

#[test]
fn a_plate_with_nothing_on_it_stands_where_its_place_says() {
    let mut u = uses(plate(), config(QuarterTurn::R0, None));
    u.at = Some(f([5.0, 6.0, -200.0], Y, Z));
    let p = place(&[u], &stock(), None).unwrap();
    assert_frame(&p.fixtures[0].frame, [5.0, 6.0, -200.0], Y);
}

#[test]
fn a_riser_picked_alone_stands_square_under_the_stock_never_refused() {
    // Station 1 is 25 mm up at the plate's origin: it lands at the middle of the stock's bottom
    // (40, 30, -30), so the plate's frame is 25 mm below that.
    let p = place(&[uses(plate(), config(QuarterTurn::R0, None))], &stock(), None).unwrap();
    assert_frame(&p.fixtures[0].frame, [40.0, 30.0, -55.0], X);
    assert_eq!(body(&p, "Plate").origin, p.fixtures[0].frame.origin);
    // A body stock with no box gives nowhere to put it: refused, as any placement by the stock is.
    assert!(place(&[uses(plate(), config(QuarterTurn::R0, None))], &Stock::Body { body: "Casting".into() }, None).is_err());
}

#[test]
fn wrong_references_are_refused_by_name() {
    let refused = |w: Vec<FixtureUse>| -> String { place(&w, &stock(), None).map(|_| ()).unwrap_err().0 };
    let mut c = config(QuarterTurn::R0, None);
    c.jaw_set = Some("hard".into());
    assert!(refused(vec![uses(vise(), c)]).contains("no jaw set `hard`"));
    let mut c = config(QuarterTurn::R0, None);
    c.on = Some(Mount { fixture: "plate".into(), station: 5, turn: QuarterTurn::R0 });
    assert!(refused(vec![uses(plate(), config(QuarterTurn::R0, None)), uses(vise(), c)]).contains("no station 5"));
    let mut c = config(QuarterTurn::R0, None);
    c.on = Some(Mount { fixture: "vise".into(), station: 1, turn: QuarterTurn::R0 });
    assert!(refused(vec![uses(vise(), c)]).contains("itself"));
    let mut bare = plate();
    bare.stations.clear();
    assert!(refused(vec![uses(bare, config(QuarterTurn::R0, None))]).contains("Plate doesn't hold the stock and nothing stands on it"));
    assert!(refused(vec![uses(vise(), config(QuarterTurn::R0, None)), uses(vise(), config(QuarterTurn::R0, None))]).contains("twice"));
    // Two vises on one plate that would put it in two places.
    let mut a = uses(vise(), config(QuarterTurn::R0, None));
    a.config.on = Some(Mount { fixture: "plate".into(), station: 1, turn: QuarterTurn::R0 });
    let mut b = uses(vise(), config(QuarterTurn::R0, None));
    b.def.id = "vise2".into();
    b.config.on = Some(Mount { fixture: "plate".into(), station: 2, turn: QuarterTurn::R0 });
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
        d.slide = Some(Slide { axis: [0.0, v, 0.0], model_opening: v, open_max: v });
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
        with_parallels(QuarterTurn::R0, 40.0, 3.0, 5.0),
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
