//! Hand edits of toolpaths through the commands: kept on the operation, run after every
//! generate, new motion checked against the stock, and refused when malformed.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{Move, MoveKind};

use crate::Session;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn refused(s: &mut Session, id: &str, params: Value) -> String {
    match s.execute(id, &params) {
        Ok(v) => panic!("{id} {params} should be refused, gave {v}"),
        Err(e) => e.to_string(),
    }
}

/// A 60 x 40 x 20 plate with a 40 x 20 pocket 5 deep at (10..50, 10..30), stock 1 mm above it, a
/// 10 mm end mill and a pocket operation on the floor in 2.5 mm steps (two levels).
fn pocket() -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 40, "width": 20, "height": 5, "corner": [10, 10, 15], "operation": "cut", "targets": ["Part"]}));
    run(
        &mut s,
        "cam.tools.add",
        json!({"tools": [{
            "id": "T1", "number": 1, "length_offset": 1, "diameter_offset": 1,
            "kind": "flat_end_mill", "description": "10 mm 3 flute", "vendor": null, "product_id": null,
            "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
            "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0,
            "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null,
            "presets": []
        }]}),
    );
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::face_names(b);
    let i = (0..names.len())
        .find(|i| {
            solidcraft_kernel::face_surface(&b.body, *i).is_some_and(
                |f| matches!(f, solidcraft_kernel::FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 15.0).abs() < 1e-9),
            )
        })
        .unwrap();
    let floor = super::super::manufacture_toolpath::format_geometry_ref("Part", &names[i]);
    let passes = json!({"top": 20.0, "bottom": 15.0, "stepdown": 2.5, "stepover": 4.0, "radial_stock_to_leave": 0.0,
           "axial_stock_to_leave": 0.0, "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T1", "kind": {"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes},
               "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    (s, op)
}

fn generate(s: &mut Session, op: &str) -> Value {
    run(s, "cam.operation.generate", json!({"operation": op}))["generated"][0].clone()
}

fn moves_of(s: &mut Session, op: &str) -> Vec<Move> {
    let t = run(s, "cam.toolpath", json!({"operation": op}));
    serde_json::from_value(t["toolpath"]["moves"].clone()).unwrap()
}

fn passes_of(s: &mut Session, op: &str) -> Vec<Value> {
    run(s, "cam.toolpath.passes", json!({"operation": op}))["passes"].as_array().unwrap().clone()
}

fn add(s: &mut Session, op: &str, edit: Value) -> String {
    run(s, "cam.toolpath.edit.add", json!({"operation": op, "edit": edit}))["edit"].as_str().unwrap().to_string()
}

fn kinds(g: &Value) -> Vec<String> {
    g["findings"].as_array().unwrap().iter().map(|f| f["kind"].as_str().unwrap().to_string()).collect()
}

#[test]
fn deleting_a_pass_reuses_the_strategy_and_turning_it_off_brings_the_pass_back() {
    let (mut s, op) = pocket();
    let first = generate(&mut s, &op);
    assert_eq!(first["edits"], json!(0));
    let length = first["stats"]["cutting_length"].as_f64().unwrap();
    let passes = passes_of(&mut s, &op);
    assert!(passes.len() >= 2, "{passes:?}");
    let deepest = passes.iter().min_by(|a, b| a["z"].as_f64().unwrap().total_cmp(&b["z"].as_f64().unwrap())).unwrap().clone();
    let id = add(&mut s, &op, json!({"edit": "delete_passes", "passes": [deepest]}));
    // Only the edits changed: the toolpath is out of date until generated again.
    assert!(refused(&mut s, "cam.toolpath", json!({"operation": op})).contains("generate it first"));
    let g = generate(&mut s, &op);
    assert_eq!(g["edits"], json!(1));
    let edited = g["stats"]["cutting_length"].as_f64().unwrap();
    assert!(edited < length - 1.0, "{edited} vs {length}");
    assert!(kinds(&g).contains(&"edit_left_uncut".to_string()), "{g}");
    assert_eq!(passes_of(&mut s, &op).len(), passes.len() - 1);
    // Off: the strategy's toolpath again, figure for figure.
    run(&mut s, "cam.toolpath.edit.update", json!({"operation": op, "edit": id, "on": false}));
    let off = generate(&mut s, &op);
    assert_eq!(off["edits"], json!(0));
    assert_eq!(off["stats"], first["stats"]);
    assert_eq!(off["findings"], json!([]));
    // Undo turns it back on, and deleting it leaves the operation unedited.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(generate(&mut s, &op)["edits"], json!(1));
    run(&mut s, "cam.toolpath.edit.delete", json!({"operation": op, "edit": id}));
    assert_eq!(generate(&mut s, &op)["stats"], first["stats"]);
}

#[test]
fn a_trim_to_a_drawn_square_keeps_the_cuts_inside_it() {
    let (mut s, op) = pocket();
    generate(&mut s, &op);
    let sq = |a: [f64; 2], b: [f64; 2]| json!({"seg": "line", "a": a, "b": b});
    let square = json!([[sq([15.0, 15.0], [20.0, 15.0]), sq([20.0, 15.0], [20.0, 20.0]), sq([20.0, 20.0], [15.0, 20.0]), sq([15.0, 20.0], [15.0, 15.0])]]);
    add(&mut s, &op, json!({"edit": "trim", "boundary": {"boundary": "drawn", "loops": square}, "keep": "inside"}));
    let g = generate(&mut s, &op);
    assert!(kinds(&g).contains(&"edit_left_uncut".to_string()), "{g}");
    let mut cuts = 0;
    for m in moves_of(&mut s, &op) {
        if matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < 20.0 - 1e-6 {
            assert!((15.0 - 1e-6..=20.0 + 1e-6).contains(&m.to[0]) && (15.0 - 1e-6..=20.0 + 1e-6).contains(&m.to[1]), "{m:?}");
            cuts += 1;
        }
    }
    assert!(cuts > 0);
}

#[test]
fn an_edit_that_no_longer_fits_is_named_and_the_toolpath_is_still_made() {
    let (mut s, op) = pocket();
    let first = generate(&mut s, &op);
    let id = add(
        &mut s,
        &op,
        json!({"edit": "split", "pass": {"index": 99, "start": [-500.0, 0.0, 0.0], "end": [-500.0, 1.0, 0.0], "z": 0.0, "length": 1.0}, "at": [-500.0, 0.5, 0.0]}),
    );
    let g = generate(&mut s, &op);
    assert_eq!(g["stats"], first["stats"]);
    let f = &g["findings"][0];
    assert_eq!(f["kind"], "edit_skipped");
    assert_eq!(f["edit"], json!(id));
    assert_eq!(f["why"], "pass_not_found");
}

#[test]
fn a_link_through_the_stock_is_skipped_as_a_gouge_and_one_above_it_is_kept() {
    let (mut s, op) = pocket();
    generate(&mut s, &op);
    // Keep two strips at the pocket's ends: the middle (x 23..37) is left uncut, 15..21 high.
    let line = |a: [f64; 2], b: [f64; 2]| json!({"seg": "line", "a": a, "b": b});
    let strip = |x0: f64, x1: f64| json!([line([x0, 0.0], [x1, 0.0]), line([x1, 0.0], [x1, 40.0]), line([x1, 40.0], [x0, 40.0]), line([x0, 40.0], [x0, 0.0])]);
    add(&mut s, &op, json!({"edit": "trim", "boundary": {"boundary": "drawn", "loops": [strip(0.0, 18.0), strip(42.0, 60.0)]}, "keep": "inside"}));
    let g = generate(&mut s, &op);
    assert!(!kinds(&g).contains(&"edit_skipped".to_string()), "{g}");
    // A pass on one side followed by one on the other, at the same level.
    let passes = passes_of(&mut s, &op);
    let x = |v: &Value| v[0].as_f64().unwrap();
    let across = (0..passes.len() - 1)
        .find(|&i| (x(&passes[i]["end"]) < 30.0) != (x(&passes[i + 1]["start"]) < 30.0) && passes[i]["z"] == passes[i + 1]["z"])
        .expect("a pass followed by one across the uncut middle");
    let after = passes[across].clone();
    // 19 mm runs through the material left in the middle.
    let low = add(&mut s, &op, json!({"edit": "link", "after": after, "link": {"link": "height", "z": 19.0}}));
    let g = generate(&mut s, &op);
    let skipped: Vec<&Value> = g["findings"].as_array().unwrap().iter().filter(|f| f["kind"] == "edit_skipped").collect();
    assert_eq!(skipped.len(), 1, "{g}");
    assert_eq!(skipped[0]["edit"], json!(low));
    assert_eq!(skipped[0]["why"], "would_gouge");
    assert!(!moves_of(&mut s, &op).iter().any(|m| (m.to[2] - 19.0).abs() < 1e-9));
    // Above the stock the same link is kept.
    run(&mut s, "cam.toolpath.edit.update", json!({"operation": op, "edit": low, "kind": {"edit": "link", "after": after, "link": {"link": "height", "z": 30.0}}}));
    let g = generate(&mut s, &op);
    assert!(!kinds(&g).contains(&"edit_skipped".to_string()), "{g}");
    assert!(moves_of(&mut s, &op).iter().any(|m| (m.to[2] - 30.0).abs() < 1e-9));
}

#[test]
fn malformed_edits_and_unknown_names_are_refused() {
    let (mut s, op) = pocket();
    assert!(refused(&mut s, "cam.toolpath.passes", json!({"operation": op})).contains("generate it first"));
    assert!(refused(&mut s, "cam.toolpath.edit.add", json!({"operation": "nope", "edit": {"edit": "split"}})).contains("no operation"));
    assert!(refused(&mut s, "cam.toolpath.edit.add", json!({"operation": op, "edit": {"edit": "melt"}})).contains("not an edit"));
    let open = json!([[{"seg": "line", "a": [0.0, 0.0], "b": [5.0, 0.0]}, {"seg": "line", "a": [5.0, 0.0], "b": [5.0, 5.0]}]]);
    refused(&mut s, "cam.toolpath.edit.add", json!({"operation": op, "edit": {"edit": "trim", "boundary": {"boundary": "drawn", "loops": open}, "keep": "inside"}}));
    assert!(refused(&mut s, "cam.toolpath.edit.delete", json!({"operation": op, "edit": "edit-0"})).contains("no edit"));
    let p = json!({"index": 0, "start": [0.0, 0.0, 0.0], "end": [1.0, 0.0, 0.0], "z": 0.0, "length": 1.0});
    let a = add(&mut s, &op, json!({"edit": "reverse", "pass": p}));
    let b = add(&mut s, &op, json!({"edit": "split", "pass": p, "at": [0.5, 0.0, 0.0]}));
    assert!(refused(&mut s, "cam.toolpath.edit.update", json!({"operation": op, "edit": a, "on": true})).contains("nothing to change"));
    assert!(refused(&mut s, "cam.toolpath.edit.move", json!({"operation": op, "edit": a, "before": a})).contains("itself"));
    run(&mut s, "cam.toolpath.edit.move", json!({"operation": op, "edit": b, "before": a}));
    let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
    let order: Vec<String> = s.doc.manufacture.setups[si].operations[oi].edits.iter().map(|e| e.id.clone()).collect();
    assert_eq!(order, vec![b, a]);
}

#[test]
fn reversing_and_ramping_in_wait_for_the_part_check() {
    let (mut s, op) = pocket();
    let ramped = json!({"top": 20.0, "bottom": 15.0, "stepdown": 2.5, "stepover": 4.0, "radial_stock_to_leave": 0.0,
           "axial_stock_to_leave": 0.0, "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": 0.05, "lead_radius": 0.0});
    let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
    let mut kind = serde_json::to_value(&s.doc.manufacture.setups[si].operations[oi].kind).unwrap();
    kind["passes"] = ramped;
    run(&mut s, "cam.operation.update", json!({"operation": op, "kind": kind}));
    let first = generate(&mut s, &op);
    let pass = passes_of(&mut s, &op)[0].clone();
    let reverse = add(&mut s, &op, json!({"edit": "reverse", "pass": pass}));
    let line = |a: [f64; 2], b: [f64; 2]| json!({"seg": "line", "a": a, "b": b});
    let half = json!([[line([0.0, 0.0], [30.0, 0.0]), line([30.0, 0.0], [30.0, 40.0]), line([30.0, 40.0], [0.0, 40.0]), line([0.0, 40.0], [0.0, 0.0])]]);
    let trim = add(&mut s, &op, json!({"edit": "trim", "boundary": {"boundary": "drawn", "loops": half}, "keep": "outside"}));
    let g = generate(&mut s, &op);
    let skipped: Vec<(Value, Value)> =
        g["findings"].as_array().unwrap().iter().filter(|f| f["kind"] == "edit_skipped").map(|f| (f["edit"].clone(), f["why"].clone())).collect();
    assert!(skipped.contains(&(json!(reverse), json!("not_editable_here"))), "{g}");
    // The trim needs a new ramp where its kept pieces lost theirs, so it waits too.
    assert!(skipped.contains(&(json!(trim), json!("not_editable_here"))), "{g}");
    assert_eq!(g["stats"], first["stats"]);
}

