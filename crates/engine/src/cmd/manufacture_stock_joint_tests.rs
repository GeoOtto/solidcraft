//! Clicks that join a vise to the part or stock, and the vise staying joined when they change.

use std::sync::Arc;

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{
    DatumKind, FixtureConfig, FixtureDatum, FixtureDef, FixtureUse, Frame, JawPoint, JointMiss, Opening, StockJoint,
};

use super::super::manufacture_fixture_solids::tests::{folder, plain, vise, write_vise};
use super::super::manufacture_zero::{ZeroCheck, check_setup};
use super::*;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn same(a: Point, b: Point) -> bool {
    a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 1e-6)
}

/// A 40 x 30 x 20 part with a 10 mm hole through its middle, (30, 25), in a 60 x 50 x 30 blank with
/// its top at Z 0.
fn job() -> Session {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "corner": [10, 10, -25], "body_name": "Part"}));
    run(&mut s, "solid.cylinder", json!({"diameter": 10, "height": 40, "base": [30, 25, -35], "operation": "cut", "body_name": "Part"}));
    run(&mut s, "cam.setup.create", json!({}));
    let mut su = s.doc.manufacture.setups[0].clone();
    su.wcs.origin = [0.0; 3];
    su.stock = Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None };
    // Typed, so it stays that size when the part changes.
    su.stock_rule = None;
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0] = su;
    s
}

fn setup(s: &Session) -> &Setup {
    &s.doc.manufacture.setups[0]
}

/// A click from `from` toward `to`, meaning what is within 1 mm of its line.
fn click(s: &Session, from: Point, to: Point) -> Result<Option<JointTarget>, String> {
    let d = v(to) - v(from);
    let near = |q: Point| {
        let r = v(q) - v(from);
        (r - d * (r.dot(d) / d.dot(d))).len() <= 1.0
    };
    joint_target(s, setup(s), &Click { origin: from, direction: p(d), near: &near })
}

#[test]
fn a_click_takes_the_corner_the_hole_or_the_spot_it_is_on() {
    let s = job();
    let down = |x: f64, y: f64| click(&s, [x, y, 100.0], [x, y, 0.0]).unwrap();
    // A bare spot of the part's top.
    let t = down(20.0, 15.0).unwrap();
    assert!(matches!(&t.to, ZeroPick::Part { body, geometry: ZeroGeometry::OnFace { .. } } if body == "Part"), "{t:?}");
    assert!(same(t.at, [20.0, 15.0, -5.0]) && !t.keep_grip, "{t:?}");
    // Half a millimetre from the part's corner: the corner.
    let t = down(10.4, 10.3).unwrap();
    assert!(matches!(&t.to, ZeroPick::Part { geometry: ZeroGeometry::Point { .. }, .. }) && same(t.at, [10.0, 10.0, -5.0]), "{t:?}");
    // The hole's edge: its center.
    let t = down(35.5, 25.0).unwrap();
    assert!(matches!(&t.to, ZeroPick::Part { geometry: ZeroGeometry::Point { .. }, .. }) && same(t.at, [30.0, 25.0, -5.0]), "{t:?}");
    // The hole's wall: its middle line, which leaves the height to the grip.
    let t = click(&s, [27.0, 25.0, 0.0], [35.0, 25.0, -15.0]).unwrap().unwrap();
    assert!(t.keep_grip && (t.at[0] - 30.0).abs() < 1e-6 && (t.at[1] - 25.0).abs() < 1e-6, "{t:?}");
    // Past the part: a spot of the stock's top, and its corner.
    let t = down(5.0, 40.0).unwrap();
    assert!(
        matches!(&t.to, ZeroPick::Stock { geometry: ZeroGeometry::OnFace { name, .. } } if name == "+z") && same(t.at, [5.0, 40.0, 0.0]),
        "{t:?}"
    );
    let t = down(59.5, 0.2).unwrap();
    assert!(matches!(&t.to, ZeroPick::Stock { geometry: ZeroGeometry::Point { name } } if name == "+x-y+z") && same(t.at, [60.0, 0.0, 0.0]), "{t:?}");
    // Beside both.
    assert!(down(200.0, 0.0).is_none());
    // What an earlier setup left: the part in it takes the vise, the stock past it says why not.
    let mut later = job();
    let first = setup(&later).id.clone();
    Arc::make_mut(&mut later.doc_mut().manufacture).setups[0].stock = serde_json::from_value(json!({"kind": "from_setup", "setup": first})).unwrap();
    let down = |x: f64, y: f64| click(&later, [x, y, 100.0], [x, y, 0.0]);
    assert!(matches!(down(20.0, 15.0).unwrap().unwrap().to, ZeroPick::Part { .. }));
    assert_eq!(down(5.0, 40.0).unwrap_err(), NO_FACES_LEFT);
    // From the side the top is edge-on, so a click on its edge runs just over it: the edge takes
    // the vise where it was clicked, and its corner when that is what is under the click.
    let side = |x: f64, z: f64| click(&later, [x, -100.0, z], [x, 0.0, z]);
    let t = side(22.0, -4.5).unwrap().unwrap();
    assert!(matches!(&t.to, ZeroPick::Part { geometry: ZeroGeometry::OnFace { .. }, .. }) && same(t.at, [22.0, 10.0, -5.0]), "{t:?}");
    let t = side(10.3, -4.7).unwrap().unwrap();
    assert!(matches!(&t.to, ZeroPick::Part { geometry: ZeroGeometry::Point { .. }, .. }) && same(t.at, [10.0, 10.0, -5.0]), "{t:?}");
    assert_eq!(side(22.0, -3.0).unwrap_err(), NO_FACES_LEFT);
}

