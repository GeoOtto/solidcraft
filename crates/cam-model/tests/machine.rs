//! Machine bodies: old files still read, and `check_bodies` refuses what a simulation can't use.

use solidcraft_cam_model::{
    Axis, AxisKind, BodyMount, BodyRole, BodyShape, Machine, MachineBody, Primitive, RapidMode, RotaryLimits, TABLE_TOP_MAX, TableTop, check_bodies,
};

fn axis(address: char, model: Option<&str>) -> Axis {
    Axis {
        address,
        kind: AxisKind::Rotary,
        direction: [0.0, 0.0, 1.0],
        pivot: [0.0; 3],
        limits: RotaryLimits { min: None, max: None },
        model: model.map(str::to_owned),
        near_limit: Some(0.1),
    }
}

fn platter() -> MachineBody {
    MachineBody {
        id: "platter".into(),
        name: "Platter".into(),
        source: "builder's layout drawing".into(),
        on: BodyMount::Axis { address: 'C' },
        role: BodyRole::Platter,
        shape: BodyShape::Primitives {
            shapes: vec![Primitive::Cylinder { base: [0.0, 0.0, -50.0], axis: [0.0, 0.0, 1.0], radius: 250.0, height: 50.0 }],
        },
        envelope: vec![],
    }
}

fn machine(models: Vec<MachineBody>) -> Machine {
    Machine {
        id: "m".into(),
        name: "M".into(),
        post: "haas-ngc".into(),
        head_axes: vec![],
        table_axes: vec![axis('C', Some("platter"))],
        max_spindle_rpm: 8100.0,
        max_feed: 10000.0,
        rapid_feed: 20000.0,
        tool_change_position: None,
        tcpc: true,
        dynamic_work_offset: true,
        models,
        rapid: RapidMode::default(),
        spindle_gauge: [0.0; 3],
        pivot_measured: false,
        proshop_resources: vec![],
        tool_library: None,
        table: None,
        tool_setter: None,
        timing: Default::default(),
        post_defaults: Default::default(),
        home_centre: None,
    }
}

#[test]
fn a_machines_tool_library_survives_a_round_trip_and_an_old_file_reads_none() {
    let mut m = machine(vec![]);
    m.tool_library = Some("_VF2ss".into());
    let back: Machine = serde_json::from_value(serde_json::to_value(&m).unwrap()).unwrap();
    assert_eq!(back.tool_library.as_deref(), Some("_VF2ss"));
    let mut v = serde_json::to_value(machine(vec![])).unwrap();
    v.as_object_mut().unwrap().remove("tool_library");
    let old: Machine = serde_json::from_value(v).unwrap();
    assert_eq!(old.tool_library, None);
}

#[test]
fn an_old_string_list_reads_as_unhashed_files_and_rapids_default_per_axis() {
    let mut v = serde_json::to_value(machine(vec![])).unwrap();
    v["models"] = serde_json::json!(["machines/umc750.step"]);
    let obj = v.as_object_mut().unwrap();
    obj.remove("rapid");
    obj.remove("spindle_gauge");
    for a in obj["table_axes"].as_array_mut().unwrap() {
        a.as_object_mut().unwrap().remove("near_limit");
    }
    let m: Machine = serde_json::from_value(v).unwrap();
    assert_eq!(m.rapid, RapidMode::PerAxis);
    assert_eq!(m.spindle_gauge, [0.0; 3]);
    assert_eq!(m.table_axes[0].near_limit, None);
    assert_eq!(m.models.len(), 1);
    assert_eq!(m.models[0].id, "machines/umc750.step");
    assert_eq!(m.models[0].on, BodyMount::Unassigned);
    assert_eq!(m.models[0].shape, BodyShape::File { path: "machines/umc750.step".into(), sha256: None, component: None });
}

#[test]
fn an_old_string_an_axis_named_goes_on_that_axis_and_the_rest_stay_unassigned() {
    let mut v = serde_json::to_value(machine(vec![])).unwrap();
    v["models"] = serde_json::json!(["head.step", "table.step"]);
    v["table_axes"][0]["model"] = serde_json::json!("table.step");
    let m: Machine = serde_json::from_value(v).unwrap();
    assert_eq!(m.models[0].id, "head.step");
    assert_eq!(m.models[0].on, BodyMount::Unassigned);
    assert_eq!(m.models[1].id, "table.step");
    assert_eq!(m.models[1].on, BodyMount::Axis { address: 'C' });
    assert!(check_bodies(&m).is_ok());
}

#[test]
fn a_new_body_without_on_is_refused_at_read() {
    let mut v = serde_json::to_value(machine(vec![platter()])).unwrap();
    v["models"][0].as_object_mut().unwrap().remove("on");
    assert!(serde_json::from_value::<Machine>(v).is_err());
}

