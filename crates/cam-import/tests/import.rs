//! Reading hand-written job folders (analytic shapes only; nothing here was made by another
//! CAM product).

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use solidcraft_cam_import::{FolderBundle, MemoryBundle, Note, read};
use solidcraft_cam_model::{DrillCycle, MoveKind, MultiAxisStrategy, OperationKind, Strategy, WorkOffset};

fn tool(id: &str, number: u32, kind: &str, diameter: f64, corner_radius: f64) -> Value {
    json!({
        "id": id, "number": number, "length_offset": number, "diameter_offset": number, "kind": kind,
        "description": id, "vendor": null, "product_id": null, "diameter": diameter,
        "corner_radius": corner_radius, "tip_angle": null, "flute_length": 25.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": diameter,
        "flutes": 3, "thread_pitch": null, "material": null, "coolant": "flood", "holder": null
    })
}

fn op(id: &str, tool: &str, moves: &str) -> Value {
    json!({
        "id": id, "name": format!("{id} name"), "setup": "s1", "tool": tool, "spindle_rpm": 8000,
        "cutting_feed": 40, "plunge_feed": 10, "coolant": "flood", "compensation": "computer",
        "comp_side": null, "spindle": "cw", "point": "tip", "moves": moves, "source": "test"
    })
}

fn job(units: &str, ops: Vec<Value>) -> Value {
    json!({
        "format": "solidcraft-cam-job/1", "units": units, "source": "hand-written test",
        "model": "model.step",
        "setups": [{ "id": "s1", "name": "OP10", "origin": [0, 0, 0], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1],
                     "work_offset": "G54", "stock": { "min": [-1, -1, -0.5], "max": [1, 1, 0] } }],
        "tools": [tool("em", 1, "flat_end_mill", 12.7, 0.0), tool("ball", 2, "ball_end_mill", 6.35, 3.175), tool("drill", 3, "drill", 6.0, 0.0)],
        "operations": ops
    })
}

fn bundle(job: &Value, files: &[(&str, Value)]) -> MemoryBundle {
    let mut b = MemoryBundle::default();
    b.files.insert("job.json".into(), serde_json::to_vec(job).unwrap());
    for (name, v) in files {
        b.files.insert((*name).into(), serde_json::to_vec(v).unwrap());
    }
    b
}

/// A move as `cam_model::Move` saves it: `kind` holds the tagged move kind.
fn mv(kind: Value, to: [f64; 3], feed: f64) -> Value {
    json!({"kind": kind, "to": to, "axis": [0, 0, 1], "feed": feed})
}

/// A one-inch square contour with a quarter arc, in inches.
fn contour() -> Value {
    json!([
        mv(json!({"kind": "rapid"}), [0.0, 0.0, 1.0], 0.0),
        mv(json!({"kind": "linear"}), [0.0, 0.0, -0.25], 10.0),
        mv(json!({"kind": "linear"}), [1.0, 0.0, -0.25], 40.0),
        mv(json!({"kind": "arc", "center": [1.0, 0.5, -0.25], "normal": [0, 0, 1], "ccw": true}), [1.5, 0.5, -0.25], 40.0),
        mv(json!({"kind": "rapid"}), [1.5, 0.5, 1.0], 0.0),
    ])
}

fn only_op(j: &Value, files: &[(&str, Value)]) -> Result<solidcraft_cam_import::ImportedOperation, String> {
    let job = read(&bundle(j, files)).map_err(|e| e.0)?;
    if let Some(Note::OperationRefused { why, .. }) = job.notes.iter().find(|n| matches!(n, Note::OperationRefused { .. })) {
        return Err(why.clone());
    }
    job.operations.into_iter().next().ok_or_else(|| "no operation".to_string())
}

#[test]
fn an_inch_contour_reads_as_a_locked_toolpath_in_mm() {
    let j = job("inch", vec![op("o1", "em", "moves/o1.json")]);
    let job = read(&bundle(&j, &[("moves/o1.json", contour())])).unwrap();
    assert_eq!(job.model.as_deref(), Some("model.step"));
    assert_eq!(job.setups[0].wcs.offset, WorkOffset::G54);
    assert!(job.notes.iter().any(|n| matches!(n, Note::NoHolder { tool } if tool == "em")));
    let o = &job.operations[0];
    assert_eq!(o.key(), "locked/o1");
    assert!((o.operation.cutting_feed - 40.0 * 25.4).abs() < 1e-9);
    assert!((o.moves[2].to[0] - 25.4).abs() < 1e-9);
    assert!((o.moves[2].feed - 1016.0).abs() < 1e-9);
    let OperationKind::ThreeAxis(Strategy::Locked(l)) = &o.operation.kind else { panic!("not a 3-axis locked op") };
    assert_eq!(l.move_count, 5);
    assert_eq!(l.moves_hash, Sha256::digest(&o.bytes).iter().map(|b| format!("{b:02x}")).collect::<String>());
    assert!((l.bounds[1][0] - 1.5 * 25.4).abs() < 1e-9 && (l.bounds[0][2] + 0.25 * 25.4).abs() < 1e-9);
    assert_eq!(l.checked, None);
    assert_eq!(l.model, None);
    assert!(!l.spindle_ccw);
    // The stored bytes read back to the same moves.
    assert_eq!(serde_json::from_slice::<Vec<solidcraft_cam_model::Move>>(&o.bytes).unwrap(), o.moves);
}

#[test]
fn a_ball_end_given_at_its_centre_reads_to_the_same_tip_moves_as_at_its_tip() {
    let r = 3.175;
    let tip = json!([
        mv(json!({"kind": "rapid"}), [0.0, 0.0, 10.0], 0.0),
        mv(json!({"kind": "linear"}), [0.0, 0.0, -2.0], 300.0),
        mv(json!({"kind": "arc", "center": [5.0, 0.0, -2.0], "normal": [0, 0, 1], "ccw": false}), [10.0, 0.0, -2.0], 600.0),
    ]);
    let centre = json!([
        mv(json!({"kind": "rapid"}), [0.0, 0.0, 10.0 + r], 0.0),
        mv(json!({"kind": "linear"}), [0.0, 0.0, -2.0 + r], 300.0),
        mv(json!({"kind": "arc", "center": [5.0, 0.0, -2.0 + r], "normal": [0, 0, 1], "ccw": false}), [10.0, 0.0, -2.0 + r], 600.0),
    ]);
    let mut by_tip = op("o1", "ball", "t.json");
    let mut by_centre = op("o1", "ball", "c.json");
    by_tip["point"] = json!("tip");
    by_centre["point"] = json!("centre");
    let a = only_op(&job("mm", vec![by_tip]), &[("t.json", tip)]).unwrap();
    let b = only_op(&job("mm", vec![by_centre]), &[("c.json", centre)]).unwrap();
    for (x, y) in a.moves.iter().zip(&b.moves) {
        assert!(x.to.iter().zip(y.to).all(|(p, q)| (p - q).abs() < 1e-9), "{x:?} {y:?}");
    }
    assert!(matches!(b.moves[2].kind, MoveKind::Arc { center, .. } if (center[2] + 2.0).abs() < 1e-9));
}

