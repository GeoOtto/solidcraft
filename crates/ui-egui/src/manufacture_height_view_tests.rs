//! The operation form's heights in the view: which planes show, and how a drag sets a height.

use serde_json::json;

use super::*;
use crate::manufacture_operation_form::StrategyChoice;

fn app_with_form(strategy: StrategyChoice) -> SolveApp {
    let mut app = crate::SolveApp::new(solidcraft_engine::Session::default(), crate::Services::default());
    app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    let setup = app.run("cam.setup.create", json!({})).unwrap()["setup"].as_str().unwrap().to_string();
    let program = app.run("cam.program", json!({})).unwrap()["program"].clone();
    let form = OperationForm::new(&app.session.doc, &program, &setup, strategy);
    crate::manufacture_window::open(&mut app);
    if let Some(w) = app.manufacture.as_mut() {
        w.form = Some(Form::Operation(Box::new(form)));
    }
    app
}

#[test]
fn a_form_with_passes_shows_its_four_heights_and_a_drag_types_the_value() {
    let mut app = app_with_form(StrategyChoice::Pocket);
    {
        let f = form(&app).unwrap();
        let shown: Vec<Height> = heights(&app, f).into_iter().map(|(h, _)| h).collect();
        assert_eq!(shown, HEIGHTS.to_vec(), "every height that reads is drawn");
    }
    // A drag puts the value in the box as the person would type it, and the plane follows.
    move_height(&mut app, Height::Top, -2.5);
    move_height(&mut app, Height::Clearance, 30.0);
    let f = form(&app).unwrap();
    assert_eq!(f.top, crate::length_input::shown(&app.session.doc, -2.5));
    assert_eq!(f.clearance, crate::length_input::shown(&app.session.doc, 30.0));
    let top = heights(&app, f).into_iter().find(|(h, _)| *h == Height::Top).map(|(_, z)| z).unwrap();
    assert!((top + 2.5).abs() < 1e-6, "{top}");
    // A dragged height is the person's: it no longer matches what the form filled in, so a
    // refill from picks leaves it.
    assert_ne!(f.filled.top.as_deref(), Some(f.top.as_str()));
}

#[test]
fn a_box_that_does_not_read_draws_no_plane() {
    let mut app = app_with_form(StrategyChoice::Contour);
    if let Some(Form::Operation(f)) = app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
        f.retract = "two inches".into();
    }
    let f = form(&app).unwrap();
    assert!(heights(&app, f).iter().all(|(h, _)| *h != Height::Retract));
}

#[test]
fn a_form_without_passes_draws_no_heights() {
    for strategy in [StrategyChoice::Drill, StrategyChoice::Engrave, StrategyChoice::Probe, StrategyChoice::ProbeGeometry] {
        let mut app = app_with_form(strategy);
        assert!(form(&app).is_none(), "{strategy:?}");
        // Nothing to move either.
        move_height(&mut app, Height::Top, 1.0);
    }
}