#[test]
fn a_joined_vise_goes_with_the_part_and_the_stock() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let mut s = job();
    let on = |s: &mut Session, t: JointTarget| {
        let joint =
            StockJoint { point: JawPoint::default(), to: t.to, at: t.at, near: Some(t.near), offset: [0.0; 2], keep_grip: t.keep_grip, across: None };
        let u = FixtureUse {
            id: String::new(),
            def: vise(&hash),
            config: plain(),
            at: None,
            offset: None,
            idle: false,
            group: None,
            joined: Some(joint),
            joint: None,
            piece: None,
            jaws: None,
        };
        let id = setup(s).id.clone();
        run(s, "cam.setup.update", json!({"setup": id, "workholding": [u]}));
    };
    let at = |s: &Session| follow(s, setup(s)).workholding[0].joined.as_ref().unwrap().at;
    let findings = |s: &Session| follow(s, setup(s)).findings.clone();

    // A corner of the stock: goes with the stock's size, and stays where it is when the setup's
    // zero moves.
    let corner = click(&s, [60.0, 0.0, 100.0], [60.0, 0.0, 0.0]).unwrap().unwrap();
    on(&mut s, corner);
    let id = setup(&s).id.clone();
    run(&mut s, "cam.setup.update", json!({"setup": id, "stock": {"kind": "box", "min": [0, 0, -30], "max": [90, 50, 5]}}));
    assert!(same(at(&s), [90.0, 0.0, 5.0]) && findings(&s).is_empty(), "{:?} {:?}", at(&s), findings(&s));
    run(&mut s, "cam.setup.update", json!({"setup": id, "wcs": {"origin": [10, 0, 0]}}));
    assert!(same(at(&s), [80.0, 0.0, 5.0]), "{:?}", at(&s));
    run(&mut s, "cam.setup.update", json!({"setup": id, "wcs": {"origin": [0, 0, 0]}}));

    // A spot of the stock's side past where the stock now ends: at its end.
    let spot = JointTarget {
        to: ZeroPick::Stock { geometry: ZeroGeometry::OnFace { name: "-y".into(), at: [70.0, 0.0, -10.0] } },
        at: [0.0; 3],
        near: [0.0; 3],
        keep_grip: false,
    };
    on(&mut s, spot);
    assert!(same(at(&s), [70.0, 0.0, -10.0]), "{:?}", at(&s));
    run(&mut s, "cam.setup.update", json!({"setup": id, "stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]}}));
    assert!(same(at(&s), [60.0, 0.0, -10.0]), "{:?}", at(&s));

    // The part's top corner, and the part is made longer.
    let corner = click(&s, [50.0, 10.0, 100.0], [50.0, 10.0, 0.0]).unwrap().unwrap();
    on(&mut s, corner);
    assert!(same(at(&s), [50.0, 10.0, -5.0]), "{:?}", at(&s));
    let (block, hole) = (s.doc.features[0].id, s.doc.features[1].id);
    run(&mut s, "timeline.edit", json!({"feature": block, "set": {"length": 45}}));
    assert!(same(at(&s), [55.0, 10.0, -5.0]) && findings(&s).is_empty(), "{:?} {:?}", at(&s), findings(&s));

    // The part gone: the vise stays, and it is said.
    run(&mut s, "timeline.delete", json!({"feature": hole}));
    run(&mut s, "timeline.delete", json!({"feature": block}));
    assert!(matches!(findings(&s).as_slice(), [SetupFinding::JointLost { fixture, .. }] if *fixture == vise(&hash).id), "{:?}", findings(&s));
    assert!(same(at(&s), setup(&s).workholding[0].joined.as_ref().unwrap().at));
}

#[test]
fn jaws_joined_past_the_stock_are_said_in_the_form_and_the_vise_is_still_drawn() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let s = job();
    let to = ZeroPick::Stock { geometry: ZeroGeometry::Point { name: "+x-y+z".into() } };
    let joint = StockJoint { point: JawPoint::default(), to, at: [0.0; 3], near: None, offset: [500.0, 0.0], keep_grip: true, across: None };
    let u = FixtureUse {
        id: String::new(),
        def: vise(&hash),
        config: plain(),
        at: None,
        offset: None,
        idle: false,
        group: None,
        joined: Some(joint),
        joint: None,
        piece: None,
        jaws: None,
    };
    let made = super::super::manufacture_pick::preview(&s, &json!({"setup": setup(&s).id, "workholding": [u]})).unwrap();
    assert!(matches!(made.joined.as_slice(), [SetupFinding::JointMisses { miss: JointMiss::PastEnd { .. }, .. }]), "{:?}", made.joined);
    assert!(made.made.is_some());
}

/// The shared vise with two named places: the middle of its bed, and along its jaws.
fn vise_with_places(dir: &std::path::Path) -> FixtureDef {
    let mut def = vise(&write_vise(dir));
    let seat = def.seat.as_ref().unwrap().frame;
    let datum = |id: &str, z_axis: Point, x_axis: Point| FixtureDatum {
        id: id.into(),
        name: id.into(),
        kind: DatumKind::Plane,
        frame: Frame { origin: seat.origin, x_axis, z_axis },
        moves_with_jaw: false,
        on_fixed_jaw: false,
    };
    def.datums = vec![datum("bed", [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]), datum("center", [1.0, 0.0, 0.0], [0.0, 1.0, 0.0])];
    def
}

fn on_vise(datum: &str) -> Value {
    json!({"on": "datum", "fixture": "vise", "datum": datum})
}

/// The zero picked on the joined vise itself: neither moves the other. The part changes: the vise
/// goes with it and the zero is said to have moved (it never does by itself). Picked again, both
/// are right in one pass, and stay put on the next.
#[test]
fn a_zero_on_the_joined_vise_settles_with_it_in_one_pass() {
    let dir = folder();
    let def = vise_with_places(dir.path());
    let mut s = job();
    let t = click(&s, [50.0, 10.0, 100.0], [50.0, 10.0, 0.0]).unwrap().unwrap();
    let joined =
        Some(StockJoint { point: JawPoint::default(), to: t.to, at: t.at, near: Some(t.near), offset: [0.0; 2], keep_grip: false, across: None });
    let u = FixtureUse {
        id: String::new(),
        def,
        config: plain(),
        at: None,
        offset: None,
        idle: false,
        group: None,
        joined,
        joint: None,
        piece: None,
        jaws: None,
    };
    let id = setup(&s).id.clone();
    run(&mut s, "cam.setup.update", json!({"setup": id, "workholding": [u]}));
    let front = json!({"on": "stock", "geometry": {"kind": "face", "name": "-y"}});
    let zero = json!({"setup": id, "wcs": {"origin_at": {"at": "picks", "picks": [on_vise("center"), front, on_vise("bed")]}}});
    run(&mut s, "cam.setup.update", zero.clone());
    let origin = |s: &Session| setup(s).wcs.origin;
    // The middle of the jaws' top is at the corner, and the bed 40 mm under it.
    assert!(same(origin(&s), [50.0, 0.0, -45.0]), "{:?}", origin(&s));
    let corner = |s: &Session| joined_at(&follow(s, setup(s)))[0].1;
    assert!(same(corner(&s), [50.0, 10.0, -5.0]), "{:?}", corner(&s));

    let block = s.doc.features[0].id;
    run(&mut s, "timeline.edit", json!({"feature": block, "set": {"length": 45}}));
    assert!(same(corner(&s), [55.0, 10.0, -5.0]), "{:?}", corner(&s));
    let moved = check_setup(&s, setup(&s));
    assert!(matches!(moved, ZeroCheck::Moved { by } if (by - 5.0).abs() < 1e-6), "{moved:?}");
    run(&mut s, "cam.setup.update", zero.clone());
    assert_eq!(check_setup(&s, setup(&s)), ZeroCheck::Holds);
    for pass in 0..2 {
        assert!(same(origin(&s), [55.0, 0.0, -45.0]), "pass {pass}: {:?}", origin(&s));
        assert!(same(corner(&s), [55.0, 10.0, -5.0]), "pass {pass}: {:?}", corner(&s));
        // Nothing to change the second time: refused.
        assert!(s.execute("cam.setup.update", &zero).is_err());
    }
}

/// George, 2026-12-24: zero could not go on any vise of the shop's, none of which names a
/// place. The vise's own bed, fixed jaw and middle do.
#[test]
fn a_zero_goes_on_a_vise_that_names_no_places() {
    let dir = folder();
    let def = vise(&write_vise(dir.path()));
    assert!(def.datums.is_empty());
    let mut s = job();
    let u = FixtureUse {
        id: String::new(),
        def,
        config: plain(),
        at: None,
        offset: None,
        idle: false,
        group: None,
        joined: None,
        joint: None,
        piece: None,
        jaws: None,
    };
    let id = setup(&s).id.clone();
    run(&mut s, "cam.setup.update", json!({"setup": id, "workholding": [u]}));
    let picks = ["vise:bed", "vise:fixed_jaw", "vise:width"].map(on_vise);
    let zero = json!({"setup": id, "wcs": {"origin_at": {"at": "picks", "picks": picks}}});
    run(&mut s, "cam.setup.update", zero);
    // Stock 60 x 50, its bottom on the bed of the jaws.
    let origin = setup(&s).wcs.origin;
    assert!(same(origin, [30.0, 0.0, -30.0]), "{origin:?}");
    assert_eq!(check_setup(&s, setup(&s)), ZeroCheck::Holds);
    let gone = json!({"setup": id, "wcs": {"origin_at": {"at": "picks", "picks": [on_vise("vise:between")]}}});
    assert!(s.execute("cam.setup.update", &gone).is_err(), "only self-centering jaws have a middle between them");
}

/// Two vises on one long part, each joined to its own end: both are placed there, and neither is
/// said to be in the other's way of holding the stock.
#[test]
fn two_vises_hold_one_part_each_at_its_own_corner() {
    let dir = folder();
    let def = vise(&write_vise(dir.path()));
    let mut s = job();
    let long = json!({"kind": "box", "min": [0, 0, -30], "max": [600, 50, 0]});
    let id = setup(&s).id.clone();
    run(&mut s, "cam.setup.update", json!({"setup": id, "stock": long}));
    let on = |n: &str, corner: &str, along: f64| FixtureUse {
        id: n.into(),
        def: def.clone(),
        config: plain(),
        at: None,
        offset: None,
        idle: false,
        group: None,
        joint: None,
        piece: None,
        jaws: None,
        joined: Some(StockJoint {
            point: JawPoint::default(),
            to: ZeroPick::Stock { geometry: ZeroGeometry::Point { name: corner.into() } },
            at: [0.0; 3],
            near: None,
            offset: [along, 0.0],
            keep_grip: true,
            across: None,
        }),
    };
    run(&mut s, "cam.setup.update", json!({"setup": id, "workholding": [on("left", "-x-y+z", 100.0), on("right", "+x-y+z", -100.0)]}));
    let su = follow(&s, setup(&s)).into_owned();
    assert!(!su.findings.iter().any(|f| matches!(f, SetupFinding::JointMisses { .. } | SetupFinding::JointLost { .. })), "{:?}", su.findings);
    let middle = |n: &str| jaw_points(&su, None, n).into_iter().find(|(j, _)| *j == JawPoint::default()).unwrap().1;
    assert!((middle("left")[0] - 100.0).abs() < 1e-6 && (middle("right")[0] - 500.0).abs() < 1e-6, "{:?} {:?}", middle("left"), middle("right"));
    let placed = place(&su.workholding, &su.stock, None).unwrap();
    assert!(!placed.findings.iter().any(|f| matches!(f, SetupFinding::StockHeldTwice { .. })), "{:?}", placed.findings);
}

/// A new setup made in one call (Vera, 2026-12-23): the vise was clicked while the form drew another
/// zero, and the zero is picked on that vise. It is read where the vise stands, not where the sent
/// place would put it from the default zero.
#[test]
fn a_new_setups_zero_on_a_vise_joined_from_another_zero_is_the_vises_own() {
    let dir = folder();
    let def = vise_with_places(dir.path());
    let mut s = job();
    let to = click(&s, [50.0, 10.0, 100.0], [50.0, 10.0, 0.0]).unwrap().unwrap().to;
    let joined =
        Some(StockJoint { point: JawPoint::default(), to, at: [-300.0, 70.0, 25.0], near: None, offset: [0.0; 2], keep_grip: false, across: None });
    let u = FixtureUse {
        id: String::new(),
        def,
        config: plain(),
        at: None,
        offset: None,
        idle: false,
        group: None,
        joined,
        joint: None,
        piece: None,
        jaws: None,
    };
    let front = json!({"on": "stock", "geometry": {"kind": "face", "name": "-y"}});
    let picks = json!([on_vise("center"), front, on_vise("bed")]);
    run(&mut s, "cam.setup.create", json!({"workholding": [u], "wcs": {"origin_at": {"at": "picks", "picks": picks}}}));
    let made = s.doc.manufacture.setups.last().unwrap();
    assert!((made.wcs.origin[0] - 50.0).abs() < 1e-6 && (made.wcs.origin[2] + 45.0).abs() < 1e-6, "{:?}", made.wcs.origin);
    let corner = joined_at(made)[0].1;
    assert!(same(corner, [50.0, 10.0, -5.0]), "stored from the new zero: {corner:?}");
}

/// A hole's middle keeps the height it was clicked at, whatever the zero was then.
#[test]
fn a_hole_joint_keeps_its_height_when_the_place_sent_is_from_another_zero() {
    let mut s = job();
    // The hole's wall, 15 mm down.
    let t = click(&s, [27.0, 25.0, 0.0], [35.0, 25.0, -15.0]).unwrap().unwrap();
    let joined = Some(StockJoint {
        point: JawPoint::default(),
        to: t.to,
        at: [7.0, 8.0, 900.0],
        near: Some(t.near),
        offset: [0.0; 2],
        keep_grip: false,
        across: None,
    });
    let dir = folder();
    let def = vise(&write_vise(dir.path()));
    let u = FixtureUse {
        id: String::new(),
        def,
        config: plain(),
        at: None,
        offset: None,
        idle: false,
        group: None,
        joined,
        joint: None,
        piece: None,
        jaws: None,
    };
    let id = setup(&s).id.clone();
    run(&mut s, "cam.setup.update", json!({"setup": id, "workholding": [u]}));
    let at = joined_at(setup(&s))[0].1;
    assert!(same(at, [30.0, 25.0, -15.0]), "{at:?}");
}

/// Jaws joined past a stock that is a body of the design: said on Post and Simulate too.
#[test]
fn jaws_past_a_body_stock_are_said_with_the_setups_warnings() {
    let dir = folder();
    let def = vise(&write_vise(dir.path()));
    let mut s = job();
    let to = click(&s, [50.0, 10.0, 100.0], [50.0, 10.0, 0.0]).unwrap().unwrap();
    let joined = Some(StockJoint {
        point: JawPoint::default(),
        to: to.to,
        at: to.at,
        near: Some(to.near),
        offset: [900.0, 0.0],
        keep_grip: true,
        across: None,
    });
    let mut su = setup(&s).clone();
    su.stock = Stock::Body { body: "Part".into(), also: vec![], tenon: None };
    su.workholding = vec![FixtureUse {
        id: String::new(),
        def,
        config: plain(),
        at: None,
        offset: None,
        idle: false,
        group: None,
        joined,
        joint: None,
        piece: None,
        jaws: None,
    }];
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0] = su;
    let now = with_misses(&s, follow(&s, setup(&s)).into_owned());
    assert!(now.findings.iter().any(|f| matches!(f, SetupFinding::JointMisses { miss: JointMiss::PastEnd { .. }, .. })), "{:?}", now.findings);
    let lines = crate::cmd::manufacture_output::setup_lines(&now, None, solidcraft_cam_sheet::DisplayUnits::Inches);
    assert!(lines.iter().any(|l| l.contains("Vise")), "{lines:?}");
}

