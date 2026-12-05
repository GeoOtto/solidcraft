//! The Manufacture window: its forms build the `cam.*` commands' parameters in the design's unit,
//! and the ribbon opens it.

use serde_json::{Value, json};

use super::*;
use crate::scenario::Harness;

fn inch_doc() -> solidcraft_engine::doc::Document {
    solidcraft_engine::doc::Document { units: "in".into(), ..Default::default() }
}

#[test]
fn a_setup_form_sends_its_stock_growth_in_millimetres() {
    let f = SetupForm {
        name: "Vise".into(),
        op_number: "20".into(),
        offset: "55".into(),
        side: "0.1".into(),
        top: "0.05".into(),
        bottom: "".into(),
        editing: None,
    };
    let p = setup_params(&inch_doc(), &f).unwrap();
    assert_eq!(p["name"], "Vise");
    assert_eq!(p["op_number"], json!(20));
    assert_eq!(p["wcs"]["offset"], json!({"kind": "standard", "number": 55}));
    assert_eq!(parse_offset("G154 P3"), Some(json!({"kind": "extended", "p": 3})));
    assert_eq!(parse_offset("p12"), Some(json!({"kind": "extended", "p": 12})));
    assert_eq!(parse_offset("G59"), Some(json!({"kind": "standard", "number": 59})));
    assert_eq!(parse_offset("60"), None);
    assert_eq!(parse_offset("P0"), None);
    let close = |v: &Value, mm: f64| (v.as_f64().unwrap() - mm).abs() < 1e-9;
    assert!(close(&p["stock_around"]["side"], 2.54), "{p}");
    assert!(close(&p["stock_around"]["top"], 1.27), "{p}");
    assert!(close(&p["stock_around"]["bottom"], 0.0), "{p}");
    let bad = SetupForm { offset: "G60".into(), ..f.clone() };
    assert!(setup_params(&inch_doc(), &bad).is_err());
    let bad = SetupForm { op_number: "twenty".into(), ..f };
    assert!(setup_params(&inch_doc(), &bad).is_err());
}

#[test]
fn the_ribbon_opens_the_window_and_its_forms_make_the_program() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    h.app.start("cam.setup.create");
    h.frames(2);
    let w = h.app.manufacture.as_ref().expect("New Setup opens the window");
    let Some(Form::Setup(f)) = w.form.clone() else { panic!("on a new setup's form") };
    let params = setup_params(&h.app.session.doc, &f).unwrap();
    h.app.run("cam.setup.create", params).unwrap();
    assert_eq!(h.app.session.doc.manufacture.setups.len(), 1);
    assert_eq!(h.app.session.doc.manufacture.setups[0].name, "OP10");
    // Undo takes the setup away and the window lets go of it.
    h.app.manufacture.as_mut().unwrap().pick = Some(Pick::Setup(h.app.session.doc.manufacture.setups[0].id.clone()));
    h.app.run("edit.undo", json!({})).unwrap();
    h.frames(2);
    assert!(h.app.session.doc.manufacture.setups.is_empty());
    assert_eq!(h.app.manufacture.as_ref().unwrap().pick, None);
}
