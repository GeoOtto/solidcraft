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
    // Take 2 mm off the whole top of the part: the stock added to it follows, and the saved heights
    // with it in the same step, the bottom down to 18. Nothing is left for Update Heights.
    run(&mut s, "solid.box", json!({"length": 62, "width": 42, "height": 5, "corner": [-1, -1, 18], "operation": "cut", "targets": ["Part"]}));
    let g = generated(&mut s, &op);
    assert_eq!(g["reused"], json!(false), "the part changed");
    assert!((g["stats"]["z_min"].as_f64().unwrap() - 18.0).abs() < 1e-9, "{g}");
    assert_eq!(saved_heights(&s, &op), (19.0, 18.0, 29.0, 22.0));
    assert_eq!(run(&mut s, "cam.operation.resolve_heights", json!({"operation": op}))["changed"], json!([]));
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
fn one_lost_height_keeps_its_number_and_the_others_go_on() {
    let (mut s, setup) = plate();
    // The clearance from a face of a vise that is not in the setup any more.
    let gone = json!({"from": {"kind": "fixture_face", "fixture": "vise-1", "body": "Jaw", "face": "f1"}, "offset": 5.0});
    let refs = json!({"top": from("stock_top", 0.0), "bottom": from("model_top", 0.0), "clearance": gone, "retract": from("top", 3.0)});
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes_with(refs)}));
    let g = generated(&mut s, &op);
    assert_eq!(height_findings(&g).iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["clearance"], "{g}");
    assert!((g["stats"]["z_min"].as_f64().unwrap() - 20.0).abs() < 1e-9, "the bottom is the part's top: {g}");
    let r = run(&mut s, "cam.operation.resolve_heights", json!({}));
    assert_eq!((&r["changed"], &r["unresolved"][0]["height"]), (&json!([op.clone()]), &json!("clearance")), "{r}");
    assert_eq!(saved_heights(&s, &op), (21.0, 20.0, 65.0, 24.0));

    // A thicker bar takes the top and the retract with it, and the clearance up as far.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "stock_around": {"side": 2.0, "top": 10.0, "bottom": 0.0}}));
    assert_eq!(height_findings(&generated(&mut s, &op)).len(), 1);
    assert_eq!(run(&mut s, "cam.operation.resolve_heights", json!({}))["changed"], json!([op.clone()]));
    assert_eq!(saved_heights(&s, &op), (30.0, 20.0, 74.0, 33.0));
    // So does a taller part, whose stock goes with it, in the same step.
    run(&mut s, "solid.box", json!({"length": 5, "width": 5, "height": 2, "corner": [0, 0, 20], "operation": "join", "targets": ["Part"]}));
    assert_eq!(saved_heights(&s, &op), (32.0, 22.0, 76.0, 35.0));
}

