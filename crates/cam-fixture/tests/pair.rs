//! Two different jaws on one vise: hand-made jaws, every place worked out by hand.

use solidcraft_cam_fixture::pair::{NotCut, STEP, fit_step, halves, pair, picked, put_on, sides_of, step_cut, without_picks, words};
use solidcraft_cam_fixture::{Placement, check_fixture, place};
use solidcraft_cam_model::{
    DovetailRule, FixtureDef, FixtureKind, FixturePart, FixtureUse, Frame, JawGrip, JawMix, JawSet, ModelRef, PartRole, Seat, SetupFinding, Slide,
    Stock, StockAxis, Tenon,
};

const EPS: f64 = 1e-9;
const Y: [f64; 3] = [0.0, 1.0, 0.0];

fn up_at(y: f64, z: f64) -> Frame {
    Frame { origin: [0.0, y, z], ..Frame::IDENTITY }
}

fn file(name: &str) -> ModelRef {
    ModelRef { path: name.into(), sha256: "0".repeat(64) }
}

fn set(name: &str, model: Option<&str>, grips: JawGrip, seat: (f64, f64), inset: f64) -> JawSet {
    JawSet {
        name: name.into(),
        fixed_bodies: vec![format!("{name} A")],
        moving_bodies: vec![format!("{name} B")],
        seat: Some(Seat { frame: up_at(0.0, seat.0), jaw_height: seat.1, jaw_width: None }),
        grips,
        model: model.map(file),
        frame: model.map(|_| Frame::IDENTITY),
        replaces: vec!["Fixed".into(), "Moving".into()],
        grip_inset: Some(inset),
        pair: None,
    }
}

/// Jaws 40 mm high from 50 mm up, drawn 50 mm open. Its lips are 2.5 mm deep and in, its steps are
/// 20 mm up and stand 5 mm forward.
fn vise(centering: bool) -> FixtureUse {
    let rule = |angle: f64| JawGrip::Dovetail { rule: DovetailRule { angle, height: 3.0, width_min: 10.0, width_max: 90.0 } };
    let def = FixtureDef {
        proshop: None,
        id: "vise".into(),
        name: "Vise".into(),
        kind: FixtureKind::Vise,
        source: "hand-made test vise".into(),
        model: file("vise.step"),
        parts: vec![
            FixturePart { name: "body".into(), bodies: vec!["Body".into()], role: PartRole::Base },
            FixturePart { name: "fixed".into(), bodies: vec!["Fixed".into()], role: PartRole::FixedJaw },
            FixturePart { name: "moving".into(), bodies: vec!["Moving".into()], role: PartRole::MovingJaw },
        ],
        slide: Some(Slide { axis: Y, model_opening: 50.0, open_max: 200.0, centering }),
        jaw_sets: vec![
            set("lip", Some("lip.step"), JawGrip::Gripper, (87.5, 2.5), 2.5),
            set("step", Some("step.step"), JawGrip::Plain, (70.0, 20.0), -5.0),
            set("dove", None, rule(0.2), (87.0, 3.0), 0.0),
            set("dove 2", None, rule(0.5), (87.0, 3.0), 0.0),
            set("high", None, JawGrip::Plain, (95.0, 10.0), 0.0),
        ],
        seat: Some(Seat { frame: up_at(0.0, 50.0), jaw_height: 40.0, jaw_width: Some(150.0) }),
        mounts: vec![],
        stations: vec![],
        min_grip: Some(3.0),
        dovetail: None,
        configs: vec![],
        datums: vec![],
        nickname: None,
    };
    serde_json::from_value(serde_json::json!({"def": def, "config": {}})).unwrap()
}

fn placed(u: &FixtureUse) -> Placement {
    place(std::slice::from_ref(u), &Stock::Box { min: [0.0; 3], max: [100.0, 60.0, 30.0], tenon: None }, None).unwrap()
}

/// Where `body` went from where its model draws it, and the file it is of.
fn at(p: &Placement, body: &str) -> ([f64; 3], Option<String>) {
    let b = p.bodies.iter().find(|b| b.body == body).unwrap_or_else(|| panic!("no {body} in {:?}", p.bodies));
    (b.frame.origin, b.model.as_ref().map(|m| m.path.clone()))
}

fn near(a: [f64; 3], b: [f64; 3]) {
    assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() < EPS), "{a:?} is not {b:?}");
}

