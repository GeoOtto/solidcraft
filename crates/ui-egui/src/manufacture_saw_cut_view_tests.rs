//! The setup form's saw-cut planes in the view: which planes show, and how a drag moves one.

use serde_json::json;

use super::*;
use crate::manufacture_stock::{STOCK_TYPES, SawCutRow};
use crate::manufacture_window::SetupForm;

#[test]
fn a_drag_moves_the_plane_by_the_share_of_the_move_along_its_axis() {
    // One mm along the axis moves the handle 2 points right: 10 points right is 5 mm.
    assert_eq!(dragged_at(1.0, [10.0, 0.0], [2.0, 0.0]), Some(6.0));
    // Across the axis it does not move; at an angle only the part along it counts.
    assert_eq!(dragged_at(1.0, [0.0, 7.0], [2.0, 0.0]), Some(1.0));
    assert_eq!(dragged_at(0.0, [3.0, 4.0], [0.0, 1.0]), Some(4.0));
    // An axis pointing at the viewer can't be dragged along.
    assert_eq!(dragged_at(1.0, [10.0, 0.0], [0.0, 0.0]), None);
}

#[test]
fn the_planes_are_the_square_cuts_and_the_one_being_typed() {
    let mut app = crate::SolveApp::new(solidcraft_engine::Session::default(), crate::Services::default());
    app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    let first = app.run("cam.setup.create", json!({})).unwrap()["setup"].as_str().unwrap().to_string();
    let kind = STOCK_TYPES.iter().position(|(t, _)| *t == StockType::FromSetup).unwrap();
    let mut stock = StockFields { kind, setups: vec![(first.clone(), "OP10".into())], ..Default::default() };
    stock.cuts = vec![
        SawCutRow { read: Some((0, 12.0, false)), read_for: first.clone(), ..Default::default() },
        SawCutRow { read: None, read_for: first.clone(), ..Default::default() },
    ];
    stock.cut_at = "5".into();
    stock.cut_axis = 2;
    stock.cut_keep = 1;
    crate::manufacture_window::open(&mut app);
    let form = SetupForm { editing: None, name: String::new(), op_number: String::new(), offset: String::new(), stock, refit: false };
    if let Some(w) = app.manufacture.as_mut() {
        w.form = Some(Form::Setup(Box::new(form)));
    }
    let f = fields(&app).unwrap();
    let shown = planes(&app, f);
    assert_eq!(shown.len(), 2, "the angled cut is not drawn: {shown:?}");
    assert_eq!(shown[0], Plane { cut: Some(0), axis: 0, at: 12.0, plus: false });
    assert_eq!(shown[1].cut, None);
    assert_eq!((shown[1].axis, shown[1].plus), (2, true));
    // Moving the typed plane writes its value back into the form.
    move_plane(&mut app, &first, None, 7.5);
    assert_eq!(fields(&app).unwrap().cut_at, crate::length_input::shown(&app.session.doc, 7.5));
    // Moving a cut moves its stored plane and its typed value.
    move_plane(&mut app, &first, Some(0), 3.0);
    let c = &fields(&app).unwrap().cuts[0];
    assert_eq!(c.read.map(|r| (r.0, r.2)), Some((0, false)));
    assert!(c.read.is_some_and(|r| (r.1 - 3.0).abs() < 1e-9), "{c:?}");
    assert_eq!(c.at_text, crate::length_input::shown(&app.session.doc, 3.0));
}
