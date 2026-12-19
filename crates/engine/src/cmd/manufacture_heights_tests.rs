//! Heights given as references: worked out again from the design before each generate, written
//! back only where they moved, and kept (with a finding) when they can't be worked out.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::FindingKind;

use super::*;
use crate::cmd::manufacture_toolpath::tests::{add_op, floor_face, passes, plate, run};

fn from(kind: &str, offset: f64) -> Value {
    json!({"from": {"kind": kind}, "offset": offset})
}

fn from_face(face: &str, offset: f64) -> Value {
    json!({"from": {"kind": "face", "face": face}, "offset": offset})
}

/// Passes typed far from the part (top 50, bottom 40), with `refs` as their references.
fn passes_with(refs: Value) -> Value {
    let mut p = passes(50.0, 40.0);
    p["height_refs"] = refs;
    p
}

fn saved_heights(s: &Session, op: &str) -> (f64, f64, f64, f64) {
    let (si, oi) = s.doc.manufacture.find_operation(op).unwrap();
    let p = passes_of(&s.doc.manufacture.setups[si].operations[oi].kind).unwrap();
    (p.top, p.bottom, p.clearance_height, p.retract_height)
}

fn generated(s: &mut Session, op: &str) -> Value {
    run(s, "cam.operation.generate", json!({"operation": op}))["generated"][0].clone()
}

fn height_findings(g: &Value) -> Vec<(String, String)> {
    let findings: Vec<solidcraft_doc::manufacture::model::Finding> = serde_json::from_value(g["findings"].clone()).unwrap();
    findings
        .into_iter()
        .filter_map(|f| match f.kind {
            FindingKind::HeightUnresolved { height, why } => Some((height, why)),
            _ => None,
        })
        .collect()
}

#[test]
fn heights_from_the_stock_and_model_follow_the_model_and_are_saved_only_when_they_move() {
    let (mut s, setup) = plate();
    // Face from the stock's top (21) down to the part's top (20).
    let refs = json!({"top": from("stock_top", 0.0), "bottom": from("model_top", 0.0), "clearance": from("top", 10.0), "retract": from("top", 3.0)});
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes_with(refs)}));
    let g = generated(&mut s, &op);
    assert!(height_findings(&g).is_empty(), "{g}");
    assert!((g["stats"]["z_min"].as_f64().unwrap() - 20.0).abs() < 1e-9, "{g}");
    assert!((g["stats"]["z_max"].as_f64().unwrap() - 31.0).abs() < 1e-9, "clearance 10 above the top: {g}");
    // Generating never writes the design; Update Heights writes what moved, once.
    assert_eq!(saved_heights(&s, &op), (50.0, 40.0, 65.0, 55.0));
    let r = run(&mut s, "cam.operation.resolve_heights", json!({}));
    assert_eq!(r, json!({"changed": [op.clone()], "unresolved": []}));
    assert_eq!(saved_heights(&s, &op), (21.0, 20.0, 31.0, 24.0));
    let before = s.doc_revision();
    assert_eq!(run(&mut s, "cam.operation.resolve_heights", json!({"setup": setup})), json!({"changed": [], "unresolved": []}));
    assert_eq!(s.doc_revision(), before, "nothing moved, so nothing is changed");
    // Take 2 mm off the whole top of the part: the bottom follows it down to 18.
    run(&mut s, "solid.box", json!({"length": 62, "width": 42, "height": 5, "corner": [-1, -1, 18], "operation": "cut", "targets": ["Part"]}));
    let g = generated(&mut s, &op);
    assert_eq!(g["reused"], json!(false), "the part changed");
    assert!((g["stats"]["z_min"].as_f64().unwrap() - 18.0).abs() < 1e-9, "{g}");
    assert_eq!(run(&mut s, "cam.operation.resolve_heights", json!({"operation": op}))["changed"], json!([op.clone()]));
    assert_eq!(saved_heights(&s, &op).1, 18.0);
    // Undo puts the saved heights back.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(saved_heights(&s, &op).1, 20.0);
}

