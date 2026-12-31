//! Soft jaws as blanks of their own size: made-up jaws, every place worked out by hand.

use solidcraft_cam_fixture::pair::without_picks;
use solidcraft_cam_fixture::soft_blank::{blank_set, blanks_of, block, fit_blanks, own_jaw};
use solidcraft_cam_fixture::zero_places::{self, VisePlace};
use solidcraft_cam_fixture::{Placement, check_fixture, place};
use solidcraft_cam_model::{
    FixtureDef, FixtureKind, FixturePart, FixtureUse, Frame, JawBlank, ModelRef, OwnJaw, Parallels, PartRole, Seat, SetupFinding, Slide, Stock,
};

const EPS: f64 = 1e-9;

/// Jaws 40 high from 50 up, 15 thick and 150 wide, drawn 50 open; they open 80.
fn vise(centering: bool) -> FixtureUse {
    let part = |name: &str, bodies: &[&str], role| FixturePart { name: name.into(), bodies: bodies.iter().map(|b| (*b).to_string()).collect(), role };
    let def = FixtureDef {
        proshop: None,
        id: "vise".into(),
        name: "Vise".into(),
        kind: FixtureKind::Vise,
        source: "made-up vise".into(),
        model: ModelRef { path: "vise.step".into(), sha256: "0".repeat(64) },
        parts: vec![
            part("body", &["Body"], PartRole::Base),
            part("fixed", &["Fixed", "Screw"], PartRole::FixedJaw),
            part("moving", &["Moving", "Slide block"], PartRole::MovingJaw),
        ],
        slide: Some(Slide { axis: [0.0, 1.0, 0.0], model_opening: 50.0, open_max: 80.0, centering }),
        jaw_sets: vec![],
        seat: Some(Seat { frame: Frame { origin: [0.0, 0.0, 50.0], ..Frame::IDENTITY }, jaw_height: 40.0, jaw_width: Some(150.0) }),
        mounts: vec![],
        stations: vec![],
        min_grip: None,
        dovetail: None,
        configs: vec![],
        datums: vec![],
        nickname: None,
    };
    serde_json::from_value(serde_json::json!({ "id": "v", "def": def, "config": { "name": "" } })).unwrap()
}

fn own(takes: &[&str]) -> OwnJaw {
    OwnJaw { back: 15.0, bottom: 0.0, height: 40.0, width: 150.0, middle: 0.0, takes: takes.iter().map(|t| (*t).to_string()).collect() }
}

fn blank(size: [f64; 3], takes: &[&str]) -> JawBlank {
    JawBlank { thickness: size[0], height: size[1], width: size[2], own: Some(own(takes)) }
}

fn on(u: &mut FixtureUse, sizes: [[f64; 3]; 2]) {
    let name = fit_blanks(&mut u.def, &[blank(sizes[0], &["Fixed", "Screw"]), blank(sizes[1], &["Moving"])]).unwrap();
    u.config.jaw_set = Some(name);
    check_fixture(&u.def).unwrap();
}

/// 100 long, 60 between the jaws, 30 high.
fn placed(u: &FixtureUse) -> Placement {
    place(std::slice::from_ref(u), &Stock::Box { min: [0.0; 3], max: [100.0, 60.0, 30.0], tenon: None }, None).unwrap()
}

/// Where the face of each blank stands across the jaws, and its bottom and top, once placed.
fn faces(u: &FixtureUse, p: &Placement) -> [[f64; 3]; 2] {
    let set = u.def.jaw_sets.iter().find(|j| Some(&j.name) == u.config.jaw_set.as_ref()).unwrap();
    [(false, "Fixed"), (true, "Moving")].map(|(moving, body)| {
        let (corner, [_, up, _]) = block(&u.def, set, moving).unwrap();
        let at = p.bodies.iter().find(|b| b.body == body).unwrap().frame.origin;
        [corner.y + at[1], corner.z + at[2], corner.z + up.z + at[2]]
    })
}

/// A size nobody typed: an inch thick, the hard jaw's height up to the next half inch, its width.
#[test]
fn the_usual_blank_is_an_inch_thick_and_a_half_inch_size_tall() {
    let set = blank_set(&vise(false).def, &[blank([0.0; 3], &["Fixed"]), blank([0.0; 3], &["Moving"])]).unwrap();
    for b in blanks_of(&set).unwrap() {
        assert!((b.thickness - 25.4).abs() < EPS && (b.height - 50.8).abs() < EPS && (b.width - 150.0).abs() < EPS, "{b:?}");
    }
    // A jaw already that tall stays so, and a thicker one is never made thinner.
    let tall = OwnJaw { back: 30.0, height: 50.8, ..own(&["Fixed"]) };
    let set = blank_set(
        &vise(false).def,
        &[JawBlank { own: Some(tall.clone()), ..JawBlank::default() }, JawBlank { own: Some(tall), ..JawBlank::default() }],
    );
    let b = blanks_of(set.as_ref().unwrap()).unwrap()[0].clone();
    assert!((b.thickness - 30.0).abs() < EPS && (b.height - 50.8).abs() < EPS, "{b:?}");
}