fn mixes(p: &Placement) -> Vec<JawMix> {
    p.findings.iter().filter_map(|f| if let SetupFinding::JawsMixed { what, .. } = f { Some(*what) } else { None }).collect()
}

/// The lip's tip is on the stock's near side, the plain jaw's face flat on its far side, and the
/// stock sits on the lip.
#[test]
fn a_lip_on_one_side_and_the_vises_own_jaw_on_the_other() {
    let mut u = vise(false);
    assert!(put_on(&mut u, Some("lip"), None));
    let p = placed(&u);
    // The lip's floor, 87.5 up, is under the stock at 0; its jaw face is 2.5 inside the stock.
    near(at(&p, "Body").0, [50.0, 2.5, -87.5]);
    assert_eq!(at(&p, "lip A"), (at(&p, "Body").0, Some("lip.step".into())));
    // Open 57.5, drawn at 50: the moving face, at 50 in the model, is at 60.
    assert_eq!(p.fixtures[0].opening, Some(57.5));
    near(at(&p, "Moving").0, [50.0, 10.0, -87.5]);
    assert!(p.bodies.iter().all(|b| b.body != "Fixed" && b.body != "lip B"), "{:?}", p.bodies);
    // Held by the lip's 2.5: less than the vise's least, said by the jaw that has less.
    assert_eq!(p.fixtures[0].grip, Some(2.5));
    assert!(p.findings.iter().any(|f| matches!(f, SetupFinding::GripTooShallow { grip, .. } if *grip == 2.5)), "{:?}", p.findings);
    assert_eq!(mixes(&p), [JawMix::LipOnOneSide]);
    assert!(p.findings.iter().filter(|f| matches!(f, SetupFinding::JawsMixed { .. })).all(|f| !f.is_red()));
}

/// Self-centering: each jaw's own face still meets the stock, so the middle between the jaws is
/// off the stock's middle by half of what they differ.
#[test]
fn two_jaws_of_two_files_on_a_centering_vise() {
    let mut u = vise(true);
    assert!(put_on(&mut u, Some("step"), Some("lip")));
    let p = placed(&u);
    // The step stands 5 forward, so its jaw face is at -5; the lip's is 2.5 inside, at 57.5.
    assert_eq!(p.fixtures[0].opening, Some(62.5));
    assert_eq!(at(&p, "step A"), ([50.0, 20.0, -87.5], Some("step.step".into())));
    assert_eq!(at(&p, "lip B"), ([50.0, 32.5, -87.5], Some("lip.step".into())));
    assert!(p.bodies.iter().all(|b| b.body != "Fixed" && b.body != "Moving"));
    assert_eq!(words(&u, &u.def.jaw_sets[5]).as_deref(), Some("-Y jaw: step, +Y jaw: lip"));
}

/// The same jaws on both sides are that jaw set, as ever, and the vise's own on both are its own.
#[test]
fn the_same_jaws_on_both_sides_are_no_pick_of_two() {
    let mut u = vise(false);
    let was = u.def.clone();
    assert_eq!(picked(&u), None, "the stock picks");
    assert!(put_on(&mut u, Some("lip"), Some("step")));
    assert_eq!(picked(&u), Some([Some("lip"), Some("step")]));
    assert_eq!(u.def.jaw_sets.len(), was.jaw_sets.len() + 1);
    assert_eq!(*without_picks(&u.def), was);
    assert!(put_on(&mut u, Some("step"), Some("step")));
    assert_eq!((picked(&u), &u.def), (Some([Some("step"); 2]), &was));
    assert!(put_on(&mut u, None, None));
    assert_eq!((picked(&u), &u.def), (Some([None, None]), &was));
    assert!(!put_on(&mut u, Some("gone"), None) && !put_on(&mut u, Some("gone"), Some("gone")));
    assert_eq!((picked(&u), &u.def), (Some([None, None]), &was), "nothing changed");
}