/// The setup sheet lists the vise, its jaws reversed or not, when the stock is a body of the design
/// too, also where the vise can't be placed.
#[test]
fn the_sheet_lists_the_vise_round_a_body_stock() {
    use solidcraft_doc::manufacture::model::{JawTurn, JawsTurned, ReversedJaws};
    let dir = folder();
    let def = vise(&write_vise(dir.path()));
    let s = job();
    let mut su = setup(&s).clone();
    su.stock = Stock::Body { body: "Part".into(), also: vec![], tenon: None };
    let turn = |body: &str, y: f64| Some(JawTurn { bodies: vec![body.into()], about: [0.0, y, 0.0], back: 0.0, rise: 0.0, outside: None });
    let turns = vec![JawsTurned { set: None, fixed: turn("Fixed", -10.0), moving: turn("Moving", 60.0) }];
    let config = FixtureConfig { reversed: Some(ReversedJaws { fixed: true, moving: true, turns }), ..plain() };
    su.workholding = vec![FixtureUse {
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
    }];
    let stock_box = crate::cmd::manufacture_toolpath::fixture_stock_box(&s, &su);
    assert!(stock_box.is_some());
    for stock_box in [stock_box, None] {
        let listed = crate::cmd::manufacture_output::workholding_extras(&su, stock_box).workholding;
        assert!(listed.len() == 1 && listed[0].jaws.as_deref().is_some_and(|j| j.contains("reversed")), "{listed:?}");
    }
}

