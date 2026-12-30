//! The setup form's fixtures standing on the table in the view: which have a handle, and how a
//! drag moves one.

use serde_json::json;
use solidcraft_engine::doc::manufacture::model::{
    FixtureConfig, FixtureDef, FixtureKind, FixturePart, FixtureUse, Frame, ModelRef, Opening, PartRole, QuarterTurn, Seat, Slide,
};

use super::*;
use crate::manufacture_window::SetupForm;
use crate::manufacture_workholding::template_fields;

fn vise() -> FixtureDef {
    FixtureDef {
        proshop: None,
        id: "kurt6".into(),
        name: "6 in Kurt".into(),
        kind: FixtureKind::Vise,
        source: "test".into(),
        model: ModelRef { path: "vise.step".into(), sha256: "0".repeat(64) },
        parts: vec![
            FixturePart { name: "base".into(), bodies: vec!["Body".into()], role: PartRole::Base },
            FixturePart { name: "fixed".into(), bodies: vec!["Fixed".into()], role: PartRole::FixedJaw },
            FixturePart { name: "moving".into(), bodies: vec!["Moving".into()], role: PartRole::MovingJaw },
        ],
        slide: Some(Slide { axis: [0.0, 1.0, 0.0], model_opening: 50.0, open_max: 200.0, centering: false }),
        jaw_sets: vec![],
        seat: Some(Seat {
            frame: Frame { origin: [0.0, 0.0, 50.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] },
            jaw_height: 40.0,
            jaw_width: None,
        }),
        mounts: vec![],
        stations: vec![],
        min_grip: None,
        dovetail: None,
        configs: vec![],
        datums: vec![],
        nickname: None,
    }
}

fn plain() -> FixtureConfig {
    FixtureConfig { name: String::new(), jaw_set: None, plain_jaws: false, gripper: false, opening: Opening::ToStock, grip: None, turn: QuarterTurn::R0, on: None, parallels: None, cut: None, reversed: None }
}

#[test]
fn a_drag_keeps_the_fixture_where_it_was_grabbed() {
    // Grabbed 3 mm right of its place: the pointer at 50 puts the place at 47.
    assert_eq!(dragged_place([50.0, 20.0], [3.0, -2.0]), [47.0, 22.0]);
    assert_eq!(dragged_place([0.0, 0.0], [0.0, 0.0]), [0.0, 0.0]);
}

#[test]
fn only_the_fixtures_standing_on_the_table_in_a_saved_setup_have_a_handle() {
    let mut app = crate::SolveApp::new(solidcraft_engine::Session::default(), crate::Services::default());
    app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    let setup = app.run("cam.setup.create", json!({})).unwrap()["setup"].as_str().unwrap().to_string();
    let at = Frame { origin: [200.0, 10.0, -30.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] };
    let uses = vec![
        FixtureUse { id: String::new(), def: vise(), config: plain(), at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None },
        FixtureUse { id: "kurt6-2".into(), def: vise(), config: plain(), at: Some(at), offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None },
        FixtureUse { id: "kurt6-3".into(), def: vise(), config: plain(), at: Some(at), offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None },
    ];
    let mut workholding = template_fields(&app.session.doc, &uses);
    // The third still waits for its place beside the second: no handle yet.
    workholding.uses[2].place_beside = Some("kurt6-2".into());
    crate::manufacture_window::open(&mut app);
    let setup_form = SetupForm { editing: Some(setup.clone()), workholding, ..Default::default() };
    if let Some(w) = app.manufacture.as_mut() {
        w.form = Some(Form::Setup(Box::new(setup_form)));
    }
    let (_, f) = form_of(&app);
    let shown = standing(&app, f);
    assert_eq!(shown.len(), 1, "the holder and the one still waiting have no handle: {shown:?}");
    assert_eq!(shown[0].index, 1);
    assert_eq!(shown[0].name, "kurt6-2");
    assert!(shown[0].at.iter().zip(at.origin).all(|(a, b)| (a - b).abs() < 1e-6), "{shown:?}");
    // A new setup (not saved yet) shows none: its fixtures are drawn once it is.
    if let Some(Form::Setup(f)) = app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
        f.editing = None;
    }
    assert!(form(&app).is_none());
}

fn form_of(app: &SolveApp) -> (&str, &WorkholdingFields) {
    form(app).expect("a saved setup is being edited")
}