#[test]
fn a_tool_setter_is_saved_only_when_known() {
    let mut m = machine(vec![platter()]);
    let v = serde_json::to_value(&m).unwrap();
    assert!(v.get("tool_setter").is_none());
    assert_eq!(serde_json::from_value::<Machine>(v).unwrap().tool_setter, None);
    m.tool_setter = Some(false);
    let back: Machine = serde_json::from_value(serde_json::to_value(&m).unwrap()).unwrap();
    assert_eq!(back.tool_setter, Some(false));
}

#[test]
fn a_machines_times_are_saved_only_when_known() {
    let mut m = machine(vec![platter()]);
    let v = serde_json::to_value(&m).unwrap();
    assert!(v.get("timing").is_none());
    assert!(serde_json::from_value::<Machine>(v).unwrap().timing.is_empty());
    m.timing.tool_change_s = Some(1.6);
    let v = serde_json::to_value(&m).unwrap();
    assert_eq!(v["timing"], serde_json::json!({"tool_change_s": 1.6}));
    assert_eq!(serde_json::from_value::<Machine>(v).unwrap(), m);
}

#[test]
fn bodies_round_trip() {
    let m = machine(vec![platter()]);
    let back: Machine = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
    assert_eq!(back, m);
    assert!(check_bodies(&m).is_ok());
}

#[test]
fn check_bodies_refuses_what_a_simulation_cannot_use() {
    let bad = |f: &dyn Fn(&mut Machine)| {
        let mut m = machine(vec![platter()]);
        f(&mut m);
        check_bodies(&m).is_err()
    };
    assert!(bad(&|m| m.models.push(platter())));
    assert!(bad(&|m| m.models[0].on = BodyMount::Axis { address: 'B' }));
    assert!(bad(&|m| m.models[0].on = BodyMount::Frame));
    assert!(bad(&|m| m.table_axes[0].model = Some("nothing".into())));
    assert!(bad(&|m| m.table_axes[0].near_limit = Some(-1.0)));
    assert!(bad(&|m| m.spindle_gauge = [f64::NAN, 0.0, 0.0]));
    assert!(bad(&|m| m.models[0].shape = BodyShape::Primitives { shapes: vec![] }));
    assert!(bad(&|m| m.models[0].shape = BodyShape::Primitives { shapes: vec![Primitive::Box { min: [0.0; 3], max: [1.0, 0.0, 1.0] }] }));
    assert!(bad(&|m| m.models[0].envelope = vec![Primitive::Cylinder { base: [0.0; 3], axis: [0.0, 0.0, 2.0], radius: 1.0, height: 1.0 }]));
    assert!(bad(&|m| m.models[0].envelope = vec![Primitive::Frustum { base: [0.0; 3], axis: [0.0, 0.0, 1.0], r0: 0.0, r1: 0.0, height: 1.0 }]));
    for path in ["../x.step", "/abs.step", "C:/x.step", "a\\b.step", ""] {
        assert!(bad(&|m| m.models[0].shape = BodyShape::File { path: path.into(), sha256: None, component: None }), "{path}");
    }
    assert!(bad(&|m| m.models[0].shape = BodyShape::File { path: "umc.step".into(), sha256: Some("AB".repeat(32)), component: None }));
    let mut ok = machine(vec![platter()]);
    ok.models[0].shape = BodyShape::File { path: "machines/umc.step".into(), sha256: Some("ab".repeat(32)), component: Some("Platter".into()) };
    assert!(check_bodies(&ok).is_ok());
}

#[test]
fn a_table_round_trips_an_old_file_has_none_and_a_bad_one_is_refused() {
    let mut m = machine(vec![platter()]);
    let old = serde_json::to_value(&m).unwrap();
    assert!(old.get("table").is_none(), "left out of the file while it is not known");
    assert_eq!(serde_json::from_value::<Machine>(old).unwrap().table, None);
    let good = TableTop { middle: [-381.0, -203.2, -609.6], size: [914.4, 355.6], round: false, measured: true, source: "Haas".into() };
    m.table = Some(good.clone());
    let back: Machine = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
    assert_eq!(back.table, m.table);
    assert!(check_bodies(&m).is_ok());
    // A table with only its place and size is not measured.
    let bare: TableTop = serde_json::from_value(serde_json::json!({"middle": [0.0, 0.0, 0.0], "size": [1.0, 1.0]})).unwrap();
    assert!(!bare.measured && !bare.round);
    for (middle, size) in [
        ([f64::NAN, 0.0, 0.0], [900.0, 350.0]),
        ([0.0, 0.0, -TABLE_TOP_MAX * 2.0], [900.0, 350.0]),
        ([0.0; 3], [0.0, 350.0]),
        ([0.0; 3], [900.0, -1.0]),
        ([0.0; 3], [f64::INFINITY, 350.0]),
    ] {
        m.table = Some(TableTop { middle, size, ..good.clone() });
        assert!(check_bodies(&m).is_err(), "{middle:?} {size:?}");
    }
}
