//! Clicks that join a fixture to the part, the stock or another fixture, and it staying joined when
//! they change.

use std::sync::Arc;

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{FixtureUse, Mount, Opening, QuarterTurn};

use super::super::manufacture_fixture_solids::tests::{folder, plain, vise, write_vise};
use super::super::manufacture_stock_joint::follow;
use super::*;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn same(a: Point, b: Point) -> bool {
    a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 1e-6)
}

/// A 40 x 30 x 20 part with a 10 mm hole through its middle, (30, 25), in a 60 x 50 x 30 blank with
/// its top at Z 0; a vise holds it and another fixture, `clamp`, stands idle on the table.
fn job(hash: &str) -> Session {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "corner": [10, 10, -25], "body_name": "Part"}));
    run(&mut s, "solid.cylinder", json!({"diameter": 10, "height": 40, "base": [30, 25, -35], "operation": "cut", "body_name": "Part"}));
    run(&mut s, "cam.setup.create", json!({}));
    let mut su = s.doc.manufacture.setups[0].clone();
    su.wcs.origin = [0.0; 3];
    su.stock = Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None };
    su.stock_rule = None;
    su.workholding = vec![used("vise", hash, None), used("clamp", hash, Some(FAR))];
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0] = su;
    s
}

const FAR: Frame = Frame { origin: [400.0, 0.0, -80.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] };

fn used(id: &str, hash: &str, at: Option<Frame>) -> FixtureUse {
    FixtureUse {
        id: id.into(),
        def: vise(hash),
        config: plain(),
        idle: at.is_some(),
        at,
        offset: None,
        group: None,
        joined: None,
        joint: None,
        piece: None,
        jaws: None,
    }
}

fn setup(s: &Session) -> &Setup {
    &s.doc.manufacture.setups[0]
}

/// A click from `from` toward `to`, meaning what is within 1 mm of its line, for `clamp`.
fn click(s: &Session, dir: &Path, from: Point, to: Point) -> Result<Option<Meets>, String> {
    let d = v(to) - v(from);
    let near = |q: Point| {
        let r = v(q) - v(from);
        (r - d * (r.dot(d) / d.dot(d))).len() <= 1.0
    };
    meets(s, setup(s), None, dir, &Click { origin: from, direction: p(d), near: &near }, "clamp")
}

fn on_part(m: Option<Meets>) -> (PartPoint, Frame) {
    match m {
        Some(Meets::Part { to, target }) => (*to, target),
        other => panic!("not on the part: {other:?}"),
    }
}

/// The clamp's bottom, looking down.
const BOTTOM: Frame = Frame { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, -1.0] };

/// Joins the clamp's bottom to what the click met on the part or stock.
fn join(s: &mut Session, (to, target): (PartPoint, Frame)) {
    let j = joined(setup(s), None, "clamp", BOTTOM, target, Some(to), None).unwrap();
    let mut uses = setup(s).workholding.clone();
    uses[1].joint = Some(j);
    save(s, uses);
}

fn save(s: &mut Session, uses: Vec<FixtureUse>) {
    let id = setup(s).id.clone();
    run(s, "cam.setup.update", json!({"setup": id, "workholding": uses}));
}

/// Where the clamp's bottom is, in the design, as the setup is drawn, checked and posted.
fn stands(s: &Session) -> Point {
    let su = follow(s, setup(s));
    let placed = place(&su.workholding, &su.stock, None).expect("placed");
    points(&su, &placed).into_iter().find(|(id, _)| id == "clamp").expect("joined").1
}

#[test]
fn a_click_says_the_way_the_face_looks() {
    let dir = folder();
    let s = job(&write_vise(dir.path()));
    let at = |from: Point, to: Point| on_part(click(&s, dir.path(), from, to).unwrap());
    let down = |x: f64, y: f64| at([x, y, 100.0], [x, y, 0.0]);
    // A bare spot of the part's top, its corner, the hole's edge.
    for (x, y, meets) in [(20.0, 15.0, [20.0, 15.0, -5.0]), (10.4, 10.3, [10.0, 10.0, -5.0]), (35.5, 25.0, [30.0, 25.0, -5.0])] {
        let (to, f) = down(x, y);
        assert!(same(f.origin, meets) && same(f.z_axis, [0.0, 0.0, 1.0]), "{to:?} {f:?}");
        assert!(matches!(&to.facing, ZeroPick::Part { geometry: ZeroGeometry::Face { .. }, .. }), "{to:?}");
    }
    // The hole's wall: its mouth, on the side the click came from.
    let (to, f) = at([27.0, 25.0, 0.0], [35.0, 25.0, -15.0]);
    assert!(same(f.origin, [30.0, 25.0, -5.0]) && same(f.z_axis, [0.0, 0.0, 1.0]), "{to:?} {f:?}");
    // The stock's side, low so that no jaw is in the way of the ray, and its top corner.
    let (to, f) = at([200.0, 25.0, -2.0], [60.0, 25.0, -2.0]);
    assert!(same(f.origin, [60.0, 25.0, -2.0]) && same(f.z_axis, [1.0, 0.0, 0.0]), "{to:?} {f:?}");
    let (to, f) = down(59.5, 0.2);
    assert!(same(f.origin, [60.0, 0.0, 0.0]) && same(f.z_axis, [0.0, 0.0, 1.0]), "{to:?} {f:?}");
    assert!(click(&s, dir.path(), [200.0, 200.0, 100.0], [200.0, 200.0, 0.0]).unwrap().is_none());
}

