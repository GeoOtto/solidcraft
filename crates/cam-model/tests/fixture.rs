//! How workholding and dovetail stock are written and read.

use solidcraft_cam_model::{
    DovetailRule, FixtureConfig, FixtureDef, FixtureKind, FixturePart, FixtureUse, Frame, JawSet, ModelRef, Mount, Opening, Parallels, PartRole,
    QuarterTurn, Seat, Setup, SetupFinding, Slide, Stock, StockAxis, Tenon, Wcs, WorkOffset,
};

fn setup(stock: Stock, workholding: Vec<FixtureUse>) -> Setup {
    Setup {
        id: "s1".into(),
        name: "OP10".into(),
        op_number: Some(10),
        machine: None,
        wcs: Wcs { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0], offset: WorkOffset::G54 },
        stock,
        fixture_bodies: vec![],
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
        slide: Some(Slide { axis: [0.0, -1.0, 0.0], model_opening: 50.0, open_max: 230.0 }),
        jaw_sets: vec![JawSet { name: "soft".into(), fixed_bodies: vec!["SoftA".into()], moving_bodies: vec!["SoftB".into()], seat: None }],
        seat: Some(seat),
        mounts: vec![Frame::IDENTITY],
        stations: vec![],
        min_grip: Some(3.0),
        dovetail: None,
        configs: vec![FixtureConfig {
            name: "soft, 90".into(),
            jaw_set: Some("soft".into()),
            opening: Opening::ToStock,
            grip: None,
            turn: QuarterTurn::R90,
            on: None,
            parallels: Some(Parallels { height: 34.925, fixed_thickness: 3.175, moving_thickness: 4.7625, length: Some(152.4) }),
        }],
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
    };
    let mut config = vise().configs[0].clone();
    config.on = Some(Mount { fixture: "plate".into(), station: 1, turn: QuarterTurn::R270 });
    let s = setup(
        Stock::Box { min: [0.0, 0.0, -30.0], max: [80.0, 60.0, 0.0], tenon: Some(tenon) },
        vec![
            FixtureUse {
                def: plate,
                config: FixtureConfig {
                    name: String::new(),
                    jaw_set: None,
                    opening: Opening::Value { mm: 0.0 },
                    grip: None,
                    turn: QuarterTurn::R0,
                    on: None,
                    parallels: None,
                },
                at: Some(Frame::IDENTITY),
            },
            FixtureUse { def: vise(), config, at: None },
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
    s.workholding = vec![FixtureUse { def, config, at: None }];
    s.clear_settled_findings();
    assert_eq!(s.findings, vec![SetupFinding::FixtureMissing { fixture: "riser".into() }, SetupFinding::Other]);
}
