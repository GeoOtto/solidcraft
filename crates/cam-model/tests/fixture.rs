//! How workholding and dovetail stock are written and read.

use solidcraft_cam_model::{
    DovetailRule, FixtureConfig, FixtureDef, FixtureKind, FixturePart, FixtureUse, Frame, JawGrip, JawSet, ModelRef, Mount, OFFSET_PLACE_MAX,
    OffsetFrom, OffsetPlace, Opening, Parallels, PartRole, QuarterTurn, RunOn, RunOrder, Seat, Setup, SetupFinding, Slide, Stock, StockAxis, Tenon,
    Wcs, WorkOffset,
};

fn setup(stock: Stock, workholding: Vec<FixtureUse>) -> Setup {
    Setup {
        fixture_avoid: None,
        id: "s1".into(),
        name: "OP10".into(),
        op_number: Some(10),
        machine: None,
        wcs: Wcs { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0], offset: WorkOffset::G54 },
        stock,
        fixture_bodies: vec![],
        fixture_links: vec![],
        zero_from: None,
        made_by: None,
        offset_place: None,
        run_on: Vec::new(),
        run_order: Default::default(),
        workholding,
        findings: vec![],
        stock_rule: None,
        part_bodies: vec!["Part".into()],
        operations: vec![],
        material: None,
        material_text: None,
    }
}

fn vise() -> FixtureDef {
    let seat =
        Seat { frame: Frame { origin: [0.0, 0.0, 50.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] }, jaw_height: 44.45, jaw_width: None };
    FixtureDef {
        proshop: None,
        id: "vise-6".into(),
        name: "6 in vise".into(),
        kind: FixtureKind::Vise,
        source: "hand-made test vise".into(),
        model: ModelRef { path: "vises/vise-6.step".into(), sha256: "00".repeat(32) },
        parts: vec![
            FixturePart { name: "body".into(), bodies: vec!["Body".into()], role: PartRole::Base },
            FixturePart { name: "fixed".into(), bodies: vec!["Fixed".into()], role: PartRole::FixedJaw },
            FixturePart { name: "moving".into(), bodies: vec!["Moving".into()], role: PartRole::MovingJaw },
        ],
        slide: Some(Slide { axis: [0.0, -1.0, 0.0], model_opening: 50.0, open_max: 230.0, centering: false }),
        jaw_sets: vec![JawSet {
            name: "soft".into(),
            fixed_bodies: vec!["SoftA".into()],
            moving_bodies: vec!["SoftB".into()],
            seat: None,
            grips: Default::default(),
            model: None,
            frame: None,
            replaces: vec![],
            grip_inset: None,
        }],
        seat: Some(seat),
        mounts: vec![Frame::IDENTITY],
        stations: vec![],
        min_grip: Some(3.0),
        dovetail: None,
        configs: vec![FixtureConfig {
            name: "soft, 90".into(),
            jaw_set: Some("soft".into()),
            plain_jaws: false,
            gripper: false,
            opening: Opening::ToStock,
            grip: None,
            turn: QuarterTurn::R90,
            on: None,
            parallels: Some(Parallels { height: 34.925, fixed_thickness: 3.175, moving_thickness: 4.7625, length: Some(152.4) }),
        }],
        datums: vec![],
    }
}

#[test]
fn a_setup_written_before_workholding_reads_with_none_and_writes_without_it() {
    let json = r#"{"id":"s1","name":"OP10","op_number":10,"machine":null,
        "wcs":{"origin":[0.0,0.0,0.0],"x_axis":[1.0,0.0,0.0],"z_axis":[0.0,0.0,1.0],"offset":{"kind":"standard","number":54}},
        "stock":{"kind":"box","min":[0.0,0.0,-20.0],"max":[100.0,50.0,0.0]},
        "fixture_bodies":[],"part_bodies":["Part"],"operations":[]}"#;
    let s: Setup = serde_json::from_str(json).unwrap();
    assert_eq!(s, setup(Stock::Box { min: [0.0, 0.0, -20.0], max: [100.0, 50.0, 0.0], tenon: None }, vec![]));
    let out = serde_json::to_string(&s).unwrap();
    assert!(!out.contains("workholding") && !out.contains("tenon"), "{out}");
}