#[test]
fn a_height_from_a_picked_face_reads_its_level_and_keeps_the_last_heights_once_it_is_gone() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let refs = json!({"top": from("model_top", 0.0), "bottom": from_face(&floor, 1.0), "clearance": from("top", 15.0), "retract": from("top", 5.0)});
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes_with(refs)}));
    let g = generated(&mut s, &op);
    assert!((g["stats"]["z_min"].as_f64().unwrap() - 16.0).abs() < 1e-9, "1 above the floor at 15: {g}");
    run(&mut s, "cam.operation.resolve_heights", json!({}));
    assert_eq!(saved_heights(&s, &op), (20.0, 16.0, 35.0, 25.0));
    // Fill the pocket: the floor is gone. The toolpath is made from the last heights, with a
    // finding, and Update Heights leaves them as they are.
    run(&mut s, "solid.box", json!({"length": 20, "width": 20, "height": 5, "corner": [10, 10, 15], "operation": "join", "targets": ["Part"]}));
    let g = generated(&mut s, &op);
    assert!((g["stats"]["z_min"].as_f64().unwrap() - 16.0).abs() < 1e-9, "{g}");
    let found = height_findings(&g);
    assert_eq!(found.len(), 1, "{g}");
    assert_eq!(found[0].0, "bottom");
    assert!(found[0].1.contains("not on the part"), "{found:?}");
    let r = run(&mut s, "cam.operation.resolve_heights", json!({}));
    assert_eq!(r["changed"], json!([]));
    assert_eq!(r["unresolved"][0]["operation"], json!(op));
    assert_eq!(r["unresolved"][0]["height"], json!("bottom"));
    assert_eq!(saved_heights(&s, &op), (20.0, 16.0, 35.0, 25.0), "never zero");
}

#[test]
fn resolved_heights_out_of_order_keep_the_last_heights() {
    let (mut s, setup) = plate();
    // The bottom 5 above the part's top, over a top at the part's top.
    let refs = json!({"top": from("model_top", 0.0), "bottom": from("model_top", 5.0), "clearance": from("top", 15.0), "retract": from("top", 5.0)});
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes_with(refs)}));
    let g = generated(&mut s, &op);
    assert_eq!(height_findings(&g), vec![("bottom".to_string(), "it would be above the top".to_string())]);
    assert!((g["stats"]["z_min"].as_f64().unwrap() - 40.0).abs() < 1e-9, "the typed bottom: {g}");
    // Clearance under the retract height.
    let refs = json!({"top": from("model_top", 0.0), "bottom": from("model_top", -1.0), "clearance": from("top", 2.0), "retract": from("top", 5.0)});
    let op2 = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes_with(refs)}));
    assert_eq!(height_findings(&generated(&mut s, &op2))[0].0, "clearance");
}

/// Every 3D finishing strategy carries passes with a top and a bottom, so its heights follow the
/// model as the roughing's do (3D thread, 2026-12-09).
#[test]
fn parallel_and_steep_and_shallow_heights_follow_their_references() {
    let (mut s, setup) = plate();
    let refs = json!({"top": from("stock_top", 0.0), "bottom": from("model_top", 0.0), "clearance": from("top", 10.0), "retract": from("top", 3.0)});
    let parallel = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "passes": passes_with(refs.clone()), "angle": 0.0}),
    );
    let steep =
        add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "steep_shallow3d", "faces": [], "passes": passes_with(refs), "slope": 0.5}));
    let mut changed = run(&mut s, "cam.operation.resolve_heights", json!({}))["changed"].as_array().unwrap().clone();
    changed.sort_by_key(|v| v.to_string());
    let mut want = vec![json!(parallel.clone()), json!(steep.clone())];
    want.sort_by_key(|v| v.to_string());
    assert_eq!(changed, want);
    assert_eq!(saved_heights(&s, &parallel), (21.0, 20.0, 31.0, 24.0));
    assert_eq!(saved_heights(&s, &steep), (21.0, 20.0, 31.0, 24.0));
}

#[test]
fn an_operation_without_references_is_left_as_typed() {
    let (mut s, setup) = plate();
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    let g = generated(&mut s, &op);
    assert!(height_findings(&g).is_empty());
    let st = s.world_state().unwrap();
    let su = s.doc.manufacture.setup(&setup).unwrap();
    assert!(resolve(&st, su, &su.operations[0]).is_none());
    let before = s.doc_revision();
    assert_eq!(run(&mut s, "cam.operation.resolve_heights", json!({})), json!({"changed": [], "unresolved": []}));
    assert_eq!(s.doc_revision(), before);
    assert_eq!(saved_heights(&s, &op), (21.0, 20.0, 36.0, 26.0));
}

