//! The jaw-version picker's list and pictures.

use serde_json::json;
use solidcraft_doc::manufacture::model::{DovetailRule, FixtureUse, Frame, JawGrip, JawSet, ModelRef, Seat};

use super::*;
use crate::cmd::manufacture_fixture_solids::tests::{folder, plain, vise, write_vise};

fn run(s: &mut Session, id: &str, params: serde_json::Value) -> serde_json::Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn dt_set() -> JawSet {
    JawSet {
        name: "DT jaws".into(),
        fixed_bodies: vec!["Fixed".into()],
        moving_bodies: vec!["Moving".into()],
        seat: Some(Seat { frame: Frame { origin: [0.0, 0.0, 86.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] }, jaw_height: 4.0, jaw_width: None }),
        grips: JawGrip::Dovetail { rule: DovetailRule { angle: 45f64.to_radians(), height: 2.032, width_min: 5.0, width_max: 60.0 } },
        model: None,
        frame: None,
        replaces: vec![],
        grip_inset: None,
        pair: None,
    }
}

/// A session with one part and the form parameters of a new setup holding `def` on `stock`.
fn form(def: &FixtureDef, stock: serde_json::Value) -> (Session, serde_json::Value) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    let one = FixtureUse { id: String::new(), def: def.clone(), config: plain(), at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None };
    let params = json!({"stock": stock, "workholding": [one]});
    (s, params)
}

#[test]
fn automatic_names_what_it_would_fit_and_each_version_says_whether_it_fits_the_stock() {
    let mut def = vise(&"0".repeat(64));
    def.jaw_sets = vec![dt_set()];
    // Square stock: Automatic keeps the plain jaws, and the DT jaws hold no tenon.
    let (s, square) = form(&def, json!({"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]}));
    let v = jaw_versions(&s, &square, "vise").unwrap();
    assert_eq!(v.picked_auto, None);
    assert_eq!(v.versions.len(), 1);
    assert_eq!((v.versions[0].name.as_str(), v.versions[0].grip), ("DT jaws", "dovetail"));
    // A tenon the DT jaws take: Automatic picks them, and they fit.
    let tenon = json!({"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0], "tenon": {"width": 20.0, "height": 2.032, "angle": 45f64.to_radians(), "along": "x"}});
    let (s, dt) = form(&def, tenon);
    let v = jaw_versions(&s, &dt, "vise").unwrap();
    assert_eq!(v.picked_auto.as_deref(), Some("DT jaws"));
    assert!(v.versions[0].fits, "{:?}", v.versions[0]);
    assert_eq!(v.versions[0].picture_key, picture_key(&def, Some("DT jaws")));
    assert!(jaw_versions(&s, &dt, "nope").is_err());
}

#[test]
fn a_picture_of_the_vise_with_a_version_fitted_or_none_when_its_file_is_missing() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let mut def = vise(&hash);
    def.jaw_sets = vec![dt_set()];
    let png = jaw_version_picture(dir.path(), &def, Some("DT jaws")).unwrap().expect("a picture");
    assert!(png.starts_with(b"\x89PNG"));
    assert!(jaw_version_picture(dir.path(), &def, None).unwrap().is_some());
    assert!(jaw_version_picture(dir.path(), &def, Some("nope")).is_err());
    let mut gone = def.clone();
    gone.jaw_sets[0].model = Some(ModelRef { path: "jaws/missing.step".into(), sha256: "a".repeat(64) });
    gone.jaw_sets[0].replaces = vec!["Fixed".into(), "Moving".into()];
    assert_eq!(jaw_version_picture(dir.path(), &gone, Some("DT jaws")).unwrap(), None);
}

#[test]
fn a_picture_is_kept_under_all_that_it_shows() {
    let mut def = vise(&"0".repeat(64));
    def.jaw_sets = vec![dt_set()];
    let (plain, fitted) = (picture_key(&def, None), picture_key(&def, Some("DT jaws")));
    assert_ne!(plain, fitted);
    let mut less = def.clone();
    less.parts.truncate(1);
    assert_ne!(picture_key(&less, None), plain, "one model file, other bodies");
    assert_ne!(picture_key(&less, Some("DT jaws")), fitted);
    let mut called = def.clone();
    called.nickname = Some("Big one".into());
    assert_eq!(picture_key(&called, None), plain, "a nickname shows nowhere in it");
    let changes: [fn(&mut JawSet); 5] = [
        |j| j.fixed_bodies.clear(),
        |j| j.moving_bodies.clear(),
        |j| j.replaces.push("Fixed".into()),
        |j| j.frame = Some(Frame::IDENTITY),
        |j| j.model = Some(ModelRef { path: "jaws.step".into(), sha256: "a".repeat(64) }),
    ];
    for (k, change) in changes.iter().enumerate() {
        let mut other = def.clone();
        change(&mut other.jaw_sets[0]);
        assert_ne!(picture_key(&other, Some("DT jaws")), fitted, "change {k} of the jaws");
        assert_eq!(picture_key(&other, None), plain, "change {k} shows only with the jaws fitted");
    }
}