/// Jaws that stand above the stock, and stock off the bed with nothing under it, are said with the
/// setup's warnings by the vise's name.
#[test]
fn jaw_and_stock_heights_are_said_with_the_setups_warnings() {
    let dir = folder();
    let def = vise(&write_vise(dir.path()));
    let mut su = setup(&job()).clone();
    let Stock::Box { min, max, .. } = &su.stock else { panic!("a box") };
    let tall = max[2] - min[2];
    let lines = |grip: f64, su: &mut Setup| {
        let mut config = plain();
        config.grip = Some(grip);
        su.workholding = vec![FixtureUse {
            id: String::new(),
            def: def.clone(),
            config,
            at: None,
            offset: None,
            idle: false,
            group: None,
            joined: None,
            joint: None,
            piece: None,
            jaws: None,
        }];
        let now = crate::cmd::manufacture_stock_holding::with_heights(&job(), su.clone());
        crate::cmd::manufacture_output::setup_lines(&now, None, solidcraft_cam_sheet::DisplayUnits::Inches)
    };
    let high = lines(tall + 2.54, &mut su);
    assert!(high.iter().any(|l| l.contains("Vise") && l.contains("0.1000\" above the top of the stock")), "{high:?}");
    let low = lines(2.54, &mut su);
    assert!(!low.iter().any(|l| l.contains("above the top")), "{low:?}");
    let found = crate::cmd::manufacture_stock_holding::with_heights(&job(), su).findings;
    assert!(found.iter().any(|f| matches!(f, SetupFinding::StockAboveBed { .. })), "{found:?}");
}

