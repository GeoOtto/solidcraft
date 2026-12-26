//! Hand edits of toolpaths through the commands: kept on the operation, run after every
//! generate, new motion checked against the stock, and refused when malformed.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{Move, MoveKind};

use crate::Session;

/// A toolpath's stats without the time it took to generate, which differs on every run.
fn stats(v: &Value) -> Value {
    let mut s = v["stats"].clone();
    if let Some(o) = s.as_object_mut() {
        o.remove("generate_time_s");
    }
    s
}

pub(crate) fn run(s: &mut Session, id: &str, params: Value) -> Value {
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
pub(crate) fn pocket() -> (Session, String) {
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

/// Change the pocket's retract height and ramp angle.
pub(crate) fn set_passes(s: &mut Session, op: &str, retract: f64, ramp_angle: Option<f64>) {
    let (si, oi) = s.doc.manufacture.find_operation(op).unwrap();
    let mut kind = serde_json::to_value(&s.doc.manufacture.setups[si].operations[oi].kind).unwrap();
    kind["passes"]["retract_height"] = json!(retract);
    kind["passes"]["ramp_angle"] = json!(ramp_angle);
    run(s, "cam.operation.update", json!({"operation": op, "kind": kind}));
}

pub(crate) fn generate(s: &mut Session, op: &str) -> Value {
    run(s, "cam.operation.generate", json!({"operation": op}))["generated"][0].clone()
}

pub(crate) fn moves_of(s: &mut Session, op: &str) -> Vec<Move> {
    let t = run(s, "cam.toolpath", json!({"operation": op}));
    serde_json::from_value(t["toolpath"]["moves"].clone()).unwrap()
}

pub(crate) fn passes_of(s: &mut Session, op: &str) -> Vec<Value> {
    run(s, "cam.toolpath.passes", json!({"operation": op}))["passes"].as_array().unwrap().clone()
}

fn add(s: &mut Session, op: &str, edit: Value) -> String {
    run(s, "cam.toolpath.edit.add", json!({"operation": op, "edit": edit}))["edit"].as_str().unwrap().to_string()
}

fn kinds(g: &Value) -> Vec<String> {
    g["findings"].as_array().unwrap().iter().map(|f| f["kind"].as_str().unwrap().to_string()).collect()
}

#[test]
fn a_trim_reuses_the_strategy_and_turning_it_off_brings_the_cuts_back() {
    let (mut s, op) = pocket();
    let first = generate(&mut s, &op);
    assert_eq!(first["edits"], json!(0));
    let length = first["stats"]["cutting_length"].as_f64().unwrap();
    // Trim away the pocket's right half (tool centres past x = 30).
    let line = |a: [f64; 2], b: [f64; 2]| json!({"seg": "line", "a": a, "b": b});
    let right =
        json!([[line([30.0, 0.0], [60.0, 0.0]), line([60.0, 0.0], [60.0, 40.0]), line([60.0, 40.0], [30.0, 40.0]), line([30.0, 40.0], [30.0, 0.0])]]);
    let id = add(&mut s, &op, json!({"edit": "trim", "boundary": {"boundary": "drawn", "loops": right}, "keep": "outside"}));
    // Only the edits changed: the toolpath is out of date until generated again.
    assert!(refused(&mut s, "cam.toolpath", json!({"operation": op})).contains("generate it first"));
    let g = generate(&mut s, &op);
    assert_eq!(g["edits"], json!(1));
    let edited = g["stats"]["cutting_length"].as_f64().unwrap();
    assert!(edited < length - 1.0, "{edited} vs {length}");
    assert!(kinds(&g).contains(&"edit_left_uncut".to_string()), "{g}");
    assert!(!kinds(&g).contains(&"edit_skipped".to_string()), "{g}");
    // Off: the strategy's toolpath again, figure for figure.
    run(&mut s, "cam.toolpath.edit.update", json!({"operation": op, "edit": id, "on": false}));
    let off = generate(&mut s, &op);
    assert_eq!(off["edits"], json!(0));
    assert_eq!(stats(&off), stats(&first));
    assert_eq!(off["findings"], first["findings"]);
    // Undo turns it back on, and deleting it leaves the operation unedited.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(generate(&mut s, &op)["edits"], json!(1));
    run(&mut s, "cam.toolpath.edit.delete", json!({"operation": op, "edit": id}));
    assert_eq!(stats(&generate(&mut s, &op)), stats(&first));
}

#[test]
fn a_trim_to_a_drawn_square_keeps_the_cuts_inside_it() {
    let (mut s, op) = pocket();
    generate(&mut s, &op);
    let sq = |a: [f64; 2], b: [f64; 2]| json!({"seg": "line", "a": a, "b": b});
    let square =
        json!([[sq([15.0, 15.0], [20.0, 15.0]), sq([20.0, 15.0], [20.0, 20.0]), sq([20.0, 20.0], [15.0, 20.0]), sq([15.0, 20.0], [15.0, 15.0])]]);
    add(&mut s, &op, json!({"edit": "trim", "boundary": {"boundary": "drawn", "loops": square}, "keep": "inside"}));
    let g = generate(&mut s, &op);
    assert!(kinds(&g).contains(&"edit_left_uncut".to_string()), "{g}");
    let mut cuts = 0;
    let moves = moves_of(&mut s, &op);
    for m in &moves {
        if matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < 20.0 - 1e-6 {
            assert!((15.0 - 1e-6..=20.0 + 1e-6).contains(&m.to[0]) && (15.0 - 1e-6..=20.0 + 1e-6).contains(&m.to[1]), "{m:?}");
            cuts += 1;
        }
    }
    assert!(cuts > 0);
    // The links down into the square's levels go where the conservative stock copy keeps only its
    // skin of the earlier cut: at the plunge feed, never at rapid, and never skipped.
    assert!(!kinds(&g).contains(&"edit_skipped".to_string()), "{g}");
    let down_at_feed = moves.windows(2).filter(|w| w[1].kind == MoveKind::Linear && w[1].to[2] < w[0].to[2] - 1e-6 && w[1].feed == 300.0).count();
    assert!(down_at_feed > 0, "{moves:?}");
    for w in moves.windows(2).filter(|w| w[1].kind == MoveKind::Rapid) {
        assert!(w[1].to[2] >= 20.0 - 1e-6 || w[1].to[2] >= w[0].to[2], "a rapid down into the cut: {:?}", w[1]);
    }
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
    assert_eq!(stats(&g), stats(&first));
    let f = g["findings"].as_array().unwrap().iter().find(|f| f["kind"] == "edit_skipped").expect("the edit is named");
    assert_eq!(f["edit"], json!(id));
    assert_eq!(f["why"], "pass_not_found");
}

#[test]
fn an_edit_whose_new_rapid_enters_the_stock_is_skipped_as_a_gouge() {
    let (mut s, op) = pocket();
    // A retract 1 mm under the stock's top (21): a piece the trim leaves on its own is reached by
    // a link at 20 through the stock not yet cut there, deeper than the conservative copy's skin.
    set_passes(&mut s, &op, 20.0, None);
    let first = generate(&mut s, &op);
    let line = |a: [f64; 2], b: [f64; 2]| json!({"seg": "line", "a": a, "b": b});
    let strip = |x0: f64, x1: f64| {
        json!([line([x0, 0.0], [x1, 0.0]), line([x1, 0.0], [x1, 40.0]), line([x1, 40.0], [x0, 40.0]), line([x0, 40.0], [x0, 0.0])])
    };
    let trim = add(
        &mut s,
        &op,
        json!({"edit": "trim", "boundary": {"boundary": "drawn", "loops": [strip(0.0, 18.0), strip(42.0, 60.0)]}, "keep": "inside"}),
    );
    let g = generate(&mut s, &op);
    let skipped: Vec<&Value> = g["findings"].as_array().unwrap().iter().filter(|f| f["kind"] == "edit_skipped").collect();
    assert_eq!(skipped.len(), 1, "{g}");
    assert_eq!(skipped[0]["edit"], json!(trim));
    assert_eq!(skipped[0]["why"], "would_gouge");
    assert_eq!(stats(&g), stats(&first), "skipped: the strategy's toolpath");
    // With the retract above the stock the same trim stands.
    set_passes(&mut s, &op, 25.0, None);
    let g = generate(&mut s, &op);
    assert!(!kinds(&g).contains(&"edit_skipped".to_string()), "{g}");
    assert!(kinds(&g).contains(&"edit_left_uncut".to_string()), "{g}");
}

#[test]
fn a_link_through_a_thin_skin_of_stock_goes_at_feed_not_rapid() {
    let (mut s, op) = pocket();
    // A retract 0.1 mm under the stock's top (21): the trim's links at 20.9 cross 0.1 of real
    // material, less than the conservative copy's skin (√3·0.25/2 ≈ 0.22): a light cut, so they
    // run at feed rather than being refused.
    set_passes(&mut s, &op, 20.9, None);
    let line = |a: [f64; 2], b: [f64; 2]| json!({"seg": "line", "a": a, "b": b});
    let strip = |x0: f64, x1: f64| {
        json!([line([x0, 0.0], [x1, 0.0]), line([x1, 0.0], [x1, 40.0]), line([x1, 40.0], [x0, 40.0]), line([x0, 40.0], [x0, 0.0])])
    };
    let at_feed = |moves: &[Move]| moves.iter().filter(|m| m.kind == MoveKind::Linear && (m.to[2] - 20.9).abs() < 1e-6).count();
    generate(&mut s, &op);
    let before = at_feed(&moves_of(&mut s, &op));
    add(&mut s, &op, json!({"edit": "trim", "boundary": {"boundary": "drawn", "loops": [strip(0.0, 18.0), strip(42.0, 60.0)]}, "keep": "inside"}));
    let g = generate(&mut s, &op);
    assert!(!kinds(&g).contains(&"edit_skipped".to_string()), "{g}");
    let moves = moves_of(&mut s, &op);
    assert!(at_feed(&moves) > before, "{moves:?}");
    assert!(moves.iter().any(|m| m.kind == MoveKind::Linear && (m.to[2] - 20.9).abs() < 1e-6 && (m.feed == 1000.0 || m.feed == 300.0)));
}

#[test]
fn malformed_edits_and_unknown_names_are_refused() {
    let (mut s, op) = pocket();
    assert!(refused(&mut s, "cam.toolpath.passes", json!({"operation": op})).contains("generate it first"));
    assert!(refused(&mut s, "cam.toolpath.edit.add", json!({"operation": "nope", "edit": {"edit": "split"}})).contains("no operation"));
    assert!(refused(&mut s, "cam.toolpath.edit.add", json!({"operation": op, "edit": {"edit": "melt"}})).contains("not an edit"));
    let open = json!([[{"seg": "line", "a": [0.0, 0.0], "b": [5.0, 0.0]}, {"seg": "line", "a": [5.0, 0.0], "b": [5.0, 5.0]}]]);
    refused(
        &mut s,
        "cam.toolpath.edit.add",
        json!({"operation": op, "edit": {"edit": "trim", "boundary": {"boundary": "drawn", "loops": open}, "keep": "inside"}}),
    );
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
    set_passes(&mut s, &op, 25.0, Some(0.05));
    let first = generate(&mut s, &op);
    let pass = passes_of(&mut s, &op)[0].clone();
    let reverse = add(&mut s, &op, json!({"edit": "reverse", "pass": pass}));
    let line = |a: [f64; 2], b: [f64; 2]| json!({"seg": "line", "a": a, "b": b});
    let half =
        json!([[line([0.0, 0.0], [30.0, 0.0]), line([30.0, 0.0], [30.0, 40.0]), line([30.0, 40.0], [0.0, 40.0]), line([0.0, 40.0], [0.0, 0.0])]]);
    let trim = add(&mut s, &op, json!({"edit": "trim", "boundary": {"boundary": "drawn", "loops": half}, "keep": "outside"}));
    let g = generate(&mut s, &op);
    let skipped: Vec<(Value, Value)> =
        g["findings"].as_array().unwrap().iter().filter(|f| f["kind"] == "edit_skipped").map(|f| (f["edit"].clone(), f["why"].clone())).collect();
    assert!(skipped.contains(&(json!(reverse), json!("not_editable_here"))), "{g}");
    // The trim needs a new ramp where its kept pieces lost theirs, so it waits too.
    assert!(skipped.contains(&(json!(trim), json!("not_editable_here"))), "{g}");
    assert_eq!(stats(&g), stats(&first));
}