/// A bar thicker than a lost retract or clearance: it goes up with the top, so the
/// toolpath is still made and no rapid runs under the bar. A thinner one takes nothing down.
#[test]
fn a_lost_retract_or_clearance_goes_up_with_the_bar_and_never_down() {
    let gone = || json!({"from": {"kind": "fixture_face", "fixture": "vise-1", "body": "Jaw", "face": "f1"}, "offset": 1.0});
    for kind in [json!({"strategy": "face"}), json!({"strategy": "parallel3d", "faces": [], "angle": 0.0})] {
        for lost in ["retract", "clearance"] {
            let (mut s, setup) = plate();
            let mut p = passes(21.0, 20.0);
            p["height_refs"] =
                json!({"top": from("stock_top", 0.0), "bottom": from("model_top", 0.0), "clearance": from("top", 15.0), "retract": from("top", 5.0)});
            p["height_refs"][lost] = gone();
            let mut kind = kind.clone();
            (kind["kind"], kind["passes"]) = (json!("three_axis"), p);
            let op = add_op(&mut s, &setup, kind.clone());
            // How far over the part the bar is, and the clearance and the retract then.
            for (over, clearance, retract) in [(1.0, 36.0, 26.0), (30.0, 65.0, 55.0), (31.0, 66.0, 56.0)] {
                if over > 1.0 {
                    run(&mut s, "cam.setup.update", json!({"setup": setup, "stock_around": {"side": 2.0, "top": over, "bottom": 0.0}}));
                }
                let g = generated(&mut s, &op);
                let said = height_findings(&g);
                assert_eq!((said.len(), said[0].0.as_str()), (1, lost), "{g}");
                assert_eq!(said[0].1.contains("went up"), over > 1.0, "{said:?}");
                // A 3D toolpath's own moves go no higher than the retract.
                let highest = if kind["strategy"] == "face" { clearance } else { retract };
                assert!((g["stats"]["z_max"].as_f64().unwrap() - highest).abs() < 1e-9, "{lost} lost, {over} over: {g}");
                run(&mut s, "cam.operation.resolve_heights", json!({}));
                assert_eq!(saved_heights(&s, &op), (20.0 + over, 20.0, clearance, retract), "{lost}");
            }
            run(&mut s, "cam.setup.update", json!({"setup": setup, "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}));
            run(&mut s, "cam.operation.resolve_heights", json!({}));
            let (_, _, clearance, retract) = saved_heights(&s, &op);
            assert_eq!(if lost == "retract" { retract } else { clearance }, if lost == "retract" { 56.0 } else { 66.0 }, "never down");
            // Thin and thick again and again lifts it no further.
            for over in [31.0, 1.0, 31.0, 40.0] {
                run(&mut s, "cam.setup.update", json!({"setup": setup, "stock_around": {"side": 2.0, "top": over, "bottom": 0.0}}));
                run(&mut s, "cam.operation.resolve_heights", json!({}));
                let (_, _, clearance, retract) = saved_heights(&s, &op);
                let most = f64::max(over, 31.0);
                let want = if lost == "retract" { 25.0 + most } else { 35.0 + most };
                assert_eq!(if lost == "retract" { retract } else { clearance }, want, "{lost}, {over} over");
            }
        }
    }
}

/// Heights out of order beside one that is lost: both are said, also of the same height.
#[test]
fn a_lost_height_out_of_order_says_both() {
    let (mut s, setup) = plate();
    let gone = json!({"from": {"kind": "face", "face": "Part::gone"}, "offset": 0.0});
    let mut p = passes(21.0, 20.0);
    p["height_refs"] = json!({"top": from("model_bottom", 0.0), "bottom": gone, "clearance": from("top", 15.0), "retract": from("top", 5.0)});
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": p}));
    let said = height_findings(&generated(&mut s, &op));
    assert_eq!(said.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["bottom", "bottom"], "{said:?}");
    assert!(said[0].1.contains("not on the part") && said[1].1.contains("above the top"), "{said:?}");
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
    assert!(resolve(&st, su, &su.operations[0], NO_FIXTURES).is_none());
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
    let Heights { now: h, lost } = resolve(&st, su, &su.operations[0], NO_FIXTURES).unwrap();
    assert!(lost.is_empty(), "{lost:?}");
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(near(h.top, 0.0) && near(h.bottom, -40.0) && near(h.clearance, 12.0) && near(h.retract, -42.0), "{h:?}");
}

#[test]
fn a_3d_operation_cuts_to_its_resolved_bottom_and_follows_a_face_that_moves() {
    // Verify Vera, 2026-12-09: a 3D strategy cuts from the operation with its heights resolved,
    // so a bottom typed as a reference is the one cut, and it follows the face when it moves.
    // Parallel passes leave out what lies below the bottom: with the bottom 1 under the pocket
    // floor the pocket is cut; were the bottom left where it was, the sunk pocket would not be.
    // The plate of the other tests, its pocket a named feature so the floor keeps its name when
    // the pocket is made deeper.
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 20, "width": 20, "height": 5, "corner": [10, 10, 15], "operation": "cut", "targets": ["Part"], "name": "Pocket"}));
    run(&mut s, "cam.tools.add", json!({"tools": [crate::cmd::manufacture_toolpath::tests::end_mill("T1")]}));
    let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let floor = floor_face(&s);
    let refs = json!({"top": from("stock_top", 0.0), "bottom": from_face(&floor, -1.0), "clearance": from("top", 15.0), "retract": from("top", 5.0)});
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "passes": passes_with(refs), "angle": 0.0}));
    let g = generated(&mut s, &op);
    assert!(height_findings(&g).is_empty(), "{g}");
    let low = g["stats"]["z_min"].as_f64().unwrap();
    assert!((low - 15.0).abs() < 0.05, "down to the pocket floor at 15, above the bottom at 14 (not the typed 40): {g}");
    // Sink the pocket floor 3 mm, to 12: the bottom follows it to 11, so the new floor is cut.
    run(&mut s, "timeline.edit", json!({"feature": "Pocket", "set": {"height": "8", "corner": [10, 10, 12]}}));
    let sunk = crate::cmd::manufacture_toolpath::tests::face_named(&s, |f| {
        matches!(f, solidcraft_kernel::FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 12.0).abs() < 1e-9)
    });
    assert_eq!(sunk, floor, "the floor keeps its name");
    let g = generated(&mut s, &op);
    assert_eq!(g["reused"], json!(false), "the part changed");
    assert!(height_findings(&g).is_empty(), "{g}");
    let low = g["stats"]["z_min"].as_f64().unwrap();
    assert!((low - 12.0).abs() < 0.05, "down to the new floor at 12, above the bottom at 11: {g}");
    assert_eq!(saved_heights(&s, &op).1, 40.0, "generating never writes the design");
}

/// Vera and Iggy (2026-12-23): with raw stock standing over the part, the moves between two
/// pockets ran through it at rapid, at the form's own heights (.400 and .200 in over the part).
mod raw_stock {
    use cad_geom::det::DetMath;
    use solidcraft_cam_toolpath::finish_feed::RawTop;
    use solidcraft_doc::manufacture::model::compensation_spans;
    use solidcraft_doc::manufacture::model::{CompSide, Move, MoveKind};
    use solidcraft_kernel::FaceSurface;

    use super::*;
    use crate::cmd::manufacture_over_stock::{Standing, lift};
    use crate::cmd::manufacture_toolpath::format_geometry_ref;

    const IN: f64 = 25.4;

    fn tool(id: &str, number: u32, kind: &str, diameter: f64, tip: Option<f64>) -> Value {
        json!({"id": id, "number": number, "length_offset": number, "diameter_offset": number, "kind": kind, "description": id, "vendor": null,
            "product_id": null, "diameter": diameter * IN, "corner_radius": 0.0, "tip_angle": tip.map(f64::to_radians), "flute_length": 1.5 * IN,
            "shoulder_length": 1.6 * IN, "body_length": 2.0 * IN, "overall_length": 4.0 * IN, "shaft_diameter": diameter * IN, "flutes": 3,
            "thread_pitch": if kind == "thread_mill" { json!(IN / 20.0) } else { json!(null) }, "material": "carbide", "coolant": "flood", "holder": null, "presets": []})
    }

    fn faces(s: &Session, pick: impl Fn(&FaceSurface) -> bool) -> Vec<String> {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::face_names(b);
        (0..names.len())
            .filter(|i| solidcraft_kernel::face_surface(&b.body, *i).is_some_and(|f| pick(&f)))
            .map(|i| format_geometry_ref("Part", &names[i]))
            .collect()
    }

    fn edges(s: &Session, pick: impl Fn([f64; 3]) -> bool) -> Vec<String> {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let all = b.body.edge_faces_and_points();
        let picked = all.iter().enumerate().filter(|(_, (_, pts))| pts.len() >= 2 && pts.iter().all(|p| pick([p.x / IN, p.y / IN, p.z / IN])));
        picked.map(|(i, _)| format_geometry_ref("Part", &names[i])).collect()
    }