/// The jaws' top joined to a point it can't reach with the stock still over the vise's bed: the
/// height stays with the grip. The bed joined to the stock's bottom holds it, and is kept as clicked.
#[test]
fn a_join_that_would_push_the_stock_into_the_bed_keeps_the_grips_height() {
    let dir = folder();
    let def = vise(&write_vise(dir.path()));
    let mut su = setup(&job()).clone();
    let Stock::Box { min, max, .. } = &mut su.stock else { panic!("a box") };
    (min[2], max[2]) = (-90.0, 0.0);
    let (low, high) = (*min, *max);
    su.workholding = vec![FixtureUse {
        id: "v".into(),
        def,
        config: plain(),
        at: None,
        offset: None,
        idle: false,
        group: None,
        joined: None,
        joint: None,
        piece: None,
        jaws: None,
    }];
    let corner = |name: &str, at: Point| JointTarget {
        to: ZeroPick::Stock { geometry: ZeroGeometry::Point { name: name.into() } },
        at,
        near: at,
        keep_grip: false,
    };
    let keeps = |floor: bool, to: JointTarget| at_a_height_that_holds(&su, None, "v", JawPoint { end: 0, floor }, to).keep_grip;
    assert!(keeps(false, corner("+x+y+z", high)), "the stock's top");
    assert!(keeps(false, corner("-x-y-z", low)), "nothing in the jaws");
    assert!(!keeps(true, corner("-x-y-z", low)), "the stock on the bed");
}