/// Dovetail against anything else is red, and so are two that don't match or can't meet.
#[test]
fn jaws_that_cannot_hold_together_are_red() {
    let said = |fixed, moving| {
        let mut u = vise(false);
        assert!(put_on(&mut u, fixed, moving));
        let p = placed(&u);
        let red = p.findings.iter().any(|f| matches!(f, SetupFinding::JawsMixed { .. }) && f.is_red());
        (mixes(&p), red)
    };
    assert_eq!(said(Some("dove"), Some("lip")), (vec![JawMix::DovetailOnOneSide, JawMix::Floors { by: 0.5 }], true));
    assert_eq!(said(Some("dove"), Some("dove 2")), (vec![JawMix::DovetailsDiffer], true));
    // The high jaw's floor is 5 over the top of the vise's own.
    assert_eq!(said(None, Some("high")), (vec![JawMix::NoneHeld], true));
    // Two flat jaws with two floors: on the higher one, a plain line.
    assert_eq!(said(None, Some("step")), (vec![JawMix::Floors { by: 20.0 }], false));
}

/// A pick is made again from the library's jaws as they are now.
#[test]
fn a_pick_follows_the_library() {
    let mut u = vise(false);
    assert!(put_on(&mut u, Some("lip"), None));
    let [fixed, moving] = sides_of(&u.def, u.config.jaw_set.as_deref()).map(|n| n.map(str::to_string));
    u.def = vise(false).def;
    u.def.jaw_sets[0] = set("lip", Some("lip.step"), JawGrip::Gripper, (86.0, 4.0), 2.5);
    assert!(put_on(&mut u, fixed.as_deref(), moving.as_deref()));
    assert_eq!(placed(&u).fixtures[0].grip, Some(4.0));
}

/// Jaws a person picked stay on dovetail stock, and are said not to be dovetail jaws.
#[test]
fn picked_jaws_stay_on_dovetail_stock_in_red() {
    let said = |height, fixed, moving| {
        let tenon = Tenon { along: StockAxis::X, width: 40.0, height, angle: 0.2 };
        let stock = Stock::Box { min: [0.0; 3], max: [100.0, 60.0, 30.0], tenon: Some(tenon) };
        let mut u = vise(false);
        assert!(put_on(&mut u, fixed, moving));
        let p = place(std::slice::from_ref(&u), &stock, None).unwrap();
        assert_eq!(p.fixtures[0].jaw_set, u.config.jaw_set);
        p.findings.iter().filter(|f| matches!(f, SetupFinding::TenonDoesNotFit { .. }) && f.is_red()).count()
    };
    // Shorter than the lip's 2.5: a taller one stands on the jaws' floor, which is a line of its own.
    assert_eq!((said(2.0, Some("lip"), Some("lip")), said(2.0, Some("lip"), None), said(2.0, None, None)), (1, 1, 1));
    assert_eq!((said(3.0, Some("dove"), Some("dove")), said(3.0, Some("dove"), None)), (0, 0), "the second says so itself");
}

/// For what reads one file at a time: each side by itself, with only what it takes the place of.
#[test]
fn a_pick_comes_apart_into_its_sides() {
    let def = vise(false).def;
    let two = pair(&def, Some("lip"), Some("step")).unwrap();
    assert_eq!(two.side_of("lip A", Some(&file("lip.step"))), Some(false));
    assert_eq!(two.side_of("step B", Some(&file("step.step"))), Some(true));
    assert_eq!(two.side_of("step B", Some(&file("lip.step"))), None);
    let sides = halves(&def, &two);
    let said: Vec<_> = sides.iter().map(|s| (s.name.as_str(), &s.fixed_bodies[..], &s.moving_bodies[..], &s.replaces[..])).collect();
    assert_eq!(
        said,
        [
            ("lip", &["lip A".to_string()][..], &[][..], &["Fixed".to_string()][..]),
            ("step", &[][..], &["step B".to_string()][..], &["Moving".to_string()][..])
        ]
    );
    assert_eq!(halves(&def, &def.jaw_sets[0]), [def.jaw_sets[0].clone()]);
}

/// A vise the library lists no gripper jaws for.
fn plain_vise(centering: bool) -> FixtureUse {
    let mut u = vise(centering);
    u.def.jaw_sets.retain(|j| j.grips.is_plain());
    u
}

fn step_on(u: &mut FixtureUse) -> JawSet {
    let name = fit_step(&mut u.def).unwrap();
    u.config.jaw_set = Some(name.clone());
    u.def.jaw_sets.iter().find(|j| j.name == name).unwrap().clone()
}