#[test]
fn a_clamp_goes_with_the_part_and_the_stock() {
    let dir = folder();
    let mut s = job(&write_vise(dir.path()));
    let top = |s: &Session, x: f64, y: f64| on_part(click(s, dir.path(), [x, y, 100.0], [x, y, 0.0]).unwrap());
    let id = setup(&s).id.clone();

    // On the stock's corner: with its size, and still there when the setup's zero moves.
    let met = top(&s, 59.5, 0.2);
    join(&mut s, met);
    assert!(same(stands(&s), [60.0, 0.0, 0.0]), "{:?}", stands(&s));
    run(&mut s, "cam.setup.update", json!({"setup": id, "stock": {"kind": "box", "min": [0, 0, -30], "max": [90, 50, 5]}}));
    assert!(same(stands(&s), [90.0, 0.0, 5.0]) && follow(&s, setup(&s)).findings.is_empty(), "{:?} {:?}", stands(&s), setup(&s).findings);
    run(&mut s, "cam.setup.update", json!({"setup": id, "wcs": {"origin": [10, 0, 0]}}));
    assert!(same(stands(&s), [90.0, 0.0, 5.0]), "{:?}", stands(&s));
    // Saved where it is drawn, for a build that knows no joints.
    let saved = setup(&s).workholding[1].at;
    assert_eq!(saved, follow(&s, setup(&s)).workholding[1].at);
    run(
        &mut s,
        "cam.setup.update",
        json!({"setup": id, "wcs": {"origin": [0, 0, 0]}, "stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]}}),
    );

    // On the hole's edge: with the part when that moves, without a word to the setup.
    let met = top(&s, 35.5, 25.0);
    join(&mut s, met);
    assert!(same(stands(&s), [30.0, 25.0, -5.0]), "{:?}", stands(&s));
    run(&mut s, "solid.move", json!({"bodies": ["Part"], "translate": [3, 2, 1]}));
    assert!(same(stands(&s), [33.0, 27.0, -4.0]), "{:?}", stands(&s));
    run(&mut s, "edit.undo", json!({}));
    assert!(same(stands(&s), [30.0, 25.0, -5.0]), "{:?}", stands(&s));

    // The hole is gone: it stays, and says so in red.
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "corner": [10, 10, -25], "operation": "join", "body_name": "Part"}));
    let now = follow(&s, setup(&s));
    assert!(same(stands(&s), [30.0, 25.0, -5.0]), "{:?}", stands(&s));
    assert!(now.findings.iter().any(|f| matches!(f, SetupFinding::JointLost { fixture, .. } if fixture == "clamp")), "{:?}", now.findings);
}

#[test]
fn a_fixture_joins_another_and_goes_with_it() {
    let dir = folder();
    let mut s = job(&write_vise(dir.path()));
    // The end of the first vise's bed, from the side: the vise, not the stock behind it.
    let Some(Meets::Fixture(new)) = click(&s, dir.path(), [300.0, 0.0, -75.0], [0.0, 0.0, -75.0]).unwrap() else { panic!("no fixture there") };
    assert_eq!(new.on, "vise");
    let target = new.middle;
    let j = joined(setup(&s), None, "clamp", BOTTOM, target, None, Some("vise")).unwrap();
    let mut uses = setup(&s).workholding.clone();
    uses[1].config.on = Some(Mount { fixture: "vise".into(), station: 1, turn: QuarterTurn::R0, at: Some(Frame::IDENTITY) });
    (uses[1].at, uses[1].joint) = (None, Some(j));
    save(&mut s, uses);
    let was = stands(&s);
    // The part of the vise it is on moves with the jaws' closing: so does the clamp.
    let mut uses = setup(&s).workholding.clone();
    uses[0].config.grip = Some(5.0);
    uses[0].config.opening = Opening::ToStock;
    save(&mut s, uses);
    let now = stands(&s);
    assert!((now[0] - was[0]).abs() < 1e-6 && (now[2] - was[2]).abs() > 1.0, "{was:?} {now:?}");
    // The clicked fixture itself is looked through.
    assert!(!matches!(click(&s, dir.path(), [400.0, 0.0, 100.0], [400.0, 0.0, 0.0]).unwrap(), Some(Meets::Fixture(n)) if n.on == "clamp"));
}