/// Clearance and retract go over a joined vise where it stands now, not where it stood when the
/// setup was saved (Felix, 2026-12-24): its bed on the part's top corner, and the part made taller.
#[test]
fn clearance_goes_over_a_joined_vise_where_the_part_took_it() {
    use crate::cmd::manufacture_clear_top::clear_heights;
    use crate::schema::manufacture_toolpath::StandsHighest;
    let dir = folder();
    let def = vise(&write_vise(dir.path()));
    let mut s = job();
    s.cam_fixture_folder = Some(dir.path().to_string_lossy().into_owned());
    let to = click(&s, [50.0, 10.0, 100.0], [50.0, 10.0, 0.0]).unwrap().unwrap();
    let point = JawPoint { end: 0, floor: true };
    let joined = Some(StockJoint { point, to: to.to, at: to.at, near: Some(to.near), offset: [0.0; 2], keep_grip: false, across: None });
    let u = FixtureUse {
        id: String::new(),
        def,
        config: plain(),
        at: None,
        offset: None,
        idle: false,
        group: None,
        joined,
        joint: None,
        piece: None,
        jaws: None,
    };
    let id = setup(&s).id.clone();
    run(&mut s, "cam.setup.update", json!({"setup": id, "workholding": [u]}));
    let top = |s: &Session| {
        let c = clear_heights(s, &id, None, None, &[], &[], None, None).unwrap();
        assert!(c.unread.is_empty(), "{:?}", c.unread);
        let highest = c.clearance.unwrap();
        assert_eq!(highest.by, StandsHighest::Fixture);
        highest.top
    };
    let before = top(&s);
    let block = s.doc.features[0].id;
    run(&mut s, "timeline.edit", json!({"feature": block, "set": {"height": 24}}));
    assert!((top(&s) - before - 4.0).abs() < 1e-6, "{} then {}", before, top(&s));
}

#[test]
fn a_vise_on_what_an_earlier_setup_left_closes_on_the_part() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let boxed = |opening: Value| {
        let mut s = job();
        let first = setup(&s).id.clone();
        let mut config = serde_json::to_value(plain()).unwrap();
        config["opening"] = opening;
        let u = json!({"def": vise(&hash), "config": config});
        run(&mut s, "cam.setup.create", json!({"stock": {"kind": "from_setup", "setup": first}, "workholding": [u]}));
        let later = &s.doc.manufacture.setups[1];
        super::super::manufacture_toolpath::fixture_stock_box(&s, later).unwrap()
    };
    let wide = |(min, max): StockBox| (max[0] - min[0], max[1] - min[1]);
    let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6;
    assert!(near(wide(boxed(json!({"kind": "to_stock"}))), (60.0, 50.0)));
    assert!(near(wide(boxed(json!({"kind": "to_stock", "on_part": true}))), (40.0, 30.0)));
    // So is one typed round the part; one saved before that stays on the bar.
    assert!(near(wide(boxed(json!({"kind": "value", "mm": 30.0, "on_part": true}))), (40.0, 30.0)));
    assert!(near(wide(boxed(json!({"kind": "value", "mm": 30.0}))), (60.0, 50.0)));
}