#[test]
fn thicker_blanks_close_on_the_stock_and_open_the_vise_further() {
    for centering in [false, true] {
        let mut u = vise(centering);
        on(&mut u, [[25.0, 50.0, 150.0]; 2]);
        let p = placed(&u);
        // Each face stands 10 in front of the hard jaw's, so the hard jaws would be 80 apart.
        assert!((p.fixtures[0].opening.unwrap() - 80.0).abs() < EPS, "{:?}", p.fixtures);
        assert!(p.findings.is_empty(), "{:?}", p.findings);
        // 30 high stock in jaws 50 high grips all of it: the jaws' bottom is the stock's less 20.
        let [f, m] = faces(&u, &p);
        assert!((f[0] - 0.0).abs() < EPS && (m[0] - 60.0).abs() < EPS, "{f:?} {m:?}");
        assert!((f[2] - f[1] - 50.0).abs() < EPS);
        // A little thicker, and the vise can't open that far: said, as for any stock too wide.
        on(&mut u, [[25.5, 50.0, 150.0]; 2]);
        assert!(placed(&u).findings.iter().any(|f| matches!(f, SetupFinding::OpeningOutOfRange { .. })));
    }
}

/// Everything that reads where the jaws' faces and tops are has the blank's, not the hard jaw's.
#[test]
fn the_grip_the_parallels_and_a_zero_on_the_fixed_jaw_go_by_the_blank() {
    let mut u = vise(false);
    on(&mut u, [[25.0, 50.0, 150.0]; 2]);
    let bottom = |u: &FixtureUse| faces(u, &placed(u))[0][1];
    u.def.min_grip = Some(3.0);
    // Half of a blank 50 high.
    u.config.grip = Some(25.0);
    assert!((bottom(&u) + 25.0).abs() < EPS && placed(&u).findings.is_empty(), "{:?}", placed(&u).findings);
    u.config.grip = Some(1.0);
    assert!(placed(&u).findings.iter().any(|f| matches!(f, SetupFinding::GripTooShallow { .. })));
    u.config.grip = None;
    // 45 high parallels carry the stock past the hard jaw's top; the blank still grips 5 of it.
    let p = Parallels { height: 45.0, fixed_thickness: 5.0, moving_thickness: 5.0, length: None };
    u.config.parallels = Some(p);
    assert!((bottom(&u) + 45.0).abs() < EPS && placed(&u).findings.is_empty(), "{:?}", placed(&u).findings);
    u.config.parallels = Some(Parallels { height: 55.0, ..p });
    assert!(!placed(&u).findings.is_empty(), "over the blank's top");
    u.config.parallels = None;
    let p = placed(&u);
    let zero = zero_places::at(std::slice::from_ref(&u), &p, "v", VisePlace::FixedJaw).unwrap();
    assert!(zero.point[1].abs() < EPS, "on the blank's face, against the stock: {zero:?}");
    // The library's vise is the same one, whatever is on it here.
    assert_eq!(*without_picks(&u.def), FixtureDef { min_grip: Some(3.0), ..vise(false).def });
}

/// Each side its own size: both faces still meet the stock, and it is held as high as the lower goes.
#[test]
fn two_blanks_of_different_sizes_both_meet_the_stock() {
    for centering in [false, true] {
        let mut u = vise(centering);
        on(&mut u, [[20.0, 50.0, 150.0], [17.0, 45.0, 100.0]]);
        let p = placed(&u);
        let [f, m] = faces(&u, &p);
        assert!((f[0] - 0.0).abs() < EPS && (m[0] - 60.0).abs() < EPS, "{f:?} {m:?}");
        assert!((f[1] - m[1]).abs() < EPS, "both on the vise's floor");
        let seat = u.def.jaw_sets[0].seat.unwrap();
        assert_eq!((seat.jaw_height, seat.jaw_width), (45.0, Some(100.0)));
    }
}

/// The hard jaw comes off with its screws; what it bolts onto stays.
#[test]
fn the_hard_jaw_is_told_from_its_screws_and_what_is_behind_it() {
    let at = |n: &str, e: [[f64; 2]; 3]| (n.to_string(), e);
    let jaw = at("Plate", [[0.0, 15.0], [0.0, 40.0], [-75.0, 75.0]]);
    let screw = at("Screw", [[2.0, 40.0], [20.0, 30.0], [40.0, 50.0]]);
    let behind = at("Block", [[15.0, 90.0], [-20.0, 38.0], [-70.0, 70.0]]);
    let got = own_jaw(&[behind.clone(), screw, jaw.clone()], 40.0).unwrap();
    assert_eq!(got.takes, ["Plate", "Screw"]);
    assert_eq!((got.back, got.bottom, got.height, got.width, got.middle), (15.0, 0.0, 40.0, 150.0, 0.0));
    assert_eq!(own_jaw(&[behind], 40.0), None, "nothing at the face");
}

#[test]
fn sizes_nobody_can_make_are_refused_in_words() {
    let mut u = vise(false);
    on(&mut u, [[25.0, 50.0, 150.0]; 2]);
    let ok = u.def.clone();
    for bad in [-1.0, f64::NAN, f64::INFINITY, 1e12] {
        let mut def = ok.clone();
        def.jaw_sets[0].pair.as_mut().unwrap().blank.as_mut().unwrap()[0].thickness = bad;
        assert!(check_fixture(&def).is_err(), "{bad}");
    }
    // A made-up vise with its jaws in one piece with its body.
    ok.parts.iter().for_each(|p| assert!(!p.bodies.is_empty()));
    let one = FixtureDef { parts: vec![ok.parts[0].clone()], jaw_sets: vec![], ..ok };
    assert!(blank_set(&one, &[JawBlank::default(), JawBlank::default()]).is_err());
}