    /// An inch plate 6 x 4 x 1 with two pockets .5 deep, a bore and two .25 holes, stock standing
    /// `over` in over it.
    fn job(over: f64) -> (Session, String) {
        let mut s = Session::default();
        run(&mut s, "document.units", json!({"units": "in"}));
        run(&mut s, "solid.box", json!({"length": 6, "width": 4, "height": 1, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
        for x in [0.75, 3.75] {
            let corner = [x * IN, 1.25 * IN, 0.5 * IN];
            run(&mut s, "solid.box", json!({"length": 1.5, "width": 1.5, "height": 0.5, "corner": corner, "operation": "cut", "targets": ["Part"]}));
        }
        for (r, x, y) in [(0.5, 3.0, 3.3), (0.125, 0.4, 0.4), (0.125, 5.6, 0.4)] {
            let base = [x * IN, y * IN, IN];
            run(
                &mut s,
                "solid.cylinder",
                json!({"radius": r, "height": 1, "base": base, "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
            );
        }
        let tools = [
            tool("em", 1, "flat_end_mill", 0.5, None),
            tool("dr", 2, "drill", 0.25, Some(118.0)),
            tool("ch", 3, "chamfer_mill", 0.5, Some(90.0)),
            tool("fm", 4, "face_mill", 3.0, None),
            tool("tm", 5, "thread_mill", 0.18, None),
        ];
        run(&mut s, "cam.tools.add", json!({"tools": tools}));
        let stock = json!({"side": 0.0, "top": over * IN, "bottom": 0.0});
        let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": stock}));
        let setup = setup["setup"].as_str().unwrap().to_string();
        (s, setup)
    }

    /// The form's own heights: retract .200 and clearance .400 in over `top`.
    fn heights(top: f64, bottom: f64, stepdown: f64, stepover: f64) -> Value {
        json!({"top": top * IN, "bottom": bottom * IN, "stepdown": stepdown * IN, "stepover": stepover * IN, "radial_stock_to_leave": 0.0,
            "axial_stock_to_leave": 0.0, "clearance_height": (top + 0.4) * IN, "retract_height": (top + 0.2) * IN, "ramp_angle": null,
            "lead_radius": 0.0})
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-4
    }

    /// Each operation: its name, tool, kind, and how deep its first pass goes in on its own.
    fn operations(s: &Session) -> Vec<(&'static str, &'static str, Value, Option<f64>)> {
        let floors = faces(s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && near(point.z / IN, 0.5)));
        let bore = faces(s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if near(radius / IN, 0.5)));
        let holes = faces(s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if near(radius / IN, 0.125)));
        let low = edges(s, |p| near(p[2], 0.5));
        let ends = [0.0, 6.0].map(|x| edges(s, |p| near(p[2], 1.0) && near(p[0], x))).concat();
        let rims = edges(s, |p| near(p[2], 1.0) && p[1] > 1.2 && p[1] < 2.8 && p[0] > 0.1 && p[0] < 5.9);
        assert_eq!((floors.len(), bore.is_empty(), holes.len(), low.len(), ends.len(), rims.len()), (2, false, 2, 8, 2, 8));
        let cut = |v: Value| {
            let mut v = v;
            v["kind"] = json!("three_axis");
            v
        };
        vec![
            ("pocket", "em", cut(json!({"strategy": "pocket2d", "faces": floors, "passes": heights(1.0, 0.5, 0.25, 0.2)})), Some(0.25)),
            (
                "adaptive",
                "em",
                cut(json!({"strategy": "adaptive2d", "faces": floors, "passes": heights(1.0, 0.5, 0.5, 0.05), "optimal_load": 0.05 * IN})),
                Some(0.5),
            ),
            (
                "contour",
                "em",
                cut(json!({"strategy": "contour2d", "edges": low, "passes": heights(1.0, 0.5, 0.5, 0.2), "side": "inside"})),
                Some(0.5),
            ),
            ("slot", "em", cut(json!({"strategy": "slot", "edges": ends, "passes": heights(1.0, 0.75, 0.25, 0.2)})), Some(0.25)),
            ("trace", "em", cut(json!({"strategy": "trace", "curves": ends, "passes": heights(1.0, 0.95, 0.05, 0.2)})), Some(0.05)),
            ("bore", "em", cut(json!({"strategy": "bore", "holes": bore, "internal": true, "passes": heights(1.0, 0.0, 0.1, 0.2)})), None),
            ("chamfer", "ch", cut(json!({"strategy": "chamfer2d", "edges": rims, "width": 0.03 * IN, "tip_offset": 0.02 * IN})), None),
            (
                "drill",
                "dr",
                cut(json!({"strategy": "drill", "holes": holes, "cycle": {"cycle": "drill", "dwell_s": 0.0}, "feed_height": 0.3 * IN})),
                None,
            ),
            ("thread", "tm", cut(json!({"strategy": "thread_mill", "holes": holes, "internal": true, "pitch": IN / 20.0})), None),
            (
                "engrave",
                "em",
                cut(json!({"strategy": "engrave", "content": {"content": "text", "text": "I"}, "start": [2.8 * IN, 0.3 * IN], "top": IN,
                    "face": null, "height": 0.2 * IN, "depth": 0.01 * IN, "angle": 0.0, "clearance": 0.1 * IN, "sharp_corners": false})),
                None,
            ),
        ]
    }

    fn add(s: &mut Session, setup: &str, tool: &str, kind: &Value) -> String {
        let p = json!({"setup": setup, "tool": tool, "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0});
        run(s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string()
    }

    fn moves(s: &mut Session, op: &str) -> Vec<Move> {
        let t = run(s, "cam.toolpath", json!({"operation": op}));
        serde_json::from_value(t["toolpath"]["moves"].clone()).unwrap()
    }

    /// The rapids of `m` that go straight down inside what the operation has cut, each proved open
    /// for the whole tool (flat, `across` in): a stock of its own, `top` in high in small columns,
    /// is cut by every feed before it, and no column under the tool may stand over the rapid's
    /// end. The way down is over that end, so it is open too. The tool here is no wider above its
    /// flutes and has no holder.
    fn open_ways_down(m: &[Move], across: f64, top: f64) -> Vec<usize> {
        const CELL: f64 = 0.02;
        const WIDE: usize = 300;
        let mut tops = vec![top; WIDE * 200];
        // The columns whose middles are within `r` in of a place.
        let under = |p: [f64; 3], r: f64| {
            let (x, y, r) = (p[0] / IN / CELL, p[1] / IN / CELL, r / CELL);
            let span = move |c: f64, n: f64| (c - r).clamp(0.0, n) as usize..(c + r + 1.0).clamp(0.0, n) as usize;
            let inside = move |&(i, j): &(usize, usize)| (i as f64 + 0.5 - x).det_hypot(j as f64 + 0.5 - y) <= r;
            span(y, 200.0).flat_map(move |j| span(x, WIDE as f64).map(move |i| (i, j))).filter(inside).map(|(i, j)| j * WIDE + i)
        };
        let mut open = Vec::new();
        for (i, q) in m.iter().enumerate().skip(1) {
            let (from, z) = (m[i - 1].to, q.to[2] / IN);
            let along = (q.to[0] - from[0]).det_hypot(q.to[1] - from[1]) / IN;
            let turn = match &q.kind {
                MoveKind::Rapid => {
                    if along < 1e-6 && q.to[2] < from[2] && z < top {
                        // A column less all round: one half cut stands whole here.
                        let stands = under(q.to, across / 2.0 - CELL).map(|c| tops[c]).fold(f64::NEG_INFINITY, f64::max);
                        assert!(stands <= z - 0.019, "a rapid down to {z} at {:?}, where stock stands to {stands}", q.to);
                        open.push(i);
                    }
                    continue;
                }
                MoveKind::Linear => None,
                MoveKind::Arc { center, normal, ccw } => {
                    assert!(normal[2].abs() > 0.99, "an arc seen from above");
                    let at = |p: [f64; 3]| (p[1] - center[1]).det_atan2(p[0] - center[0]);
                    let left = if *ccw == (normal[2] > 0.0) { 1.0 } else { -1.0 };
                    let turn = (left * (at(q.to) - at(from))).rem_euclid(std::f64::consts::TAU);
                    let turn = if turn < 1e-9 { std::f64::consts::TAU } else { turn };
                    Some((*center, (from[0] - center[0]).det_hypot(from[1] - center[1]), at(from), left * turn))
                }
                _ => continue,
            };
            let length = turn.map_or(along, |(_, r, _, turn)| turn.abs() * r / IN);
            let n = (2.0 * length / CELL).ceil().max(1.0);
            for k in 0..=n as usize {
                let t = k as f64 / n;
                let mut p: [f64; 3] = std::array::from_fn(|c| from[c] + t * (q.to[c] - from[c]));
                if let Some((center, r, start, turn)) = turn {
                    let a = start + t * turn;
                    (p[0], p[1]) = (center[0] + r * a.det_cos(), center[1] + r * a.det_sin());
                }
                for c in under(p, across / 2.0) {
                    tops[c] = tops[c].min(p[2] / IN);
                }
            }
        }
        open
    }

    /// The lowest a rapid runs, in inches, but for the ways down proved open in stock standing to
    /// `top` in, and (over, depth) of the red first-pass line.
    fn made(s: &mut Session, setup: &str, tool: &str, kind: &Value, top: f64) -> (Vec<Move>, f64, Option<(f64, f64)>, bool) {
        let op = add(s, setup, tool, kind);
        let g = generated(s, &op);
        let found = g["findings"].as_array().unwrap();
        let deep = found
            .iter()
            .find(|f| f["kind"] == json!("deep_first_cut"))
            .map(|f| (f["over"].as_f64().unwrap() / IN, f["depth"].as_f64().unwrap() / IN));
        let said = found.iter().any(|f| f["text"].as_str().is_some_and(|t| t.starts_with("Retract raised to")));
        let m = moves(s, &op);
        // A drill's canned cycle comes back up at rapid by itself: only moves down and across.
        let mut at = m[0].to;
        let mut low = f64::INFINITY;
        for q in &m {
            if let MoveKind::TextEngrave { strokes, .. } = &q.kind {
                low = strokes.iter().filter(|q| matches!(q.kind, MoveKind::Rapid)).map(|q| q.to[2] / IN).fold(low, f64::min);
            }
        }
        let open = if tool == "em" { open_ways_down(&m, 0.5, top) } else { Vec::new() };
        for (i, q) in m.iter().enumerate() {
            if matches!(q.kind, MoveKind::Rapid) && q.to[2] <= at[2] && !open.contains(&i) {
                low = low.min(q.to[2] / IN);
            }
            at = q.to;
        }
        (m, low, deep, said)
    }

    #[test]
    fn no_2d_operation_rapids_through_stock_standing_over_the_part() {
        let (mut s, setup) = job(0.5);
        for (name, tool, kind, first) in operations(&s) {
            let (moves, low, deep, said) = made(&mut s, &setup, tool, &kind, 1.5);
            assert!(low >= 1.5 + 0.09, "{name}: a rapid runs at {low}, the stock stands to 1.5");
            let lifted = first.is_some() || ["thread", "engrave"].contains(&name);
            assert_eq!(said, lifted, "{name}: heights lifted, said");
            // Up, across, down: the control runs a slanted rapid as a dogleg.
            if said {
                assert_eq!(slant(&moves), None, "{name}");
            }
            // In and out over all of the raw stock, for what crosses there after it.
            assert!(moves[0].to[2] / IN >= 1.9 - 1e-6 || !lifted, "{name}: {:?}", moves[0]);
            // The whole .500 over it comes off with its first pass: said, with the depth.
            match (first, deep) {
                (Some(own), Some((over, depth))) => {
                    assert!(near(over, 0.5) && near(depth, 0.5 + own), "{name}: {over} over, {depth} deep");
                }
                (None, None) => {}
                other => panic!("{name}: {other:?}"),
            }
            let done = s.doc.manufacture.setups[0].operations[0].id.clone();
            run(&mut s, "cam.operation.delete", json!({"operation": done}));
        }
    }

    /// A Face comes down onto its depth on an arc past the stock (or over its edge, with less
    /// extension typed), and both ends of its rows are off the stock.
    #[test]
    fn a_face_under_raw_stock_comes_down_clear_of_it_and_says_how_deep_it_cuts() {
        let (mut s, setup) = job(0.5);
        for ends in [Value::Null, json!({"extension": 0.0, "arc_radius": 0.3 * IN})] {
            let own = ends.is_null();
            let kind = json!({"kind": "three_axis", "strategy": "face", "passes": heights(1.0, 0.95, 0.05, 2.2), "ends": ends});
            let (moves, _, deep, _) = made(&mut s, &setup, "fm", &kind, 1.5);
            let (over, depth) = deep.expect("the raw stock over its top is said");
            assert!(near(over, 0.5) && near(depth, 0.55), "{over} over, {depth} deep");
            assert!(moves.iter().any(|m| matches!(m.kind, MoveKind::Arc { .. })), "it comes down on an arc");
            // Where the 3 in cutter is over any of the 6 x 4 stock.
            let on = |p: [f64; 3]| {
                let out = |v: f64, most: f64| (v / IN - most).max(-v / IN).max(0.0);
                out(p[0], 6.0).det_hypot(out(p[1], 4.0)) < 1.5
            };
            let real: Vec<&Move> = moves.iter().filter(|m| !m.kind.is_marker()).collect();
            let down = real.windows(2).filter(|w| matches!(w[1].kind, MoveKind::Rapid) && w[1].to[2] <= w[0].to[2]).map(|w| w[1].to);
            let low = down.filter(|p| on(*p)).map(|p| p[2] / IN).fold(f64::INFINITY, f64::min);
            assert!(low >= 1.5 + 0.09, "a rapid over the stock ends at {low}");
            assert_eq!(low.is_infinite(), own, "with its own ends it comes down off the stock");
            let done = s.doc.manufacture.setups[0].operations[0].id.clone();
            run(&mut s, "cam.operation.delete", json!({"operation": done}));
        }
    }

    /// The first rapid that goes across and up or down at once.
    fn slant(moves: &[Move]) -> Option<[Move; 2]> {
        let real: Vec<&Move> = moves.iter().filter(|m| !m.kind.is_marker()).collect();
        let slants = |a: [f64; 3], b: [f64; 3]| (a[0] - b[0]).det_hypot(a[1] - b[1]) > 1e-3 && (a[2] - b[2]).abs() > 1e-3;
        let found = real.windows(2).find(|w| matches!(w[1].kind, MoveKind::Rapid) && slants(w[0].to, w[1].to))?;
        Some([found[0].clone(), found[1].clone()])
    }

    /// Lifts `moves` over stock standing to 40, their own top at 25. Whether it said so.
    fn lift_over_40(moves: &mut Vec<Move>) -> bool {
        let over = Standing { tops: &RawTop(40.0), skin: 0.0, edge: 0.0, raw_top: 40.0, radius: 6.0, blind: false };
        lift(moves, &over, 25.0, 300.0).is_some()
    }

    #[test]
    fn a_lift_goes_up_across_and_down_and_stays_out_of_cutter_compensation() {
        let m = |kind: MoveKind, to: [f64; 3]| Move { kind, to, axis: [0.0, 0.0, 1.0], feed: 500.0, role: Default::default() };
        let on = |side| MoveKind::Compensation { side };
        use MoveKind::{Linear, Rapid};
        // The part's top at 25, stock to 40; the way over to the second cut is a slant.
        let mut moves = vec![
            m(Rapid, [0.0, 0.0, 60.0]),
            m(Rapid, [0.0, 0.0, 30.0]),
            m(Linear, [0.0, 0.0, 20.0]),
            m(on(Some(CompSide::Left)), [0.0, 0.0, 20.0]),
            m(Linear, [5.0, 0.0, 20.0]),
            m(Linear, [5.0, 20.0, 20.0]),
            m(on(None), [5.0, 20.0, 20.0]),
            m(Linear, [0.0, 20.0, 20.0]),
            m(Rapid, [50.0, 0.0, 30.0]),
            m(on(Some(CompSide::Left)), [50.0, 0.0, 30.0]),
            m(Linear, [55.0, 0.0, 20.0]),
            m(on(None), [55.0, 0.0, 20.0]),
            m(Linear, [50.0, 0.0, 20.0]),
            m(Rapid, [50.0, 0.0, 60.0]),
        ];
        let was = moves.clone();
        assert!(lift_over_40(&mut moves));
        let spans = compensation_spans(&moves).unwrap();
        assert_eq!(spans.len(), 2);
        // The first span as it was, move for move.
        let first = |all: &[Move]| all[compensation_spans(all).unwrap()[0].lead_in - 1..].iter().take(5).cloned().collect::<Vec<_>>();
        assert_eq!(first(&was), first(&moves));
        // Up, across, down to a tenth over the stock, then fed to where the lead-in starts.
        let between: Vec<_> = moves[spans[0].lead_out + 1..spans[1].lead_in - 1].iter().map(|m| (m.kind == Rapid, m.to)).collect();
        let (z, start) = (40.0 + 5.08, 40.0 + 2.54);
        assert_eq!(between, [(true, [0.0, 20.0, z]), (true, [50.0, 0.0, z]), (true, [50.0, 0.0, start]), (false, [50.0, 0.0, 30.0])]);
        assert_eq!(slant(&moves), None);
    }

    #[test]
    fn a_feed_height_typed_close_over_the_stock_is_left_alone() {
        let m = |kind: MoveKind, to: [f64; 3]| Move { kind, to, axis: [0.0, 0.0, 1.0], feed: 500.0, role: Default::default() };
        use MoveKind::{Linear, Rapid};
        // Stock to 40, across at `over`, down at a rapid to .050 in over it, fed from there.
        let made = |over: f64| {
            vec![
                m(Rapid, [0.0, 0.0, 60.0]),
                m(Rapid, [0.0, 0.0, over]),
                m(Rapid, [0.0, 0.0, 41.27]),
                m(Linear, [0.0, 0.0, 20.0]),
                m(Rapid, [0.0, 0.0, over]),
                m(Rapid, [50.0, 0.0, over]),
                m(Rapid, [50.0, 0.0, 41.27]),
                m(Linear, [50.0, 0.0, 20.0]),
                m(Rapid, [50.0, 0.0, 60.0]),
            ]
        };
        let mut high = made(45.08);
        assert!(!lift_over_40(&mut high));
        assert_eq!(high, made(45.08));
        // Across too low: that is lifted, and the ways down still stop where they did.
        let mut low = made(41.5);
        assert!(lift_over_40(&mut low));
        assert_eq!(low, made(45.08));
    }

    /// The end of the plate milled from the side, .5 of stock standing over it that way.
    #[test]
    fn a_tilted_operation_is_lifted_along_its_own_tool() {
        let (mut s, setup) = job(0.0);
        let stock = json!({"side": 0.5 * IN, "top": 0.0, "bottom": 0.0});
        run(&mut s, "cam.setup.update", json!({"setup": setup, "stock_around": stock}));
        let ends = [0.0, 4.0].map(|y| edges(&s, |p| near(p[0], 6.0) && near(p[1], y))).concat();
        assert_eq!(ends.len(), 2);
        let kind = json!({"kind": "positional", "origin": [6.0 * IN, 0.0, 0.0], "x_axis": [0.0, 1.0, 0.0], "z_axis": [1.0, 0.0, 0.0],
            "strategy": {"strategy": "trace", "curves": ends, "passes": heights(0.0, -0.05, 0.05, 0.2)}});
        let (m, low, _, said) = made(&mut s, &setup, "em", &kind, 0.5);
        assert!(said && low >= 0.5 + 0.09, "a rapid runs at {low}, the stock stands to .5");
        assert_eq!(slant(&m), None);
    }

    /// Stock of two bodies, the second standing .5 in over one of the holes: a Drill, a Thread mill
    /// and a 2D Chamfer are made, come in over it and never rapid through it (Verify Vera, found by
    /// Wren on #683: they made nothing in such stock).
    #[test]
    fn in_stock_of_two_bodies_holes_chamfers_and_faces_come_in_over_the_higher_one() {
        let (mut s, _) = job(0.0);
        let body = |s: &mut Session, name: &str, [l, w, h]: [f64; 3], [x, y, z]: [f64; 3]| {
            let corner = [x * IN, y * IN, z * IN];
            run(s, "solid.box", json!({"length": l, "width": w, "height": h, "corner": corner, "operation": "new", "body_name": name}));
        };
        body(&mut s, "Blank", [6.0, 4.0, 1.0], [0.0, 0.0, 0.0]);
        body(&mut s, "Pad", [0.9, 0.9, 0.5], [5.1, 0.0, 1.0]);
        let stock = json!({"kind": "body", "body": "Blank", "also": ["Pad"]});
        let setup = run(&mut s, "cam.setup.create", json!({"op_number": 20, "part_bodies": ["Part"], "stock": stock}));
        let setup = setup["setup"].as_str().unwrap().to_string();
        let kinds: Vec<_> = operations(&s).into_iter().filter(|(name, ..)| ["drill", "thread", "chamfer"].contains(name)).collect();
        assert_eq!(kinds.len(), 3);
        for (name, tool, kind, _) in kinds {
            let op = add(&mut s, &setup, tool, &kind);
            let g = generated(&mut s, &op);
            assert!(!g["findings"].as_array().unwrap().iter().any(|f| f["kind"] == json!("not_made")), "{name}: {g}");
            let m = moves(&mut s, &op);
            assert!(m.iter().any(|q| q.kind != MoveKind::Rapid), "{name} cuts");
            assert!(m[0].kind == MoveKind::Rapid && m[0].to[2] > 1.5 * IN, "{name}: comes in at {:?}", m[0].to);
            // Where each rapid runs, each hundredth of it: beside the pad, or over it.
            let over = |p: [f64; 3]| p[0] > 5.1 * IN && p[0] < 6.0 * IN && p[1] > 0.0 && p[1] < 0.9 * IN;
            let clear = |from: [f64; 3], to: [f64; 3]| {
                let places = (0..=100).map(|k| [0, 1, 2].map(|a| from[a] + f64::from(k) / 100.0 * (to[a] - from[a])));
                places.into_iter().all(|p| !over(p) || p[2] > 1.5 * IN - 1e-6)
            };
            let (mut at, mut holes) = (m[0].to, 0);
            for q in &m[1..] {
                match &q.kind {
                    // Down to its R plane at rapid; done, the tool is back where it came from.
                    MoveKind::Cycle { retract, .. } => {
                        assert!(clear(at, [q.to[0], q.to[1], *retract]), "{name}: down to {:.3} in over the pad", retract / IN);
                        holes += usize::from(over(q.to));
                        continue;
                    }
                    // Straight up is the way it came down.
                    MoveKind::Rapid if q.to[2] < at[2] || (0..2).any(|a| (q.to[a] - at[a]).abs() > 1e-9) => {
                        assert!(clear(at, q.to), "{name}: a rapid from {at:?} to {:?} through the pad", q.to);
                    }
                    _ => {}
                }
                at = q.to;
            }
            assert_eq!(holes, usize::from(name == "drill"), "the hole under the pad is drilled");
        }
        // A Face with no area picked takes its area from the same box: all of the plate and the
        // raised pad, from the pad's top down, and says so.
        // Its heights typed, then taken from the stock's top, which is the highest body's.
        let typed = heights(1.5, 1.0, 0.25, 2.0);
        let mut taken = heights(1.0, 1.0, 0.25, 2.0);
        let refs = json!({"top": from("stock_top", 0.0), "bottom": from("model_top", 0.0), "clearance": from("top", 0.4 * IN), "retract": from("top", 0.2 * IN)});
        taken["height_refs"] = refs;
        for passes in [typed, taken] {
            let op = add(&mut s, &setup, "fm", &json!({"kind": "three_axis", "strategy": "face", "passes": passes}));
            let g = generated(&mut s, &op);
            assert!(height_findings(&g).is_empty(), "{g}");
            let said = |text: &str| g["findings"].as_array().unwrap().iter().any(|f| f["text"].as_str().is_some_and(|t| t.contains(text)));
            assert!(said("box around the stock body \"Blank, Pad\""), "{g}");
            let m = moves(&mut s, &op);
            // The clearance is .400 in over the top, and that is the highest body's.
            assert!(m[0].kind == MoveKind::Rapid && near(m[0].to[2] / IN, 1.9), "comes in at {:?}", m[0].to);
            for z in [1.25, 1.0] {
                let cuts: Vec<_> =
                    m.windows(2).filter(|w| w[1].kind == MoveKind::Linear && near(w[0].to[2] / IN, z) && near(w[1].to[2] / IN, z)).collect();
                // Every quarter inch of the 6 x 4 plate lies under the 3 in cutter in one of the cuts.
                for (i, j) in (0..=24).flat_map(|i| (0..=16).map(move |j| (i, j))) {
                    let p = [f64::from(i) * 0.25 * IN, f64::from(j) * 0.25 * IN];
                    let under = cuts.iter().any(|w| {
                        let (a, b) = (w[0].to, w[1].to);
                        let d = [b[0] - a[0], b[1] - a[1]];
                        let t = (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-12)).clamp(0.0, 1.0);
                        (a[0] + t * d[0] - p[0]).det_hypot(a[1] + t * d[1] - p[1]) <= 1.5 * IN + 1e-6
                    });
                    assert!(under, "{:.2}, {:.2} in is not faced at {z}", p[0] / IN, p[1] / IN);
                }
            }
        }
    }

    /// Finn and Lou (2026-12-23): two threads well under the stock's top, and a two-start thread
    /// on a boss, whose tool goes round the boss at rapid between its starts.
    #[test]
    fn a_thread_mill_goes_between_holes_and_round_a_boss_over_the_stock() {
        let (mut s, setup) = job(1.2);
        let (_, tool, kind, _) = operations(&s).into_iter().find(|o| o.0 == "thread").unwrap();
        let (m, low, _, said) = made(&mut s, &setup, tool, &kind, 2.2);
        assert!(said && low >= 2.2 + 0.09 && slant(&m).is_none(), "it runs at {low}, the stock stands to 2.2");

        let boss =
            json!({"radius": 0.4, "height": 0.8, "base": [3.0 * IN, 2.0 * IN, IN], "axis": [0, 0, 1], "operation": "join", "targets": ["Part"]});
        let (mut s, setup) = job(0.0);
        run(&mut s, "solid.cylinder", boss);
        run(&mut s, "cam.setup.update", json!({"setup": setup, "stock_around": {"side": 0.0, "top": 0.5 * IN, "bottom": 0.0}}));
        let round = faces(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if near(radius / IN, 0.4)));
        assert_eq!(round.len(), 1);
        let kind = json!({"kind": "three_axis", "strategy": "thread_mill", "holes": round, "internal": false, "pitch": IN / 20.0, "starts": 2});
        let (m, low, _, said) = made(&mut s, &setup, "tm", &kind, 2.3);
        assert!(said && low >= 2.3 + 0.09 && slant(&m).is_none(), "it runs at {low}, the stock stands to 2.3");
    }

    #[test]
    fn a_pocket_is_lifted_again_when_the_face_before_it_is_deleted() {
        let (mut s, setup) = job(0.5);
        let face = json!({"kind": "three_axis", "strategy": "face", "passes": heights(1.5, 1.0, 0.25, 2.0)});
        let first = add(&mut s, &setup, "fm", &face);
        generated(&mut s, &first);
        let (_, tool, kind, _) = operations(&s).swap_remove(0);
        let pocket = add(&mut s, &setup, tool, &kind);
        generated(&mut s, &pocket);
        let across = |m: &[Move]| {
            m.windows(2)
                .filter(|w| w[1].to[0] != w[0].to[0] && matches!(w[1].kind, MoveKind::Rapid))
                .map(|w| w[1].to[2] / IN)
                .fold(f64::INFINITY, f64::min)
        };
        assert!(near(across(&moves(&mut s, &pocket)), 1.2));
        run(&mut s, "cam.operation.delete", json!({"operation": first}));
        generated(&mut s, &pocket);
        assert!(near(across(&moves(&mut s, &pocket)), 1.7));
    }

    #[test]
    fn a_pocket_lifted_after_a_slot_that_failed_names_it() {
        let (mut s, setup) = job(0.5);
        // Its edge is not on the part: nothing comes off.
        add(
            &mut s,
            &setup,
            "fm",
            &json!({"kind": "three_axis", "strategy": "slot", "edges": ["Part::none"], "passes": heights(1.5, 1.0, 0.25, 2.0)}),
        );
        let (_, tool, kind, _) = operations(&s).swap_remove(0);
        let pocket = add(&mut s, &setup, tool, &kind);
        let found = generated(&mut s, &pocket)["findings"].clone();
        let named = found.as_array().unwrap().iter().any(|f| f["text"].as_str().is_some_and(|t| t.contains("as if Slot 1 cut nothing")));
        assert!(named, "{found}");
    }

    /// The lowest a rapid of `m` goes across, in inches. A canned cycle's place is the hole's top;
    /// the control leaves the tool at its R plane.
    fn lowest_across(m: &[Move]) -> f64 {
        let end = |q: &Move| if let MoveKind::Cycle { retract, .. } = q.kind { retract } else { q.to[2] };
        let across =
            m.windows(2).filter(|w| matches!(w[1].kind, MoveKind::Rapid) && (w[1].to[0] - w[0].to[0]).det_hypot(w[1].to[1] - w[0].to[1]) > 1e-6);
        across.map(|w| w[1].to[2].min(end(&w[0])) / IN).fold(f64::INFINITY, f64::min)
    }

    /// Every operation is gone through, and every miss said at once.
    #[test]
    fn stock_faced_off_first_changes_no_height() {
        let face = json!({"kind": "three_axis", "strategy": "face", "passes": heights(1.5, 1.0, 0.25, 2.2)});
        let mut missed: Vec<String> = Vec::new();
        let mut check = |ok: bool, what: String| {
            if !ok {
                missed.push(what);
            }
        };
        for (name, tool, kind, first_pass) in operations(&job(0.0).0) {
            let ((mut a, on_flush), (mut b, on_raw)) = (job(0.0), job(0.5));
            // The one made last cut the stock it is about: gone before the next.
            let drop_last = |b: &mut Session| {
                let done = b.doc.manufacture.setups[0].operations[1].id.clone();
                run(b, "cam.operation.delete", json!({"operation": done}));
            };
            let mut kind = kind;
            let first = add(&mut b, &on_raw, "fm", &face);
            generated(&mut b, &first);
            // Moves across stay over .050 in over the faced stock. A straight way down may rapid
            // nearer, to where it feeds from: a contour's stops .039 over the part it stands by.
            let clear = |m: &[Move], low: f64| (lowest_across(m) > 1.05 && low > 1.01, format!("across at {}, down to {low}", lowest_across(m)));
            let (faced, low, deep, said) = made(&mut b, &on_raw, tool, &kind, 1.0);
            check(deep.is_none(), format!("{name}: a deep first pass, {deep:?}"));
            let (ok, runs) = clear(&faced, low);
            check(ok, format!("{name}: {runs}"));
            // What makes no passes of its own (a bore, a chamfer, the holes, a text) ends here.
            if first_pass.is_none() {
                continue;
            }
            let (plain, _, none, _) = made(&mut a, &on_flush, tool, &kind, 1.0);
            check(none.is_none() && !said, format!("{name}: {none:?} on flush stock, heights lifted {said}"));
            // The way in and out is over the raw stock's top; every move between is the same.
            check(near(faced[0].to[2] / IN, 1.9) && near(faced[faced.len() - 1].to[2] / IN, 1.9), format!("{name}: in and out"));
            let between = |m: &[Move]| m[1..m.len() - 1].to_vec();
            check(between(&plain) == between(&faced), format!("{name}: not the same moves as on stock with nothing over it"));
            drop_last(&mut b);
            // Rows that stop right at the plate's edge leave nothing standing there either.
            let mut edge = face.clone();
            edge["passes"]["stepover"] = json!(2.0 * IN);
            run(&mut b, "cam.operation.update", json!({"operation": first, "kind": edge}));
            let deep = made(&mut b, &on_raw, tool, &kind, 1.0).2;
            check(deep.is_none(), format!("{name}: rows to the edge leave {deep:?}"));
            drop_last(&mut b);
            // A height typed under the faced stock's top is lifted too.
            kind["passes"]["retract_height"] = json!(IN);
            let (moves, low, _, said) = made(&mut b, &on_raw, tool, &kind, 1.0);
            let (ok, runs) = clear(&moves, low);
            check(said && ok, format!("{name}: typed at the part's top, {runs}, heights lifted {said}"));
        }
        assert!(missed.is_empty(), "{missed:#?}");
    }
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
    // A design saved with a stock body since gone; a body renamed is followed.
    for setup in &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups {
        if let solidcraft_doc::manufacture::model::Stock::Body { body, .. } = &mut setup.stock {
            *body = "Gone".to_string();
        }
    }
    let g = generated(&mut s, &op);
    let findings: Vec<solidcraft_doc::manufacture::model::Finding> = serde_json::from_value(g["findings"].clone()).unwrap();
    assert!(!findings.iter().any(|f| matches!(f.kind, FindingKind::NotMade { .. })), "{g}");
    let red = findings.iter().find(
        |f| matches!(&f.kind, FindingKind::HeightUnresolved { height, why } if height == "stock top" && why.contains("may already be in material")),
    );
    assert!(red.is_some_and(|f| f.kind.holds_post()), "{g}");
}

/// A retract nobody typed comes down with the clearance; a typed one is a person's, and out of
/// order the heights stay as saved, with why.
#[test]
fn a_filled_in_retract_is_never_over_a_clearance_that_came_down() {
    for follows in [true, false] {
        let (mut s, setup) = plate();
        let retract = json!({"from": {"kind": "absolute"}, "offset": 26.0, "follows": follows});
        let refs = json!({"top": from("stock_top", 0.0), "bottom": from("model_top", 0.0), "clearance": from("stock_top", 4.0), "retract": retract});
        let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes_with(refs)}));
        let g = generated(&mut s, &op);
        assert_eq!(height_findings(&g).is_empty(), follows, "{g}");
        run(&mut s, "cam.operation.resolve_heights", json!({}));
        let now = saved_heights(&s, &op);
        assert_eq!(now, if follows { (21.0, 20.0, 25.0, 25.0) } else { (50.0, 40.0, 65.0, 55.0) });
    }
}