/// A flipped plate in a vise closed on the part: nothing is said once the first side's toolpaths
/// cut the sides the jaws hold and what is now the bottom to size; stock they leave on either is.
#[test]
fn stock_the_first_side_leaves_where_the_vise_holds_is_said() {
    use super::super::manufacture_toolpath::tests::{add_op, end_mill};
    let dir = folder();
    let def = vise(&write_vise(dir.path()));
    let mut s = job();
    let mut tool = end_mill("T1");
    tool["flute_length"] = json!(30.0);
    (tool["shoulder_length"], tool["body_length"]) = (json!(32.0), json!(45.0));
    run(&mut s, "cam.tools.add", json!({"tools": [tool]}));
    let first = setup(&s).id.clone();
    let edges: Vec<String> = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let bottom =
            b.body.edge_faces_and_points().into_iter().enumerate().filter(|(_, (_, p))| p.len() == 2 && p.iter().all(|p| (p.z + 25.0).abs() < 1e-9));
        bottom.map(|(i, _)| super::super::manufacture_toolpath::format_geometry_ref("Part", &names[i])).collect()
    };
    assert_eq!(edges.len(), 4);
    let passes = |top: f64, bottom: f64, walls: f64, floors: f64| {
        json!({"top": top, "bottom": bottom, "stepdown": 30.0, "stepover": 4.0, "radial_stock_to_leave": walls, "axial_stock_to_leave": floors,
               "clearance_height": 15.0, "retract_height": 5.0, "ramp_angle": null, "lead_radius": 0.0})
    };
    let sides = |leave: f64| json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "side": "outside", "passes": passes(0.0, -25.0, leave, 0.0)});
    let top = |leave: f64| json!({"kind": "three_axis", "strategy": "face", "passes": passes(0.0, -5.0, 0.0, leave)});
    let face = add_op(&mut s, &first, top(0.0));
    let round = add_op(&mut s, &first, sides(0.0));

    let mut later = setup(&s).clone();
    later.id = "flipped".into();
    later.operations.clear();
    later.stock = Stock::FromSetup { setup: first, cuts: vec![], tenon: None };
    (later.wcs.origin, later.wcs.z_axis) = ([10.0, 10.0, -25.0], [0.0, 0.0, -1.0]);
    let config = FixtureConfig { opening: Opening::ToPart, grip: Some(5.0), ..plain() };
    later.workholding = vec![FixtureUse {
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
    }];
    // (on the bottom, how much) of each line, and the lines as Post and the sheet say them.
    let said = |s: &Session, later: &Setup| {
        let now = crate::cmd::manufacture_stock_holding::with_heights(s, later.clone());
        let found: Vec<(bool, Option<f64>)> = now
            .findings
            .iter()
            .filter_map(|f| {
                if let SetupFinding::StockLeftWhereHeld { on_bed, by, .. } = f {
                    Some((*on_bed, by.map(|by| (by * 1e3).round() / 1e3)))
                } else {
                    None
                }
            })
            .collect();
        assert!(now.findings.iter().filter(|f| matches!(f, SetupFinding::StockLeftWhereHeld { .. })).all(|f| !f.is_red()));
        // Post says it when the jaws aren't on what is left, plain and not in red.
        let on_post = crate::cmd::manufacture_output::jaw_lines(&now, solidcraft_cam_sheet::DisplayUnits::Inches);
        assert_eq!(on_post.len(), now.findings.iter().filter(|f| matches!(f, SetupFinding::JawsNotOnStockLeft { .. }) && !f.is_red()).count());
        assert!(on_post.iter().all(|l| l.contains("not closed on the width the last setup leaves now") && l.contains("press Save")), "{on_post:?}");
        // The setup form reads the same beside the window.
        let left = |f: &&SetupFinding| matches!(f, SetupFinding::StockLeftWhereHeld { .. });
        let shown = crate::cmd::manufacture_stock_holding::begin_left_in_view(s, later)
            .and_then(|job| job.run(&Default::default()))
            .map(|left| left.findings)
            .unwrap_or_default();
        let opening = later.workholding[0].config.opening;
        if opening.on_part() {
            // Closed on what is left, its sides are where the jaws stand: only the bottom is said.
            let told =
                |f: &&SetupFinding| !matches!(opening, Opening::ToLeft { .. }) || matches!(f, SetupFinding::StockLeftWhereHeld { on_bed: true, .. });
            assert_eq!(shown.iter().filter(told).collect::<Vec<_>>(), now.findings.iter().filter(left).collect::<Vec<_>>());
        }
        let stock_box = crate::cmd::manufacture_toolpath::fixture_stock_box(s, &now);
        let placed = solidcraft_cam_fixture::place(&now.workholding, &now.stock, stock_box).unwrap().findings;
        let line = |f: &SetupFinding| {
            use solidcraft_cam_sheet::{DisplayUnits, by_name, setup_finding};
            setup_finding(&by_name(f, &now.workholding), DisplayUnits::Inches).text
        };
        (found, now.findings.iter().chain(&placed).map(line).collect::<Vec<String>>())
    };
    let generate = |s: &mut Session, op: &str| run(s, "cam.operation.generate", json!({"operation": op}));

    // No toolpath made yet: which sides are not cut is said without an amount.
    assert_eq!(said(&s, &later).0, [(false, None), (true, None)]);
    generate(&mut s, &face);
    assert_eq!(said(&s, &later).0, [(false, None)]);
    generate(&mut s, &round);
    let (found, lines) = said(&s, &later);
    assert!(found.is_empty(), "{lines:?}");

    // .030 left on the sides, then on the bottom.
    run(&mut s, "cam.operation.update", json!({"operation": round, "kind": sides(0.762)}));
    // Out of date: as if it were not there.
    assert_eq!(said(&s, &later).0, [(false, None)]);
    generate(&mut s, &round);
    let (found, lines) = said(&s, &later);
    assert_eq!(found, [(false, Some(0.762))]);
    assert!(lines.iter().any(|l| l.contains("finished sides, but the last setup leaves 0.0300\" on them")), "{lines:?}");

    // Saved closed on the stock, a vise stands on the old bar's sides, and that is said. The setup
    // form reads what is left, and closed on that it holds the stock and nothing is said.
    let not_on = |lines: &[String]| lines.iter().any(|l| l.contains("not closed on the width the last setup leaves now"));
    let read = |s: &Session, later: &Setup| {
        crate::cmd::manufacture_stock_holding::begin_left_in_view(s, later).and_then(|job| job.run(&Default::default())).unwrap()
    };
    let mut on_left = later.clone();
    on_left.workholding[0].config.opening = Opening::ToStock;
    let (found, lines) = said(&s, &on_left);
    assert!(found.is_empty() && not_on(&lines), "{lines:?}");
    let left = read(&s, &on_left);
    assert!(left.narrower && left.whole && left.past.iter().zip([10.0, 0.762, 10.0, 0.762]).all(|(a, b)| (a - b).abs() < 1e-3), "{left:?}");
    let boxed = |s: &Session, at: &Setup| crate::cmd::manufacture_toolpath::fixture_stock_box(s, at).unwrap();
    let bar = boxed(&s, &on_left);
    on_left.workholding[0].config.opening = Opening::ToLeft { past: left.past };
    let (min, max) = boxed(&s, &on_left);
    assert!((max[1] - min[1] - 31.524).abs() < 2e-3, "{min:?} {max:?}");
    // Along the jaws the vise stays where it was.
    assert!((min[0] - bar.0[0]).abs() < 1e-9 && (max[0] - bar.1[0]).abs() < 1e-9, "{min:?} {max:?} {bar:?}");
    let (found, lines) = said(&s, &on_left);
    assert!(found.is_empty() && !not_on(&lines), "{lines:?}");
    assert_eq!(read(&s, &on_left), left, "the form reads the same from there");
    run(&mut s, "cam.operation.update", json!({"operation": round, "kind": sides(0.254)}));
    // Out of date it tells nothing of what is left, so nothing is said that pressing OK can't put
    // right; made again, the jaws stand off the sides.
    let left = read(&s, &on_left);
    assert!(!left.narrower && !left.whole, "{left:?}");
    let (_, lines) = said(&s, &on_left);
    assert!(!not_on(&lines), "{lines:?}");
    generate(&mut s, &round);
    assert!(not_on(&said(&s, &on_left).1));
    run(&mut s, "cam.operation.update", json!({"operation": round, "kind": sides(0.0)}));
    run(&mut s, "cam.operation.update", json!({"operation": face, "kind": top(0.762)}));
    generate(&mut s, &round);
    generate(&mut s, &face);
    assert_eq!(said(&s, &later).0, [(true, Some(0.762))]);

    // Closed on the stock, as a setup saved before this is, it is not placed on the part.
    later.workholding[0].config.opening = Opening::ToStock;
    assert!(said(&s, &later).0.is_empty());
    // Opened to a typed width between the part and the bar: loose by the difference.
    later.workholding[0].config.opening = Opening::ValueOnPart { mm: 31.27 };
    let (_, lines) = said(&s, &later);
    assert!(lines.iter().any(|l| l.contains("so it is loose by 0.0500\"")), "{lines:?}");
}