#[test]
fn a_tilted_operation_measures_its_heights_along_its_own_tool_axis() {
    let (mut s, setup) = plate();
    // Coming at the front face (y = 0) from -Y: the part runs from 0 down to -40 along the
    // plane's Z, the stock 2 further each way.
    let refs = json!({"top": from("model_top", 0.0), "bottom": from("model_bottom", 0.0), "clearance": from("stock_top", 10.0), "retract": from("stock_bottom", 0.0)});
    let mut kind = json!({"kind": "positional", "origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, -1.0, 0.0]});
    kind["strategy"] = json!({"strategy": "face", "passes": passes_with(refs)});
    add_op(&mut s, &setup, kind);
    let st = s.world_state().unwrap();
    let su = s.doc.manufacture.setup(&setup).unwrap();
    let h = resolve(&st, su, &su.operations[0]).unwrap().unwrap();
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(near(h.top, 0.0) && near(h.bottom, -40.0) && near(h.clearance, 12.0) && near(h.retract, -42.0), "{h:?}");
}

#[test]
fn a_setup_started_from_the_in_process_stock_faces_from_the_box_around_it_and_says_so() {
    // OP20 starts from what OP10 left (the trial job's OP60 from OP50): the face and its
    // heights from the stock top are made from the box around that stock, with a note, never
    // refused (George's go-through rule).
    let (mut s, one) = plate();
    let two =
        run(&mut s, "cam.setup.create", json!({"op_number": 20, "part_bodies": ["Part"], "stock": {"kind": "from_setup", "setup": one}}))["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let refs = json!({"top": from("stock_top", 0.0), "bottom": from("model_top", 0.0), "clearance": from("top", 10.0), "retract": from("top", 3.0)});
    let op = add_op(&mut s, &two, json!({"kind": "three_axis", "strategy": "face", "passes": passes_with(refs)}));
    let g = generated(&mut s, &op);
    assert!(height_findings(&g).is_empty(), "{g}");
    let findings: Vec<solidcraft_doc::manufacture::model::Finding> = serde_json::from_value(g["findings"].clone()).unwrap();
    assert!(!findings.iter().any(|f| matches!(f.kind, FindingKind::NotMade { .. })), "{g}");
    assert!(findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("box around the in-process stock"))), "{g}");
    // Stock top 21 (OP10's box, 1 over the part) down to the part's top, 10 clear above it.
    assert!((g["stats"]["z_min"].as_f64().unwrap() - 20.0).abs() < 1e-9, "{g}");
    assert!((g["stats"]["z_max"].as_f64().unwrap() - 31.0).abs() < 1e-9, "{g}");
    let r = run(&mut s, "cam.operation.resolve_heights", json!({"operation": op}));
    assert_eq!(r["unresolved"], json!([]), "{r}");
}

#[test]
fn a_flipped_second_side_never_takes_the_stock_bottom_below_the_part() {
    // OP20 is OP10 turned over. OP10's stock box reaches 1 below the part there (its top skin),
    // which OP10 may have faced off: a cut to the stock bottom would run into the parallels. The
    // bottom is raised to the part's, and the toolpath says so (Verify Vera on #534).
    let (mut s, one) = plate();
    let two = run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 20, "part_bodies": ["Part"], "wcs": {"origin": [0.0, 0.0, 21.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, -1.0]},
               "stock": {"kind": "from_setup", "setup": one}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let refs =
        json!({"top": from("stock_top", 0.0), "bottom": from("stock_bottom", 0.0), "clearance": from("top", 10.0), "retract": from("top", 3.0)});
    let op = add_op(&mut s, &two, json!({"kind": "three_axis", "strategy": "face", "passes": passes_with(refs)}));
    let g = generated(&mut s, &op);
    assert!(height_findings(&g).is_empty(), "{g}");
    // The part sits at 1..21 in OP20's frame; the box around OP10's stock at 0..21.
    assert!((g["stats"]["z_min"].as_f64().unwrap() - 1.0).abs() < 1e-9, "never below the part's bottom: {g}");
    let findings: Vec<solidcraft_doc::manufacture::model::Finding> = serde_json::from_value(g["findings"].clone()).unwrap();
    assert!(
        findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("stock bottom is taken as the part's bottom"))),
        "{g}"
    );
}

#[test]
fn stock_that_cant_be_measured_is_faced_from_the_part_box_and_held_red() {
    // The stock body is gone: the part's box stands in for the area to face, and since its top
    // is the part's, the first pass may start in material. That is red, held at Post, never a
    // plain note (Verify Vera on #534); still never refused.
    let (mut s, _) = plate();
    run(&mut s, "solid.box", json!({"length": 64, "width": 44, "height": 22, "corner": [-2, -2, 0], "operation": "new", "body_name": "Blank"}));
    let two = run(&mut s, "cam.setup.create", json!({"op_number": 20, "part_bodies": ["Part"], "stock": {"kind": "body", "body": "Blank"}}))["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let op = add_op(&mut s, &two, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    run(&mut s, "body.rename", json!({"body": "Blank", "name": "Gone"}));
    let g = generated(&mut s, &op);
    let findings: Vec<solidcraft_doc::manufacture::model::Finding> = serde_json::from_value(g["findings"].clone()).unwrap();
    assert!(!findings.iter().any(|f| matches!(f.kind, FindingKind::NotMade { .. })), "{g}");
    let red = findings.iter().find(
        |f| matches!(&f.kind, FindingKind::HeightUnresolved { height, why } if height == "stock top" && why.contains("may already be in material")),
    );
    assert!(red.is_some_and(|f| f.kind.holds_post()), "{g}");
}