#[test]
fn a_ball_whose_library_says_corner_radius_0_is_still_lifted_by_half_its_diameter() {
    let mut j = job("mm", vec![]);
    j["tools"][1]["corner_radius"] = json!(0.0);
    let mut o = op("o1", "ball", "c.json");
    o["point"] = json!("centre");
    j["operations"] = json!([o]);
    let centre = json!([mv(json!({"kind": "rapid"}), [0.0, 0.0, 10.0], 0.0), mv(json!({"kind": "linear"}), [0.0, 0.0, 1.0], 300.0)]);
    let got = only_op(&j, &[("c.json", centre)]).unwrap();
    assert!((got.moves[1].to[2] - (1.0 - 6.35 / 2.0)).abs() < 1e-9, "{:?}", got.moves[1].to);
}

#[test]
fn a_drilled_pattern_keeps_its_cycles_in_mm() {
    let holes = json!([
        mv(json!({"kind": "rapid"}), [0.0, 0.0, 1.0], 0.0),
        mv(json!({"kind": "cycle", "cycle": {"cycle": "peck", "peck": 0.1}, "depth": 0.5, "retract": 0.1}), [0.0, 0.0, 0.0], 5.0),
        mv(json!({"kind": "cycle", "cycle": {"cycle": "peck", "peck": 0.1}, "depth": 0.5, "retract": 0.1}), [1.0, 0.0, 0.0], 5.0),
    ]);
    let o = only_op(&job("inch", vec![op("d1", "drill", "d.json")]), &[("d.json", holes)]).unwrap();
    let MoveKind::Cycle { cycle: DrillCycle::Peck { peck }, depth, retract } = o.moves[2].kind else { panic!("not a peck cycle") };
    assert!((peck - 2.54).abs() < 1e-9 && (depth - 12.7).abs() < 1e-9 && (retract - 2.54).abs() < 1e-9);
}