#[test]
fn a_vise_on_a_corner_of_the_stock_that_was_cut_away_in_design_says_so() {
    let dir = folder();
    let hash = write_vise(dir.path());
    for (at, gone) in [([50.0, 40.0, -50.0], true), ([-10.0, 40.0, -50.0], false)] {
        let mut s = job();
        let corner = click(&s, [60.0, 50.0, 100.0], [60.0, 50.0, 0.0]).unwrap().unwrap();
        let joint = StockJoint {
            point: JawPoint::default(),
            to: corner.to,
            at: corner.at,
            near: Some(corner.near),
            offset: [0.0; 2],
            keep_grip: corner.keep_grip,
            across: None,
        };
        let def = vise(&hash);
        let u = FixtureUse {
            id: String::new(),
            def,
            config: plain(),
            at: None,
            offset: None,
            idle: false,
            group: None,
            joined: Some(joint),
            joint: None,
            piece: None,
            jaws: None,
        };
        let id = setup(&s).id.clone();
        let stock = json!({"kind": "box", "min": [0, 0, -30], "max": [60, 50, 1]});
        run(&mut s, "cam.setup.update", json!({"setup": id, "stock": stock, "workholding": [u]}));
        let stood = follow(&s, setup(&s)).workholding[0].joined.as_ref().unwrap().at;
        let piece = setup(&s).stock_piece.clone().unwrap();
        let body = super::super::manufacture_fixture_piece::piece_bodies(&s, &piece).remove(0);
        run(&mut s, "component.activate", json!({"component": piece.component}));
        run(&mut s, "solid.box", json!({"length": 20, "width": 20, "height": 80, "corner": at, "operation": "cut", "targets": [body]}));
        run(&mut s, "component.activate", json!({"component": 0}));
        assert!(setup(&s).stock_typed.is_some());
        let now = follow(&s, setup(&s)).into_owned();
        assert!(same(now.workholding[0].joined.as_ref().unwrap().at, stood), "the vise stays where it stood");
        let said = now.findings.iter().any(|f| matches!(f, SetupFinding::JointLost { why, .. } if why.contains("cut away there in Design")));
        assert_eq!(said, gone, "{:?}", now.findings);
    }
}
