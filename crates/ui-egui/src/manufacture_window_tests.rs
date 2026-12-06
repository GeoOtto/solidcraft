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
        stock: crate::manufacture_stock::StockFields { side: "0.1".into(), top: "0.05".into(), bottom: "".into(), ..Default::default() },
        refit: false,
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
    assert_eq!(p["stock_around"]["shape"], "box");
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

#[test]
fn each_stock_type_sends_its_own_parameter_in_millimetres() {
    use crate::manufacture_stock::{STOCK_TYPES, StockFields, StockType, edit_fields, stock_param};
    let doc = inch_doc();
    let at = |t: StockType| STOCK_TYPES.iter().position(|(x, _)| *x == t).unwrap();
    let close = |v: &Value, mm: f64| (v.as_f64().unwrap_or(f64::NAN) - mm).abs() < 1e-9;
    let f = |t: StockType| StockFields {
        kind: at(t),
        side: "0.1".into(),
        round_to: "0.5".into(),
        size: ["2".into(), "1".into(), "1".into()],
        diameter: "3".into(),
        length: "2".into(),
        inner_diameter: "1".into(),
        fixed_top: "0.05".into(),
        bodies: vec!["Part".into(), "Casting".into()],
        body: 1,
        setups: vec![("setup-1".into(), "OP10".into())],
        ..Default::default()
    };
    let (k, p) = stock_param(&doc, &f(StockType::RelativeTube)).unwrap().unwrap();
    assert_eq!(k, "stock_around");
    assert_eq!(p["shape"], "tube");
    assert!(close(&p["side"], 2.54) && close(&p["round_to"], 12.7) && close(&p["inner_diameter"], 25.4), "{p}");
    let (k, p) = stock_param(&doc, &f(StockType::FixedBox)).unwrap().unwrap();
    assert_eq!(k, "stock_fixed");
    assert!(close(&p["size"][0], 50.8) && close(&p["top"], 1.27) && p.get("diameter").is_none(), "{p}");
    let (_, p) = stock_param(&doc, &f(StockType::FixedCylinder)).unwrap().unwrap();
    assert!(close(&p["diameter"], 76.2) && close(&p["length"], 50.8) && p.get("inner_diameter").is_none(), "{p}");
    assert_eq!(stock_param(&doc, &f(StockType::Body)).unwrap().unwrap(), ("stock".into(), json!({"kind": "body", "body": "Casting"})));
    assert_eq!(stock_param(&doc, &f(StockType::FromSetup)).unwrap().unwrap().1, json!({"kind": "from_setup", "setup": "setup-1"}));
    let no_inner = StockFields { inner_diameter: "".into(), ..f(StockType::FixedTube) };
    assert!(stock_param(&doc, &no_inner).is_err());
    let no_body = StockFields { bodies: Vec::new(), ..f(StockType::Body) };
    assert!(stock_param(&doc, &no_body).is_err());
    // An edit shows the stock as it was made and sends nothing until it is changed.
    let setup = json!({
        "id": "setup-2",
        "stock": {"kind": "cylinder", "center": [0, 0, 0], "radius": 25.4, "z_min": -1.0, "z_max": 49.8},
        "stock_rule": {"kind": "relative_cylinder", "side": 2.54, "top": 0.0, "bottom": 0.0}
    });
    let mut e = edit_fields(&doc, &setup, vec![], vec![]);
    assert_eq!(e.stock_type(), StockType::RelativeCylinder);
    assert_eq!(stock_param(&doc, &e).unwrap(), None);
    e.side = "0.2".into();
    assert!(close(&stock_param(&doc, &e).unwrap().unwrap().1["side"], 5.08));
    let fixed = json!({"id": "s", "stock": {"kind": "box", "min": [0, 0, 0], "max": [50.8, 25.4, 25.4]}});
    let e = edit_fields(&doc, &fixed, vec![], vec![]);
    assert_eq!(e.stock_type(), StockType::FixedBox);
    assert_eq!(e.size[0], length_input::shown(&doc, 50.8));
    assert_eq!(stock_param(&doc, &e).unwrap(), None);
    // A dovetail blank is a box with a tenon: lengths in mm, the angle in radians, along X or Y.
    let dove =
        |t: StockType| StockFields { tenon_width: "0.5".into(), tenon_height: "0.25".into(), tenon_angle: "10 deg".into(), tenon_along: 1, ..f(t) };
    let (k, p) = stock_param(&doc, &dove(StockType::FixedDovetail)).unwrap().unwrap();
    assert_eq!(k, "stock_fixed");
    assert_eq!(p["shape"], "box");
    assert!(close(&p["size"][0], 50.8) && close(&p["tenon"]["width"], 12.7) && close(&p["tenon"]["height"], 6.35), "{p}");
    assert!(close(&p["tenon"]["angle"], 10f64.to_radians()) && p["tenon"]["along"] == "y", "{p}");
    let (k, p) = stock_param(&doc, &dove(StockType::RelativeDovetail)).unwrap().unwrap();
    assert_eq!(k, "stock_around");
    assert!(p["tenon"].is_object() && p["shape"] == "box", "{p}");
    assert!(stock_param(&doc, &f(StockType::FixedBox)).unwrap().unwrap().1.get("tenon").is_none());
    assert!(stock_param(&doc, &StockFields { tenon_width: "".into(), ..dove(StockType::FixedDovetail) }).is_err());
    let blank = json!({"id": "s", "stock": {"kind": "box", "min": [0, 0, 0], "max": [50.8, 25.4, 25.4],
        "tenon": {"width": 12.7, "height": 6.35, "angle": 10f64.to_radians(), "along": "y"}}});
    let e = edit_fields(&doc, &blank, vec![], vec![]);
    assert_eq!(e.stock_type(), StockType::FixedDovetail);
    assert_eq!((e.tenon_along, e.tenon_angle.as_str()), (1, "10 deg"));
    assert_eq!(stock_param(&doc, &e).unwrap(), None);
    // A new dovetail blank starts at the shop's tenon: 0.080" high, 45 degree flanks; only the
    // width is typed.
    let fresh = crate::manufacture_stock::new_fields(&doc, vec![], vec![]);
    let typed = StockFields { kind: at(StockType::FixedDovetail), size: ["2".into(), "1".into(), "1".into()], tenon_width: "0.5".into(), ..fresh };
    let (_, p) = stock_param(&doc, &typed).unwrap().unwrap();
    assert!(close(&p["tenon"]["height"], 2.032) && close(&p["tenon"]["angle"], 45f64.to_radians()) && p["tenon"]["along"] == "x", "{p}");
}

