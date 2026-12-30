//! The places on a vise a zero goes on, worked out from its seat, slide and jaws.

use solidcraft_cam_fixture::place;
use solidcraft_cam_fixture::zero_places::{PlaneAt, VisePlace, at, places_of};
use solidcraft_cam_model::{
    FixtureConfig, FixtureDef, FixtureKind, FixtureUse, Frame, JawGrip, JawSet, ModelRef, Opening, Parallels, QuarterTurn, Seat, Slide, Stock,
};

const X: [f64; 3] = [1.0, 0.0, 0.0];
const Z: [f64; 3] = [0.0, 0.0, 1.0];

fn seat(up: f64, jaw_height: f64) -> Seat {
    Seat { frame: Frame { origin: [0.0, 0.0, up], x_axis: X, z_axis: Z }, jaw_height, jaw_width: Some(120.0) }
}

/// The bed of the jaws 50 mm up, jaws 40 high, the fixed jaw's face on y = 0.
fn vise(centering: bool) -> FixtureDef {
    FixtureDef {
        proshop: None,
        id: "vise".into(),
        name: "Vise".into(),
        kind: FixtureKind::Vise,
        source: "test".into(),
        model: ModelRef { path: "vise.step".into(), sha256: "0".repeat(64) },
        parts: vec![],
        slide: Some(Slide { axis: [0.0, 1.0, 0.0], model_opening: 50.0, open_max: 200.0, centering }),
        jaw_sets: vec![],
        seat: Some(seat(50.0, 40.0)),
        mounts: vec![],
        stations: vec![],
        min_grip: None,
        dovetail: None,
        configs: vec![],
        datums: vec![],
        nickname: None,
    }
}

fn config() -> FixtureConfig {
    FixtureConfig {
        name: String::new(),
        jaw_set: None,
        plain_jaws: false,
        gripper: false,
        opening: Opening::ToStock,
        grip: Some(10.0),
        turn: QuarterTurn::R0,
        on: None,
        parallels: None,
        cut: None,
        reversed: None,
    }
}

/// `which` of the vise round a 100 x 60 x 30 block with its low corner at 10, 20, -30.
fn found(def: FixtureDef, config: FixtureConfig, which: VisePlace) -> Option<PlaneAt> {
    let stock = Stock::Box { min: [10.0, 20.0, -30.0], max: [110.0, 80.0, 0.0], tenon: None };
    let uses =
        [FixtureUse { id: "main".into(), def, config, at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None }];
    at(&uses, &place(&uses, &stock, None).unwrap(), "main", which)
}

/// The place's distance along its normal's axis, `k`, and that it faces along it.
fn on(p: Option<PlaneAt>, k: usize) -> f64 {
    let p = p.unwrap();
    assert!((p.normal[k].abs() - 1.0).abs() < 1e-9, "{p:?}");
    p.point[k]
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

#[test]
fn a_vise_the_library_names_nothing_on_has_its_bed_jaw_face_and_center() {
    assert_eq!(places_of(&vise(false)), [VisePlace::Bed, VisePlace::FixedJaw, VisePlace::Width, VisePlace::JawTop]);
    let of = |which| found(vise(false), config(), which);
    // 10 deep in jaws 40 high: the bed is 30 under the stock's bottom.
    assert!(near(on(of(VisePlace::Bed), 2), -60.0));
    assert!(near(on(of(VisePlace::JawTop), 2), -20.0));
    assert!(near(on(of(VisePlace::FixedJaw), 1), 20.0));
    assert!(near(on(of(VisePlace::Width), 0), 60.0));
    assert_eq!(of(VisePlace::Between), None);
    // On parallels the bed is as far down as they are high.
    let parallels = Some(Parallels { height: 32.5, fixed_thickness: 3.0, moving_thickness: 3.0, length: None });
    assert!(near(on(found(vise(false), FixtureConfig { grip: None, parallels, ..config() }, VisePlace::Bed), 2), -62.5));
}

#[test]
fn a_vise_turned_a_quarter_has_its_fixed_jaw_on_the_other_side() {
    let c = FixtureConfig { turn: QuarterTurn::R90, ..config() };
    assert!(near(on(found(vise(false), c.clone(), VisePlace::FixedJaw), 0), 110.0));
    assert!(near(on(found(vise(false), c, VisePlace::Width), 1), 50.0));
}

#[test]
fn a_self_centering_vise_has_its_middle_and_no_jaw_that_stands_still() {
    assert_eq!(places_of(&vise(true)), [VisePlace::Bed, VisePlace::Width, VisePlace::Between, VisePlace::JawTop]);
    assert!(near(on(found(vise(true), config(), VisePlace::Between), 1), 50.0));
    assert_eq!(found(vise(true), config(), VisePlace::FixedJaw), None);
}

/// A step jaw holds the stock on a floor of its own, its grip face back from the jaw face: the
/// fixed jaw is where the stock is, the bed stays the vise's own.
#[test]
fn fitted_jaws_move_the_jaw_face_and_not_the_bed() {
    let set = JawSet {
        name: "step".into(),
        fixed_bodies: vec![],
        moving_bodies: vec![],
        seat: Some(seat(70.0, 20.0)),
        grips: JawGrip::Plain,
        model: None,
        frame: None,
        replaces: vec![],
        grip_inset: Some(1.5),
        pair: None,
    };
    let def = FixtureDef { jaw_sets: vec![set], ..vise(false) };
    let c = FixtureConfig { jaw_set: Some("step".into()), ..config() };
    assert!(near(on(found(def.clone(), c.clone(), VisePlace::FixedJaw), 1), 20.0));
    assert!(near(on(found(def.clone(), c.clone(), VisePlace::JawTop), 2), -20.0));
    assert!(near(on(found(def, c, VisePlace::Bed), 2), -60.0));
}

#[test]
fn a_plate_has_none_and_every_place_is_known_by_its_id() {
    let plate = FixtureDef { kind: FixtureKind::Plate, slide: None, seat: None, ..vise(false) };
    assert_eq!(places_of(&plate), []);
    assert!(VisePlace::ALL.iter().all(|p| VisePlace::of_id(p.id()) == Some(*p)));
    assert_eq!(VisePlace::of_id("bed"), None);
}
