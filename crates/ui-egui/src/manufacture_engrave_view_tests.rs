//! The Engrave form's text box: grabbing it, and where a drag puts the text.

use solidcraft_engine::doc::manufacture::model::{Engrave, EngraveContent};

use super::*;

fn text(t: &str, start: [f64; 2], height: f64, angle: f64) -> Engrave {
    Engrave {
        content: EngraveContent::Text { text: t.into() },
        start,
        top: 20.0,
        face: None,
        height,
        depth: 0.1,
        angle,
        clearance: 2.0,
        sharp_corners: true,
    }
}

#[test]
fn the_box_is_grabbed_inside_and_near_it_only() {
    let e = text("II", [10.0, 20.0], 6.0, 0.0);
    let length = text_length("II", 6.0);
    assert!(length > 0.0);
    assert!(on_box(&e, [10.0 + length / 2.0, 23.0]), "the middle");
    assert!(on_box(&e, [10.0 - 1.0, 19.0]), "a quarter of the height outside the corner");
    assert!(!on_box(&e, [10.0 - 2.0, 23.0]), "past the margin");
    assert!(!on_box(&e, [10.0 + length / 2.0, 20.0 + 6.0 + 2.0]), "above it");
}

#[test]
fn a_turned_box_is_grabbed_along_its_own_baseline() {
    // Turned a quarter turn: the text runs up +Y from the start, the letters stand toward -X.
    let e = text("II", [0.0, 0.0], 6.0, std::f64::consts::FRAC_PI_2);
    let length = text_length("II", 6.0);
    let [u, v] = in_text_frame(&e, [-3.0, length / 2.0]);
    assert!((u - length / 2.0).abs() < 1e-12 && (v - 3.0).abs() < 1e-12, "{u} {v}");
    assert!(on_box(&e, [-3.0, length / 2.0]));
    assert!(!on_box(&e, [3.0 + 2.0, length / 2.0]), "the other side of the baseline");
}

#[test]
fn a_drag_keeps_the_box_where_it_was_grabbed() {
    // Grabbed 4 along and 2 up from the start, let go at (30, 40): the start goes to (26, 38).
    assert_eq!(dragged_start([30.0, 40.0], [4.0, 2.0]), [26.0, 38.0]);
}

#[test]
fn an_open_engrave_form_has_a_box_in_the_wcs_or_its_picked_plane() {
    let mut app = crate::SolveApp::new(solidcraft_engine::Session::default(), crate::Services::default());
    assert!(form(&app).is_none());
    let program = serde_json::json!({"setups": [], "tools": []});
    let mut f = OperationForm::new(&app.session.doc, &program, "setup-1", StrategyChoice::Engrave);
    f.text = "A1".into();
    crate::manufacture_window::open(&mut app);
    let put = |app: &mut crate::SolveApp, f: &OperationForm| {
        if let Some(w) = app.manufacture.as_mut() {
            w.form = Some(Form::Operation(Box::new(f.clone())));
        }
    };
    put(&mut app, &f);
    assert!(form(&app).is_some_and(|f| engraving(&app, f).is_some()));
    // Tool orientation from a face, none picked yet: nothing to draw on.
    f.orientation = 1;
    put(&mut app, &f);
    assert!(form(&app).is_none(), "no plane picked yet");
    f.work_plane = Some(([0.0; 3], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0]));
    put(&mut app, &f);
    assert!(form(&app).is_some_and(|f| f.plane().is_some()), "drawn in the picked plane");
    f.strategy = StrategyChoice::Pocket;
    put(&mut app, &f);
    assert!(form(&app).is_none());
    assert!(open_form(&app).is_some_and(|f| f.plane().is_some()), "a pocket's plane still gets its axes");
}