/// A saw cut typed in the earlier setup's WCS goes to the model as a plane in design
/// coordinates, comes back as the same words when the setup is edited, and a flip keeps the
/// other side; a face cut needs one flat face selected.
#[test]
fn saw_cuts_on_a_stock_from_an_earlier_setup() {
    use crate::manufacture_stock::{STOCK_TYPES, StockFields, StockType, add_cut, edit_fields, read_cuts, stock_param};
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    let made = h.app.run("cam.setup.create", json!({})).unwrap();
    let first = made["setup"].as_str().unwrap().to_string();
    let kind = STOCK_TYPES.iter().position(|(t, _)| *t == StockType::FromSetup).unwrap();
    let mut f = StockFields { kind, setups: vec![(first.clone(), "OP10".into())], cut_at: "12".into(), ..Default::default() };
    add_cut(&mut h.app, &mut f, false);
    assert_eq!(f.cut_error, None);
    assert_eq!(f.cuts.len(), 1);
    let read = f.cuts[0].read.unwrap();
    assert_eq!((read.0, read.2), (0, false));
    let at = read.1;
    f.cuts[0].note = "band saw, leave 0.050".into();
    let (_, p) = stock_param(&h.app.session.doc, &f).unwrap().unwrap();
    assert_eq!(p["kind"], "from_setup");
    let cut = &p["cuts"][0];
    assert_eq!(cut["note"], "band saw, leave 0.050");
    let normal: Vec<f64> = cut["normal"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    let wcs_x = h.app.session.doc.manufacture.setups[0].wcs.x_axis;
    assert!(normal.iter().zip(wcs_x).all(|(a, b)| (a - b).abs() < 1e-9), "the offcut is on the + side: {p}");
    // The engine takes it, and an edit shows the cut as it was typed.
    let second = h.app.run("cam.setup.create", json!({"stock": p})).unwrap();
    let id = second["setup"].as_str().unwrap();
    let stored = serde_json::to_value(h.app.session.doc.manufacture.setup(id).unwrap()).unwrap();
    let mut e = edit_fields(&h.app.session.doc, &stored, vec![], vec![(first.clone(), "OP10".into())]);
    assert_eq!(e.cuts.len(), 1);
    assert_eq!(e.cuts[0].read, None, "not read in the WCS until the form shows it");
    read_cuts(&mut h.app, &mut e, &first);
    let back = e.cuts[0].read.unwrap();
    assert_eq!((back.0, back.2), (0, false));
    assert!((back.1 - at).abs() < 1e-9);
    assert_eq!(stock_param(&h.app.session.doc, &e).unwrap(), None, "nothing changed");
    // Flipping keeps the other side; removing sends no cuts.
    e.cuts[0].normal = e.cuts[0].normal.map(|x| -x);
    assert!(stock_param(&h.app.session.doc, &e).unwrap().is_some());
    e.cuts.clear();
    assert!(stock_param(&h.app.session.doc, &e).unwrap().unwrap().1.get("cuts").is_none());
    // A face cut with nothing selected says what to do.
    add_cut(&mut h.app, &mut e, true);
    assert!(e.cuts.is_empty() && e.cut_error.is_some());
}