/// The step's floor is .095 in under the jaws' top, and its edge .110 in behind their face: the
/// stock stands on the one and is held by the other, in the vise's own jaws.
#[test]
fn a_gripper_step_in_the_vises_own_jaws_holds_square_stock() {
    for centering in [false, true] {
        let mut u = plain_vise(centering);
        let set = step_on(&mut u);
        let p = placed(&u);
        assert_eq!(p.fixtures[0].jaw_set.as_deref(), Some("Gripper step"));
        assert_eq!(p.fixtures[0].grip, Some(STEP.deep));
        assert!((p.fixtures[0].opening.unwrap() - (60.0 - 2.0 * STEP.back)).abs() < EPS, "{:?}", p.fixtures);
        // The jaws' top, 90 up in the model, is the step's depth over the stock's bottom.
        assert!((at(&p, "Body").0[2] - (STEP.deep - 90.0)).abs() < EPS);
        let mut slants = Vec::new();
        for (moving, body, face, side) in [(false, "Fixed", 0.0, 0.0), (true, "Moving", 50.0, 60.0)] {
            let (b, file) = at(&p, body);
            assert_eq!(file, None);
            let cut = step_cut(&u.def, &set, moving, 1.0).unwrap();
            let face = if centering { face - 25.0 } else { face };
            near([cut.at.x, cut.at.y, cut.at.z], [0.0, face, 90.0 - STEP.deep]);
            // The edge, where the jaw stands now, is on the stock's side.
            let edge = cut.at + cut.into * cut.corners[2][0] + cut.up * cut.corners[2][1];
            assert!((b[1] + edge.y - side).abs() < EPS, "{body}: {}", b[1] + edge.y);
            slants.push(cut.corners[1][0] - cut.corners[2][0] - cut.corners[2][1]);
        }
        assert!(slants.iter().all(|s| s.abs() < EPS), "45 degrees: {slants:?}");
        assert!(mixes(&p).is_empty());
    }
}

/// The same jaws hold dovetail stock by its slants, with nobody picking anything again.
#[test]
fn a_gripper_step_holds_a_dovetail_by_its_slants() {
    let tenon = Tenon { width: 40.0, height: 2.032, angle: std::f64::consts::FRAC_PI_4, along: StockAxis::X };
    let stock = Stock::Box { min: [0.0; 3], max: [100.0, 60.0, 30.0], tenon: Some(tenon) };
    let mut u = plain_vise(true);
    step_on(&mut u);
    let p = place(std::slice::from_ref(&u), &stock, None).unwrap();
    assert_eq!(p.fixtures[0].jaw_set.as_deref(), Some("Gripper step, dovetail"));
    // The edges meet the tenon at its top, 40 wide, level with the jaws' top.
    assert!((p.fixtures[0].opening.unwrap() - (40.0 - 2.0 * STEP.back)).abs() < EPS);
    assert!((at(&p, "Body").0[2] - (2.032 - 90.0)).abs() < EPS);
    assert!(p.findings.iter().all(|f| !f.is_red()), "{:?}", p.findings);
}

#[test]
fn a_step_stays_in_the_setup_and_comes_off_with_the_next_pick() {
    let mut u = plain_vise(false);
    let set = step_on(&mut u);
    check_fixture(&u.def).unwrap();
    assert!(without_picks(&u.def).jaw_sets.iter().all(|j| j.pair.is_none()));
    assert!(halves(&u.def, &set).is_empty(), "no file of its own");
    let said = words(&u, &set).unwrap();
    assert!(said.contains("0.095") && said.contains("0.11"), "{said}");
    let saved: JawSet = serde_json::from_str(&serde_json::to_string(&set).unwrap()).unwrap();
    assert_eq!(saved, set);
    assert!(put_on(&mut u, None, None));
    assert!(u.def.jaw_sets.iter().all(|j| j.pair.is_none()));
}

#[test]
fn a_jaw_in_one_piece_with_the_vise_takes_no_step() {
    let mut u = plain_vise(false);
    u.def.parts[1].role = PartRole::Base;
    assert_eq!(fit_step(&mut u.def), Err(NotCut::OnePiece));
    let mut u = plain_vise(false);
    u.def.seat.as_mut().unwrap().jaw_height = STEP.deep;
    assert_eq!(fit_step(&mut u.def), Err(NotCut::TooLow));
    u.def.seat = None;
    assert_eq!(fit_step(&mut u.def), Err(NotCut::NoSeat));
    assert!(u.def.jaw_sets.iter().all(|j| j.pair.is_none()));
}