#[test]
fn workholding_and_a_tenon_round_trip() {
    let tenon = Tenon { width: 12.7, height: 4.0, angle: 20f64.to_radians(), along: StockAxis::X };
    let plate = FixtureDef {
        proshop: None,
        id: "plate".into(),
        name: "base plate".into(),
        kind: FixtureKind::Plate,
        source: "hand-made test plate".into(),
        model: ModelRef { path: "plate.sc".into(), sha256: "11".repeat(32) },
        parts: vec![FixturePart { name: "plate".into(), bodies: vec!["Plate".into()], role: PartRole::Base }],
        slide: None,
        jaw_sets: vec![],
        seat: None,
        mounts: vec![Frame::IDENTITY],
        stations: vec![Frame { origin: [100.0, 0.0, 25.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] }],
        min_grip: None,
        dovetail: Some(DovetailRule { angle: 20f64.to_radians(), height: 4.0, width_min: 10.0, width_max: 40.0 }),
        configs: vec![],
        datums: vec![],
    };
    let mut config = vise().configs[0].clone();
    config.on = Some(Mount { fixture: "plate".into(), station: 1, turn: QuarterTurn::R270 });
    let s = setup(
        Stock::Box { min: [0.0, 0.0, -30.0], max: [80.0, 60.0, 0.0], tenon: Some(tenon) },
        vec![
            FixtureUse {
                id: String::new(),
                def: plate,
                config: FixtureConfig {
                    name: String::new(),
                    jaw_set: None,
                    plain_jaws: false,
                    gripper: false,
                    opening: Opening::Value { mm: 0.0 },
                    grip: None,
                    turn: QuarterTurn::R0,
                    on: None,
                    parallels: None,
                },
                at: Some(Frame::IDENTITY),
                offset: None,
            },
            FixtureUse { id: String::new(), def: vise(), config, at: None, offset: None },
        ],
    );
    let json = serde_json::to_string(&s).unwrap();
    assert!(json.contains(r#""tenon":{"width":12.7,"#), "{json}");
    assert!(json.contains(r#""opening":{"kind":"to_stock"}"#), "{json}");
    assert!(json.contains(r#""role":"moving_jaw""#), "{json}");
    assert_eq!(serde_json::from_str::<Setup>(&json).unwrap(), s);
}

#[test]
fn a_config_with_only_a_name_takes_the_defaults() {
    let c: FixtureConfig = serde_json::from_str(r#"{"name":"plain"}"#).unwrap();
    assert_eq!(
        c,
        FixtureConfig {
            name: "plain".into(),
            jaw_set: None,
            plain_jaws: false,
            gripper: false,
            opening: Opening::ToStock,
            grip: None,
            turn: QuarterTurn::R0,
            on: None,
            parallels: None
        }
    );
}

#[test]
fn a_setup_finding_of_an_unknown_kind_is_kept_as_other() {
    let f: SetupFinding = serde_json::from_str(r#"{"kind":"clamp_too_loose","fixture":"v","torque":3.0}"#).unwrap();
    assert_eq!(f, SetupFinding::Other);
    let g = SetupFinding::GripTooShallow { fixture: "vise-6".into(), grip: 2.0, min: 3.0 };
    assert_eq!(serde_json::from_str::<SetupFinding>(&serde_json::to_string(&g).unwrap()).unwrap(), g);
}

#[test]
fn a_missing_fixture_finding_is_written_by_kind_and_left_out_when_there_is_none() {
    let mut s = setup(Stock::Box { min: [0.0, 0.0, -20.0], max: [100.0, 50.0, 0.0], tenon: None }, vec![]);
    assert!(!serde_json::to_string(&s).unwrap().contains("findings"));
    s.findings = vec![SetupFinding::FixtureMissing { fixture: "vise-6".into() }];
    let out = serde_json::to_string(&s).unwrap();
    assert!(out.contains(r#""findings":[{"kind":"fixture_missing","fixture":"vise-6"}]"#), "{out}");
    assert_eq!(serde_json::from_str::<Setup>(&out).unwrap(), s);
}

#[test]
fn a_missing_fixture_finding_clears_once_the_setup_holds_that_fixture() {
    let stock = Stock::Box { min: [0.0, 0.0, -20.0], max: [100.0, 50.0, 0.0], tenon: None };
    let mut s = setup(stock.clone(), vec![]);
    s.findings = vec![
        SetupFinding::FixtureMissing { fixture: "vise-6".into() },
        SetupFinding::FixtureMissing { fixture: "riser".into() },
        SetupFinding::Other,
    ];
    s.clear_settled_findings();
    assert_eq!(s.findings.len(), 3, "nothing changed, nothing cleared");
    let def = vise();
    let config = def.configs[0].clone();
    s.workholding = vec![FixtureUse { id: String::new(), def, config, at: None, offset: None }];
    s.clear_settled_findings();
    assert_eq!(s.findings, vec![SetupFinding::FixtureMissing { fixture: "riser".into() }, SetupFinding::Other]);
}

#[test]
fn a_zero_the_template_could_not_set_clears_once_the_zero_comes_from_picks() {
    let mut s = setup(Stock::Box { min: [0.0, 0.0, -20.0], max: [100.0, 50.0, 0.0], tenon: None }, vec![]);
    let f = SetupFinding::ZeroNotFromTemplate { why: "\"bed\" of fixture \"vise\" is not there".into() };
    s.findings = vec![f.clone()];
    let out = serde_json::to_string(&s).unwrap();
    assert!(out.contains(r#"{"kind":"zero_not_from_template","why":"#), "{out}");
    s.clear_settled_findings();
    assert_eq!(s.findings, vec![f.clone()], "no picks yet: kept");
    s.zero_from = Some(vec![]);
    s.clear_settled_findings();
    assert_eq!(s.findings, vec![f], "an empty pick list sets nothing");
    s.zero_from = Some(vec![solidcraft_cam_model::ZeroPick::Datum { fixture: "vise".into(), datum: "bed".into() }]);
    s.clear_settled_findings();
    assert!(s.findings.is_empty());
}

#[test]
fn operations_and_table_fixtures_follow_a_moved_zero_and_a_turn_goes_through_with_a_warning() {
    let op: solidcraft_cam_model::Operation = serde_json::from_value(serde_json::json!({
        "id": "op1", "name": "Pocket 1", "tool": "em10", "spindle_rpm": 9000.0, "cutting_feed": 2000.0, "plunge_feed": 500.0,
        "coolant": "flood", "compensation": "computer", "suppressed": false,
        "kind": {"kind": "three_axis", "strategy": "pocket2d", "faces": ["Part::F1"], "passes": {
            "top": 0.0, "bottom": -5.08, "stepdown": 1.0, "stepover": 5.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
            "clearance_height": 15.0, "retract_height": 5.0, "ramp_angle": null, "lead_radius": 1.0}}
    }))
    .unwrap();
    let plate = FixtureUse {
        id: String::new(),
        def: vise(),
        config: vise().configs[0].clone(),
        at: Some(Frame { origin: [10.0, 0.0, -25.4], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] }),
        offset: None,
    };
    // Zero on top of 1 in stock, then moved down to the stock bottom (25.4 mm).
    let mut s = setup(Stock::Box { min: [0.0, 0.0, -25.4], max: [40.0, 30.0, 0.0], tenon: None }, vec![plate]);
    s.wcs.origin = [0.0, 0.0, 25.4];
    // A bore follows as the pocket does (Bench Ben).
    let mut bore = op.clone();
    bore.id = "op2".into();
    let solidcraft_cam_model::OperationKind::ThreeAxis(solidcraft_cam_model::Strategy::Pocket2d { passes: p, .. }) = &op.kind else { panic!() };
    bore.kind = solidcraft_cam_model::OperationKind::ThreeAxis(solidcraft_cam_model::Strategy::Bore {
        holes: vec!["Part::F2".into()],
        internal: true,
        passes: p.clone(),
        pitch: None,
        radial_passes: None,
        finishing_passes: 1,
        spring_pass: false,
        direction: Default::default(),
    });
    // Flow and Blend keep their heights over the part too.
    let faces = vec!["Part::F3".to_string()];
    let (mut flow, mut blend) = (op.clone(), op.clone());
    flow.id = "op3".into();
    blend.id = "op4".into();
    flow.kind = solidcraft_cam_model::OperationKind::ThreeAxis(solidcraft_cam_model::Strategy::Flow3d {
        faces: faces.clone(),
        passes: p.clone(),
        along: Default::default(),
        cusp: None,
        tolerance: 0.01,
        surfaces: Vec::new(),
        direction: Default::default(),
    });
    blend.kind = solidcraft_cam_model::OperationKind::ThreeAxis(solidcraft_cam_model::Strategy::Blend3d {
        faces,
        passes: p.clone(),
        extension: 0.0,
        curves: None,
        order: Default::default(),
        cusp: None,
        tolerance: 0.01,
        surfaces: Vec::new(),
        direction: Default::default(),
    });
    s.operations = vec![op, bore, flow, blend];
    let old = s.wcs.clone();
    s.wcs.origin = [0.0, 0.0, 0.0];
    s.follow_moved_zero(&old).unwrap();
    let solidcraft_cam_model::OperationKind::ThreeAxis(solidcraft_cam_model::Strategy::Bore { passes: bp, .. }) = &s.operations[1].kind else {
        panic!()
    };
    assert!((bp.top - 25.4).abs() < 1e-9 && (bp.bottom - 20.32).abs() < 1e-9, "{bp:?}");
    for o in &s.operations[2..] {
        let solidcraft_cam_model::OperationKind::ThreeAxis(
            solidcraft_cam_model::Strategy::Flow3d { passes, .. } | solidcraft_cam_model::Strategy::Blend3d { passes, .. },
        ) = &o.kind
        else {
            panic!("{:?}", o.kind)
        };
        assert!((passes.top - 25.4).abs() < 1e-9 && (passes.bottom - 20.32).abs() < 1e-9, "{}: {passes:?}", o.id);
    }
    let solidcraft_cam_model::OperationKind::ThreeAxis(solidcraft_cam_model::Strategy::Pocket2d { passes, .. }) = &s.operations[0].kind else {
        panic!("{:?}", s.operations[0].kind)
    };
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(close(passes.top, 25.4) && close(passes.bottom, 20.32), "the pocket stays 0.200 in below the stock top: {passes:?}");
    assert!(close(passes.clearance_height, 40.4) && close(passes.retract_height, 30.4), "{passes:?}");
    assert!(close(s.workholding[0].at.as_ref().unwrap().origin[2], 0.0), "the plate stays on the table");
    // A sideways move leaves heights alone.
    let old = s.wcs.clone();
    s.wcs.origin = [5.0, 0.0, 0.0];
    s.follow_moved_zero(&old).unwrap();
    let solidcraft_cam_model::OperationKind::ThreeAxis(solidcraft_cam_model::Strategy::Pocket2d { passes, .. }) = &s.operations[0].kind else {
        panic!()
    };
    assert!(close(passes.top, 25.4));
    assert!(close(s.workholding[0].at.as_ref().unwrap().origin[0], 5.0));
    // A turn goes through with operations (George: "i should be able to change anything"):
    // they keep their numbers and one warning names them until each is saved again.
    let old = s.wcs.clone();
    let before = s.clone();
    s.wcs.x_axis = [0.0, 1.0, 0.0];
    s.follow_moved_zero(&old).unwrap();
    assert_eq!(s.operations, before.operations);
    let ids: Vec<String> = s.operations.iter().map(|o| o.id.clone()).collect();
    assert!(
        matches!(&s.findings[..], [solidcraft_cam_model::SetupFinding::OperationsNotFollowed { operations, why }] if *operations == ids && why.contains("turned")),
        "{:?}",
        s.findings
    );
    // Turned again: still one warning, the operation named once.
    let old = s.wcs.clone();
    s.wcs.x_axis = [-1.0, 0.0, 0.0];
    s.follow_moved_zero(&old).unwrap();
    assert!(matches!(&s.findings[..], [solidcraft_cam_model::SetupFinding::OperationsNotFollowed { operations, .. }] if *operations == ids));
    s.operation_checked(&ids[0]);
    assert_eq!(s.findings.len(), 1, "one operation still to look at");
    // A deleted operation drops off too.
    s.operations.truncate(1);
    s.clear_settled_findings();
    assert!(s.findings.is_empty());
    // An axis read back from a picked face, a hair off, is not a turn.
    let mut nearly = before.clone();
    nearly.wcs.x_axis = [1.0, 1e-11, 0.0];
    nearly.follow_moved_zero(&before.wcs).unwrap();
    assert!(nearly.findings.is_empty());
}

#[test]
fn a_zero_moved_in_x_y_and_z_carries_engraving_typed_heights_and_a_placed_fixture() {
    use solidcraft_cam_model::{Engrave, EngraveContent, HeightFrom, HeightRef, HeightRefs, OperationKind, Strategy};
    let mut pocket: solidcraft_cam_model::Operation = serde_json::from_value(serde_json::json!({
        "id": "op1", "name": "Pocket 1", "tool": "em10", "spindle_rpm": 9000.0, "cutting_feed": 2000.0, "plunge_feed": 500.0,
        "coolant": "flood", "compensation": "computer", "suppressed": false,
        "kind": {"kind": "three_axis", "strategy": "pocket2d", "faces": ["Part::F1"], "passes": {
            "top": 0.0, "bottom": -5.08, "stepdown": 1.0, "stepover": 5.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
            "clearance_height": 15.0, "retract_height": 5.0, "ramp_angle": null, "lead_radius": 1.0}}
    }))
    .unwrap();
    let OperationKind::ThreeAxis(Strategy::Pocket2d { passes, .. }) = &mut pocket.kind else { panic!() };
    // The top typed as a height in the WCS, the bottom from the stock bottom, the clearance from
    // the model top and the retract from the top: only the WCS height is a number to move.
    passes.height_refs = Some(Box::new(HeightRefs {
        top: HeightRef { from: HeightFrom::Absolute, offset: 0.0, follows: false, lost_over_top: None },
        bottom: HeightRef { from: HeightFrom::StockBottom, offset: 20.32, follows: false, lost_over_top: None },
        clearance: HeightRef { from: HeightFrom::ModelTop, offset: 15.0, follows: false, lost_over_top: None },
        retract: HeightRef { from: HeightFrom::Top, offset: 5.0, follows: false, lost_over_top: None },
    }));
    let mut engrave = pocket.clone();
    engrave.id = "op2".into();
    engrave.name = "Engrave 1".into();
    engrave.kind = OperationKind::ThreeAxis(Strategy::Engrave(Engrave {
        content: EngraveContent::Text { text: "P-1".into() },
        start: [10.0, 5.0],
        top: 0.0,
        face: None,
        height: 3.175,
        depth: 0.127,
        angle: 0.0,
        clearance: 2.54,
        sharp_corners: false,
    }));
    let plate = FixtureUse {
        id: String::new(),
        def: vise(),
        config: vise().configs[0].clone(),
        at: Some(Frame { origin: [20.0, 15.0, -25.4], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] }),
        offset: None,
    };
    let mut s = setup(Stock::Box { min: [0.0, 0.0, -25.4], max: [40.0, 30.0, 0.0], tenon: None }, vec![plate]);
    s.operations = vec![pocket, engrave];
    // Zero from the top front left corner to the bottom back right one.
    let old = s.wcs.clone();
    s.wcs.origin = [40.0, 30.0, -25.4];
    s.follow_moved_zero(&old).unwrap();
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    let OperationKind::ThreeAxis(Strategy::Pocket2d { passes, .. }) = &s.operations[0].kind else { panic!() };
    assert!(close(passes.top, 25.4) && close(passes.bottom, 20.32), "{passes:?}");
    let refs = passes.height_refs.as_ref().unwrap();
    assert!(close(refs.top.offset, 25.4), "the typed WCS height moves with zero: {refs:?}");
    assert!(close(refs.bottom.offset, 20.32) && close(refs.clearance.offset, 15.0) && close(refs.retract.offset, 5.0), "{refs:?}");
    let OperationKind::ThreeAxis(Strategy::Engrave(e)) = &s.operations[1].kind else { panic!() };
    assert!(close(e.start[0], -30.0) && close(e.start[1], -25.0) && close(e.top, 25.4), "the text stays where it was on the part: {e:?}");
    assert!(close(e.clearance, 2.54), "its retract is above its own top");
    let at = s.workholding[0].at.as_ref().unwrap();
    assert!(close(at.origin[0], -20.0) && close(at.origin[1], -15.0) && close(at.origin[2], 0.0), "the fixture stays put: {at:?}");
}

/// An operation carried to a setup whose zero is 5 mm higher keeps a height typed in the WCS
/// where it was (Verify Vera, on #220): the typed number drops by 5, a model-top ref is measured
/// again and stays as it is.
#[test]
fn an_operation_carried_to_another_zero_moves_its_typed_height_refs() {
    use solidcraft_cam_model::{HeightFrom, HeightRef, HeightRefs, OperationKind, Strategy};
    let mut op: solidcraft_cam_model::Operation = serde_json::from_value(serde_json::json!({
        "id": "op1", "name": "Face 1", "tool": "em10", "spindle_rpm": 9000.0, "cutting_feed": 2000.0, "plunge_feed": 500.0,
        "coolant": "flood", "compensation": "computer", "suppressed": false,
        "kind": {"kind": "three_axis", "strategy": "face", "passes": {
            "top": 0.0, "bottom": -1.0, "stepdown": 1.0, "stepover": 5.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
            "clearance_height": 15.0, "retract_height": 5.0, "ramp_angle": null, "lead_radius": 1.0}}
    }))
    .unwrap();
    let OperationKind::ThreeAxis(Strategy::Face { passes, .. }) = &mut op.kind else { panic!() };
    passes.height_refs = Some(Box::new(HeightRefs {
        top: HeightRef { from: HeightFrom::Absolute, offset: 0.0, follows: false, lost_over_top: None },
        bottom: HeightRef { from: HeightFrom::ModelTop, offset: -1.0, follows: false, lost_over_top: None },
        clearance: HeightRef { from: HeightFrom::Top, offset: 15.0, follows: false, lost_over_top: None },
        retract: HeightRef { from: HeightFrom::Top, offset: 5.0, follows: false, lost_over_top: None },
    }));
    let from = Wcs { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0], offset: WorkOffset::G54 };
    let to = Wcs { origin: [0.0, 0.0, 5.0], ..from.clone() };
    solidcraft_cam_model::setup::carry_operation(&mut op, &from, &to).unwrap();
    let OperationKind::ThreeAxis(Strategy::Face { passes, .. }) = &op.kind else { panic!() };
    let refs = passes.height_refs.as_ref().unwrap();
    assert!((refs.top.offset + 5.0).abs() < 1e-9, "{refs:?}");
    assert!((refs.bottom.offset + 1.0).abs() < 1e-9 && refs.bottom.from == HeightFrom::ModelTop, "{refs:?}");
    assert!((passes.top + 5.0).abs() < 1e-9, "{passes:?}");
}

#[test]
fn a_fixture_in_a_setup_is_known_by_its_own_id_and_old_files_by_the_definitions() {
    let old = FixtureUse { id: String::new(), def: vise(), config: vise().configs[0].clone(), at: None, offset: None };
    let text = serde_json::to_string(&old).unwrap();
    assert!(text.starts_with("{\"def\":"), "a use with no id of its own writes none: {text}");
    let read: FixtureUse = serde_json::from_str(&text).unwrap();
    assert_eq!(read.use_id(), vise().id);
    let second = FixtureUse { id: "vise-2".into(), ..read };
    assert_eq!(second.use_id(), "vise-2");
    assert_eq!(serde_json::from_str::<FixtureUse>(&serde_json::to_string(&second).unwrap()).unwrap(), second);
}

#[test]
fn a_fixture_named_twice_in_a_template_stays_said_until_a_second_is_there_or_it_is_gone() {
    let stock = Stock::Box { min: [0.0, 0.0, -20.0], max: [100.0, 50.0, 0.0], tenon: None };
    let def = vise();
    let config = def.configs[0].clone();
    let one = FixtureUse { id: String::new(), def: def.clone(), config: config.clone(), at: None, offset: None };
    let mut s = setup(stock, vec![one.clone()]);
    let twice = SetupFinding::FixtureTwiceInTemplate { fixture: def.id.clone() };
    s.findings = vec![twice.clone()];
    let out = serde_json::to_string(&s).unwrap();
    assert!(out.contains(&format!(r#"{{"kind":"fixture_twice_in_template","fixture":"{}"}}"#, def.id)), "{out}");
    s.clear_settled_findings();
    assert_eq!(s.findings, vec![twice.clone()], "the first alone is what the template left");
    // A second of the same fixture added: settled.
    let mut two = s.clone();
    two.workholding.push(FixtureUse { id: format!("{}-2", def.id), ..one.clone() });
    two.clear_settled_findings();
    assert!(two.findings.is_empty());
    // The fixture taken out: settled.
    s.workholding.clear();
    s.clear_settled_findings();
    assert!(s.findings.is_empty());
}

#[test]
fn a_frame_turned_keeps_its_z_and_turns_its_x_a_quarter_at_a_time() {
    let f = Frame { origin: [1.0, 2.0, 3.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] };
    let at = [10.0, 20.0, -5.0];
    assert_eq!(f.turned(at, QuarterTurn::R0), Frame { origin: at, ..f });
    assert_eq!(f.turned(at, QuarterTurn::R90).x_axis, [0.0, 1.0, 0.0]);
    assert_eq!(f.turned(at, QuarterTurn::R180).x_axis, [-1.0, 0.0, 0.0]);
    assert_eq!(f.turned(at, QuarterTurn::R270).x_axis, [0.0, -1.0, 0.0]);
    // About a Z along the design's -Y (a setup on its side): X to -Z... Z x X = (0,-1,0) x (1,0,0) = (0,0,1).
    let side = Frame { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, -1.0, 0.0] };
    let t = side.turned([0.0; 3], QuarterTurn::R90);
    assert_eq!((t.x_axis, t.z_axis), ([0.0, 0.0, 1.0], [0.0, -1.0, 0.0]));
}

#[test]
fn old_workholding_writes_back_byte_for_byte_and_new_jaw_fields_round_trip() {
    // Written at their defaults, the centering, gripper and jaw-set grip fields are left out, so a
    // setup saved before them reads and writes back exactly as it was.
    let old = setup(
        Stock::Box { min: [0.0, 0.0, -30.0], max: [80.0, 60.0, 0.0], tenon: None },
        vec![FixtureUse { id: String::new(), def: vise(), config: vise().configs[0].clone(), at: None, offset: None }],
    );
    let text = serde_json::to_string(&old).unwrap();
    for key in ["centering", "gripper", "grips"] {
        assert!(!text.contains(key), "{key} in {text}");
    }
    let read: Setup = serde_json::from_str(&text).unwrap();
    assert_eq!(serde_json::to_string(&read).unwrap(), text);

    let mut def = vise();
    def.slide = Some(Slide { axis: [0.0, 1.0, 0.0], model_opening: 50.0, open_max: 100.0, centering: true });
    def.jaw_sets.push(JawSet {
        name: "dt".into(),
        fixed_bodies: vec!["DtA".into()],
        moving_bodies: vec!["DtB".into()],
        seat: def.seat,
        grips: JawGrip::Dovetail { rule: DovetailRule { angle: 20f64.to_radians(), height: 2.032, width_min: 10.0, width_max: 60.0 } },
        model: None,
        frame: None,
        replaces: vec![],
        grip_inset: None,
    });
    def.jaw_sets.push(JawSet {
        name: "grip".into(),
        fixed_bodies: vec![],
        moving_bodies: vec![],
        seat: def.seat,
        grips: JawGrip::Gripper,
        model: None,
        frame: None,
        replaces: vec![],
        grip_inset: None,
    });
    let mut config = def.configs[0].clone();
    config.gripper = true;
    let new = setup(
        Stock::Box { min: [0.0, 0.0, -30.0], max: [80.0, 60.0, 0.0], tenon: None },
        vec![FixtureUse { id: String::new(), def, config, at: None, offset: None }],
    );
    let text = serde_json::to_string(&new).unwrap();
    assert!(text.contains(r#""centering":true"#) && text.contains(r#""gripper":true"#), "{text}");
    assert!(text.contains(r#""grips":{"kind":"dovetail","rule":{"#) && text.contains(r#""grips":{"kind":"gripper"}"#), "{text}");
    assert_eq!(serde_json::from_str::<Setup>(&text).unwrap(), new);
    let picked = SetupFinding::JawSetPicked { fixture: "vise-6".into(), set: "dt".into() };
    let missing = SetupFinding::JawSetMissing { fixture: "vise-6".into(), wanted: "gripper".into(), why: String::new() };
    let loose = SetupFinding::OpeningNotOnStock { fixture: "vise-6".into(), opening: 80.0, stock: 60.0 };
    assert!(!picked.is_red() && missing.is_red() && loose.is_red() && SetupFinding::Other.is_red());
    // Operations the setup's change did not carry along are work not checked: red (Vera, #382).
    let not_followed = SetupFinding::OperationsNotFollowed { operations: vec!["op-1".into()], why: "the zero moved".into() };
    assert!(not_followed.is_red());
    let pre_op = SetupFinding::PreOpMissing { pre_op: "op40".into() };
    assert!(!pre_op.is_red());
    assert!(!serde_json::to_string(&missing).unwrap().contains("why"));
    for f in [picked, missing, loose] {
        assert_eq!(serde_json::from_str::<SetupFinding>(&serde_json::to_string(&f).unwrap()).unwrap(), f);
    }
}

#[test]
fn a_tenons_far_face_is_its_root_widened_by_both_flanks() {
    let t = solidcraft_cam_model::Tenon { width: 10.0, height: 2.0, angle: std::f64::consts::FRAC_PI_4, along: solidcraft_cam_model::StockAxis::X };
    assert!((t.far_width() - 14.0).abs() < 1e-9);
    let straight = solidcraft_cam_model::Tenon { angle: 0.0, ..t };
    assert_eq!(straight.far_width(), 10.0);
}

fn dovetail_flanks(tenon: Tenon) -> solidcraft_cam_model::Operation {
    serde_json::from_value(serde_json::json!({
        "id": "flanks", "name": "Dovetail Flanks 1", "tool": "dt", "spindle_rpm": 9000.0, "cutting_feed": 500.0, "plunge_feed": 200.0,
        "coolant": "flood", "compensation": "computer", "suppressed": false,
        "kind": {"kind": "three_axis", "strategy": "dovetail_flanks", "tenon": tenon, "at": [0.0, 0.0, 0.0],
            "passes": {"top": 0.0, "bottom": 0.0, "stepdown": 1.0, "stepover": 1.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
                "clearance_height": 10.0, "retract_height": 5.0, "ramp_angle": null, "lead_radius": 0.0}}
    }))
    .unwrap()
}

#[test]
fn a_held_setup_and_its_pre_op_agree_or_both_say_what_differs() {
    use solidcraft_cam_model::pre_op_findings;
    let tenon = Tenon { width: 20.0, height: 5.0, angle: std::f64::consts::FRAC_PI_4, along: StockAxis::X };
    // Held tenon down; OP 40 turned over (Z down, X the same), tenon up.
    let mut held = setup(Stock::Box { min: [0.0, 0.0, -30.0], max: [100.0, 50.0, 0.0], tenon: Some(tenon) }, vec![]);
    held.id = "op50".into();
    held.name = "OP 50".into();
    held.made_by = Some("op40".into());
    let mut pre = setup(Stock::Box { min: [-50.0, -25.0, -30.0], max: [50.0, 25.0, 0.0], tenon: None }, vec![]);
    pre.id = "op40".into();
    pre.name = "OP 40".into();
    pre.wcs.z_axis = [0.0, 0.0, -1.0];
    pre.operations = vec![dovetail_flanks(tenon)];
    let all = vec![pre.clone(), held.clone()];
    assert!(pre_op_findings(&all, &held).is_empty());
    assert!(pre_op_findings(&all, &pre).is_empty());
    // The link written out by name, and left out when there is none.
    assert!(serde_json::to_string(&held).unwrap().contains(r#""made_by":"op40""#));
    assert!(!serde_json::to_string(&pre).unwrap().contains("made_by"));
    // A wider tenon in OP 40 and a shorter blank: both setups say so.
    let mut wide = tenon;
    wide.width = 22.0;
    let mut pre2 = pre.clone();
    pre2.operations = vec![dovetail_flanks(wide)];
    pre2.stock = Stock::Box { min: [-50.0, -25.0, -30.0], max: [49.0, 25.0, 0.0], tenon: None };
    let all = vec![pre2.clone(), held.clone()];
    let on_held = pre_op_findings(&all, &held);
    assert_eq!(on_held, vec![SetupFinding::PreOpDiffers { other: "OP 40".into(), what: "blank size, tenon width".into() }]);
    assert_eq!(pre_op_findings(&all, &pre2), vec![SetupFinding::PreOpDiffers { other: "OP 50".into(), what: "blank size, tenon width".into() }]);
    // A tenon turned across: its direction differs.
    let mut turned = tenon;
    turned.along = StockAxis::Y;
    let mut pre3 = pre.clone();
    pre3.operations = vec![dovetail_flanks(turned)];
    let found = pre_op_findings(&[pre3, held.clone()], &held);
    assert_eq!(found, vec![SetupFinding::PreOpDiffers { other: "OP 40".into(), what: "tenon direction".into() }]);
    // No flanks operation, a suppressed one included, is a difference too.
    let mut pre4 = pre.clone();
    pre4.operations[0].suppressed = true;
    let found = pre_op_findings(&[pre4, held.clone()], &held);
    assert_eq!(found, vec![SetupFinding::PreOpDiffers { other: "OP 40".into(), what: "no dovetail flanks toolpath in the pre-op".into() }]);
    // Gone, or naming itself: the held setup says its pre-op is missing.
    assert_eq!(pre_op_findings(std::slice::from_ref(&held), &held), vec![SetupFinding::PreOpMissing { pre_op: "op40".into() }]);
    let mut own = held.clone();
    own.made_by = Some("op50".into());
    assert_eq!(pre_op_findings(std::slice::from_ref(&own), &own), vec![SetupFinding::PreOpMissing { pre_op: "op50".into() }]);
    // The copy for reports carries them; the setup itself is unchanged.
    let copy = held.with_pre_op_findings(std::slice::from_ref(&held));
    assert_eq!(copy.findings, vec![SetupFinding::PreOpMissing { pre_op: "op40".into() }]);
    assert!(held.findings.is_empty());
}

#[test]
fn a_jaw_version_from_its_own_file_round_trips_and_old_sets_write_none_of_it() {
    let old = JawSet {
        name: "soft".into(),
        fixed_bodies: vec!["A".into()],
        moving_bodies: vec![],
        seat: None,
        grips: Default::default(),
        model: None,
        frame: None,
        replaces: vec![],
        grip_inset: None,
    };
    let text = serde_json::to_string(&old).unwrap();
    assert!(!text.contains("model") && !text.contains("frame") && !text.contains("replaces"), "{text}");
    let new = JawSet {
        model: Some(ModelRef { path: "jaws/dt.step".into(), sha256: "a".repeat(64) }),
        frame: Some(Frame { origin: [0.0, 0.0, 5.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] }),
        replaces: vec!["Jaw plate".into()],
        ..old
    };
    let text = serde_json::to_string(&new).unwrap();
    assert!(text.contains(r#""model":{"path":"jaws/dt.step""#) && text.contains(r#""replaces":["Jaw plate"]"#), "{text}");
    assert_eq!(serde_json::from_str::<JawSet>(&text).unwrap(), new);
}

fn box_stock() -> Stock {
    Stock::Box { min: [-50.0, -25.0, -20.0], max: [50.0, 25.0, 0.0], tenon: None }
}

#[test]
fn a_setup_without_an_offset_place_reads_none_and_writes_no_key() {
    let s = setup(box_stock(), vec![]);
    let text = serde_json::to_string(&s).unwrap();
    assert!(!text.contains("offset_place"), "{text}");
    let back: Setup = serde_json::from_str(&text).unwrap();
    assert_eq!(back.offset_place, None);
}

#[test]
fn an_offset_place_round_trips_typed_and_from_a_fixture() {
    for from in [OffsetFrom::Typed, OffsetFrom::Fixture { use_id: "kurt-dx6-2".into(), mount: [-300.0, -200.0, -500.0] }] {
        let mut s = setup(box_stock(), vec![]);
        s.offset_place = Some(OffsetPlace { at: [-381.0, -203.2, -457.2], from });
        let text = serde_json::to_string(&s).unwrap();
        let back: Setup = serde_json::from_str(&text).unwrap();
        assert_eq!(back, s, "{text}");
    }
    let typed: OffsetPlace = serde_json::from_str(r#"{"at":[1,2,3],"from":{"kind":"typed"}}"#).unwrap();
    assert_eq!(typed, OffsetPlace { at: [1.0, 2.0, 3.0], from: OffsetFrom::Typed });
}

#[test]
fn an_offset_place_past_the_limit_or_not_finite_is_named() {
    let ok = OffsetPlace { at: [-OFFSET_PLACE_MAX, 0.0, OFFSET_PLACE_MAX], from: OffsetFrom::Typed };
    assert_eq!(ok.problem(), None);
    for at in [[f64::NAN, 0.0, 0.0], [0.0, f64::INFINITY, 0.0], [0.0, 0.0, OFFSET_PLACE_MAX + 1.0]] {
        assert!(OffsetPlace { at, from: OffsetFrom::Typed }.problem().is_some(), "{at:?}");
    }
    let no_id = OffsetPlace { at: [0.0; 3], from: OffsetFrom::Fixture { use_id: " ".into(), mount: [0.0; 3] } };
    assert!(no_id.problem().is_some());
    let bad_mount = OffsetPlace { at: [0.0; 3], from: OffsetFrom::Fixture { use_id: "v".into(), mount: [0.0, f64::NAN, 0.0] } };
    assert!(bad_mount.problem().is_some());
}

#[test]
fn a_moved_zero_moves_the_offset_place_by_the_same_amount_and_a_turn_clears_it() {
    // Zero from the stock top to its bottom-left corner: 50 left, 25 to the front, 20 down. The
    // part stays on the table, so the register's values move the same way.
    let mut s = setup(box_stock(), vec![]);
    let place = OffsetPlace { at: [-400.0, -200.0, -450.0], from: OffsetFrom::Fixture { use_id: "v".into(), mount: [-420.0, -230.0, -500.0] } };
    s.offset_place = Some(place);
    // A second vise the setup also runs in: its register moves the same way.
    s.run_on = vec![RunOn { use_id: "v-2".into(), offset_place: Some(OffsetPlace { at: [-200.0, -200.0, -450.0], from: OffsetFrom::Typed }) }];
    let old = s.wcs.clone();
    s.wcs.origin = [-50.0, -25.0, -20.0];
    s.follow_moved_zero(&old).unwrap();
    let moved = s.offset_place.clone().unwrap();
    assert_eq!(moved.at, [-450.0, -225.0, -470.0]);
    assert_eq!(s.run_on[0].offset_place.as_ref().map(|p| p.at), Some([-250.0, -225.0, -470.0]));
    assert_eq!(moved.from, OffsetFrom::Fixture { use_id: "v".into(), mount: [-420.0, -230.0, -500.0] });

    // A move that would take it past the limit is refused, and nothing changes.
    let mut far = setup(box_stock(), vec![]);
    far.offset_place = Some(OffsetPlace { at: [OFFSET_PLACE_MAX, 0.0, 0.0], from: OffsetFrom::Typed });
    let before = far.clone();
    far.wcs.origin = [1.0, 0.0, 0.0];
    assert!(far.follow_moved_zero(&before.wcs).is_err());
    assert_eq!(far.offset_place, before.offset_place);

    // Turned axes (no operations yet): the part sits another way, the old values are dropped.
    let old = s.wcs.clone();
    s.wcs.x_axis = [0.0, 1.0, 0.0];
    s.follow_moved_zero(&old).unwrap();
    assert_eq!(s.offset_place, None);
    assert_eq!(s.run_on[0].offset_place, None);
}

#[test]
fn a_setup_runs_once_unless_it_lists_other_vises_and_writes_no_new_keys_then() {
    let one = setup(box_stock(), vec![]);
    let text = serde_json::to_string(&one).unwrap();
    assert!(!text.contains("run_on") && !text.contains("run_order"), "{text}");
    assert_eq!(one.runs().len(), 1);
    assert_eq!((one.runs()[0].use_id.as_str(), one.runs()[0].offset), ("", WorkOffset::G54));

    // Three vises on a VF-2SS table: the holding one (G54) first, then the listed ones in order,
    // each in its own offset. A listed vise that is gone is left out.
    let on_table = |id: &str, number: u8, at: Option<[f64; 3]>| FixtureUse {
        id: id.into(),
        def: vise(),
        config: FixtureConfig {
            name: String::new(),
            jaw_set: None,
            plain_jaws: false,
            gripper: false,
            opening: Opening::ToStock,
            grip: None,
            turn: QuarterTurn::default(),
            on: None,
            parallels: None,
        },
        at: at.map(|origin| Frame { origin, ..Frame::IDENTITY }),
        offset: Some(WorkOffset::Standard { number }),
    };
    let mut s = setup(
        box_stock(),
        vec![on_table("", 54, None), on_table("vise-6-2", 55, Some([200.0, 0.0, 0.0])), on_table("vise-6-3", 56, Some([400.0, 0.0, 0.0]))],
    );
    s.run_on = ["vise-6-3", "vise-6-2", "gone"].iter().map(|id| RunOn { use_id: (*id).into(), offset_place: None }).collect();
    s.run_order = RunOrder::ByPart;
    let runs: Vec<(String, WorkOffset)> = s.runs().into_iter().map(|r| (r.use_id, r.offset)).collect();
    assert_eq!(
        runs,
        [
            ("vise-6".to_string(), WorkOffset::G54),
            ("vise-6-3".into(), WorkOffset::Standard { number: 56 }),
            ("vise-6-2".into(), WorkOffset::Standard { number: 55 })
        ]
    );
    // "gone" is left out, never refused, and named in a red finding.
    let said = s.run_findings();
    assert!(
        matches!(&said[..], [f @ SetupFinding::RunLeftOut { fixture, why }] if fixture == "gone" && why.contains("no such vise") && f.is_red()),
        "{said:?}"
    );
    // The holding vise edited after the list was set (a new grip): the copies no longer match, so
    // they drop out of the runs and are named, and the edit itself stands (Verify Vera, #616).
    let mut regripped = s.clone();
    regripped.workholding[0].config.grip = Some(10.0);
    assert_eq!(regripped.runs().len(), 1);
    let said = regripped.run_findings();
    assert_eq!(said.len(), 3, "{said:?}");
    assert!(
        said.iter().filter(|f| matches!(f, SetupFinding::RunLeftOut { why, .. } if why.contains("set up the same way"))).count() == 2,
        "{said:?}"
    );
    let text = serde_json::to_string(&s).unwrap();
    assert!(text.contains(r#""run_order":"by_part""#), "{text}");
    let back: Setup = serde_json::from_str(&text).unwrap();
    assert_eq!(back, s);
}

#[test]
fn a_setup_turned_with_operations_drops_its_offset_place_and_names_the_operations() {
    let op: solidcraft_cam_model::Operation = serde_json::from_value(serde_json::json!({
        "id": "op1", "name": "Pocket 1", "tool": "em10", "spindle_rpm": 9000.0, "cutting_feed": 2000.0, "plunge_feed": 500.0,
        "coolant": "flood", "compensation": "computer", "suppressed": false,
        "kind": {"kind": "three_axis", "strategy": "pocket2d", "faces": ["Part::F1"], "passes": {
            "top": 0.0, "bottom": -5.08, "stepdown": 1.0, "stepover": 5.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
            "clearance_height": 15.0, "retract_height": 5.0, "ramp_angle": null, "lead_radius": 1.0}}
    }))
    .unwrap();
    let mut s = setup(box_stock(), vec![]);
    s.operations = vec![op.clone()];
    s.offset_place = Some(OffsetPlace { at: [-400.0, -200.0, -450.0], from: OffsetFrom::Typed });
    let old = s.wcs.clone();
    s.wcs.x_axis = [0.0, 1.0, 0.0];
    s.follow_moved_zero(&old).unwrap();
    assert_eq!(s.offset_place, None);
    assert_eq!(s.operations, vec![op]);
    assert!(
        s.findings.iter().any(|f| matches!(f, SetupFinding::OperationsNotFollowed { operations, .. } if operations == &vec!["op1".to_string()])),
        "{:?}",
        s.findings
    );
}

#[test]
fn the_setup_runs_in_the_offset_of_the_vise_holding_its_stock() {
    use solidcraft_cam_model::holding_use;
    let g = |number| WorkOffset::Standard { number };
    let plain: FixtureConfig = serde_json::from_value(serde_json::json!({"name": ""})).unwrap();
    let one = |id: &str, offset, at: Option<Frame>| FixtureUse { id: id.into(), def: vise(), config: plain.clone(), at, offset: Some(g(offset)) };
    let mut s = setup(box_stock(), vec![]);
    s.workholding = vec![
        one("kurt", 54, Some(Frame { origin: [-200.0, 0.0, 0.0], ..Frame::IDENTITY })),
        one("kurt-2", 55, None),
        one("kurt-3", 56, Some(Frame { origin: [200.0, 0.0, 0.0], ..Frame::IDENTITY })),
    ];
    assert_eq!(holding_use(&s.workholding).map(FixtureUse::use_id), Some("kurt-2"));
    // Typed G54 while the middle vise (G55) holds the stock: said in red.
    let found = s.offset_findings();
    assert_eq!(found, vec![SetupFinding::OffsetDiffersFromFixture { fixture: "kurt-2".into(), fixture_offset: g(55), setup_offset: g(54) }]);
    assert!(found[0].is_red());
    assert!(s.with_pre_op_findings(&[]).findings.contains(&found[0]));
    // Following the holding vise clears it.
    assert_eq!(s.follow_holding_offset(), Some(g(54)), "what it replaced, for the reply");
    assert_eq!(s.wcs.offset, g(55));
    assert!(s.offset_findings().is_empty());
    assert_eq!(s.follow_holding_offset(), None);
    // No offset on the holding vise, or no vise holding: nothing said, nothing changed.
    s.workholding[1].offset = None;
    s.wcs.offset = g(57);
    assert!(s.offset_findings().is_empty());
    assert_eq!(s.follow_holding_offset(), None);
    s.workholding[1].at = Some(Frame::IDENTITY);
    assert!(holding_use(&s.workholding).is_none());
    assert!(s.offset_findings().is_empty());
    // Written only when set, read back the same.
    let json = serde_json::to_value(&s.workholding).unwrap();
    assert!(json[1].get("offset").is_none());
    assert_eq!(json[0]["offset"], serde_json::json!({"kind": "standard", "number": 54}));
    let back: Vec<FixtureUse> = serde_json::from_value(json).unwrap();
    assert_eq!(back, s.workholding);
}

#[test]
fn fixture_avoid_follows_the_operation_then_the_setup_then_the_shop_default() {
    use solidcraft_cam_model::FixtureAvoid;
    let setup_avoid = FixtureAvoid { radial: 1.0, axial: 2.0 };
    let op_avoid = FixtureAvoid { radial: 0.5, axial: 0.0 };
    assert_eq!(FixtureAvoid::of(None, None), FixtureAvoid::DEFAULT);
    assert!((FixtureAvoid::DEFAULT.radial - 2.54).abs() < 1e-12 && (FixtureAvoid::DEFAULT.axial - 2.54).abs() < 1e-12);
    assert_eq!(FixtureAvoid::of(Some(setup_avoid), None), setup_avoid);
    assert_eq!(FixtureAvoid::of(Some(setup_avoid), Some(op_avoid)), op_avoid);
    assert_eq!(FixtureAvoid::of(None, Some(op_avoid)), op_avoid);
    assert!(op_avoid.is_valid());
    for bad in
        [FixtureAvoid { radial: -0.1, axial: 1.0 }, FixtureAvoid { radial: 1.0, axial: f64::NAN }, FixtureAvoid { radial: f64::INFINITY, axial: 1.0 }]
    {
        assert!(!bad.is_valid(), "{bad:?}");
    }
}

#[test]
fn fixture_avoid_is_left_out_of_older_files_and_read_back() {
    let mut s = setup(box_stock(), vec![]);
    let text = serde_json::to_string(&s).unwrap();
    assert!(!text.contains("fixture_avoid"), "{text}");
    let back: Setup = serde_json::from_str(&text).unwrap();
    assert_eq!(back.fixture_avoid, None);
    s.fixture_avoid = Some(solidcraft_cam_model::FixtureAvoid { radial: 1.5, axial: 0.25 });
    let back: Setup = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert_eq!(back.fixture_avoid, s.fixture_avoid);
}

#[test]
fn an_operation_keeps_its_own_fixture_avoid_the_fixtures_it_ignores_and_its_model() {
    let op: solidcraft_cam_model::Operation = serde_json::from_value(serde_json::json!({
        "id": "op1", "name": "Face", "tool": "em", "preset": null, "spindle_rpm": 1000.0, "cutting_feed": 500.0, "plunge_feed": 200.0,
        "coolant": "flood", "compensation": "computer", "suppressed": false,
        "fixture_avoid": {"radial": 0.5, "axial": 1.0}, "fixtures_ignored": ["vise-2"], "model": {"bodies": ["Foot"], "in_place": true},
        "kind": {"kind": "three_axis", "strategy": "pocket2d", "faces": ["Part::F1"], "passes": {
            "top": 0.0, "bottom": -5.08, "stepdown": 1.0, "stepover": 5.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
            "clearance_height": 15.0, "retract_height": 5.0, "ramp_angle": null, "lead_radius": 1.0}}
    }))
    .unwrap();
    assert_eq!(op.fixture_avoid, Some(solidcraft_cam_model::FixtureAvoid { radial: 0.5, axial: 1.0 }));
    assert_eq!(op.fixtures_ignored, vec!["vise-2".to_string()]);
    assert_eq!(op.model, Some(solidcraft_cam_model::OwnModel { bodies: vec!["Foot".to_string()], in_place: true }));
    let mut plain = op.clone();
    plain.fixture_avoid = None;
    plain.fixtures_ignored.clear();
    plain.model = None;
    let text = serde_json::to_string(&plain).unwrap();
    assert!(!text.contains("fixture_avoid") && !text.contains("fixtures_ignored") && !text.contains("model"), "{text}");
    let back: solidcraft_cam_model::Operation = serde_json::from_value(serde_json::to_value(&op).unwrap()).unwrap();
    assert_eq!(back, op);
}

/// The one posted order (plan #608), as the Haas post wrote it on #624: probe op first, then
/// two cutting ops, a typed entry and a left-out op, over three vises.
#[test]
fn several_runs_are_visited_by_tool_in_snake_order_or_by_part() {
    use solidcraft_cam_model::{Visit, run_visits};
    let slots = [Visit::Cuts, Visit::Cuts, Visit::Typed, Visit::Cuts, Visit::LeftOut, Visit::Cuts];
    // By tool: 0,1,2 then 2,1,0 then 0,1,2 ...; the typed and left-out slots once, not turning it.
    assert_eq!(
        run_visits(&slots, 3, RunOrder::ByTool),
        [(0, 0), (0, 1), (0, 2), (1, 2), (1, 1), (1, 0), (2, 0), (3, 0), (3, 1), (3, 2), (4, 0), (5, 2), (5, 1), (5, 0)]
    );
    // By part: every slot in run 0, then each cutting and typed slot in runs 1 and 2.
    assert_eq!(
        run_visits(&slots, 3, RunOrder::ByPart),
        [(0, 0), (1, 0), (2, 0), (3, 0), (4, 0), (5, 0), (0, 1), (1, 1), (2, 1), (3, 1), (5, 1), (0, 2), (1, 2), (2, 2), (3, 2), (5, 2)]
    );
    // One run (or none) is the plain order, either way.
    for by in [RunOrder::ByTool, RunOrder::ByPart] {
        for runs in [0, 1] {
            assert_eq!(run_visits(&slots, runs, by), (0..slots.len()).map(|j| (j, 0)).collect::<Vec<_>>());
        }
    }
}