#[test]
fn a_work_plane_makes_a_positional_operation_and_a_tilting_one_a_multi_axis_one() {
    let mut tilted = op("p1", "em", "p.json");
    tilted["work_plane"] = json!({"origin": [0, 0, 1], "x_axis": [1, 0, 0], "z_axis": [0, -1, 1]});
    let o = only_op(&job("inch", vec![tilted]), &[("p.json", contour())]).unwrap();
    let OperationKind::Positional { origin, z_axis, .. } = o.operation.kind else { panic!("not positional") };
    assert!((origin[2] - 25.4).abs() < 1e-9 && (z_axis[1] + std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-9);

    let s = std::f64::consts::FRAC_1_SQRT_2;
    let swept = json!([
        {"kind": {"kind": "rapid"}, "to": [0, 0, 20], "axis": [0, 0, 1], "feed": 0},
        {"kind": {"kind": "linear"}, "to": [5, 0, 5], "axis": [s, 0, s], "feed": 500},
    ]);
    let mut five = op("m1", "ball", "m.json");
    five["multi_axis"] = json!(true);
    let o = only_op(&job("mm", vec![five]), &[("m.json", swept)]).unwrap();
    assert!(matches!(o.operation.kind, OperationKind::MultiAxis(MultiAxisStrategy::Locked(_))));
}

#[test]
fn control_comp_needs_its_side_and_a_left_hand_spindle_is_kept() {
    let mut o = op("o1", "em", "m.json");
    o["compensation"] = json!("control");
    assert!(only_op(&job("inch", vec![o.clone()]), &[("m.json", contour())]).unwrap_err().contains("side"));
    o["comp_side"] = json!("outside");
    o["spindle"] = json!("ccw");
    let got = only_op(&job("inch", vec![o]), &[("m.json", contour())]).unwrap();
    let OperationKind::ThreeAxis(Strategy::Locked(l)) = got.operation.kind else { panic!("not locked") };
    assert!(l.spindle_ccw && l.comp_side == Some(solidcraft_cam_model::Side::Outside));
}

#[test]
fn bad_operations_are_refused_by_name_and_the_rest_import() {
    let cases: Vec<(&str, Box<dyn Fn(&mut Value, &mut Value)>)> = vec![
        ("not a file inside", Box::new(|o, _| o["moves"] = json!("../outside.json"))),
        (
            "point",
            Box::new(|o, _| {
                o.as_object_mut().unwrap().remove("point");
            }),
        ),
        (
            "spindle",
            Box::new(|o, _| {
                o.as_object_mut().unwrap().remove("spindle");
            }),
        ),
        ("not in the job", Box::new(|o, _| o["tool"] = json!("nope"))),
        ("usable point", Box::new(|_, m| m[2]["to"] = json!([f64::MAX, 0, 0]))),
        ("can't be read", Box::new(|_, m| m[2]["to"] = json!(["x", 0, 0]))),
        (
            "not a rapid, line, arc",
            Box::new(|_, m| m[2] = json!({"kind": {"kind": "section", "name": "x", "finishing": false}, "to": [0,0,0], "axis": [0,0,1], "feed": 0})),
        ),
        ("can't be read", Box::new(|_, m| m[2]["kind"] = json!({"kind": "teleport"}))),
        ("one circle", Box::new(|_, m| m[3]["to"] = json!([1.6, 0.5, -0.25]))),
        ("outside the XY", Box::new(|_, m| m[3]["kind"]["normal"] = json!([0, 0.6, 0.8]))),
        ("first move must be a rapid", Box::new(|_, m| m[0] = m[3].clone())),
        ("first move must be a rapid", Box::new(|_, m| m[0]["kind"] = json!({"kind": "linear"}))),
        ("tilts the tool", Box::new(|_, m| m[1]["axis"] = json!([0, 1, 0]))),
        ("unit direction", Box::new(|_, m| m[1]["axis"] = json!([0, 0, 2]))),
        ("feed", Box::new(|_, m| m[2]["feed"] = json!(0))),
        ("holds no moves", Box::new(|_, m| *m = json!([]))),
    ];
    for (want, change) in cases {
        let (mut o, mut m) = (op("bad", "em", "bad.json"), contour());
        change(&mut o, &mut m);
        let j = job("inch", vec![o, op("good", "em", "good.json")]);
        let read = read(&bundle(&j, &[("bad.json", m), ("good.json", contour())])).unwrap();
        let why = read.notes.iter().find_map(|n| match n {
            Note::OperationRefused { why, .. } => Some(why.clone()),
            _ => None,
        });
        assert!(why.as_deref().is_some_and(|w| w.contains(want)), "{want}: {why:?}");
        assert_eq!(read.operations.len(), 1, "{want}");
        assert_eq!(read.operations[0].operation.id, "good");
    }
}

#[test]
fn bad_cycles_are_refused() {
    let base = |cycle: Value, depth: f64, retract: f64| {
        json!([
            mv(json!({"kind": "rapid"}), [0.0, 0.0, 1.0], 0.0),
            mv(json!({"kind": "cycle", "cycle": cycle, "depth": depth, "retract": retract}), [0.0, 0.0, 0.0], 5.0),
        ])
    };
    for (m, want) in [
        (base(json!({"cycle": "drill", "dwell_s": 0}), 0.0, 0.1), "depth"),
        (base(json!({"cycle": "drill", "dwell_s": 0}), 0.5, -0.1), "R plane"),
        (base(json!({"cycle": "orbit"}), 0.5, 0.1), "can't be read"),
        (base(json!({"cycle": "peck", "peck": 0}), 0.5, 0.1), "peck"),
    ] {
        let why = only_op(&job("inch", vec![op("d", "drill", "d.json")]), &[("d.json", m)]).unwrap_err();
        assert!(why.contains(want), "{want}: {why}");
    }
    // A cycle given at a ball's centre is refused, never guessed.
    let mut o = op("d", "ball", "d.json");
    o["point"] = json!("centre");
    let why = only_op(&job("inch", vec![o]), &[("d.json", base(json!({"cycle": "drill", "dwell_s": 0}), 0.5, 0.1))]).unwrap_err();
    assert!(why.contains("tip"), "{why}");
}

#[test]
fn whole_job_problems_refuse_the_job() {
    let mut j = job("inch", vec![]);
    j["format"] = json!("solidcraft-cam-job/2");
    assert!(read(&bundle(&j, &[])).unwrap_err().0.contains("format"));
    let mut j = job("furlongs", vec![]);
    assert!(read(&bundle(&j, &[])).is_err());
    j = job("inch", vec![]);
    j["setups"][0]["work_offset"] = json!("G60");
    assert!(read(&bundle(&j, &[])).unwrap_err().0.contains("work offset"));
    j = job("inch", vec![]);
    j["setups"][0]["z_axis"] = json!([1, 0, 0]);
    assert!(read(&bundle(&j, &[])).unwrap_err().0.contains("right angles"));
    j = job("inch", vec![]);
    j["model"] = json!("/etc/passwd");
    assert!(read(&bundle(&j, &[])).is_err());
    assert!(read(&MemoryBundle::default()).is_err());
}

#[test]
fn no_stock_and_extended_offsets_are_reported_and_read() {
    let mut j = job("mm", vec![]);
    j["setups"][0]["stock"] = Value::Null;
    j["setups"][0]["work_offset"] = json!("G154 P12");
    let read = read(&bundle(&j, &[])).unwrap();
    assert!(read.notes.contains(&Note::NoStock { setup: "OP10".into() }));
    assert_eq!(read.setups[0].wcs.offset, WorkOffset::Extended { p: 12 });
    assert_eq!(read.setups[0].stock, None);
}

#[test]
fn a_fusion_chamfer_mill_comes_in_by_its_side_angle_and_a_disagreement_is_said() {
    let read_with = |taper: Value, tip: Value| {
        let mut j = job("inch", vec![op("o1", "em", "m.json")]);
        j["tools"][0]["kind"] = json!("chamfer_mill");
        j["tools"][0]["taper_angle"] = taper;
        j["tools"][0]["tip_angle"] = tip;
        let read = read(&bundle(&j, &[("m.json", contour())])).unwrap();
        assert_eq!(read.operations.len(), 1, "{:?}", read.notes);
        let said: Vec<String> = read.notes.iter().filter(|n| matches!(n, Note::ToolCheck { .. })).map(ToString::to_string).collect();
        (read.tools[0].tip_angle.unwrap().to_degrees().round(), said)
    };
    let deg = |d: f64| json!(d.to_radians());
    assert_eq!(read_with(deg(45.0), Value::Null), (90.0, vec![]));
    assert_eq!(read_with(Value::Null, deg(90.0)), (90.0, vec![]));
    assert_eq!(read_with(deg(45.0), deg(90.0)), (90.0, vec![]));
    let (point, said) = read_with(deg(45.0), deg(60.0));
    assert_eq!(point, 60.0);
    assert!(said.len() == 1 && said[0].contains("60 degrees") && said[0].contains("45 degrees"), "{said:?}");
}

#[test]
fn a_bad_tool_is_left_out_with_its_operations() {
    let mut j = job("inch", vec![op("o1", "em", "m.json")]);
    j["tools"][0]["diameter"] = json!(-1.0);
    let read = read(&bundle(&j, &[("m.json", contour())])).unwrap();
    assert!(read.notes.iter().any(|n| matches!(n, Note::ToolRefused { tool, .. } if tool == "em")));
    assert!(read.operations.is_empty());
}

#[test]
fn a_folder_on_disk_is_read_and_a_link_out_of_it_is_refused() {
    let dir = std::env::temp_dir().join(format!("cam-import-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("moves")).unwrap();
    std::fs::write(dir.join("job.json"), serde_json::to_vec(&job("inch", vec![op("o1", "em", "moves/o1.json")])).unwrap()).unwrap();
    std::fs::write(dir.join("moves/o1.json"), serde_json::to_vec(&contour()).unwrap()).unwrap();
    let read_job = read(&FolderBundle::new(&dir)).unwrap();
    assert_eq!(read_job.operations.len(), 1);
    #[cfg(unix)]
    {
        let outside = std::env::temp_dir().join(format!("cam-import-outside-{}.json", std::process::id()));
        std::fs::write(&outside, serde_json::to_vec(&contour()).unwrap()).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("moves/link.json")).unwrap();
        std::fs::write(dir.join("job.json"), serde_json::to_vec(&job("inch", vec![op("o1", "em", "moves/link.json")])).unwrap()).unwrap();
        let read_job = read(&FolderBundle::new(&dir)).unwrap();
        assert!(read_job.operations.is_empty());
        assert!(read_job.notes.iter().any(|n| matches!(n, Note::OperationRefused { why, .. } if why.contains("outside"))));
        let _ = std::fs::remove_file(outside);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A pocket op with a rebuild block in inches: heights, settings and picks come in mm.
fn rebuilt_pocket() -> Value {
    let mut o = op("o1", "em", "moves/o1.json");
    o["rebuild"] = json!({
        "kind": "pocket2d", "source_type": "2D Pocket",
        "top": 0.0, "bottom": -0.25, "clearance": 1.0, "retract": 0.1, "feed_height": 0.2,
        "stepdown": 0.125, "stepover": 0.3, "wall_stock": 0.01, "floor_stock": -0.002, "ramp_angle": 3.0,
        "gaps": ["SurfCAM's cusp height has no Millmold setting; step-over used"],
        "source_settings": { "Cut Direction": "Climb" },
        "picks": {
            "edges": [
                { "kind": "line", "from": [0, 0, -0.25], "to": [1, 0, -0.25] },
                { "kind": "arc", "from": [1, 0, -0.25], "to": [1.5, 0.5, -0.25], "center": [1, 0.5, -0.25], "normal": [0, 0, 1] }
            ],
            "faces": [ { "samples": [[0.5, 0.5, -0.25], [0.25, 0.75, -0.25]] } ],
            "holes": [ { "at": [0.5, 0.5, 0], "axis": [0, 0, 1], "depth": 0.5, "diameter": 0.25 } ]
        }
    });
    o
}

#[test]
fn a_rebuild_block_reads_in_mm_beside_the_locked_toolpath() {
    use solidcraft_cam_import::{PickCurve, RebuildKind};
    let o = only_op(&job("inch", vec![rebuilt_pocket()]), &[("moves/o1.json", contour())]).unwrap();
    // The locked toolpath is unchanged by the block.
    assert_eq!(o.key(), "locked/o1");
    let r = o.rebuild.unwrap();
    assert_eq!(r.kind, RebuildKind::Pocket2d);
    assert_eq!(r.source_type, "2D Pocket");
    let mm = |v: Option<f64>, inch: f64| (v.unwrap() - inch * 25.4).abs() < 1e-9;
    assert!(mm(r.heights.top, 0.0) && mm(r.heights.bottom, -0.25) && mm(r.heights.clearance, 1.0));
    assert!(mm(r.heights.retract, 0.1) && mm(r.heights.feed_height, 0.2));
    assert!(mm(r.stepdown, 0.125) && mm(r.stepover, 0.3) && mm(r.wall_stock, 0.01) && mm(r.floor_stock, -0.002));
    assert!((r.ramp_angle.unwrap() - 3.0_f64.to_radians()).abs() < 1e-12);
    assert_eq!(r.gaps.len(), 1);
    assert_eq!(r.source_settings["Cut Direction"], "Climb");
    assert!(matches!(r.edges[0], PickCurve::Line { to, .. } if (to[0] - 25.4).abs() < 1e-9));
    assert!(matches!(r.edges[1], PickCurve::Arc { center, .. } if (center[1] - 12.7).abs() < 1e-9));
    assert!((r.faces[0][1][1] - 0.75 * 25.4).abs() < 1e-9);
    assert!((r.holes[0].depth - 12.7).abs() < 1e-9 && (r.holes[0].diameter.unwrap() - 6.35).abs() < 1e-9);
}

#[test]
fn a_drill_rebuild_keeps_its_cycle_in_mm_and_left_out_fields_stay_unset() {
    let mut o = op("o1", "drill", "moves/o1.json");
    o["rebuild"] = json!({ "kind": "drill", "cycle": { "cycle": "peck", "peck": 0.05 } });
    let o = only_op(&job("inch", vec![o]), &[("moves/o1.json", contour())]).unwrap();
    let r = o.rebuild.unwrap();
    assert!(matches!(r.cycle, Some(DrillCycle::Peck { peck }) if (peck - 1.27).abs() < 1e-9));
    assert_eq!((r.heights.top, r.stepdown, r.ramp_angle, r.side), (None, None, None, None));
    assert!(r.edges.is_empty() && r.faces.is_empty() && r.holes.is_empty() && r.gaps.is_empty());
}

#[test]
fn a_chamfer_rebuild_reads_its_width_and_tip_offset_in_mm() {
    use solidcraft_cam_import::RebuildKind;
    let mut o = op("o1", "em", "moves/o1.json");
    o["rebuild"] = json!({ "kind": "chamfer2d", "source_type": "2D Chamfer", "chamfer_width": 0.008, "tip_offset": 0.03,
                           "picks": { "edges": [{ "kind": "line", "from": [0, 0, 0.75], "to": [1, 0, 0.75] }] } });
    let r = only_op(&job("inch", vec![o]), &[("moves/o1.json", contour())]).unwrap().rebuild.unwrap();
    assert_eq!(r.kind, RebuildKind::Chamfer2d);
    assert!((r.chamfer_width.unwrap() - 0.2032).abs() < 1e-9 && (r.tip_offset.unwrap() - 0.762).abs() < 1e-9);
    // Left out, the tip offset stays unset for Millmold's default.
    let mut o = op("o1", "em", "moves/o1.json");
    o["rebuild"] = json!({ "kind": "chamfer2d", "chamfer_width": 0.01 });
    let r = only_op(&job("inch", vec![o]), &[("moves/o1.json", contour())]).unwrap().rebuild.unwrap();
    assert_eq!(r.tip_offset, None);
}

#[test]
fn an_adaptive_rebuild_reads_its_load_in_mm_and_its_rest() {
    use solidcraft_cam_import::RebuildKind;
    let read = |block: Value| {
        let mut o = op("o1", "em", "moves/o1.json");
        o["rebuild"] = block;
        only_op(&job("inch", vec![o]), &[("moves/o1.json", contour())]).unwrap().rebuild.unwrap()
    };
    let r = read(json!({ "kind": "adaptive2d", "optimal_load": 0.05, "rest": true, "picks": { "faces": [{ "samples": [[0, 0, 0]] }] } }));
    assert!(r.kind == RebuildKind::Adaptive2d && r.rest && r.faces.len() == 1);
    assert!((r.optimal_load.unwrap() - 1.27).abs() < 1e-9);
    let both = read(json!({ "kind": "adaptive2d", "direction": "both" }));
    assert_eq!(both.direction, Some(solidcraft_cam_model::CutDirection::Both));
    let r = read(json!({ "kind": "adaptive2d" }));
    assert!(r.optimal_load.is_none() && !r.rest);
}

#[test]
fn a_flow_block_reads_its_spacing_and_the_limits_millmold_lacks() {
    let read = |block: Value| {
        let mut o = op("o1", "em", "moves/o1.json");
        o["rebuild"] = block;
        only_op(&job("inch", vec![o]), &[("moves/o1.json", contour())]).unwrap().rebuild.unwrap()
    };
    let r = read(json!({ "kind": "flow3d", "cusp": 0.01, "extension": 0.1, "tolerance": 0.001, "slope_from": 0, "slope_to": 90 }));
    let mm = [r.cusp, r.extension, r.tolerance].map(|v| (v.unwrap() * 1e6).round() / 1e6);
    assert!(mm == [0.254, 2.54, 0.0254] && !r.slope_limits && !r.layers, "{mm:?}");
    let r = read(json!({ "kind": "flow3d", "slope_to": 30, "layers": true }));
    assert!(r.slope_limits && r.layers && r.cusp.is_none());
}

#[test]
fn a_3d_finish_block_reads_its_slopes_angle_and_direction() {
    use solidcraft_cam_import::RebuildKind;
    use solidcraft_cam_model::CutDirection;
    let read = |block: Value| {
        let mut o = op("o1", "em", "moves/o1.json");
        o["rebuild"] = block;
        only_op(&job("inch", vec![o]), &[("moves/o1.json", contour())]).unwrap().rebuild
    };
    let r = read(json!({ "kind": "parallel3d", "angle": 45, "slope_from": 30, "direction": "both" })).unwrap();
    let degrees = [r.angle.unwrap(), r.slopes[0], r.slopes[1]].map(|a| a.to_degrees().round());
    assert!(degrees == [45.0, 30.0, 90.0] && r.slope_limits && r.direction == Some(CutDirection::Both), "{degrees:?}");
    let r = read(json!({ "kind": "steep_shallow3d", "steep_angle": 40, "spiral": true })).unwrap();
    assert!((r.steep_angle.unwrap().to_degrees() - 40.0).abs() < 1e-9 && r.spiral && !r.slope_limits && r.angle.is_none());
    let r = read(json!({ "kind": "contour3d" })).unwrap();
    assert!(r.kind == RebuildKind::Contour3d && r.kind.is_3d() && !RebuildKind::Drill.is_3d());
    for bad in [json!({ "slope_from": 50, "slope_to": 50 }), json!({ "angle": 400 }), json!({ "steep_angle": 95 }), json!({ "direction": "up" })] {
        let mut b = json!({ "kind": "parallel3d" });
        b.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
        assert!(read(b).is_none(), "{bad}");
    }
}

#[test]
fn a_blend_block_reads_its_curves_and_where_its_spacing_is_measured() {
    use solidcraft_cam_import::StepoverAt;
    let read = |block: Value| {
        let mut o = op("o1", "em", "moves/o1.json");
        o["rebuild"] = block;
        only_op(&job("inch", vec![o]), &[("moves/o1.json", contour())]).unwrap().rebuild
    };
    let line = |y: f64| json!([{ "kind": "line", "from": [0, y, 0], "to": [1, y, 0] }]);
    let r = read(json!({ "kind": "blend3d", "stepover": 0.1, "stepover_at": "tip", "picks": { "curves": [line(0.0), line(2.0)] } })).unwrap();
    assert_eq!((r.curves.len(), r.stepover_at), (2, Some(StepoverAt::Tip)));
    assert!((r.curves[1][0].ends()[1][1] - 50.8).abs() < 1e-9, "{:?}", r.curves);
    let r = read(json!({ "kind": "blend3d" })).unwrap();
    assert!(r.curves.is_empty() && r.stepover_at.is_none());
    assert!(read(json!({ "kind": "blend3d", "picks": { "curves": [line(0.0), []] } })).is_none());
}

#[test]
fn a_contour_block_reads_its_passes_and_curves_given_as_points() {
    use solidcraft_cam_import::PickCurve;
    let read = |block: Value| {
        let mut o = op("o1", "em", "moves/o1.json");
        o["rebuild"] = block;
        only_op(&job("inch", vec![o]), &[("moves/o1.json", contour())]).unwrap().rebuild
    };
    let curve = |points: Value| json!({ "edges": [{ "kind": "points", "points": points }] });
    let r = read(json!({ "kind": "contour2d", "roughing_passes": 3, "finish_passes": 2, "finish_stepover": 0.01, "picks": curve(json!([[0, 0, 0], [1, 0, 0], [2, 1, 0]])) }))
        .unwrap();
    assert!((r.roughing_passes, r.finish_passes) == (Some(3), Some(2)) && (r.finish_stepover.unwrap() - 0.254).abs() < 1e-9);
    assert!(matches!(&r.edges[0], PickCurve::Points(p) if p.len() == 3 && (p[2][1] - 25.4).abs() < 1e-9));
    assert!(r.take_stock.is_none());
    let run_on = |by: f64| json!({ "kind": "contour2d", "take_stock": false, "repeat_finish": true, "extensions": [{ "at": [0, 0, 0], "by": by }] });
    let told = read(run_on(0.25)).unwrap();
    assert!(told.take_stock == Some(false) && told.repeat_finish && !r.repeat_finish);
    assert!(read(run_on(1e9)).is_none());
    let holes = |samples: Value| json!({ "kind": "drill", "same_diameter": true, "picks": { "hole_faces": [{ "samples": samples }] } });
    assert!(read(holes(json!([[1, 0, 0]]))).unwrap().same_diameter);
    assert!(read(holes(json!([]))).is_none());
    assert!(read(json!({ "kind": "contour2d", "finish_passes": 2 })).is_none());
    assert!(read(json!({ "kind": "contour2d", "picks": curve(json!([[0, 0, 0], [0, 0, 0]])) })).is_none());
}

#[test]
fn an_adaptive_block_reads_its_boundary_and_the_faces_it_keeps_off() {
    use solidcraft_cam_import::{BoundaryTool, SurfaceMode};
    let read = |picks: Value| {
        let mut o = op("o1", "em", "moves/o1.json");
        o["rebuild"] = json!({ "kind": "adaptive3d", "fine_stepdown": 0.05, "flats": true, "picks": picks });
        only_op(&job("inch", vec![o]), &[("moves/o1.json", contour())]).unwrap().rebuild
    };
    let round = json!({ "kind": "arc", "from": [1, 0, 0], "to": [1, 0, 0], "center": [0, 0, 0], "normal": [0, 0, 1] });
    let r = read(json!({
        "boundary": { "chains": [[round]], "tool": "inside", "offset": -0.1, "contact": true },
        "surfaces": [{ "mode": "avoid", "whole_model": true }, { "mode": "machine", "faces": [{ "samples": [[1, 1, 0]] }], "wall_clearance": 0.01 }]
    }))
    .unwrap();
    let b = r.boundary.unwrap();
    assert!(b.chains.len() == 1 && b.tool == BoundaryTool::Inside && b.contact && (b.offset + 2.54).abs() < 1e-9);
    assert!(r.surfaces[0].whole_model && r.surfaces[1].mode == SurfaceMode::Machine && (r.surfaces[1].wall_clearance - 0.254).abs() < 1e-9);
    assert!(r.flats && (r.fine_stepdown.unwrap() - 1.27).abs() < 1e-9);
    // An empty chain, and a group that is neither the whole model nor faces.
    assert!(read(json!({ "boundary": { "chains": [[]] } })).is_none());
    assert!(read(json!({ "surfaces": [{ "mode": "avoid" }] })).is_none());
}

#[test]
fn a_rebuild_block_says_what_each_height_was_measured_from() {
    use solidcraft_cam_import::HeightLevel;
    let mut o = op("o1", "em", "moves/o1.json");
    o["rebuild"] = json!({ "kind": "face", "heights_from": {
        "top": { "from": "stock_top", "offset": -0.1 }, "bottom": { "from": "pick", "face": { "samples": [[1, 0, 0]] } },
        "retract": { "from": "pick", "point": [0, 0, 1] } } });
    let from = only_op(&job("inch", vec![o]), &[("moves/o1.json", contour())]).unwrap().rebuild.unwrap().heights_from;
    let (top, bottom, retract) = (from.top.unwrap(), from.bottom.unwrap(), from.retract.unwrap());
    assert!(top.from == HeightLevel::StockTop && (top.offset + 2.54).abs() < 1e-9 && top.face.is_empty());
    assert!(bottom.from == HeightLevel::Pick && bottom.offset == 0.0 && (bottom.face[0][0] - 25.4).abs() < 1e-9);
    assert!(retract.from == HeightLevel::Pick && retract.face.is_empty() && from.clearance.is_none());
}

/// What a toolpath's own model has and its setup's part doesn't can't be seen in a block, so it
/// never comes in as one to cut the part, whatever its kind.
#[test]
fn an_operation_made_on_a_model_of_its_own_stays_locked_and_says_so() {
    for said in [false, true] {
        let mut o = op("o1", "em", "moves/o1.json");
        o["rebuild"] = json!({ "kind": "face" });
        if said {
            o["settings"] = json!({ "own_model": "none" });
        }
        let job = read(&bundle(&job("inch", vec![o]), &[("moves/o1.json", contour())])).unwrap();
        assert_eq!(job.operations[0].rebuild.as_ref().unwrap().on_setup_part, said);
    }
    for (kind, own, says) in [
        ("face", json!({ "mode": "add" }), "a model of its own as well as the setup's part"),
        ("adaptive3d", json!({ "mode": "add", "bodies": ["Filleted"] }), "(\"Filleted\") as well as the setup's part"),
        ("adaptive2d", json!({ "mode": "replace", "bodies": ["A", "B", "C", "D"] }), "(\"A\", \"B\", \"C\" and 1 more) in place of the setup's part"),
        ("drill", json!({ "mode": "touch" }), "newer than this Millmold"),
    ] {
        let mut o = op("o1", "em", "moves/o1.json");
        o["rebuild"] = json!({ "kind": kind, "own_model": own });
        let job = read(&bundle(&job("inch", vec![o]), &[("moves/o1.json", contour())])).unwrap();
        assert!(job.operations[0].rebuild.is_none(), "{kind}");
        assert!(job.notes.iter().any(|n| matches!(n, Note::RebuildRefused { why, .. } if why.contains(says))), "{kind}: {:?}", job.notes);
    }
}

#[test]
fn a_bad_rebuild_block_leaves_the_operation_locked_and_says_why() {
    let bad: Vec<(&str, Value)> = vec![
        ("an unknown kind", json!({ "kind": "swarf" })),
        ("bottom above top", json!({ "kind": "face", "top": 0.0, "bottom": 0.1 })),
        ("a field we don't know", json!({ "kind": "face", "swirl": 0.001 })),
        ("a step-down of 0", json!({ "kind": "pocket2d", "stepdown": 0.0 })),
        ("a steep ramp", json!({ "kind": "pocket2d", "ramp_angle": 95.0 })),
        ("a line with no length", json!({ "kind": "contour2d", "picks": { "edges": [{ "kind": "line", "from": [0, 0, 0], "to": [0, 0, 0] }] } })),
        (
            "an arc off its circle",
            json!({ "kind": "contour2d", "picks": { "edges": [{ "kind": "arc", "from": [1, 0, 0], "to": [0, 2, 0], "center": [0, 0, 0], "normal": [0, 0, 1] }] } }),
        ),
        ("a face with no samples", json!({ "kind": "pocket2d", "picks": { "faces": [{ "samples": [] }] } })),
        ("a hole of no depth", json!({ "kind": "drill", "picks": { "holes": [{ "at": [0, 0, 0], "axis": [0, 0, 1], "depth": 0 }] } })),
        ("a hole axis not a direction", json!({ "kind": "drill", "picks": { "holes": [{ "at": [0, 0, 0], "axis": [0, 0, 2], "depth": 1 }] } })),
        ("a point out of reach", json!({ "kind": "pocket2d", "picks": { "faces": [{ "samples": [[1e9, 0, 0]] }] } })),
        ("an empty gap line", json!({ "kind": "face", "gaps": [" "] })),
        ("a negative peck", json!({ "kind": "drill", "cycle": { "cycle": "peck", "peck": -1 } })),
        ("a picked height with no pick", json!({ "kind": "face", "heights_from": { "top": { "from": "pick" } } })),
        ("a pick on another height", json!({ "kind": "face", "heights_from": { "top": { "from": "stock_top", "point": [0, 0, 0] } } })),
        ("a slope past straight up", json!({ "kind": "flow3d", "slope_to": 91 })),
        ("an optimal load of 0", json!({ "kind": "adaptive2d", "optimal_load": 0 })),
        ("a chamfer with no width", json!({ "kind": "chamfer2d", "tip_offset": 0.03 })),
        ("a chamfer width of 0", json!({ "kind": "chamfer2d", "chamfer_width": 0.0 })),
        ("a negative tip offset", json!({ "kind": "chamfer2d", "chamfer_width": 0.01, "tip_offset": -0.01 })),
    ];
    for (what, block) in bad {
        let mut o = op("o1", "em", "moves/o1.json");
        o["rebuild"] = block;
        let job = read(&bundle(&job("inch", vec![o]), &[("moves/o1.json", contour())])).unwrap();
        assert_eq!(job.operations.len(), 1, "{what}: the operation still imports");
        assert!(job.operations[0].rebuild.is_none(), "{what}");
        assert!(job.notes.iter().any(|n| matches!(n, Note::RebuildRefused { operation, .. } if operation == "o1 name")), "{what}");
        // A field or kind from a newer exporter says so, so it isn't read as a bad job.
        let newer = job.notes.iter().any(|n| matches!(n, Note::RebuildRefused { why, .. } if why.contains("exporter is newer")));
        assert_eq!(newer, what == "an unknown kind" || what == "a field we don't know", "{what}");
    }
}

/// A job as the Fusion migration's exporter writes it (plan step 3): bodies with roles, every
/// kind of stock, machine, op number, fixtures, programs, and the operation marks.
fn migrated(ops: Vec<Value>, setups: Vec<Value>) -> Value {
    json!({
        "format": "solidcraft-cam-job/1", "units": "inch", "source": "hand-written test", "model": "model.step",
        "bodies": [
            {"name": "Part", "role": "part"},
            {"name": "Stock", "role": "stock", "source": "the template's stock component"},
            {"name": "Vise", "role": "fixture"}
        ],
        "setups": setups,
        "tools": [tool("em", 1, "flat_end_mill", 12.7, 0.0)],
        "operations": ops,
        "programs": [{"name": "OP10", "number": 1001, "comment": "side 1", "operations": ["o1", "gone"]}]
    })
}

fn setup(id: &str, stock: Value) -> Value {
    json!({"id": id, "name": format!("OP{id}"), "origin": [0, 0, 0], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1],
           "work_offset": "G55", "stock": stock})
}

#[test]
fn setup_additions_read_in_mm_and_name_only_the_jobs_bodies() {
    let mut first = setup("s1", json!({"kind": "relative_box", "min": [-1, -1, -1], "max": [1, 1, 0], "rule": "0.1 in on every side"}));
    first["op_number"] = json!(50);
    first["machine"] = json!("vf2ss");
    first["part_bodies"] = json!(["Part"]);
    first["fixture_bodies"] = json!(["Vise"]);
    first["fixtures"] = json!([{"library": "kurt-dx6", "body": "Vise"}]);
    let setups = vec![
        first,
        setup("s2", json!({"kind": "preceding_setup", "setup": "s1"})),
        setup("s3", json!({"kind": "body", "body": "Stock"})),
        setup("s4", json!({"kind": "cylinder", "center": [0, 0, 0], "radius": 1, "z_min": -2, "z_max": 0})),
        setup("s5", json!({"kind": "box", "min": [0, 0, -1], "max": [2, 2, 0]})),
    ];
    let mut o1 = op("o1", "em", "moves/o1.json");
    o1["suppressed"] = json!(true);
    o1["optional"] = json!(true);
    o1["protected"] = json!(true);
    let job = read(&bundle(&migrated(vec![o1], setups), &[("moves/o1.json", contour())])).unwrap();
    let s = &job.setups;
    assert_eq!((s[0].op_number, s[0].machine.as_deref()), (Some(50), Some("vf2ss")));
    assert_eq!((s[0].part_bodies.clone(), s[0].fixture_bodies.clone()), (vec!["Part".to_string()], vec!["Vise".to_string()]));
    assert_eq!(s[0].fixtures[0].library, "kurt-dx6");
    match &s[0].stock {
        Some(solidcraft_cam_model::Stock::Box { min, max, .. }) => assert!((min[0] + 25.4).abs() < 1e-9 && max[2].abs() < 1e-9),
        other => panic!("{other:?}"),
    }
    assert!(job.notes.iter().any(|n| matches!(n, Note::StockRule { setup, rule } if setup == "OPs1" && rule.contains("0.1 in"))));
    assert!(matches!(&s[1].stock, Some(solidcraft_cam_model::Stock::FromSetup { setup, .. }) if setup == "s1"));
    assert!(matches!(&s[2].stock, Some(solidcraft_cam_model::Stock::Body { body, .. }) if body == "Stock"));
    match &s[3].stock {
        Some(solidcraft_cam_model::Stock::Cylinder { radius, z_min, .. }) => assert!((radius - 25.4).abs() < 1e-9 && (z_min + 50.8).abs() < 1e-9),
        other => panic!("{other:?}"),
    }
    assert!(matches!(&s[4].stock, Some(solidcraft_cam_model::Stock::Box { .. })));
    let o = &job.operations[0];
    assert!(o.operation.suppressed && o.optional && o.protected && !o.out_of_date);
    assert_eq!(job.bodies.len(), 3);
    assert_eq!(job.bodies[1].source, "the template's stock component");
    assert_eq!(job.programs[0].operations, vec!["o1".to_string()]);
    assert_eq!(job.programs[0].number, Some(1001));
    assert!(job.notes.iter().any(|n| matches!(n, Note::ProgramOperationMissing { operation, .. } if operation == "gone")));
}

#[test]
fn an_older_folder_reads_as_before() {
    let job = read(&bundle(&job("inch", vec![op("o1", "em", "moves/o1.json")]), &[("moves/o1.json", contour())])).unwrap();
    let s = &job.setups[0];
    assert!(s.op_number.is_none() && s.machine.is_none() && s.part_bodies.is_empty() && s.fixtures.is_empty());
    assert!(job.bodies.is_empty() && job.programs.is_empty());
    let o = &job.operations[0];
    assert!(!o.operation.suppressed && !o.optional && !o.protected && !o.out_of_date);
}

#[test]
fn bad_setup_additions_refuse_the_job() {
    let cases = [
        ("stock from a later setup", vec![setup("s1", json!({"kind": "preceding_setup", "setup": "s2"})), setup("s2", json!(null))]),
        ("stock from itself", vec![setup("s1", json!({"kind": "preceding_setup", "setup": "s1"}))]),
        ("stock body not listed", vec![setup("s1", json!({"kind": "body", "body": "Nope"}))]),
        ("relative box without its rule", vec![setup("s1", json!({"kind": "relative_box", "min": [0, 0, -1], "max": [1, 1, 0], "rule": " "}))]),
        ("cylinder of radius 0", vec![setup("s1", json!({"kind": "cylinder", "center": [0, 0, 0], "radius": 0, "z_min": -1, "z_max": 0}))]),
        ("cylinder upside down", vec![setup("s1", json!({"kind": "cylinder", "center": [0, 0, 0], "radius": 1, "z_min": 0, "z_max": -1}))]),
        ("unknown stock kind", vec![setup("s1", json!({"kind": "sphere"}))]),
        ("NaN cylinder", vec![setup("s1", json!({"kind": "cylinder", "center": [0, 0, 0], "radius": 1, "z_min": -1, "z_max": 0}))]),
    ];
    for (what, setups) in cases {
        let mut j = migrated(vec![], setups);
        if what == "NaN cylinder" {
            // JSON can't hold NaN: an overflowing number is the hostile stand-in.
            j["setups"][0]["stock"]["radius"] = json!(1e300);
        }
        assert!(read(&bundle(&j, &[])).is_err(), "{what}");
    }
    let mut bad = setup("s1", json!(null));
    for (field, value) in [
        ("part_bodies", json!(["Nope"])),
        ("fixture_bodies", json!(["Part", "Nope"])),
        ("fixtures", json!([{"library": "", "body": null}])),
        ("fixtures", json!([{"library": "kurt", "body": "Nope"}])),
        ("op_number", json!(0)),
        ("op_number", json!(10000)),
        ("machine", json!("")),
    ] {
        bad[field] = value.clone();
        assert!(read(&bundle(&migrated(vec![], vec![bad.clone()]), &[])).is_err(), "{field} {value}");
        bad = setup("s1", json!(null));
    }
    let mut j = migrated(vec![], vec![setup("s1", json!(null))]);
    j["bodies"] = json!([{"name": "Part", "role": "part"}, {"name": "Part", "role": "stock"}]);
    assert!(read(&bundle(&j, &[])).is_err(), "two bodies of one name");
    let mut j = migrated(vec![], vec![setup("s1", json!(null))]);
    j["bodies"] = json!([{"name": "Part", "role": "tooling"}]);
    assert!(read(&bundle(&j, &[])).is_err(), "unknown role");
    let mut j = migrated(vec![], vec![setup("s1", json!(null))]);
    j["programs"] = json!([{"name": "P", "number": 100000, "operations": []}]);
    assert!(read(&bundle(&j, &[])).is_err(), "program number too big");
}

#[test]
fn an_out_of_date_toolpath_needs_a_rebuild_block_and_brings_no_moves() {
    let mut stale = op("o1", "em", "moves/o1.json");
    stale["toolpath"] = json!("out_of_date");
    stale.as_object_mut().unwrap().remove("moves");
    // No rebuild block: nothing can be made of it.
    let refused = only_op(&migrated(vec![stale.clone()], vec![setup("s1", json!(null))]), &[]);
    assert!(refused.unwrap_err().contains("out of date"));
    // With one: the rebuilt operation only, no moves read (the file isn't even there).
    stale["rebuild"] = rebuilt_pocket()["rebuild"].clone();
    let job = read(&bundle(&migrated(vec![stale], vec![setup("s1", json!(null))]), &[])).unwrap();
    let o = job.operations.first().unwrap_or_else(|| panic!("{:?}", job.notes));
    assert!(o.out_of_date && o.moves.is_empty() && o.bytes.is_empty() && o.rebuild.is_some());
    assert!(job.notes.iter().any(|n| matches!(n, Note::OutOfDate { .. })));
    // A current operation still needs its moves.
    let mut current = op("o1", "em", "x");
    current.as_object_mut().unwrap().remove("moves");
    assert!(only_op(&migrated(vec![current], vec![setup("s1", json!(null))]), &[]).unwrap_err().contains("no moves file"));
}

/// A misspelled key is never silently dropped: a 3+2 operation whose `work_plane` is misspelled
/// would otherwise import as 3-axis in the setup's frame, its locked moves placed wrong.
#[test]
fn a_misspelled_key_is_refused_never_dropped() {
    let mut tilted = op("o1", "em", "m.json");
    tilted["workplane"] = json!({"origin": [0, 0, 1], "x_axis": [1, 0, 0], "z_axis": [0, -1, 1]});
    let why = only_op(&job("inch", vec![tilted]), &[("m.json", contour())]).unwrap_err();
    assert!(why.contains("workplane"), "{why}");

    let mut plane = op("o1", "em", "m.json");
    plane["work_plane"] = json!({"origin": [0, 0, 1], "x_axis": [1, 0, 0], "z_axis": [0, -1, 1], "y_axis": [0, 1, 1]});
    assert!(only_op(&job("inch", vec![plane]), &[("m.json", contour())]).is_err());

    // A setup, its stock, a body or a program with an unknown key refuses the whole job.
    for (at, key) in [("/setups/0", "wrk_offset"), ("/setups/0/stock", "maximum")] {
        let mut j = job("inch", vec![]);
        j.pointer_mut(at).unwrap()[key] = json!(1);
        assert!(read(&bundle(&j, &[])).is_err(), "{at} {key}");
    }
    let mut j = job("inch", vec![]);
    j["setups"][0]["stock"] = json!({"kind": "cylinder", "center": [0, 0, 0], "radius": 1, "z_min": -1, "z_max": 0, "height": 1});
    assert!(read(&bundle(&j, &[])).is_err());
    let mut j = job("inch", vec![]);
    j["bodies"] = json!([{"name": "Part", "role": "part", "colour": "red"}]);
    assert!(read(&bundle(&j, &[])).is_err());
    let mut j = job("inch", vec![]);
    j["programs"] = json!([{"name": "1001", "operations": [], "post": "haas"}]);
    assert!(read(&bundle(&j, &[])).is_err());
    let mut j = job("inch", vec![]);
    j["setups"][0]["fixtures"] = json!([{"library": "kurt-dx6", "place": [0, 0, 0]}]);
    assert!(read(&bundle(&j, &[])).is_err());
}

/// O0 is not a program.
#[test]
fn a_program_numbered_0_refuses_the_job() {
    let mut j = job("inch", vec![]);
    j["programs"] = json!([{"name": "zero", "number": 0, "operations": []}]);
    assert!(read(&bundle(&j, &[])).unwrap_err().0.contains("1 to"));
}

/// The exporter's list of what it left out is named line by line, whatever else its block holds.
#[test]
fn what_the_export_left_out_is_named_and_an_odd_list_is_passed_over() {
    let files = [("moves/a.json", contour())];
    let named = |own: Value| {
        let mut j = job("inch", vec![op("a", "em", "moves/a.json")]);
        j["mmt"] = own;
        let r = read(&bundle(&j, &files)).unwrap();
        assert_eq!(r.operations.len(), 1);
        r.notes.iter().filter(|n| matches!(n, Note::NotExported { .. })).map(ToString::to_string).collect::<Vec<_>>()
    };
    let long = "x".repeat(1000);
    let listed = json!({"exporter": "any", "skipped_operations": [
        {"id": "7", "name": "Probe Z", "strategy": "probing", "why": "probing\nisn't carried over"},
        {"id": "8", "name": null, "why": long}, {"id": "9", "name": "Stop"}, {"why": "nameless"}, 5]});
    let lines = named(listed);
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(lines[0], "Probe Z was left out by the export: probing isn't carried over");
    assert!(lines[1].starts_with("8 was left out") && lines[1].len() < 340, "{}", lines[1]);
    assert_eq!(lines[2], "Stop was left out by the export");
    for odd in [Value::Null, json!(3), json!([1]), json!({"skipped_operations": "all"})] {
        assert!(named(odd).is_empty());
    }
}

/// A toolpath sent with its moves only came in locked without a word. Each says so, and the notes
/// count them in one line; one with the exporter's own reason keeps that, and is named.
#[test]
fn a_toolpath_with_no_settings_to_rebuild_it_from_says_so() {
    let files = [("moves/a.json", contour())];
    let said = |own: usize| {
        let mut ops: Vec<Value> = ["a", "b", "c"].iter().map(|id| op(id, "em", "moves/a.json")).collect();
        for o in &mut ops[..own] {
            o["settings"] = json!({"locked_reason": "a picked area"});
        }
        let r = read(&bundle(&job("inch", ops), &files)).unwrap();
        let whys: Vec<String> = r
            .operations
            .iter()
            .map(|o| match &o.operation.kind {
                OperationKind::ThreeAxis(Strategy::Locked(l)) => l.why.clone(),
                other => panic!("{other:?}"),
            })
            .collect();
        let lines: Vec<String> = r.notes.iter().map(ToString::to_string).filter(|n| n.contains("can't be edited")).collect();
        (whys, lines)
    };
    let none = solidcraft_cam_import::NO_SETTINGS;
    assert_eq!(said(0), (vec![none.to_string(); 3], vec![format!("3 toolpaths can't be edited: {none}")]));
    assert_eq!(said(2), (vec!["a picked area".into(), "a picked area".into(), none.into()], vec![format!("1 toolpath can't be edited: {none}")]));
    assert_eq!(said(3).1, Vec::<String>::new());
}

/// A slim neck above the flutes comes over section by section, so the check sees it as it is.
#[test]
fn a_tool_keeps_the_sections_of_its_neck() {
    let mut j = job("inch", vec![op("a", "em", "moves/a.json")]);
    j["tools"][0]["shoulder_length"] = json!(30.0);
    j["tools"][0]["shaft"] = json!([
        {"height": 6.0, "lower_diameter": 11.0, "upper_diameter": 11.0},
        {"height": 2.0, "lower_diameter": 11.0, "upper_diameter": 12.7}
    ]);
    let read = read(&bundle(&j, &[("moves/a.json", contour())])).unwrap();
    let shaft: Vec<_> = read.tools[0].shaft.iter().map(|s| (s.height, s.lower_diameter, s.upper_diameter)).collect();
    assert_eq!(shaft, [(6.0, 11.0, 11.0), (2.0, 11.0, 12.7)]);
}
