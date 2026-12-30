//! Joining any piece by a point of its own from the setup form: the clicks, the card's rows, and
//! what a piece on the part no longer is.

use serde_json::json;
use solidcraft_engine::doc::manufacture::model::{FixtureDef, FixtureUse, SetupFinding, ZeroGeometry};

use super::*;
use crate::manufacture_fixture_build::add;
use crate::manufacture_fixture_build::tests::{riser, setup_open, typed, vise};
use crate::manufacture_workholding::{fields_of, list_param};

const Z: [f64; 3] = [0.0, 0.0, 1.0];
const BOTTOM: Frame = Frame { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, -1.0] };

fn inches() -> Document {
    Document { units: "in".into(), ..Document::default() }
}

fn clamp() -> FixtureDef {
    FixtureDef { id: "clamp".into(), name: "CLAMP".into(), stations: vec![], ..riser() }
}

fn joint(on_stock: bool) -> PieceJoint {
    let face = |name: &str| ZeroPick::Stock { geometry: ZeroGeometry::Face { name: name.into() } };
    let to = on_stock.then(|| PartPoint { to: face("+z"), facing: face("+z"), near: None, along: [1.0, 0.0, 0.0], out: Z });
    PieceJoint { own: BOTTOM, to, target: Frame { z_axis: Z, ..BOTTOM }, offset: [25.4, 0.0, 0.0], angle: 90.0, flip: false }
}

fn sent(doc: &Document, f: &WorkholdingFields) -> Vec<FixtureUse> {
    serde_json::from_value(list_param(doc, f).unwrap()).unwrap()
}

/// A vise holding the stock with a riser under it, and a clamp beside them.
fn built(doc: &Document) -> WorkholdingFields {
    let mut f = WorkholdingFields::default();
    for d in [riser(), vise(), clamp()] {
        add(doc, &mut f, &d);
    }
    f
}

fn find<'a>(f: &'a WorkholdingFields, id: &str) -> &'a UseFields {
    f.uses.iter().find(|u| u.use_id() == id).unwrap()
}

#[test]
fn a_clamp_joined_to_the_stock_stands_on_nothing_and_comes_off_onto_the_table() {
    let doc = inches();
    let mut f = built(&doc);
    join(&doc, &mut f, "clamp", joint(true), None);
    let u = find(&f, "clamp");
    assert!(u.on_part() && !u.table && u.on.is_none() && u.place_beside.is_none());
    let out = sent(&doc, &f);
    assert_eq!(out[2].joint, Some(joint(true)), "typed and read back the same, a quarter turn exact");
    assert!(out[0].joint.is_none() && find(&f, "vise").holds());
    // Opened again it is the same, with no place on the table to show, and nothing to save.
    let again = fields_of(&doc, FixtureUse { at: Some(Frame { origin: [1.0, 2.0, 3.0], ..Frame::IDENTITY }), ..out[2].clone() });
    assert!(again.on_part() && !again.table && again.table_x.is_empty());
    assert_eq!(again.at.map(|a| a.origin), Some([1.0, 2.0, 3.0]));
    // Off again: on the table, with a place still to be worked out.
    take_off(&mut f, "clamp");
    let u = find(&f, "clamp");
    assert!(u.joint.is_none() && u.table && u.place_beside.is_some());
}

#[test]
fn a_vise_holding_the_stock_joined_to_a_plate_goes_on_holding_it() {
    let doc = inches();
    let mut f = built(&doc);
    join(&doc, &mut f, "vise", joint(false), Some("clamp"));
    assert!(find(&f, "vise").holds());
    let (clamp, riser) = (find(&f, "clamp"), find(&f, "riser"));
    assert!(!clamp.table, "what it is on goes where the stock is");
    assert!(riser.table, "and the riser it left stands on the table");
    assert_eq!(under(&f, "vise"), ["vise", "clamp"]);
    // A second vise joined to the riser holds nothing there.
    add(&doc, &mut f, &vise());
    join(&doc, &mut f, "vise-2", joint(false), Some("riser"));
    assert!(!find(&f, "vise-2").holds() && find(&f, "vise").holds());
    // Moved to one of its joint points, the joint is gone.
    crate::manufacture_fixture_build::stand_on(&mut f, "vise-2", "riser", 2);
    assert!(find(&f, "vise-2").joint.is_none());
}

#[test]
fn a_joint_that_tilts_the_table_is_said_by_name() {
    crate::i18n::install();
    let doc = inches();
    let f = built(&doc);
    let lines = crate::manufacture_stock_joint::said(&doc, &f, &[SetupFinding::JointTiltsTable { fixture: "riser".into() }]);
    assert!(lines.len() == 1 && lines[0].contains("RISER"), "{lines:?}");
}

/// The whole thing in the window: a click on a clamp, one on the part, and it stands there.
#[test]
fn a_click_on_the_clamp_and_one_on_the_part_join_it() {
    fn rows(h: &crate::scenario::Harness) -> &WorkholdingFields {
        let Some(Form::Setup(f)) = h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else { panic!("the setup form") };
        &f.workholding
    }
    let dir = std::env::temp_dir().join(format!("solidcraft-piece-joint-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut h = setup_open(false);
    h.app.preferences.cam_fixture_library = dir.to_string_lossy().into_owned();
    let plate = json!({"folder": dir.to_string_lossy(), "name": "P", "length": 152.4, "width": 152.4, "thickness": 25.4});
    let made = h.app.session.execute("cam.fixtures.new_plate", &plate).unwrap();
    let def: FixtureDef = serde_json::from_value(made["fixture"].clone()).unwrap();
    let id = def.id.clone();
    let thick = def.stations[0].origin[2];
    typed(&mut h, |doc, f| {
        f.workholding.folder = dir.to_string_lossy().into_owned();
        add(doc, &mut f.workholding, &def);
        start(&mut f.workholding, &id);
    });
    h.frames(60);
    let at = h.app.manufacture.as_ref().and_then(|w| match w.form.as_ref()? {
        Form::Setup(f) => f.preview.as_ref()?.1.as_ref()?.joints.first().map(|j| j.at),
        _ => None,
    });
    let at = at.expect("the plate's joint points are drawn");
    // Beside that point, past its hole, on the bare top.
    h.step(&json!({"click": {"world": [at[0] + 6.0, at[1] + 20.0, at[2]]}})).unwrap();
    h.frames(3);
    let p = rows(&h).build.piece.clone().expect("still being joined");
    assert!(p.own.is_some_and(|own| (own.origin[2] - thick).abs() < 1e-6), "{p:?}");
    // The middle of the block's top.
    h.step(&json!({"click": {"world": [20, 15, 20]}})).unwrap();
    h.frames(3);
    let f = rows(&h);
    assert_eq!(f.build.piece, None);
    let j = f.uses[0].joint.as_ref().expect("joined");
    assert!(j.to.is_some(), "{j:?}");
    let drawn = crate::manufacture_fixture_view::shown_setup(&h.app).unwrap().0;
    assert!(drawn.workholding[0].at.is_some() && drawn.workholding[0].joint.is_some());
    // Esc puts down one being joined and leaves the form open.
    typed(&mut h, |_, f| start(&mut f.workholding, &id));
    h.frames(2);
    h.step(&json!({"key": "Escape"})).unwrap();
    h.frames(2);
    assert_eq!(rows(&h).build.piece, None);
    let _ = std::fs::remove_dir_all(&dir);
}
