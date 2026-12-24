//! Toolpath commands: geometry read from the design's exact faces, the session's toolpaths kept
//! until what they depend on changes, figures worked out by hand.

use cad_geom::det::DetMath;
use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{Coolant, Finding, FindingKind, Move, MoveKind, Toolpath};
use solidcraft_kernel::FaceSurface;

use std::sync::atomic::AtomicBool;

use super::*;
use crate::Session;

pub(crate) fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn refused(s: &mut Session, id: &str, params: Value) -> String {
    match s.execute(id, &params) {
        Ok(v) => panic!("{id} {params} should be refused, gave {v}"),
        Err(e) => e.to_string(),
    }
}

/// A 10 mm flat end mill, in the CAM model's JSON.
pub(crate) fn end_mill(id: &str) -> Value {
    json!({
        "id": id, "number": 1, "length_offset": 1, "diameter_offset": 1,
        "kind": "flat_end_mill", "description": "10 mm 3 flute", "vendor": null, "product_id": null,
        "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0,
        "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null,
        "presets": []
    })
}

pub(crate) fn passes(top: f64, bottom: f64) -> Value {
    json!({"top": top, "bottom": bottom, "stepdown": 2.5, "stepover": 4.0, "radial_stock_to_leave": 0.0,
           "axial_stock_to_leave": 0.0, "clearance_height": top + 15.0, "retract_height": top + 5.0, "ramp_angle": null, "lead_radius": 0.0})
}

/// A 60 x 40 x 20 plate from the origin up, with a 20 x 20 pocket 5 deep at (10..30, 10..30) and
/// a 6 mm hole 10 deep at (45, 20). One setup with stock 1 mm above it, and one end mill.
pub(crate) fn plate() -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 20, "width": 20, "height": 5, "corner": [10, 10, 15], "operation": "cut", "targets": ["Part"]}));
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 3, "height": 10, "base": [45, 20, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    (s, setup)
}

/// The name of the face of Part that `pick` chooses by its exact surface.
pub(crate) fn face_named(s: &Session, pick: impl Fn(&FaceSurface) -> bool) -> String {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::face_names(b);
    let i = (0..names.len()).find(|i| solidcraft_kernel::face_surface(&b.body, *i).is_some_and(|f| pick(&f))).expect("face");
    format_geometry_ref("Part", &names[i])
}

pub(crate) fn floor_face(s: &Session) -> String {
    face_named(s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 15.0).abs() < 1e-9))
}

fn hole_face(s: &Session) -> String {
    face_named(s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 3.0).abs() < 1e-9))
}

/// The edge along the plate's front bottom (y = 0, z = 0).
fn front_bottom_edge(s: &Session) -> String {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::edge_names(b);
    let edges = b.body.edge_faces_and_points();
    let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(|p| p.z.abs() < 1e-9 && p.y.abs() < 1e-9)).expect("edge");
    format_geometry_ref("Part", &names[i])
}

pub(crate) fn add_op(s: &mut Session, setup: &str, kind: Value) -> String {
    run(
        s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T1", "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string()
}

/// `op`'s findings once generated, as (kind, why): `why` is the finding's `why` words, if any.
fn findings_of(s: &mut Session, op: &str) -> Vec<(String, String)> {
    let g = run(s, "cam.operation.generate", json!({"operation": op}));
    let found = g["generated"][0]["findings"].as_array().cloned().unwrap_or_default();
    found.iter().map(|f| (f["kind"].as_str().unwrap_or("").to_string(), f["why"].as_str().unwrap_or("").to_string())).collect()
}

fn moves_of(s: &mut Session, op: &str) -> Vec<Move> {
    let t = run(s, "cam.toolpath", json!({"operation": op}));
    serde_json::from_value(t["toolpath"]["moves"].clone()).unwrap()
}

#[test]
fn references_split_at_the_last_double_colon() {
    assert_eq!(parse_geometry_ref("Part::F5:top"), (Some("Part"), "F5:top"));
    assert_eq!(parse_geometry_ref("A::B::F5:top"), (Some("A::B"), "F5:top"));
    assert_eq!(parse_geometry_ref("F5:top"), (None, "F5:top"));
    let r = format_geometry_ref("A::B", "F1|F2");
    assert_eq!(parse_geometry_ref(&r), (Some("A::B"), "F1|F2"));
}

#[test]
fn adaptive_from_outside_on_a_floor_closed_in_by_walls_warns_the_stock_round_it_is_cleared() {
    // Iggy 2026-12-16 (Bill's face 31, a counterbore floor): From outside reads the picks as the
    // part that stays. A pocket floor, walls all round it, says the stock round it is cleared;
    // the plate's top (the part's outline) says nothing; without From outside nothing either.
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let top = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 20.0).abs() < 1e-9));
    let notes = |s: &mut Session, face: &str, outside: bool| -> usize {
        let op = add_op(
            s,
            &setup,
            json!({"kind": "three_axis", "strategy": "adaptive2d", "faces": [face], "passes": passes(20.0, 15.0), "optimal_load": 1.0, "from_outside": outside}),
        );
        let st = s.world_state().unwrap();
        let mfg = &s.doc.manufacture;
        let (si, oi) = mfg.find_operation(&op).unwrap();
        let o = &mfg.setups[si].operations[oi];
        let frame = Frame::of_operation(&mfg.setups[si].wcs, o).unwrap();
        let (_, _, left) = geometry(&st, &mfg.setups[si], &frame, strategy_of(o).unwrap(), mfg.tool(&o.tool)).unwrap();
        left.iter().filter(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("closed in by the part's walls"))).count()
    };
    assert_eq!(notes(&mut s, &floor, true), 1);
    assert_eq!(notes(&mut s, &top, true), 0);
    assert_eq!(notes(&mut s, &floor, false), 0);
}

#[test]
fn a_pocket_on_a_picked_floor_stays_inside_it_and_is_kept_until_the_design_changes() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert_eq!(g["generated"][0]["reused"], json!(false));
    let stats = &g["generated"][0]["stats"];
    assert_eq!(g["generated"][0]["findings"], json!([]), "a plain pocket reports nothing");
    assert!((stats["z_min"].as_f64().unwrap() - 15.0).abs() < 1e-9, "{stats}");
    assert!(stats["cutting_length"].as_f64().unwrap() > 0.0);
    // The 10 mm tool's centre stays 5 mm inside the 20 x 20 floor (10..30): 15..25 in X and Y,
    // wherever it is below the top.
    for m in moves_of(&mut s, &op) {
        if m.to[2] < 20.0 - 1e-6 && !matches!(m.kind, MoveKind::Section { .. }) {
            assert!((15.0 - 1e-6..=25.0 + 1e-6).contains(&m.to[0]) && (15.0 - 1e-6..=25.0 + 1e-6).contains(&m.to[1]), "{m:?}");
        }
    }
    // Asked again with nothing changed: the same toolpath, not made again.
    let again = run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    assert_eq!(again["generated"][0]["reused"], json!(true));
    // An unrelated change to the design leaves the body's shape, so the toolpath stays.
    run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"]}));
    assert_eq!(run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0]["reused"], json!(true));
    // Changing the operation makes its toolpath out of date until it is generated again.
    run(&mut s, "cam.operation.update", json!({"operation": op, "cutting_feed": 1200.0}));
    assert!(refused(&mut s, "cam.toolpath", json!({"operation": op})).contains("generate it first"));
    assert_eq!(run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0]["reused"], json!(false));
    // Undo brings back the toolpath made before the edit.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0]["reused"], json!(true));
}

#[test]
fn a_drill_reads_the_hole_top_and_depth_from_its_wall() {
    let (mut s, setup) = plate();
    let hole = hole_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "peck", "peck": 2.0}}));
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let cycles: Vec<Move> = moves_of(&mut s, &op).into_iter().filter(|m| matches!(m.kind, MoveKind::Cycle { .. })).collect();
    assert_eq!(cycles.len(), 1);
    let MoveKind::Cycle { depth, retract, .. } = cycles[0].kind else { panic!("not a cycle") };
    assert!(
        (cycles[0].to[0] - 45.0).abs() < 1e-9 && (cycles[0].to[1] - 20.0).abs() < 1e-9 && (cycles[0].to[2] - 20.0).abs() < 1e-9,
        "{:?}",
        cycles[0]
    );
    assert!((depth - 10.0).abs() < 1e-9, "{depth}");
    assert!(retract > 20.0);
    let stats = &run(&mut s, "cam.toolpath", json!({"operation": op, "moves": false}))["stats"];
    assert_eq!(stats["holes"], json!(1));
    assert!((stats["z_min"].as_f64().unwrap() - 10.0).abs() < 1e-9, "{stats}");
}

#[test]
fn an_outside_contour_follows_the_loop_of_a_picked_edge_a_radius_away() {
    let (mut s, setup) = plate();
    let edge = front_bottom_edge(&s);
    let op = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(20.0, 0.0), "side": "outside"}),
    );
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let mut at_bottom = 0;
    for m in moves_of(&mut s, &op) {
        if matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2].abs() < 1e-9 {
            // Distance outside the 60 x 40 rectangle: the tool radius.
            let dx = (-m.to[0]).max(m.to[0] - 60.0).max(0.0);
            let dy = (-m.to[1]).max(m.to[1] - 40.0).max(0.0);
            assert!(((dx * dx + dy * dy).sqrt() - 5.0).abs() < 1e-6, "{m:?}");
            at_bottom += 1;
        }
    }
    assert!(at_bottom >= 4, "{at_bottom}");
}

#[test]
fn measure_gives_heights_in_the_setup_wcs() {
    let (mut s, setup) = plate();
    let (floor, hole, edge) = (floor_face(&s), hole_face(&s), front_bottom_edge(&s));
    // A bare name is found on the setup's part bodies.
    let bare = parse_geometry_ref(&floor).1.to_string();
    let m = run(&mut s, "cam.geometry.measure", json!({"setup": setup, "refs": [floor, hole, edge, bare]}));
    let items = m["items"].as_array().unwrap();
    let z = |i: usize, k: &str| items[i][k].as_f64().unwrap();
    assert_eq!(items[0]["kind"], "plane");
    assert!((z(0, "z_min") - 15.0).abs() < 1e-9 && (z(0, "z_max") - 15.0).abs() < 1e-9);
    assert_eq!(items[1]["kind"], "cylinder");
    assert!((z(1, "z_min") - 10.0).abs() < 1e-9 && (z(1, "z_max") - 20.0).abs() < 1e-9);
    assert!((items[1]["diameter"].as_f64().unwrap() - 6.0).abs() < 1e-9);
    assert_eq!(items[2]["kind"], "edge");
    assert!(z(2, "z_min").abs() < 1e-9 && z(2, "z_max").abs() < 1e-9);
    assert_eq!(items[3]["kind"], "plane");
    assert!((m["part_top"].as_f64().unwrap() - 20.0).abs() < 1e-9);
    assert!(m["part_bottom"].as_f64().unwrap().abs() < 1e-9);
    assert!((m["stock_top"].as_f64().unwrap() - 21.0).abs() < 1e-9);
    assert!(m["stock_bottom"].as_f64().unwrap().abs() < 1e-9);
    assert!(refused(&mut s, "cam.geometry.measure", json!({"setup": setup, "refs": ["Part::no such face"]})).contains("no such face"));
    assert!(refused(&mut s, "cam.geometry.measure", json!({"setup": setup, "refs": ["Nobody::F1"]})).contains("Nobody"));
}

/// Why `op` got no toolpath: Generate never refuses an operation, it gives an empty toolpath
/// carrying a [`FindingKind::NotMade`] (George, 2026-12-08).
pub(crate) fn not_generated(s: &mut Session, op: &str) -> String {
    let made = run(s, "cam.operation.generate", json!({"operation": op}));
    assert_eq!(made["failed"], json!([]), "{made}");
    assert_eq!(made["generated"][0]["stats"]["moves"], 0, "{made}");
    let t: Toolpath = serde_json::from_value(run(s, "cam.toolpath", json!({"operation": op}))["toolpath"].clone()).unwrap();
    assert!(t.moves.is_empty());
    t.findings
        .iter()
        .find_map(|f| match &f.kind {
            FindingKind::NotMade { why, .. } => Some(why.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no NotMade finding in {:?}", t.findings))
}

#[test]
fn an_operation_nothing_can_be_made_for_gives_an_empty_toolpath_saying_why() {
    let (mut s, setup) = plate();
    let hole = hole_face(&s);
    // A pocket on a hole wall is not a floor: the pick is left out, red, and nothing is cut
    // (George's go-through rule), never a refusal.
    let wall = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [hole], "passes": passes(20.0, 15.0)}));
    let found = findings_of(&mut s, &wall);
    assert!(found.iter().any(|(k, why)| k == "pick_left_out" && why.contains("not a flat face")), "{found:?}");
    assert!(found.iter().any(|(k, _)| k == "not_made"), "{found:?}");
    run(&mut s, "cam.operation.update", json!({"operation": wall, "suppressed": true}));
    // A strategy not written yet cuts nothing and says so, by name.
    let bad = add_op(&mut s, &setup, json!({"kind": "multi_axis", "strategy": "multi_axis_contour", "edges": []}));
    let face = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    assert!(not_generated(&mut s, &bad).contains("multi-axis"));
    // A setup's generate makes both: nothing failed, the bad one empty with its finding.
    let g = run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    assert_eq!(g["failed"], json!([]), "{g}");
    assert_eq!(g["generated"][0]["operation"], json!(bad));
    assert_eq!(g["generated"][0]["findings"][0]["kind"], "not_made", "{g}");
    assert_eq!(g["generated"][1]["operation"], json!(face));
    // Asking for no operation, or two things at once, is still a mistake in the call.
    assert!(refused(&mut s, "cam.operation.generate", json!({})).contains("exactly one"));
    assert!(refused(&mut s, "cam.operation.generate", json!({"operation": face, "setup": setup})).contains("exactly one"));
    // The post and simulation get every toolpath, the empty one too, in order: its finding
    // warns there.
    let all = setup_toolpaths(&mut s, &setup).unwrap();
    assert_eq!(all.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(), vec![bad.clone(), face.clone()]);
    assert!(all[0].1.moves.is_empty() && all[0].1.findings[0].kind.holds_post());
    // Its finding is drawn at its spot; only the face has paths.
    let shown = shown_toolpaths(&s);
    assert_eq!(shown.len(), 2);
    let empty = shown.iter().find(|t| t.operation == bad).unwrap();
    assert!(empty.paths.is_empty() && matches!(empty.findings[0].kind, FindingKind::NotMade { .. }));
    let faced = shown.iter().find(|t| t.operation == face).unwrap();
    assert!(faced.paths.iter().any(|p| p.rapid) && faced.paths.iter().any(|p| !p.rapid));
    // A tool taken out of the program: still a toolpath, saying so.
    let (si, oi) = s.doc.manufacture.find_operation(&face).unwrap();
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[si].operations[oi].tool = "T9".into();
    assert!(not_generated(&mut s, &face).contains("not in the program"));
}

#[test]
fn a_setups_toolpaths_key_is_set_once_all_are_made_and_changes_with_any_of_them() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let face = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    let pocket = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    assert_eq!(setup_toolpaths_key(&s, &setup), None, "nothing made yet");
    run(&mut s, "cam.operation.generate", json!({"operation": face}));
    assert_eq!(setup_toolpaths_key(&s, &setup), None, "the pocket is not made yet");
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let made = setup_toolpaths_key(&s, &setup).expect("all made");
    // Asked again with nothing changed, and a generate that reuses them: the same.
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    assert_eq!(setup_toolpaths_key(&s, &setup), Some(made));
    // An edit puts it out of date until made again, then it is a new key.
    run(
        &mut s,
        "cam.operation.update",
        json!({"operation": pocket, "kind": {"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 16.0)}}),
    );
    assert_eq!(setup_toolpaths_key(&s, &setup), None);
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let again = setup_toolpaths_key(&s, &setup).expect("made again");
    assert_ne!(again, made);
    // Suppressing one leaves the other's: a new key at once.
    run(&mut s, "cam.operation.update", json!({"operation": face, "suppressed": true}));
    assert!(setup_toolpaths_key(&s, &setup).is_some_and(|k| k != again));
    assert_eq!(setup_toolpaths_key(&s, "no such setup"), None);
}

pub(crate) fn mv(kind: MoveKind, to: [f64; 3]) -> Move {
    Move { role: solidcraft_doc::manufacture::model::MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed: 600.0 }
}

#[test]
fn a_toolpath_is_drawn_in_the_design_through_the_wcs() {
    // WCS at (100, 0, 0) turned a quarter turn about Z: its X is the design's Y.
    let wcs = Frame::new([100.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let t = Toolpath {
        operation: "op".into(),
        tool: "T1".into(),
        spindle_rpm: 1000.0,
        coolant: Coolant::Off,
        work_plane: None,
        moves: vec![mv(MoveKind::Rapid, [0.0, 0.0, 5.0]), mv(MoveKind::Linear, [10.0, 0.0, 5.0])],
        findings: vec![Finding { at: [2.0, 0.0, 5.0], kind: FindingKind::Unreached }],
        control_profile: None,
    };
    let paths = display_paths(&wcs, &t);
    assert_eq!(paths.len(), 1);
    let p = &paths[0].points;
    assert_eq!((p[1].x, p[1].y, p[1].z), (100.0, 10.0, 5.0));
    // A finding is placed like the moves.
    let f = placed_findings(&wcs, &t);
    assert_eq!((f[0].at.x, f[0].at.y, f[0].at.z, &f[0].kind), (100.0, 2.0, 5.0, &FindingKind::Unreached));
    // In a work plane (its X the WCS X, its Z the WCS -Y, so its Y is the WCS Z) the finding at
    // (1, 2, 3) is WCS (1, -3, 2), the design's (103, 1, 2).
    let tilted = Toolpath {
        work_plane: Some(([0.0; 3], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0])),
        findings: vec![Finding { at: [1.0, 2.0, 3.0], kind: FindingKind::TooNarrow { needs: 4.0 } }],
        ..t
    };
    let f = placed_findings(&wcs, &tilted);
    assert!((f[0].at.x - 103.0).abs() < 1e-12 && (f[0].at.y - 1.0).abs() < 1e-12 && (f[0].at.z - 2.0).abs() < 1e-12, "{:?}", f[0].at);
}

#[test]
fn wcs_points_and_rays_map_both_ways() {
    let (mut s, setup) = plate();
    run(
        &mut s,
        "cam.setup.update",
        json!({"setup": setup, "wcs": {"origin": [10.0, 20.0, 5.0], "x_axis": [0.0, 1.0, 0.0], "z_axis": [0.0, 0.0, 1.0]}}),
    );
    let p = wcs_to_design(&s, &setup, [1.0, 2.0, 3.0]).unwrap();
    // WCS X is the design's Y, WCS Y the design's -X.
    assert_eq!((p.x, p.y, p.z), (8.0, 21.0, 8.0));
    let hit = wcs_ray_on_plane(&s, &setup, Vec3::new(8.0, 21.0, 50.0), Vec3::new(0.0, 0.0, -1.0), 3.0).unwrap();
    assert!((hit[0] - 1.0).abs() < 1e-12 && (hit[1] - 2.0).abs() < 1e-12, "{hit:?}");
    assert!(wcs_ray_on_plane(&s, &setup, Vec3::new(8.0, 21.0, 50.0), Vec3::new(0.0, 0.0, 1.0), 3.0).is_none());
    assert!(wcs_to_design(&s, "no such setup", [0.0; 3]).is_none());
}

/// The edge along the plate's front top (y = 0, z = 20).
fn front_top_edge(s: &Session) -> String {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::edge_names(b);
    let edges = b.body.edge_faces_and_points();
    let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(|p| (p.z - 20.0).abs() < 1e-9 && p.y.abs() < 1e-9)).expect("edge");
    format_geometry_ref("Part", &names[i])
}

#[test]
fn a_slot_runs_along_a_picked_straight_edge_and_a_curved_one_is_left_out() {
    let (mut s, setup) = plate();
    let edge = front_top_edge(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "slot", "edges": [edge], "passes": passes(20.0, 18.0)}));
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let cuts: Vec<Move> = moves_of(&mut s, &op).into_iter().filter(|m| matches!(m.kind, MoveKind::Linear) && m.to[2] < 20.0 - 1e-9).collect();
    assert!(!cuts.is_empty());
    // The tool's centre runs on the edge: y = 0, x from 0 to 60.
    assert!(cuts.iter().all(|m| m.to[1].abs() < 1e-9 && (-1e-9..=60.0 + 1e-9).contains(&m.to[0])), "{cuts:?}");
    // The hole's rim is a circle: no slot along it yet.
    let rim = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let edges = b.body.edge_faces_and_points();
        let i = edges
            .iter()
            .position(|(_, pts)| {
                pts.len() > 2
                    && pts.iter().all(|p| (p.z - 20.0).abs() < 1e-9 && ((p.x - 45.0).det_powi(2) + (p.y - 20.0).det_powi(2) - 9.0).abs() < 1e-6)
            })
            .expect("rim");
        format_geometry_ref("Part", &names[i])
    };
    let curved = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "slot", "edges": [rim], "passes": passes(20.0, 18.0)}));
    let found = findings_of(&mut s, &curved);
    assert!(found.iter().any(|(k, why)| k == "pick_left_out" && why.contains("curved")), "{found:?}");
    assert!(moves_of(&mut s, &curved).is_empty());
}

#[test]
fn engraving_is_made_by_its_own_crate_and_counted_by_its_strokes() {
    let (mut s, setup) = plate();
    let engrave = json!({"kind": "three_axis", "strategy": "engrave", "content": {"content": "text", "text": "I"}, "start": [5.0, 5.0], "top": 20.0,
        "face": null, "height": 4.0, "depth": 0.2, "angle": 0.0, "clearance": 2.0, "sharp_corners": false});
    let op = add_op(&mut s, &setup, engrave);
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let stats = &g["generated"][0]["stats"];
    // An "I" is cut at 0.2 deep below the face at 20, from the retract plane 2 above it.
    assert!((stats["z_min"].as_f64().unwrap() - 19.8).abs() < 1e-9, "{stats}");
    assert!((stats["z_max"].as_f64().unwrap() - 22.0).abs() < 1e-9, "{stats}");
    assert!(stats["cutting_length"].as_f64().unwrap() > 0.2);
    assert!(shown_toolpaths(&s).iter().any(|t| t.operation == op && t.paths.iter().any(|p| !p.rapid)));
}

/// A 3+2 operation tilted to come at the plate's front face (y = 0) from -Y: plane X is the
/// design's X, plane Y the design's Z, plane Z the design's -Y.
fn front_plane() -> Value {
    json!({"origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, -1.0, 0.0]})
}

fn positional(strategy: Value) -> Value {
    let mut k = front_plane();
    k["kind"] = json!("positional");
    k["strategy"] = strategy;
    k
}

#[test]
fn a_tilted_operation_reads_its_geometry_in_its_work_plane_and_is_drawn_on_the_part() {
    let (mut s, setup) = plate();
    // A Ø4 hole 8 deep into the front face at x = 30, z = 10.
    run(&mut s, "solid.cylinder", json!({"radius": 2, "height": 8, "base": [30, 0, 10], "axis": [0, 1, 0], "operation": "cut", "targets": ["Part"]}));
    let side_hole = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 2.0).abs() < 1e-9));
    let op = add_op(&mut s, &setup, positional(json!({"strategy": "drill", "holes": [side_hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}})));
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let toolpath = run(&mut s, "cam.toolpath", json!({"operation": op}))["toolpath"].clone();
    assert!(toolpath["work_plane"].is_array(), "{toolpath}");
    let moves: Vec<Move> = serde_json::from_value(toolpath["moves"].clone()).unwrap();
    let cycle = moves.iter().find(|m| matches!(m.kind, MoveKind::Cycle { .. })).unwrap();
    // In the plane: the hole is at (30, 10), its top (the front face) at 0, 8 deep.
    assert!((cycle.to[0] - 30.0).abs() < 1e-9 && (cycle.to[1] - 10.0).abs() < 1e-9 && cycle.to[2].abs() < 1e-9, "{cycle:?}");
    let MoveKind::Cycle { depth, .. } = cycle.kind else { panic!("not a cycle") };
    assert!((depth - 8.0).abs() < 1e-9);
    // Drawn on the part: the hole's bottom is at (30, 8, 10) in the design, and the tool axis
    // points out of the front face (-Y).
    let shown = shown_toolpaths(&s).into_iter().find(|t| t.operation == op).unwrap();
    let near = |p: &Vec3| (p.x - 30.0).abs() < 1e-9 && (p.y - 8.0).abs() < 1e-9 && (p.z - 10.0).abs() < 1e-9;
    assert!(shown.paths.iter().any(|p| !p.rapid && p.points.iter().any(near)), "{:?}", shown.paths);
    let (_, axis) = shown.axis.unwrap();
    assert!((axis.y + 1.0).abs() < 1e-12 && axis.x.abs() < 1e-12 && axis.z.abs() < 1e-12, "{axis:?}");
    // Measured in the plane: the hole wall runs from -8 to 0.
    let m = run(&mut s, "cam.geometry.measure", json!({"setup": setup, "refs": [side_hole], "work_plane": front_plane()}));
    let item = &m["items"][0];
    assert!((item["z_min"].as_f64().unwrap() + 8.0).abs() < 1e-9 && item["z_max"].as_f64().unwrap().abs() < 1e-9, "{m}");
    assert!(m["stock_top"].is_null());

    // Geometry level to the WCS but not to the plane is left out, red, and nothing is cut: the
    // pocket floor faces +Z, and the left bottom edge runs along Y (the plane's tool axis).
    let floor = floor_face(&s);
    let pocket = add_op(&mut s, &setup, positional(json!({"strategy": "pocket2d", "faces": [floor], "passes": passes(0.0, -5.0)})));
    let found = findings_of(&mut s, &pocket);
    assert!(found.iter().any(|(k, why)| k == "pick_left_out" && why.contains("does not face up the tool axis")), "{found:?}");
    let left = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let edges = b.body.edge_faces_and_points();
        let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(|p| p.x.abs() < 1e-9 && p.z.abs() < 1e-9)).expect("edge");
        format_geometry_ref("Part", &names[i])
    };
    let contour =
        add_op(&mut s, &setup, positional(json!({"strategy": "contour2d", "edges": [left], "passes": passes(0.0, -5.0), "side": "outside"})));
    // A contour's edges are read as joined loops: when they can't be, the whole op cuts nothing.
    let found = findings_of(&mut s, &contour);
    assert!(matches!(&found[..], [(k, why)] if k == "not_made" && why.contains("not level")), "{found:?}");
}

/// Operation `op`'s geometry as generate reads it, bore starts filled.
fn geometry_of(s: &Session, op: &str) -> std::result::Result<Geometry, String> {
    let st = s.world_state().unwrap();
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(op).unwrap();
    let setup = &mfg.setups[si];
    let o = &setup.operations[oi];
    let frame = Frame::of_operation(&setup.wcs, o).unwrap();
    let (mut g, _, left) = geometry(&st, setup, &frame, strategy_of(o).unwrap(), mfg.tool(&o.tool))?;
    // A pick left out (go-through) is read here as the reason it was left out.
    let whys: Vec<String> =
        left.iter().filter_map(|f| if let FindingKind::PickLeftOut { why, .. } = &f.kind { Some(why.clone()) } else { None }).collect();
    if !whys.is_empty() {
        return Err(whys.join("; "));
    }
    bore_starts(s, &st, setup, oi, &frame, &mut g);
    Ok(g)
}

fn tool_of(id: &str, number: u32, kind: &str, diameter: f64) -> Value {
    let mut t = end_mill(id);
    t["number"] = json!(number);
    t["kind"] = json!(kind);
    t["diameter"] = json!(diameter);
    t["shaft_diameter"] = json!(diameter);
    t
}

fn add_op_with(s: &mut Session, setup: &str, tool: &str, kind: Value) -> String {
    run(
        s,
        "cam.operation.create",
        json!({"setup": setup, "tool": tool, "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 600.0, "plunge_feed": 200.0}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn a_bore_reads_its_hole_and_what_an_earlier_drill_left_there() {
    let (mut s, setup) = plate();
    run(&mut s, "cam.tools.add", json!({"tools": [tool_of("T2", 2, "flat_end_mill", 3.0), tool_of("T3", 3, "drill", 2.0)]}));
    let hole = hole_face(&s);
    let bore = |s: &mut Session, internal: bool| {
        add_op_with(
            s,
            &setup,
            "T2",
            json!({"kind": "three_axis", "strategy": "bore", "holes": [hole], "internal": internal, "passes": passes(20.0, 10.0)}),
        )
    };
    let op = bore(&mut s, true);
    let g = geometry_of(&s, &op).unwrap();
    assert_eq!(g.bores.len(), 1);
    let b = g.bores[0];
    assert!((b.at.x - 45.0).abs() < 1e-9 && (b.at.y - 20.0).abs() < 1e-9 && (b.diameter - 6.0).abs() < 1e-9, "{b:?}");
    assert!(b.full, "a whole drilled hole");
    assert_eq!((b.start_diameter, b.start_bottom), (None, None), "nothing before it: from solid");
    // Generated: a toolpath that stays inside the 6 mm hole (the 3 mm tool's centre within 1.5).
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(made["generated"][0]["stats"]["cutting_length"].as_f64().unwrap() > 0.0, "{made}");
    for m in moves_of(&mut s, &op) {
        if m.to[2] < 20.0 - 1e-6 && !matches!(m.kind, MoveKind::Section { .. }) {
            assert!(((m.to[0] - 45.0).det_powi(2) + (m.to[1] - 20.0).det_powi(2)).sqrt() <= 1.5 + 1e-6, "{m:?}");
        }
    }
    // A spot drill before it is no pilot: still from solid.
    let mut spot = tool_of("T4", 4, "spot_drill", 2.0);
    spot["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    let mut drill_tool = tool_of("T3", 3, "drill", 2.0);
    drill_tool["tip_angle"] = json!(118.0_f64.to_radians());
    run(&mut s, "cam.tools.add", json!({"tools": [spot, drill_tool]}));
    let drill_op = |s: &mut Session, tool: &str| {
        let d = add_op_with(
            s,
            &setup,
            tool,
            json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}}),
        );
        run(s, "cam.operation.move", json!({"operation": d, "before": op}));
        d
    };
    let key = key_of(&s, &op).unwrap();
    let spotted = drill_op(&mut s, "T4");
    assert_ne!(key_of(&s, &op).unwrap(), key, "what it reads of earlier operations is in its key");
    let b = geometry_of(&s, &op).unwrap().bores[0];
    assert_eq!((b.start_diameter, b.start_bottom), (None, None), "a spot drill's hole is no pilot");
    // A 2 mm drill before it: the bore starts from that hole, down to where the drill's point
    // begins (its whole diameter), read off the drill's own cycle.
    let drill = drill_op(&mut s, "T3");
    run(&mut s, "cam.operation.generate", json!({"operation": drill}));
    let cycle = moves_of(&mut s, &drill)
        .into_iter()
        .find_map(|m| match m.kind {
            MoveKind::Cycle { depth, .. } => Some((m.to, depth)),
            _ => None,
        })
        .unwrap();
    assert!((cycle.0[0] - 45.0).abs() < 1e-9 && (cycle.0[1] - 20.0).abs() < 1e-9);
    let full = cycle.0[2] - cycle.1 + 1.0 / 59.0_f64.to_radians().det_tan();
    let b = geometry_of(&s, &op).unwrap().bores[0];
    assert_eq!(b.start_diameter, Some(2.0));
    assert!(b.start_bottom.is_some_and(|z| (z - full).abs() < 1e-9), "{b:?} vs {full}");
    // Suppressed, the drill made nothing: from solid again.
    run(&mut s, "cam.operation.update", json!({"operation": drill, "suppressed": true}));
    assert_eq!(geometry_of(&s, &op).unwrap().bores[0].start_diameter, None);
    let _ = spotted;
    // A drill the bore's own size is a pilot too: only the finishing ring is left (Bench Ben).
    let mut same = tool_of("T5", 5, "drill", 6.0);
    same["tip_angle"] = json!(118.0_f64.to_radians());
    run(&mut s, "cam.tools.add", json!({"tools": [same]}));
    let same_drill = drill_op(&mut s, "T5");
    run(&mut s, "cam.operation.generate", json!({"operation": same_drill}));
    assert_eq!(geometry_of(&s, &op).unwrap().bores[0].start_diameter, Some(6.0));
    // Bored only as deep as the drill is full width (its point ends 1.8 mm lower), the bore is one
    // ring that takes no stock, so it is never over the engagement limit (Verify Vera).
    let to_size = add_op_with(
        &mut s,
        &setup,
        "T2",
        json!({"kind": "three_axis", "strategy": "bore", "holes": [hole], "internal": true, "passes": passes(20.0, 12.0)}),
    );
    let made = run(&mut s, "cam.operation.generate", json!({"operation": to_size}));
    assert!(made["generated"][0]["stats"]["cutting_length"].as_f64().unwrap() > 0.0, "{made}");
    assert!(!made["generated"][0]["findings"].to_string().contains("engagement_over_limit"), "{made}");
    // Picked as a boss, the hole is refused by name.
    let wrong = bore(&mut s, false);
    assert!(geometry_of(&s, &wrong).unwrap_err().contains("is a hole"));
}

#[test]
fn a_boss_is_bored_outside_from_the_stock_round_it() {
    let (mut s, setup) = plate();
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 5, "height": 5, "base": [20, 20, 20], "axis": [0, 0, 1], "operation": "join", "targets": ["Part"]}),
    );
    run(&mut s, "cam.tools.add", json!({"tools": [tool_of("T2", 2, "flat_end_mill", 6.0)]}));
    let wall = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 5.0).abs() < 1e-9));
    let op = add_op_with(
        &mut s,
        &setup,
        "T2",
        json!({"kind": "three_axis", "strategy": "bore", "holes": [wall], "internal": false, "passes": passes(25.0, 20.0)}),
    );
    let b = geometry_of(&s, &op).unwrap().bores[0];
    assert!((b.diameter - 10.0).abs() < 1e-9 && b.full && b.start_bottom.is_none(), "{b:?}");
    // The stock runs 2 mm round the 60 x 40 plate: from (20, 20) its far corner is (62, 42).
    let far = 2.0 * (42.0_f64 * 42.0 + 22.0 * 22.0).sqrt();
    assert!(b.start_diameter.is_some_and(|d| (d - far).abs() < 1e-9), "{b:?}");
    let inside = add_op_with(&mut s, &setup, "T2", json!({"kind": "three_axis", "strategy": "bore", "holes": [wall], "passes": passes(25.0, 20.0)}));
    assert!(geometry_of(&s, &inside).unwrap_err().contains("is a boss"));
}

#[test]
fn a_trace_follows_picked_straight_and_round_edges() {
    let (mut s, setup) = plate();
    let top_circle = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let edges = b.body.edge_faces_and_points();
        let i = edges
            .iter()
            .position(|(_, pts)| {
                pts.len() > 2
                    && pts
                        .iter()
                        .all(|p| (p.z - 20.0).abs() < 1e-9 && (((p.x - 45.0).det_powi(2) + (p.y - 20.0).det_powi(2)).sqrt() - 3.0).abs() < 1e-6)
            })
            .expect("the hole's top edge");
        format_geometry_ref("Part", &names[i])
    };
    let front = front_bottom_edge(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "trace", "curves": [top_circle, front], "passes": passes(20.0, 19.0)}));
    let g = geometry_of(&s, &op).unwrap();
    assert_eq!(g.paths.len(), 2);
    match g.paths[0][0] {
        Seg2::Arc { center, radius, sweep, .. } => {
            assert!((center.x - 45.0).abs() < 1e-9 && (center.y - 20.0).abs() < 1e-9 && (radius - 3.0).abs() < 1e-9);
            assert!((sweep.abs() - std::f64::consts::TAU).abs() < 1e-9, "the whole circle: {sweep}");
        }
        other => panic!("{other:?}"),
    }
    match g.paths[1][0] {
        Seg2::Line { a, b } => assert!(a.y.abs() < 1e-9 && b.y.abs() < 1e-9 && ((a.x - b.x).abs() - 60.0).abs() < 1e-9, "{a:?} {b:?}"),
        other => panic!("{other:?}"),
    }
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(made["generated"][0]["stats"]["cutting_length"].as_f64().unwrap() > 60.0, "{made}");
    // A side edge running up the part is not level: refused by name.
    let up = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let edges = b.body.edge_faces_and_points();
        let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(|p| p.x.abs() < 1e-9 && p.y.abs() < 1e-9)).expect("edge");
        format_geometry_ref("Part", &names[i])
    };
    let sloped = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "trace", "curves": [up], "passes": passes(20.0, 19.0)}));
    assert!(geometry_of(&s, &sloped).is_err());
}

/// George's go-through rule (Iggy, 2026-12-10: Bore and Trace as #331 made the others): a pick
/// that can't be read is left out with a red finding and the rest is still cut.
#[test]
fn bore_and_trace_leave_out_a_pick_they_cannot_read_and_cut_the_rest() {
    let (s, _) = plate();
    let (hole, floor, front) = (hole_face(&s), floor_face(&s), front_bottom_edge(&s));
    let up = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let edges = b.body.edge_faces_and_points();
        let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(|p| p.x.abs() < 1e-9 && p.y.abs() < 1e-9)).expect("edge");
        format_geometry_ref("Part", &names[i])
    };
    let st = s.world_state().unwrap();
    let su = &s.doc.manufacture.setups[0];
    let frame = Frame::of_wcs(&su.wcs).unwrap();
    let read = |strategy: Value| {
        let strategy: Strategy = serde_json::from_value(strategy).unwrap();
        geometry(&st, su, &frame, &strategy, Some(&serde_json::from_value::<Tool>(end_mill("T1")).unwrap())).unwrap()
    };
    let picks_left = |left: &[Finding]| -> Vec<String> {
        left.iter().filter_map(|f| if let FindingKind::PickLeftOut { pick, .. } = &f.kind { Some(pick.clone()) } else { None }).collect()
    };
    let (g, used, left) = read(json!({"strategy": "bore", "holes": [hole, floor], "passes": passes(20.0, 10.0)}));
    assert_eq!(g.bores.len(), 1);
    assert_eq!(used, ["Part"]);
    assert_eq!(picks_left(&left), std::slice::from_ref(&floor));
    let (g, _, left) = read(json!({"strategy": "trace", "curves": [front, up], "passes": passes(0.0, -1.0)}));
    assert_eq!(g.paths.len(), 1);
    assert_eq!(picks_left(&left), [up]);
    // Nothing readable: no geometry, and the strategy names that.
    let (g, _, left) = read(json!({"strategy": "bore", "holes": [floor], "passes": passes(20.0, 10.0)}));
    assert!(g.bores.is_empty() && left.len() == 1);
}

#[test]
fn a_pilot_hole_counts_only_as_deep_as_its_tool_cuts_its_whole_diameter() {
    let tool = |kind: &str, corner: f64, tip: Option<f64>| -> Tool {
        let mut t = tool_of("T", 1, kind, 4.0);
        t["corner_radius"] = json!(corner);
        t["tip_angle"] = json!(tip);
        serde_json::from_value(t).unwrap()
    };
    let at = |t: &Tool| full_diameter_depth(t, 10.0);
    // A ball saved with no corner radius is still round to its whole radius.
    assert_eq!(at(&tool("ball_end_mill", 0.0, None)), Some(8.0));
    assert_eq!(at(&tool("ball_end_mill", 2.0, None)), Some(8.0));
    assert_eq!(at(&tool("flat_end_mill", 0.0, None)), Some(10.0));
    assert_eq!(at(&tool("bull_nose_end_mill", 0.5, None)), Some(9.5));
    // A drill's point: 118 degrees given, 90 assumed when none is.
    assert!(
        at(&tool("drill", 0.0, Some(118.0_f64.to_radians()))).is_some_and(|d| (d - (10.0 - 2.0 / 59.0_f64.to_radians().det_tan())).abs() < 1e-12)
    );
    assert!(at(&tool("drill", 0.0, None)).is_some_and(|d| (d - 8.0).abs() < 1e-12));
    assert_eq!(at(&tool("spot_drill", 0.0, Some(std::f64::consts::FRAC_PI_2))), None);
    assert_eq!(at(&tool("counter_sink", 0.0, None)), None);
}

/// The strategy's own toolpath kept for `op`, as stored.
fn raw_of(s: &Session, op: &str) -> Arc<Toolpath> {
    store().iter().find(|e| e.session == s.uid && e.operation == op).map(|e| e.raw.clone()).expect("a kept toolpath")
}

#[test]
fn a_change_of_hand_edits_alone_runs_them_again_without_the_strategy() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let first = run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0].clone();
    let raw = raw_of(&s, &op);
    let pass = run(&mut s, "cam.toolpath.passes", json!({"operation": op}))["passes"][0].clone();
    let edit = run(&mut s, "cam.toolpath.edit.add", json!({"operation": op, "edit": {"edit": "reverse", "pass": pass}}))["edit"].clone();
    // The edit alone makes the toolpath out of date.
    assert!(refused(&mut s, "cam.toolpath", json!({"operation": op})).contains("generate it first"));
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0].clone();
    assert_eq!(g["reused"], json!(false));
    assert_eq!(g["edits"], json!(1));
    // The strategy did not run again: the same kept toolpath underneath.
    assert!(Arc::ptr_eq(&raw, &raw_of(&s, &op)));
    run(&mut s, "cam.toolpath.edit.update", json!({"operation": op, "edit": edit, "on": false}));
    let off = run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0].clone();
    assert_eq!((off["edits"].clone(), off["stats"].clone()), (json!(0), first["stats"].clone()));
    assert!(Arc::ptr_eq(&raw, &raw_of(&s, &op)));
    // Undo to before the edit was added: the unedited toolpath, still current.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let back = run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0].clone();
    assert_eq!(back["edits"], json!(0));
    assert_eq!(back["stats"], first["stats"]);
    assert_eq!(back["reused"], json!(true), "{back}");
}

/// The shop's 6 mm probe, in the CAM model's JSON.
fn probe_tool(id: &str) -> Value {
    json!({
        "id": id, "number": 24, "length_offset": 24, "diameter_offset": 24,
        "kind": "probe", "description": "6 mm probe", "vendor": null, "product_id": null,
        "diameter": 6.0, "corner_radius": 3.0, "tip_angle": null, "flute_length": 30.0,
        "shoulder_length": 50.0, "body_length": 50.0, "overall_length": 100.0, "shaft_diameter": 6.0,
        "flutes": 0, "thread_pitch": null, "material": null, "coolant": "off", "holder": null,
        "presets": []
    })
}

#[test]
fn a_picked_face_becomes_a_probe_target_and_the_part_a_stack_of_prisms() {
    use solidcraft_cam_toolpath::probe::{ObstacleKind, ProbeFeature};
    use solidcraft_doc::manufacture::model::ProbeAxis;
    let (s, _) = plate();
    let st = s.world_state().unwrap();
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let b = st.body("Part").unwrap();
    let feature = |name: String| {
        let (b, i) = locate(&st, &["Part".to_string()], &name, RefKind::Face).unwrap();
        probe_target(&frame, b, i, &name).unwrap()
    };
    // The +X side: X60, outward +X, Y 0..40, Z 0..20.
    let east = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 60.0).abs() < 1e-9));
    assert_eq!(feature(east), ProbeFeature::Side { axis: ProbeAxis::X, outward: 1.0, at: 60.0, along: (0.0, 40.0), bottom: 0.0, top: 20.0 });
    // The pocket's -X wall: X10, facing +X into the pocket, Y 10..30, Z 15..20.
    let wall = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 10.0).abs() < 1e-9));
    assert_eq!(feature(wall), ProbeFeature::Side { axis: ProbeAxis::X, outward: 1.0, at: 10.0, along: (10.0, 30.0), bottom: 15.0, top: 20.0 });
    // The 6 mm hole: a bore at (45, 20), Z 10..20.
    let ProbeFeature::Cylinder { center, diameter, internal, bottom, top } = feature(hole_face(&s)) else { panic!("not a cylinder") };
    assert!((center.x - 45.0).abs() < 1e-9 && (center.y - 20.0).abs() < 1e-9);
    assert!((diameter - 6.0).abs() < 1e-9 && internal && (bottom - 10.0).abs() < 1e-9 && (top - 20.0).abs() < 1e-9);
    // The part: flat faces at Z 0, 10 (the hole's floor), 15 (the pocket's floor) and 20 make three
    // slabs; the top one has the pocket and the hole cut out of it.
    let p = prisms(&frame, b, ObstacleKind::Part, f64::NEG_INFINITY).unwrap();
    let heights: Vec<(f64, f64)> = p.iter().map(|o| (o.bottom, o.top)).collect();
    // The heights come from the kernel's face planes, so they are near, not exactly, the numbers.
    let want = [(0.0, 10.0), (10.0, 15.0), (15.0, 20.0)];
    assert_eq!(heights.len(), want.len(), "{heights:?}");
    assert!(heights.iter().zip(&want).all(|(h, w)| (h.0 - w.0).abs() < 1e-9 && (h.1 - w.1).abs() < 1e-9), "{heights:?}");
    assert_eq!(p[2].regions[0].holes.len(), 2);
}

#[test]
fn a_dome_bulging_inside_one_slab_stays_inside_its_prism() {
    use solidcraft_cam_toolpath::probe::ObstacleKind;
    // A 60 x 40 x 10 block with a ball of radius 6 joined at (30, 20, 14): the dome stands from the
    // top at Z10 to Z20, 4.47 across at Z10 (sqrt(36 - 16)) and 6 at its equator, Z14, inside
    // the one slab 10..20. The sections at the slab's ends (4.47 and nearly 0) miss the equator,
    // and so would one at its middle (Z15, 5.92); the sphere face's box (X 24..36) holds it.
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.sphere", json!({"radius": 6, "center": [30, 20, 14], "operation": "join", "targets": ["Part"]}));
    let st = s.world_state().unwrap();
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let p = prisms(&frame, st.body("Part").unwrap(), ObstacleKind::Part, f64::NEG_INFINITY).unwrap();
    let dome = p.iter().find(|o| (o.bottom - 10.0).abs() < 1e-6).expect("a slab from Z10");
    assert!((dome.top - 20.0).abs() < 1e-3, "{:?}", p.iter().map(|o| (o.bottom, o.top)).collect::<Vec<_>>());
    // A point just inside the equator, at X 35.9: inside the slab's regions.
    let dot = Region2 {
        outer: Loop2::polygon(&[Vec2::new(35.89, 19.99), Vec2::new(35.9, 19.99), Vec2::new(35.9, 20.0), Vec2::new(35.89, 20.0)]),
        holes: vec![],
    };
    assert!(dome.regions.iter().any(|r| Solidcore.regions_overlap(&dot, r, 1e-9) == Some(true)));
    // The block below is its exact section: nothing reaches past X60.
    let base = p.iter().find(|o| o.bottom.abs() < 1e-6).unwrap();
    let past = Region2 {
        outer: Loop2::polygon(&[Vec2::new(60.01, 0.0), Vec2::new(61.0, 0.0), Vec2::new(61.0, 40.0), Vec2::new(60.01, 40.0)]),
        holes: vec![],
    };
    assert!(base.regions.iter().all(|r| Solidcore.regions_overlap(&past, r, 1e-9) == Some(false)));
}

#[test]
fn a_probe_operation_measures_a_picked_wall_and_leaves_out_a_pocket_too_shallow() {
    let (mut s, setup) = plate();
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let east = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 60.0).abs() < 1e-9));
    let probe_op = |s: &mut Session, probe: &str, target: Vec<String>| -> String {
        run(
            s,
            "cam.operation.create",
            json!({"setup": setup, "tool": "P", "kind": {"kind": "three_axis", "strategy": "probe", "probe": probe, "target": target},
                   "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"}),
        )["operation"]
            .as_str()
            .unwrap()
            .to_string()
    };
    // The +X wall at X60 (top Z20): tip 3 + 1 + 3 = 7 under the top, the ball's centre 3 + 5.08
    // off the wall: start (68.08, 20, 13), measuring X60.
    let op = probe_op(&mut s, "surface_x", vec![east]);
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let moves = moves_of(&mut s, &op);
    assert_eq!(moves[0].kind, MoveKind::Rapid);
    let cycle = moves.iter().find(|m| matches!(m.kind, MoveKind::Probe { .. })).expect("a cycle");
    assert!((cycle.to[0] - 68.08).abs() < 1e-9 && (cycle.to[1] - 20.0).abs() < 1e-9 && (cycle.to[2] - 13.0).abs() < 1e-9, "{cycle:?}");
    // The 20 mm pocket in X has room for the 6 mm ball, but its walls stand only 4 (Z16 to Z20)
    // and the tip goes 3 + 1 + 3 = 7 under their top: left out, named on the toolpath.
    let walls = vec![
        face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 10.0).abs() < 1e-9)),
        face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x < -0.99 && (point.x - 30.0).abs() < 1e-9)),
    ];
    let op = probe_op(&mut s, "pocket_x", walls);
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let findings: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
    assert!(
        matches!(
            &findings[..],
            [Finding { kind: FindingKind::ProbeCycleLeftOut { why: solidcraft_doc::manufacture::model::ProbeLeftOut::WallTooShort, .. }, .. }]
        ),
        "{findings:?}"
    );
}

/// An angle probe that is not the first operation its setup runs carries a red finding naming
/// the one before it, kept toolpath or not; moved first, it doesn't (Verify Vera on #330).
#[test]
fn an_angle_probe_after_another_operation_is_said_in_red_until_it_runs_first() {
    let (mut s, setup) = plate();
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let east = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 60.0).abs() < 1e-9));
    let probe_op = |s: &mut Session, probe: &str| -> String {
        run(
            s,
            "cam.operation.create",
            json!({"setup": setup, "tool": "P", "kind": {"kind": "three_axis", "strategy": "probe", "probe": probe, "target": [east.clone()]},
                   "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"}),
        )["operation"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let side = probe_op(&mut s, "surface_x");
    let angle = probe_op(&mut s, "angle_x");
    let side_name = s.doc.manufacture.find_operation(&side).map(|(si, oi)| s.doc.manufacture.setups[si].operations[oi].name.clone()).unwrap();
    let findings = |s: &mut Session| -> Vec<Finding> {
        let g = run(s, "cam.operation.generate", json!({"operation": angle}));
        serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap()
    };
    let not_first = |f: &[Finding]| f.iter().filter(|f| matches!(&f.kind, FindingKind::AngleProbeNotFirst { .. })).cloned().collect::<Vec<_>>();
    let f = not_first(&findings(&mut s));
    assert!(matches!(&f[..], [Finding { kind: FindingKind::AngleProbeNotFirst { before }, .. }] if *before == side_name), "{f:?}");
    assert!(f[0].kind.holds_post());
    // The kept toolpath says it too when handed out again.
    assert_eq!(not_first(&findings(&mut s)).len(), 1);
    // Dragged before the side probe: nothing to say, though the toolpath is kept.
    run(&mut s, "cam.operation.move", json!({"operation": angle, "before": side}));
    assert!(not_first(&findings(&mut s)).is_empty());
    // The side probe after it is never named.
    let g = run(&mut s, "cam.operation.generate", json!({"operation": side}));
    let f: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
    assert!(not_first(&f).is_empty(), "{f:?}");
}

/// A toolpath made in one setup is not shown once its operation is dragged to a setup with
/// another zero (Verify Vera, on #220): the setup is part of what the toolpath was made from.
#[test]
fn a_toolpath_goes_stale_when_its_operation_moves_to_another_setup() {
    let (mut s, setup) = plate();
    let engrave = json!({"kind": "three_axis", "strategy": "engrave", "content": {"content": "text", "text": "I"}, "start": [5.0, 5.0], "top": 20.0,
        "face": null, "height": 4.0, "depth": 0.2, "angle": 0.0, "clearance": 2.0, "sharp_corners": false});
    let op = add_op(&mut s, &setup, engrave);
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(shown_toolpaths(&s).iter().any(|t| t.operation == op));
    let lower = run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 20, "part_bodies": ["Part"], "wcs": {"origin_at": {"at": "stock", "x": "min", "y": "min", "z": "min"}}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    run(&mut s, "cam.operation.move", json!({"operation": op, "setup": lower}));
    assert!(!shown_toolpaths(&s).iter().any(|t| t.operation == op), "the old toolpath is not shown for the moved operation");
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(shown_toolpaths(&s).iter().any(|t| t.operation == op && t.setup == lower), "made again, it is shown in its new setup");
}

#[test]
fn a_zero_whose_picks_have_moved_rides_every_toolpath_as_a_finding_that_holds_post() {
    let (mut s, setup) = plate();
    // Zero on the stock's top corner: 2 mm outside the part in X and Y, 1 mm above it.
    let corner = json!([{"on": "stock", "geometry": {"kind": "point", "name": "-x-y+z"}}]);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "wcs": {"origin_at": {"at": "picks", "picks": corner}}}));
    assert_eq!(s.doc.manufacture.setups[0].wcs.origin, [-2.0, -2.0, 21.0]);
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(-1.0, -6.0)}));
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert_eq!(g["generated"][0]["findings"], json!([]), "the picks still give the zero");

    // The stock grows to 5 mm a side. Zero stays where it was stored; the corner it was picked
    // on is now 3 mm away in X and in Y, and every toolpath of the setup says so.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "stock_around": {"side": 5.0, "top": 1.0, "bottom": 0.0}}));
    assert_eq!(s.doc.manufacture.setups[0].wcs.origin, [-2.0, -2.0, 21.0]);
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let found = &g["generated"][0]["findings"];
    assert_eq!(found.as_array().map(Vec::len), Some(1), "{found}");
    assert_eq!(found[0]["kind"], json!("zero_picks_moved"));
    assert!((found[0]["by"].as_f64().unwrap() - 18.0_f64.sqrt()).abs() < 1e-9, "{found}");
    // A kept toolpath handed out again carries it too, and the kind holds Post.
    let again = run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    assert_eq!(again["generated"][0]["reused"], json!(true));
    let kept: Vec<Finding> = serde_json::from_value(again["generated"][0]["findings"].clone()).unwrap();
    assert!(matches!(&kept[..], [Finding { kind: k @ FindingKind::ZeroPicksMoved { why, .. }, .. }] if why.is_empty() && k.holds_post()), "{kept:?}");

    // Zero set again from the same picks: it moves to the corner, and the finding is gone.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "wcs": {"origin_at": {"at": "picks", "picks": corner}}}));
    assert_eq!(s.doc.manufacture.setups[0].wcs.origin, [-5.0, -5.0, 21.0]);
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert_eq!(g["generated"][0]["findings"], json!([]));
    // Picks dropped by typing a zero: nothing left to compare, nothing held.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}));
    assert_eq!(run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0]["findings"][0]["kind"], json!("zero_picks_moved"));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "wcs": {"origin": [-5.0, -5.0, 21.0]}}));
    assert_eq!(run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0]["findings"], json!([]));
}

/// The edge of Part all of whose points `on` takes.
fn edge_where(s: &Session, on: impl Fn(&Vec3) -> bool) -> String {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::edge_names(b);
    let edges = b.body.edge_faces_and_points();
    let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(&on)).expect("the edge");
    format_geometry_ref("Part", &names[i])
}

/// George (2026-12-07): chamfer picks at several heights were all cut at the first pick's. The
/// hole's top edge (Z 20) and an edge of the pocket floor (Z 15) in one chamfer: each loop
/// reaches the strategy with its own height.
#[test]
fn a_chamfer_picked_at_two_heights_keeps_each_loop_at_its_own() {
    let (s, _) = plate();
    let rim =
        edge_where(&s, |p: &Vec3| (((p.x - 45.0).det_powi(2) + (p.y - 20.0).det_powi(2)).sqrt() - 3.0).abs() < 1e-6 && (p.z - 20.0).abs() < 1e-6);
    let floor = edge_where(&s, |p: &Vec3| (p.z - 15.0).abs() < 1e-9 && (p.y - 10.0).abs() < 1e-9);
    let st = s.world_state().unwrap();
    let su = &s.doc.manufacture.setups[0];
    let frame = Frame::of_wcs(&su.wcs).unwrap();
    let strategy: Strategy =
        serde_json::from_value(json!({"strategy": "chamfer2d", "edges": [rim, floor], "width": 0.5, "tip_offset": 0.5})).unwrap();
    let (g, _, left) = geometry(&st, su, &frame, &strategy, None).unwrap();
    assert!(left.is_empty(), "{left:?}");
    // The hole's rim is cut from inside it, so it is an opening; the pocket's floor is an area.
    assert_eq!((g.regions.len(), g.openings.len()), (1, 1), "{:?} {:?}", g.regions, g.openings);
    assert_eq!((g.region_tops.len(), g.opening_tops.len()), (1, 1));
    // The two picks 5 apart, as on the part (the heights are in the setup's frame).
    assert!((g.opening_tops[0] - g.region_tops[0] - 5.0).abs() < 1e-9, "{:?} {:?}", g.opening_tops, g.region_tops);
}

#[test]
fn a_chamfer_on_a_picked_hole_edge_runs_inside_the_hole() {
    let (mut s, setup) = plate();
    let mut mill = end_mill("T2");
    mill["kind"] = json!("chamfer_mill");
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    // The Ø6 hole's top edge, round (45, 20) at the plate's top.
    let edge = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let edges = b.body.edge_faces_and_points();
        let on_rim = |p: &Vec3| (p.z - 20.0).abs() < 1e-9 && (((p.x - 45.0).det_powi(2) + (p.y - 20.0).det_powi(2)).sqrt() - 3.0).abs() < 1e-6;
        let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(on_rim)).expect("the hole's top edge");
        format_geometry_ref("Part", &names[i])
    };
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T2", "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0,
               "kind": {"kind": "three_axis", "strategy": "chamfer2d", "edges": [edge], "width": 0.5, "tip_offset": 0.5}}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(made["generated"][0]["findings"].as_array().unwrap().is_empty(), "{made}");
    // Every cutting move below the top is inside the hole (the chamfer is its rim, cut from
    // inside), not round it on the top face.
    let cuts: Vec<Move> =
        moves_of(&mut s, &op).into_iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < 20.0 - 1e-6).collect();
    assert!(!cuts.is_empty());
    for m in &cuts {
        let r = ((m.to[0] - 45.0).det_powi(2) + (m.to[1] - 20.0).det_powi(2)).sqrt();
        assert!(r < 3.0, "{m:?} at {r} from the hole's centre");
    }
}

#[test]
fn edge_points_a_hair_off_their_loop_still_lie_on_it() {
    // A 60 x 20 side face's outline; the edge along its bottom read back with 1e-13 mm of noise
    // either way, as on George's plate.
    let v = |x: f64, y: f64| Vec2::new(x, y);
    let line = |a: Vec2, b: Vec2| Seg2::Line { a, b };
    let outer = Loop2 {
        segs: vec![
            line(v(0.0, 0.0), v(60.0, 0.0)),
            line(v(60.0, 0.0), v(60.0, 20.0)),
            line(v(60.0, 20.0), v(0.0, 20.0)),
            line(v(0.0, 20.0), v(0.0, 0.0)),
        ],
    };
    let alone = Region2 { outer, holes: Vec::new() };
    for noise in [1e-13, -1e-13] {
        assert!(edge_on_loop(&alone, &[v(0.0, noise), v(60.0, -noise)]), "{noise}");
        assert!(edge_on_loop(&alone, &[v(60.0 + noise, 0.0), v(60.0 - noise, 20.0)]), "{noise}");
    }
    // An edge off the outline (a line across the face, or a step 0.01 away) is not on it.
    assert!(!edge_on_loop(&alone, &[v(10.0, 10.0), v(50.0, 10.0)]));
    assert!(!edge_on_loop(&alone, &[v(10.0, 0.01), v(50.0, 0.01)]));
}

/// The edge of `Part` whose read points all pass `on`.
fn part_edge(s: &Session, on: impl Fn(&Vec3) -> bool) -> String {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::edge_names(b);
    let edges = b.body.edge_faces_and_points();
    let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(&on)).expect("the edge");
    format_geometry_ref("Part", &names[i])
}

#[test]
fn a_chamfer_picked_by_the_bottom_edge_of_a_modelled_chamfer_follows_the_sharp_edge_it_replaced() {
    let (mut s, setup) = plate();
    // 1 mm chamfers round the plate's top and 0.5 mm round the Ø6 hole's rim, as on an imported
    // part.
    run(&mut s, "solid.chamfer", json!({"edges": [[30, 0, 20], [60, 20, 20], [30, 40, 20], [0, 20, 20]], "distance": 1, "body": "Part"}));
    run(&mut s, "solid.chamfer", json!({"edges": [[48, 20, 20]], "distance": 0.5, "body": "Part"}));
    let mut mill = end_mill("T2");
    mill["kind"] = json!("chamfer_mill");
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    let mut sixty = end_mill("T3");
    sixty["number"] = json!(3);
    sixty["kind"] = json!("chamfer_mill");
    sixty["tip_angle"] = json!(60f64.to_radians());
    run(&mut s, "cam.tools.add", json!({"tools": [mill, sixty]}));
    // The chamfers' bottom edges: along the front wall at z 19, round the hole at z 19.5.
    let front = part_edge(&s, |p| p.y.abs() < 1e-9 && (p.z - 19.0).abs() < 1e-9);
    let rim = part_edge(&s, |p| (p.z - 19.5).abs() < 1e-9 && (((p.x - 45.0).det_powi(2) + (p.y - 20.0).det_powi(2)).sqrt() - 3.0).abs() < 1e-6);
    let chamfer = |s: &mut Session, tool: &str, edges: Value| {
        run(
            s,
            "cam.operation.create",
            json!({"setup": setup, "tool": tool, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0,
                   "kind": {"kind": "three_axis", "strategy": "chamfer2d", "edges": edges, "width": 1.0, "tip_offset": 0.5}}),
        )["operation"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let op = chamfer(&mut s, "T2", json!([front, rim]));
    {
        let st = s.world_state().unwrap();
        let mfg = &s.doc.manufacture;
        let (si, oi) = mfg.find_operation(&op).unwrap();
        let su = &mfg.setups[si];
        let o = &su.operations[oi];
        let frame = Frame::of_operation(&su.wcs, o).unwrap();
        let OperationKind::ThreeAxis(strategy) = &o.kind else { panic!("a three-axis operation") };
        let (g, _, findings) = geometry(&st, su, &frame, strategy, None).unwrap();
        assert!(findings.is_empty(), "{findings:?}");
        // Cut at the chamfer's top (the plate's top), round the walls' outline: the plate's
        // 60 x 40 outline and, from inside, the Ø6 hole.
        assert_eq!(g.top, Some(20.0));
        assert_eq!((g.regions.len(), g.openings.len()), (1, 1), "{g:?}");
        let bounds = |r: &Region2| {
            let pts: Vec<Vec2> = r.outer.segs.iter().filter_map(|sg| if let Seg2::Line { a, .. } = sg { Some(*a) } else { None }).collect();
            let xs = pts.iter().map(|p| p.x);
            let ys = pts.iter().map(|p| p.y);
            (xs.clone().fold(f64::MAX, f64::min), xs.fold(f64::MIN, f64::max), ys.clone().fold(f64::MAX, f64::min), ys.fold(f64::MIN, f64::max))
        };
        let (x0, x1, y0, y1) = bounds(&g.regions[0]);
        assert!(x0.abs() < 1e-9 && (x1 - 60.0).abs() < 1e-9 && y0.abs() < 1e-9 && (y1 - 40.0).abs() < 1e-9, "{:?}", g.regions[0]);
        let hole = &g.openings[0].outer.segs;
        assert!(
            hole.iter().all(|sg| matches!(sg, Seg2::Arc { center, radius, .. } if (center.x - 45.0).abs() < 1e-9 && (center.y - 20.0).abs() < 1e-9 && (radius - 3.0).abs() < 1e-9)),
            "{hole:?}"
        );
        // The modelled chamfers' widths across the top, which the operation's width is cut past
        // (George, 2026-12-22, like Fusion): 1 round the plate, 0.5 round the hole.
        assert!(g.region_chamfers.len() == 1 && (g.region_chamfers[0] - 1.0).abs() < 1e-9, "{:?}", g.region_chamfers);
        assert!(g.opening_chamfers.len() == 1 && (g.opening_chamfers[0] - 0.5).abs() < 1e-9, "{:?}", g.opening_chamfers);
    }
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    // Exactly the note that Width is cut past the model, once a height: 1 mm past the plate's
    // 1 mm chamfer is 2 mm from the sharp edge, and past the hole's 0.5 mm one 1.5 mm (Verify Vera
    // on #661). Nothing asks for Width to be confirmed: a command that leaves `past_model` out
    // means past the model.
    let past = |made: &Value| {
        let found: Vec<Finding> = serde_json::from_value(made["generated"][0]["findings"].clone()).unwrap();
        let mut whole: Vec<f64> = found
            .iter()
            .map(|f| match &f.kind {
                FindingKind::Note { text, lengths } if text == solidcraft_cam_toolpath::PAST_MODELLED_NOTE && lengths.len() == 2 => {
                    assert!((lengths[0] - 1.0).abs() < 1e-9, "{made}");
                    lengths[1]
                }
                _ => panic!("another finding: {made}"),
            })
            .collect();
        whole.sort_by(f64::total_cmp);
        whole
    };
    assert!(matches!(past(&made)[..], [a, b] if (a - 1.5).abs() < 1e-9 && (b - 2.0).abs() < 1e-9), "{made}");
    // A 60° mill on a 45° chamfer is said, not refused.
    let other = chamfer(&mut s, "T3", json!([front]));
    let made = run(&mut s, "cam.operation.generate", json!({"operation": other}));
    let said = made["generated"][0]["findings"].to_string();
    assert!(said.contains("45.0° from vertical") && said.contains("this 60° chamfer mill cuts 30.0°") && said.contains("Simulate"), "{said}");
    // The same on the hole's countersink (a cone round the tool axis), whose half angle the engine
    // reads from the cone itself (Verify Vera on #654): no angle note with the 90° mill (above,
    // picked with the plate), one with the 60°.
    let sink = chamfer(&mut s, "T3", json!([rim]));
    let made = run(&mut s, "cam.operation.generate", json!({"operation": sink}));
    let said = made["generated"][0]["findings"].to_string();
    assert!(said.contains("45.0° from vertical") && said.contains("this 60° chamfer mill cuts 30.0°"), "{said}");
    let alone = chamfer(&mut s, "T2", json!([rim]));
    let made = run(&mut s, "cam.operation.generate", json!({"operation": alone}));
    assert!(matches!(past(&made)[..], [a] if (a - 1.5).abs() < 1e-9), "{made}");
}

/// Each hole a drill operation on `holes` reads: (top, depth).
fn drilled(s: &Session, holes: &[String], chamfer: bool) -> std::result::Result<Vec<(f64, f64)>, String> {
    use solidcraft_doc::manufacture::model::{DrillCycle, HoleChamfer};
    let st = s.world_state().unwrap();
    let su = &s.doc.manufacture.setups[0];
    let frame = Frame::of_wcs(&su.wcs).unwrap();
    let strategy = Strategy::Drill {
        holes: holes.to_vec(),
        cycle: DrillCycle::Drill { dwell_s: 0.0 },
        chamfer: chamfer.then_some(HoleChamfer::Width { width: 0.5 }),
    };
    let (g, used, left) = geometry(&st, su, &frame, &strategy, Some(&serde_json::from_value::<Tool>(end_mill("T1")).unwrap()))?;
    assert!(used.iter().all(|b| b == "Part"));
    // A pick left out is told by its finding's words.
    let whys: Vec<String> =
        left.iter().filter_map(|f| if let FindingKind::PickLeftOut { why, .. } = &f.kind { Some(why.clone()) } else { None }).collect();
    if !whys.is_empty() {
        return Err(whys.join("; "));
    }
    Ok(g.holes.iter().map(|h| ((h.top * 1e9).round() / 1e9, (h.depth * 1e9).round() / 1e9)).collect())
}

/// Sam (2026-12-10): a thread mill on a picked hole said there was no geometry to cut. The hole
/// (by its wall or its top edge) reaches the strategy as a thread hole with its diameter, and
/// Generate threads it.
#[test]
fn a_thread_mill_reads_the_picked_hole_by_its_wall_or_top_edge() {
    let (mut s, setup) = plate();
    let wall = hole_face(&s);
    let rim =
        edge_where(&s, |p: &Vec3| (((p.x - 45.0).det_powi(2) + (p.y - 20.0).det_powi(2)).sqrt() - 3.0).abs() < 1e-6 && (p.z - 20.0).abs() < 1e-6);
    for pick in [&wall, &rim] {
        let st = s.world_state().unwrap();
        let su = &s.doc.manufacture.setups[0];
        let frame = Frame::of_wcs(&su.wcs).unwrap();
        let strategy: Strategy = serde_json::from_value(json!({"strategy": "thread_mill", "holes": [pick], "internal": true, "pitch": 1.0})).unwrap();
        let (g, used, left) = geometry(&st, su, &frame, &strategy, Some(&serde_json::from_value::<Tool>(end_mill("T1")).unwrap())).unwrap();
        assert!(g.holes.is_empty() && used == ["Part"] && left.is_empty(), "{left:?}");
        let [t] = g.threads.as_slice() else { panic!("{:?}", g.threads) };
        assert!(
            (t.at.x - 45.0).det_hypot(t.at.y - 20.0) < 1e-9
                && (t.top - 20.0).abs() < 1e-9
                && (t.depth - 10.0).abs() < 1e-9
                && (t.diameter - 6.0).abs() < 1e-9,
            "{t:?}"
        );
    }
    // Through Generate with a 4 mm single-tooth thread mill: helical moves inside the hole.
    let mut mill = end_mill("T2");
    mill["number"] = json!(2);
    mill["kind"] = json!("thread_mill");
    mill["diameter"] = json!(4.0);
    mill["shaft_diameter"] = json!(4.0);
    mill["thread_pitch"] = json!(1.0);
    mill["profile_angle"] = json!(std::f64::consts::PI / 3.0);
    mill["thread_teeth"] = json!(1);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    // With the major given: only the note naming the feed at the tool's center, 300 x (7 - 4) / 7.
    // Without it, the major is the hole plus twice the 60° depth, and the hole says so (Verify
    // Vera on #437: a hole modelled at the thread size would be cut oversize).
    let threaded = |s: &mut Session, major: Option<f64>| {
        let mut kind = json!({"kind": "three_axis", "strategy": "thread_mill", "holes": [wall], "internal": true, "pitch": 1.0});
        if let Some(m) = major {
            kind["major_diameter"] = json!(m);
        }
        let op = run(
            s,
            "cam.operation.create",
            json!({"setup": setup, "tool": "T2", "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 300.0, "plunge_feed": 100.0}),
        )["operation"]
            .as_str()
            .unwrap()
            .to_string();
        let g = run(s, "cam.operation.generate", json!({"operation": op}));
        let findings: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        (moves_of(s, &op), findings)
    };
    let (moves, findings) = threaded(&mut s, Some(7.0));
    assert!(
        matches!(&findings[..], [Finding { kind: FindingKind::Note { text, lengths }, .. }]
            if text.contains("center feeds at") && (lengths[0] - 900.0 / 7.0).abs() < 1e-9 && (lengths[1] - 300.0).abs() < 1e-9),
        "{findings:?}"
    );
    assert!(moves.iter().any(|m| matches!(m.kind, MoveKind::Arc { .. }) && (m.to[0] - 45.0).det_hypot(m.to[1] - 20.0) < 3.0), "{moves:?}");
    let (_, findings) = threaded(&mut s, None);
    let assumed: Vec<f64> = findings
        .iter()
        .filter_map(|f| match &f.kind {
            FindingKind::Note { text, lengths } if text.contains("tap drill") => {
                assert!((f.at[0] - 45.0).abs() < 1e-9 && (f.at[1] - 20.0).abs() < 1e-9, "{f:?}");
                lengths.first().copied()
            }
            _ => None,
        })
        .collect();
    let depth = solidcraft_cam_toolpath::thread::INTERNAL_DEPTH_PER_PITCH;
    assert!(matches!(assumed.as_slice(), [m] if (m - (6.0 + 2.0 * depth)).abs() < 1e-9), "{findings:?}");
}

/// George (2026-12-07): a drill that chamfers holes takes a hole's round top edge as well as its
/// wall, and over a modelled countersink sizes the chamfer at the top face.
#[test]
fn a_drill_takes_a_holes_round_top_edge_and_a_chamfering_drill_reads_a_modelled_countersinks_top() {
    let (mut s, _) = plate();
    let wall = hole_face(&s);
    let ring =
        |r: f64, z: f64| move |p: &Vec3| (((p.x - 45.0).det_powi(2) + (p.y - 20.0).det_powi(2)).sqrt() - r).abs() < 1e-6 && (p.z - z).abs() < 1e-6;
    let rim = edge_where(&s, ring(3.0, 20.0));
    // The Ø6 hole, 10 deep from the top at 20, whether its wall or its top edge is picked.
    assert_eq!(drilled(&s, std::slice::from_ref(&wall), false), Ok(vec![(20.0, 10.0)]));
    assert_eq!(drilled(&s, std::slice::from_ref(&rim), false), Ok(vec![(20.0, 10.0)]));
    assert_eq!(drilled(&s, std::slice::from_ref(&rim), true), Ok(vec![(20.0, 10.0)]));
    // A straight edge is not a hole.
    let front = edge_where(&s, |p| p.y.abs() < 1e-9 && (p.z - 20.0).abs() < 1e-9);
    assert!(drilled(&s, &[front], true).unwrap_err().contains("not round"));
    // A 0.5 mm countersink modelled on the rim: the wall now starts 0.5 lower.
    run(&mut s, "solid.chamfer", json!({"edges": [[48, 20, 20]], "distance": 0.5, "body": "Part"}));
    let wall = hole_face(&s);
    let top_rim = edge_where(&s, ring(3.5, 20.0));
    let low_rim = edge_where(&s, ring(3.0, 19.5));
    // Plain drilling starts at the wall; a chamfering drill at the top face the countersink
    // meets, picked by the wall or by either rim.
    assert_eq!(drilled(&s, std::slice::from_ref(&wall), false), Ok(vec![(19.5, 9.5)]));
    assert_eq!(drilled(&s, std::slice::from_ref(&wall), true), Ok(vec![(20.0, 10.0)]));
    assert_eq!(drilled(&s, std::slice::from_ref(&top_rim), true), Ok(vec![(20.0, 10.0)]));
    assert_eq!(drilled(&s, std::slice::from_ref(&low_rim), false), Ok(vec![(19.5, 9.5)]));
    assert_eq!(drilled(&s, std::slice::from_ref(&low_rim), true), Ok(vec![(20.0, 10.0)]));
    // The blind hole's bottom rim is not its top (Vera, on #270).
    let bottom_rim = edge_where(&s, ring(3.0, 10.0));
    assert!(drilled(&s, &[bottom_rim], false).unwrap_err().contains("not the hole's top edge"));
    // A through hole, chamfered at its exit: neither its exit rim nor the exit chamfer's outer
    // edge is its top.
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 2, "height": 20, "base": [5, 35, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    run(&mut s, "solid.chamfer", json!({"edges": [[7, 35, 0]], "distance": 0.5, "body": "Part"}));
    let through =
        |r: f64, z: f64| move |p: &Vec3| (((p.x - 5.0).det_powi(2) + (p.y - 35.0).det_powi(2)).sqrt() - r).abs() < 1e-6 && (p.z - z).abs() < 1e-6;
    let exit = edge_where(&s, through(2.0, 0.5));
    let exit_outer = edge_where(&s, through(2.5, 0.0));
    let entry = edge_where(&s, through(2.0, 20.0));
    assert!(drilled(&s, &[exit], false).unwrap_err().contains("not the hole's top edge"));
    assert!(drilled(&s, &[exit_outer], true).unwrap_err().contains("not the hole's top edge"));
    assert_eq!(drilled(&s, &[entry], true), Ok(vec![(20.0, 19.5)]));
    // A stepped hole whose step is a taper: Ø8 down to 15, a cone to Ø4 at 13, Ø4 down to 5. The
    // cone meets two walls round one axis. The rim where it meets the small bore is that bore's
    // top (carried up the taper for a chamfering drill); the rim where it meets the big bore is
    // not the big bore's top.
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 4, "height": 5, "base": [52, 8, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    run(
        &mut s,
        "solid.cone",
        json!({"radius": 4, "top_radius": 2, "height": 2, "base": [52, 8, 15], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 2, "height": 8, "base": [52, 8, 13], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    let step =
        |r: f64, z: f64| move |p: &Vec3| (((p.x - 52.0).det_powi(2) + (p.y - 8.0).det_powi(2)).sqrt() - r).abs() < 1e-6 && (p.z - z).abs() < 1e-6;
    let small_top = edge_where(&s, step(2.0, 13.0));
    let taper_top = edge_where(&s, step(4.0, 15.0));
    assert_eq!(drilled(&s, std::slice::from_ref(&small_top), false), Ok(vec![(13.0, 8.0)]));
    assert_eq!(drilled(&s, std::slice::from_ref(&small_top), true), Ok(vec![(15.0, 10.0)]));
    assert!(drilled(&s, &[taper_top], true).unwrap_err().contains("not the hole's top edge"));
}

#[test]
fn one_operations_stop_stops_it_alone() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let a = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let b = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 16.0)}));
    let stops = [AtomicBool::new(true), AtomicBool::new(false)];
    let done = begin_generate_operations(&s, &[a.clone(), b.clone()]).unwrap().run_each(&stops, &|_, _| {});
    assert_eq!(done.stopped, vec![a.clone()]);
    let made = done.answer.unwrap();
    assert_eq!(made["generated"][0]["operation"], json!(b), "{made}");
    assert!(shown_toolpaths(&s).iter().all(|t| t.operation != a));
}

#[test]
fn only_operations_generated_before_and_now_out_of_date_are_made_again_live() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let made = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let never = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 16.0)}));
    run(&mut s, "cam.operation.generate", json!({"operation": made}));
    assert!(out_of_date_operations(&s).is_empty(), "made is current; never was never generated");
    // Live updates also make what was never generated: a design opened from a file has none.
    assert_eq!(operations_without_toolpath(&s), vec![never.clone()]);
    run(&mut s, "cam.operation.update", json!({"operation": made, "cutting_feed": 1200.0}));
    assert_eq!(out_of_date_operations(&s), vec![made.clone()]);
    let done = begin_generate_operations(&s, &[made.clone(), "gone".into()]).unwrap().run(&AtomicBool::new(false), &|_, _| {});
    assert!(done.answer.is_ok() && done.stopped.is_empty());
    assert!(out_of_date_operations(&s).is_empty());
    assert_eq!(run(&mut s, "cam.operation.generate", json!({"operation": made}))["generated"][0]["reused"], json!(true));
    assert!(begin_generate_operations(&s, &["gone".into()]).is_err());
    let _ = never;
}

#[test]
fn an_out_of_date_toolpath_stays_drawn_until_its_new_one_is_made_but_never_a_drafts() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    assert!(out_of_date_toolpaths(&s).is_empty(), "never generated: nothing to draw");
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let old = shown_toolpaths(&s);
    assert!(out_of_date_toolpaths(&s).is_empty(), "current: drawn as usual");
    // An open form's draft with other values is made, then the saved operation goes out of date:
    // the last saved toolpath is the one drawn, faded, never the draft's.
    let saved = s.doc.manufacture.find_operation(&op).map(|(si, oi)| s.doc.manufacture.setups[si].operations[oi].clone()).unwrap();
    let mut draft = saved.clone();
    draft.cutting_feed = 1100.0;
    let done = begin_generate_draft(&s, &setup, &draft).unwrap().run(&AtomicBool::new(false), &|_, _| {});
    assert!(done.answer.is_ok(), "{:?}", done.answer.err());
    run(&mut s, "cam.operation.update", json!({"operation": op, "cutting_feed": 1200.0}));
    assert!(shown_toolpaths(&s).is_empty());
    let stale = out_of_date_toolpaths(&s);
    assert_eq!(stale.len(), 1);
    assert!(stale[0].operation == op && Arc::ptr_eq(&stale[0].paths, &old[0].paths), "the saved toolpath, not the draft's");
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(out_of_date_toolpaths(&s).is_empty(), "made again: drawn as usual");
}

#[test]
fn a_draft_that_ok_saved_is_the_toolpath_drawn_once_out_of_date() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let saved = s.doc.manufacture.find_operation(&op).map(|(si, oi)| s.doc.manufacture.setups[si].operations[oi].clone()).unwrap();
    let mut draft = saved.clone();
    draft.cutting_feed = 1100.0;
    let done = begin_generate_draft(&s, &setup, &draft).unwrap().run(&AtomicBool::new(false), &|_, _| {});
    assert!(done.answer.is_ok(), "{:?}", done.answer.err());
    let drafted = shown_draft(&s, &setup, &draft).unwrap();
    // OK saves the form's values: the draft's toolpath is the operation's.
    run(&mut s, "cam.operation.update", json!({"operation": op, "cutting_feed": 1100.0}));
    assert!(shown_toolpaths(&s).iter().any(|t| t.operation == op && Arc::ptr_eq(&t.paths, &drafted.paths)));
    // Out of date again: the OK'd toolpath is the one drawn faded, not the one before it.
    run(&mut s, "cam.operation.update", json!({"operation": op, "cutting_feed": 1200.0}));
    let stale = out_of_date_toolpaths(&s);
    assert_eq!(stale.len(), 1);
    assert!(Arc::ptr_eq(&stale[0].paths, &drafted.paths), "the OK'd draft's toolpath");
}

#[test]
fn an_open_forms_draft_is_made_without_touching_the_design_and_ok_reuses_it() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let saved = s.doc.manufacture.find_operation(&op).map(|(si, oi)| s.doc.manufacture.setups[si].operations[oi].clone()).unwrap();
    // The form changes the feed: nothing made for it yet.
    let mut draft = saved.clone();
    draft.cutting_feed = 1200.0;
    assert!(shown_draft(&s, &setup, &draft).is_none());
    let revision = s.doc_revision();
    let done = begin_generate_draft(&s, &setup, &draft).unwrap().run(&AtomicBool::new(false), &|_, _| {});
    assert!(done.answer.is_ok(), "{:?}", done.answer.err());
    // Shown for the form; the design and the saved operation's toolpath are untouched.
    assert!(shown_draft(&s, &setup, &draft).is_some_and(|t| t.operation == op && !t.paths.is_empty()));
    assert_eq!(s.doc_revision(), revision);
    assert!(shown_toolpaths(&s).is_empty(), "the saved operation is not made by its draft");
    assert!(shown_draft(&s, &setup, &saved).is_none());
    // OK saves the same values: the draft's toolpath is the operation's, not made again.
    run(&mut s, "cam.operation.update", json!({"operation": op, "cutting_feed": 1200.0}));
    assert_eq!(run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0]["reused"], json!(true));
    // A new operation's draft (id "draft") is made the same way, and the design has no such operation.
    let mut new = draft.clone();
    new.id = "draft".into();
    new.name = String::new();
    let done = begin_generate_draft(&s, &setup, &new).unwrap().run(&AtomicBool::new(false), &|_, _| {});
    assert!(done.answer.is_ok(), "{:?}", done.answer.err());
    assert!(shown_draft(&s, &setup, &new).is_some());
    assert!(s.doc.manufacture.find_operation("draft").is_none());
    // A stopped draft keeps nothing.
    new.cutting_feed = 900.0;
    let done = begin_generate_draft(&s, &setup, &new).unwrap().run(&AtomicBool::new(true), &|_, _| {});
    assert_eq!(done.stopped, vec!["draft".to_string()]);
    assert!(shown_draft(&s, &setup, &new).is_none());
}

/// Two pockets on the plate, at different depths.
fn two_pockets(s: &mut Session, setup: &str) -> (String, String) {
    let floor = floor_face(s);
    let a = add_op(s, setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let b = add_op(s, setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 16.0)}));
    (a, b)
}

#[test]
fn a_setup_made_side_by_side_is_the_same_as_its_operations_made_one_at_a_time() {
    let (mut s, setup) = plate();
    let (a, b) = two_pockets(&mut s, &setup);
    let made = run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let order: Vec<&str> = made["generated"].as_array().unwrap().iter().map(|g| g["operation"].as_str().unwrap()).collect();
    assert_eq!(order, [a.as_str(), b.as_str()], "listed in program order: {made}");
    let together = [moves_of(&mut s, &a), moves_of(&mut s, &b)];
    // The same design again, each operation made alone.
    let (mut s, setup) = plate();
    let (a, b) = two_pockets(&mut s, &setup);
    for op in [&a, &b] {
        run(&mut s, "cam.operation.generate", json!({"operation": op}));
    }
    assert_eq!(together, [moves_of(&mut s, &a), moves_of(&mut s, &b)]);
}

#[test]
fn a_generate_job_off_the_window_thread_makes_what_the_command_makes_and_says_when_each_is_done() {
    let (mut s, setup) = plate();
    let (a, b) = two_pockets(&mut s, &setup);
    let job = begin_generate(&s, &json!({"setup": setup})).unwrap();
    assert_eq!(job.operations(), [a, b]);
    let seen = std::sync::Mutex::new(Vec::new());
    let stop = AtomicBool::new(false);
    let done = std::thread::scope(|scope| scope.spawn(|| job.run(&stop, &|i, f| seen.lock().unwrap().push((i, f)))).join().unwrap());
    assert!(done.stopped.is_empty());
    let answer = done.answer.unwrap();
    assert_eq!(answer["generated"].as_array().unwrap().len(), 2, "{answer}");
    let mut seen = seen.into_inner().unwrap();
    seen.sort_by_key(|(i, _)| *i);
    assert_eq!(seen, [(0, 1.0), (1, 1.0)]);
    // What the worker made is the session's own: the command now takes it unchanged.
    let again = run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    assert!(again["generated"].as_array().unwrap().iter().all(|g| g["reused"] == true), "{again}");
}

#[test]
fn a_stopped_generate_makes_nothing_more_and_keeps_no_failure() {
    let (mut s, setup) = plate();
    let (a, b) = two_pockets(&mut s, &setup);
    let done = begin_generate(&s, &json!({"setup": setup})).unwrap().run(&AtomicBool::new(true), &|_, _| {});
    assert_eq!(done.stopped, [a.clone(), b]);
    let answer = done.answer.unwrap();
    assert!(answer["generated"].as_array().unwrap().is_empty() && answer["failed"].as_array().unwrap().is_empty(), "{answer}");
    // Nothing was kept, so the next generate makes it.
    assert_eq!(run(&mut s, "cam.operation.generate", json!({"operation": a}))["generated"][0]["reused"], false);
    // A refused ask is refused before any thread starts.
    assert!(begin_generate(&s, &json!({"operation": "nope"})).is_err());
}

#[test]
fn a_change_made_while_a_generate_runs_is_never_shown_the_old_toolpath() {
    let (mut s, setup) = plate();
    let (a, _) = two_pockets(&mut s, &setup);
    let job = begin_generate(&s, &json!({"operation": a})).unwrap();
    // The operation changes in the window's session while the worker still has the old one.
    run(&mut s, "cam.operation.update", json!({"operation": a, "cutting_feed": 1200.0}));
    let done = job.run(&AtomicBool::new(false), &|_, _| {});
    assert_eq!(done.answer.unwrap()["generated"][0]["operation"], a.as_str());
    // The worker's toolpath is of the old operation: the session does not take it.
    assert!(refused(&mut s, "cam.toolpath", json!({"operation": a})).contains("generate it first"));
    assert_eq!(run(&mut s, "cam.operation.generate", json!({"operation": a}))["generated"][0]["reused"], false);
}

/// George (2026-12-07): a hole chamfered by a Drill op picked by its top edge. The wall's
/// diameter reaches the strategy, so a chamfer width is measured from it: a 0.5 chamfer on the
/// Ø6 hole is 7 across, 3.5 deep for a sharp 90° chamfer mill, from the top at 20.
#[test]
fn a_drill_chamfer_picked_by_the_rim_plunges_as_deep_as_the_width_needs() {
    let (mut s, setup) = plate();
    let mut mill = end_mill("T2");
    mill["kind"] = json!("chamfer_mill");
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let rim = edge_where(&s, |p| (((p.x - 45.0).det_powi(2) + (p.y - 20.0).det_powi(2)).sqrt() - 3.0).abs() < 1e-6 && (p.z - 20.0).abs() < 1e-6);
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T2", "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0,
               "kind": {"kind": "three_axis", "strategy": "drill", "holes": [rim], "cycle": {"cycle": "drill", "dwell_s": 0.0},
                        "chamfer": {"by": "width", "width": 0.5}}}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(made["generated"][0]["findings"].as_array().unwrap().is_empty(), "{made}");
    let cycles: Vec<(f64, f64)> = moves_of(&mut s, &op)
        .into_iter()
        .filter_map(|m| match m.kind {
            MoveKind::Cycle { depth, .. } => Some((m.to[2], depth)),
            _ => None,
        })
        .collect();
    assert_eq!(cycles.len(), 1, "{cycles:?}");
    assert!((cycles[0].0 - 20.0).abs() < 1e-9 && (cycles[0].1 - 3.5).abs() < 1e-9, "{cycles:?}");
}

/// Verify Vera on #283: one hole picked by an edge that is not its top (a through hole's exit
/// rim) is left out, red, and every other hole is still drilled (George's go-through rule).
#[test]
fn a_drill_op_leaves_out_only_a_hole_it_cannot_read_and_drills_the_rest() {
    let (mut s, setup) = plate();
    let wall = hole_face(&s);
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 2, "height": 20, "base": [5, 35, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    let exit = edge_where(&s, |p| (((p.x - 5.0).det_powi(2) + (p.y - 35.0).det_powi(2)).sqrt() - 2.0).abs() < 1e-6 && p.z.abs() < 1e-6);
    let op = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "drill", "holes": [wall, exit], "cycle": {"cycle": "drill", "dwell_s": 0.0}}),
    );
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
    assert!(
        found.iter().any(|f| matches!(&f.kind, FindingKind::PickLeftOut { pick, why } if *pick == exit && why.contains("not the hole's top edge"))
            && f.kind.holds_post()),
        "{found:?}"
    );
    let cycles: Vec<Move> = moves_of(&mut s, &op).into_iter().filter(|m| matches!(m.kind, MoveKind::Cycle { .. })).collect();
    assert_eq!(cycles.len(), 1, "the Ø6 hole is still drilled: {cycles:?}");
}

/// A toolpath's import findings: gap lines, "not compared", and whether the original is also on.
/// `cam.toolpath` reads only a current toolpath, so it is generated first.
fn import_kinds(s: &mut Session, op: &str) -> Vec<FindingKind> {
    run(s, "cam.operation.generate", json!({"operation": op}));
    let t: Toolpath = serde_json::from_value(run(s, "cam.toolpath", json!({"operation": op}))["toolpath"].clone()).unwrap();
    t.findings
        .into_iter()
        .map(|f| f.kind)
        .filter(|k| matches!(k, FindingKind::ImportGap { .. } | FindingKind::ImportNotCompared | FindingKind::ImportOriginalActive { .. }))
        .collect()
}

#[test]
fn a_rebuilt_operation_is_red_until_compared_and_while_its_original_is_also_on() {
    let (mut s, setup) = plate();
    let rebuilt = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    let original = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    let original_name = {
        let (si, oi) = s.doc.manufacture.find_operation(&original).unwrap();
        s.doc.manufacture.setups[si].operations[oi].name.clone()
    };
    let (si, oi) = s.doc.manufacture.find_operation(&rebuilt).unwrap();
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[si].operations[oi].imported = Some(solidcraft_doc::manufacture::model::ImportedFrom {
        source: "test exporter: Face".into(),
        original: Some(original.clone()),
        gaps: vec!["the source's cusp height has no Millmold setting".into()],
        compared: None,
    });
    let gap = FindingKind::ImportGap { text: "the source's cusp height has no Millmold setting".into() };
    let both_on = FindingKind::ImportOriginalActive { original: original_name };
    assert_eq!(import_kinds(&mut s, &rebuilt), vec![gap.clone(), FindingKind::ImportNotCompared, both_on]);
    // Every one shows red and still posts.
    let all = setup_toolpaths(&mut s, &setup).unwrap();
    assert!(all[0].1.findings.iter().filter(|f| matches!(f.kind, FindingKind::ImportNotCompared)).all(|f| f.kind.holds_post()));
    assert!(!all[0].1.moves.is_empty());
    // The original suppressed: only the rebuilt op cuts, so that finding goes; the rest stay.
    let (si, oi) = s.doc.manufacture.find_operation(&original).unwrap();
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[si].operations[oi].suppressed = true;
    assert_eq!(import_kinds(&mut s, &rebuilt), vec![gap.clone(), FindingKind::ImportNotCompared]);
    // The original deleted: nothing to compare with any more is not an error.
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[si].operations.retain(|o| o.id != original);
    assert_eq!(import_kinds(&mut s, &rebuilt), vec![gap, FindingKind::ImportNotCompared]);
    // An operation made here has none.
    let made_here = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    assert!(import_kinds(&mut s, &made_here).is_empty());
}

#[test]
fn a_gap_the_programmer_has_dealt_with_is_cleared_and_its_red_finding_goes() {
    let (mut s, setup) = plate();
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[si].operations[oi].imported = Some(solidcraft_doc::manufacture::model::ImportedFrom {
        source: "test exporter: Face".into(),
        original: None,
        gaps: vec!["first gap".into(), "second gap".into()],
        compared: None,
    });
    let gap = |text: &str| FindingKind::ImportGap { text: text.into() };
    assert_eq!(import_kinds(&mut s, &op), vec![gap("first gap"), gap("second gap"), FindingKind::ImportNotCompared]);
    run(&mut s, "cam.operation.update", json!({"operation": op, "clear_import_gaps": ["second gap"]}));
    assert_eq!(import_kinds(&mut s, &op), vec![gap("first gap"), FindingKind::ImportNotCompared]);
    // Only a line it holds; never on an operation made here.
    assert!(refused(&mut s, "cam.operation.update", json!({"operation": op, "clear_import_gaps": ["no such gap"]})).contains("no import gap"));
    let other = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    assert!(refused(&mut s, "cam.operation.update", json!({"operation": other, "clear_import_gaps": ["first gap"]})).contains("not rebuilt"));
}

#[test]
fn a_bore_round_an_open_slots_walls_comes_in_from_beside_the_stock() {
    // George 2026-12-16 (2-10865's OP50 slot runs off the part's side): a 14 wide slot 5 deep
    // cut through the plate's front (x 44..58, y 0..12) bores round its three walls and out
    // through its mouth, entered from beside the stock (2 mm round the plate): the 10 mm end
    // mill's centre stays 5 in from the side walls and comes down past y = -2 - 5.
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 14, "width": 13, "height": 6, "corner": [44, -1, 15], "operation": "cut", "targets": ["Part"]}));
    let wall = |s: &Session, nx: f64, ny: f64, at: f64| {
        face_named(
            s,
            move |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x * nx + normal.y * ny > 0.99 && ((nx.abs() > 0.5 && (point.x - at).abs() < 1e-9) || (ny.abs() > 0.5 && (point.y - at).abs() < 1e-9))),
        )
    };
    let picks = [wall(&s, 1.0, 0.0, 44.0), wall(&s, -1.0, 0.0, 58.0), wall(&s, 0.0, -1.0, 12.0)];
    let op = add_op_with(
        &mut s,
        &setup,
        "T1",
        json!({"kind": "three_axis", "strategy": "bore", "holes": picks, "internal": true, "passes": passes(20.0, 15.0)}),
    );
    let g = geometry_of(&s, &op).unwrap();
    assert!(g.bores.is_empty() && g.wall_loops.is_empty(), "{:?} {:?}", g.bores, g.wall_loops);
    assert_eq!(g.open_slots.len(), 1, "{:?}", g.open_slots);
    use solidcraft_math::prelude::*;
    let slot = &g.open_slots[0];
    assert_eq!(slot.walls.len(), 3);
    assert!(slot.out.dist(Vec2::new(0.0, -1.0)) < 1e-9, "{:?}", slot.out);
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(made["generated"][0]["stats"]["cutting_length"].as_f64().unwrap() > 0.0, "{made}");
    let moves = moves_of(&mut s, &op);
    assert!(moves.iter().any(|m| (m.to[2] - 15.0).abs() < 1e-9), "reaches the floor");
    let first_down = moves.iter().find(|m| m.to[2] < 20.0 - 1e-6 && !matches!(m.kind, MoveKind::Section { .. })).unwrap();
    assert!(first_down.to[1] <= -2.0 - 5.0 + 1e-6, "comes down beside the stock: {first_down:?}");
    for m in moves {
        if m.to[2] < 20.0 - 1e-6 && !matches!(m.kind, MoveKind::Section { .. }) {
            assert!((49.0 - 1e-6..=53.0 + 1e-6).contains(&m.to[0]) && m.to[1] <= 7.0 + 1e-6, "{m:?}");
        }
    }
}

#[test]
fn a_square_bosss_walls_picked_inside_are_a_boss_not_an_open_slot() {
    // Iggy 2026-12-16: walls on the part's outline are an open slot only when they and the mouth
    // close round air (a notch into the metal). A 10 x 10 boss on the plate's top: one side, or
    // two sides round its corner, picked in an inside bore are its outside, refused as a boss.
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 5, "corner": [40, 25, 20], "operation": "join", "targets": ["Part"]}));
    let wall = |s: &Session, nx: f64, ny: f64, at: f64| {
        face_named(
            s,
            move |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x * nx + normal.y * ny > 0.99 && ((nx.abs() > 0.5 && (point.x - at).abs() < 1e-9) || (ny.abs() > 0.5 && (point.y - at).abs() < 1e-9))),
        )
    };
    let side = wall(&s, 1.0, 0.0, 50.0);
    let corner = [side.clone(), wall(&s, 0.0, 1.0, 35.0)];
    for picks in [vec![side.clone()], corner.to_vec()] {
        let op = add_op_with(
            &mut s,
            &setup,
            "T1",
            json!({"kind": "three_axis", "strategy": "bore", "holes": picks, "internal": true, "passes": passes(25.0, 20.0)}),
        );
        let why = geometry_of(&s, &op).unwrap_err();
        assert!(why.contains("is a boss"), "{why}");
    }
}

#[test]
fn a_bore_round_a_pockets_picked_wall_ramps_round_the_whole_loop_of_its_walls() {
    // George 2026-12-16 ("ramp around it like Bore's helix"): one wall of the plate's 20 x 20
    // pocket picked in a Bore reads the whole loop of walls; the 10 mm end mill's centre stays
    // 5 in from each wall, rings stepped in by 4 from 5 (the wall less the tool's radius) to 9
    // (one more would leave no ring), the floor at 15.
    let (mut s, setup) = plate();
    let wall = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 10.0).abs() < 1e-9));
    let op = add_op_with(
        &mut s,
        &setup,
        "T1",
        json!({"kind": "three_axis", "strategy": "bore", "holes": [wall], "internal": true, "passes": passes(20.0, 15.0)}),
    );
    let g = geometry_of(&s, &op).unwrap();
    assert!(g.bores.is_empty(), "{:?}", g.bores);
    assert_eq!(g.wall_loops.len(), 1);
    use solidcraft_math::prelude::*;
    let area: f64 = g.wall_loops[0].outer.signed_area();
    assert!((area - 400.0).abs() < 1e-6, "{area}");
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(made["generated"][0]["stats"]["cutting_length"].as_f64().unwrap() > 0.0, "{made}");
    let moves = moves_of(&mut s, &op);
    assert!(moves.iter().any(|m| (m.to[2] - 15.0).abs() < 1e-9), "reaches the floor");
    for m in moves {
        if m.to[2] < 20.0 - 1e-6 && !matches!(m.kind, MoveKind::Section { .. }) {
            assert!((15.0 - 1e-6..=25.0 + 1e-6).contains(&m.to[0]) && (15.0 - 1e-6..=25.0 + 1e-6).contains(&m.to[1]), "{m:?}");
        }
    }
}

#[test]
fn a_contour_keeps_the_avoid_distance_off_a_clamp_body_unless_the_operation_ignores_it() {
    // The plate's front side contoured outside: the tool centre runs on y = -5. A clamp body
    // stands in front of the middle (x 20..40, y -20..-12, top 25), 7 mm off the path.
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 20, "width": 8, "height": 25, "corner": [20, -20, 0], "operation": "new", "body_name": "Clamp"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    let edge = front_bottom_edge(&s);
    let op = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(20.0, 0.0), "side": "outside"}),
    );
    let blocked = |s: &mut Session| {
        let g = run(s, "cam.operation.generate", json!({"operation": op}));
        let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        found
    };
    // The .100" default (5 + 2.54 > 7): the stretch by the clamp is left out and named, and no
    // cut below the clamp's top comes within it.
    let found = blocked(&mut s);
    assert!(found.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { fixture, .. } if fixture == "Clamp")), "{found:?}");
    for m in moves_of(&mut s, &op) {
        if matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < 25.0 && m.to[0] > 20.0 && m.to[0] < 40.0 {
            assert!(m.to[1] > -12.0 + 7.5 || m.to[1] < -20.0 - 7.5, "a cut at {:?}", m.to);
        }
    }
    // The operation's own 1 mm sideways (5 + 1 < 7): nothing is in the way.
    run(&mut s, "cam.operation.update", json!({"operation": op, "fixture_avoid": {"set": {"radial": 1.0, "axial": 1.0}}}));
    let found = blocked(&mut s);
    assert!(!found.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { .. })), "{found:?}");
    // Ignored: cut as if it were not there, and a note says so.
    run(&mut s, "cam.operation.update", json!({"operation": op, "fixture_avoid": {"set": null}, "fixtures_ignored": ["Clamp"]}));
    let found = blocked(&mut s);
    assert!(!found.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { .. })), "{found:?}");
    assert!(found.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("Clamp is ignored"))), "{found:?}");
}

/// Plan "Manual NC finish": a tool break check with no tool of its own checks the tool of the
/// operation before it; moved to the top of the setup it has none and says so (red), and moved
/// back it checks that tool again.
#[test]
fn a_tool_break_check_checks_the_tool_before_it_and_follows_a_move() {
    let (mut s, setup) = plate();
    let face = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    let check = json!({"kind": "three_axis", "strategy": "manual_nc", "action": "break_check", "tolerance": 0.254});
    let entry = run(&mut s, "cam.operation.create", json!({"setup": setup, "kind": check}))["operation"].as_str().unwrap().to_string();
    // `cam.toolpath` hands out only a current toolpath, so the entry is generated first.
    let checked = |s: &mut Session| {
        run(s, "cam.operation.generate", json!({"operation": entry}));
        match moves_of(s, &entry).first().map(|m| m.kind.clone()) {
            Some(MoveKind::Manual { action: solidcraft_doc::manufacture::model::ManualAction::BreakCheck { tool, .. } }) => tool,
            k => panic!("{k:?}"),
        }
    };
    assert_eq!(checked(&mut s).as_deref(), Some("T1"));
    assert!(findings_of(&mut s, &entry).is_empty());
    // The saved entry keeps no tool: the toolpath carries the one it found.
    let saved = &run(&mut s, "cam.program", json!({}))["program"]["setups"][0]["operations"][1]["kind"];
    assert!(saved.get("tool").is_none_or(Value::is_null), "{saved}");

    run(&mut s, "cam.operation.move", json!({"operation": entry, "before": face}));
    assert_eq!(checked(&mut s), None);
    let found = findings_of(&mut s, &entry);
    assert!(found.iter().any(|(k, why)| k == "not_made" && why.contains("no tool before it")), "{found:?}");

    run(&mut s, "cam.operation.move", json!({"operation": entry}));
    assert_eq!(checked(&mut s).as_deref(), Some("T1"));

    // A probe between them is passed over: the probe never goes to the tool setter (Vera on
    // #604); the check still checks the face's tool.
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let east = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 60.0).abs() < 1e-9));
    run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "P", "before": entry, "kind": {"kind": "three_axis", "strategy": "probe", "probe": "surface_x", "target": [east]},
               "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"}),
    );
    assert_eq!(checked(&mut s).as_deref(), Some("T1"));
}

#[test]
fn each_drawn_move_says_what_it_does_for_its_colour() {
    use solidcraft_doc::manufacture::model::MoveRole;
    let m = |kind: MoveKind, to: [f64; 3]| Move { kind, to, axis: [0.0, 0.0, 1.0], feed: 500.0, role: MoveRole::Auto };
    let line = |to: [f64; 3]| m(MoveKind::Linear, to);
    // Untagged: straight down the tool axis a plunge, straight up a retract, any other feed line a cut.
    assert_eq!(piece_role(&line([1.0, 2.0, 0.0]), false, [1.0, 2.0, 5.0]), ShownRole::Plunge);
    assert_eq!(piece_role(&line([1.0, 2.0, 5.0]), false, [1.0, 2.0, 0.0]), ShownRole::Retract);
    assert_eq!(piece_role(&line([3.0, 0.0, 0.0]), false, [0.0, 0.0, 5.0]), ShownRole::Cut);
    assert_eq!(piece_role(&line([3.0, 0.0, 0.0]), false, [0.0, 0.0, 0.0]), ShownRole::Cut);
    // A tilted tool's axis is its own: down it is a plunge.
    let tilted = Move { axis: [0.0, 1.0, 0.0], ..line([0.0, 1.0, 0.0]) };
    assert_eq!(piece_role(&tilted, false, [0.0, 4.0, 0.0]), ShownRole::Plunge);
    // What the strategy tagged wins (George: links, leads, ramps each their own colour).
    let tagged = |role| piece_role(&line([3.0, 0.0, 0.0]).with_role(role), false, [0.0; 3]);
    assert_eq!(tagged(MoveRole::Link), ShownRole::Link);
    assert_eq!(tagged(MoveRole::LeadIn), ShownRole::LeadIn);
    assert_eq!(tagged(MoveRole::LeadOut), ShownRole::LeadOut);
    assert_eq!(tagged(MoveRole::Ramp), ShownRole::Ramp);
    assert_eq!(tagged(MoveRole::Cut), ShownRole::Cut);
    assert_eq!(piece_role(&m(MoveKind::Rapid, [0.0, 0.0, 9.0]), true, [0.0; 3]), ShownRole::Rapid);
    // A piece the drawing makes a rapid is one, whatever its tag.
    assert_eq!(piece_role(&line([3.0, 0.0, 0.0]).with_role(MoveRole::Link), true, [0.0; 3]), ShownRole::Rapid);
    assert_eq!(piece_role(&m(MoveKind::ProbeMove, [1.0, 0.0, 0.0]), false, [0.0; 3]), ShownRole::Probe);
    // Every role has its place in the key, once.
    for (i, r) in ShownRole::ALL.iter().enumerate() {
        assert_eq!(r.index(), i);
    }
}

/// A part whose round walls came in as two half faces each, as many STEP writers leave them, in
/// an inch design: a 2 x 2 x 1/2 in block with a Ø1/2 in hole through its middle under a
/// countersink from Ø1 in on top down to the hole at 1/4 in. One setup with an end mill.
pub(crate) fn split_walls() -> (Session, String) {
    // Lengths are inches; points are mm.
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "solid.box", json!({"length": 2, "width": 2, "height": 0.5, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 0.25, "height": 0.5, "base": [25.4, 25.4, 0], "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}),
    );
    run(
        &mut s,
        "solid.cone",
        json!({"radius": 0.5, "top_radius": 0.25, "height": 0.25, "base": [25.4, 25.4, 12.7], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    let st = s.world_state().unwrap();
    let whole = &st.body("Part").unwrap().body;
    let round = round_faces(whole);
    assert_eq!(round.len(), 2, "one wall and one cone");
    split_through_step(whole, Vec3::new(0.0, 1.0, 0.0))
}

/// `whole` with every round wall cut in two by the upright plane along `along` through (1, 1) in,
/// brought in from a STEP file, with one setup and an end mill.
fn split_through_step(whole: &Body, along: Vec3) -> (Session, String) {
    use solidcraft_kernel::{SplitTool, split_faces, step_export, step_import};
    let round = round_faces(whole);
    let plane = solidcraft_kernel::api::record::Plane { origin: Vec3::new(25.4, 25.4, 0.0), x: along, y: Vec3::new(0.0, 0.0, 1.0) };
    let halves = split_faces(whole, &round, &SplitTool::Plane(plane)).unwrap();
    // Through a STEP file, so the pieces are the file's and no split anyone asked for.
    let text = step_export(&[&halves], "SolidCraft").unwrap();
    assert!(round_faces(&step_import(&text).unwrap().bodies[0].body).len() >= 2 * round.len(), "the file keeps the halves");
    let dir = tempfile::Builder::new().prefix("solidcraft-halves-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap();
    let path = dir.path().join("Part.step");
    std::fs::write(&path, text).unwrap();
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "file.insert_step", json!({"path": path.to_string_lossy()}));
    let name = s.world_state().unwrap().bodies[0].name.clone();
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let setup = run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 50, "part_bodies": [name], "stock_around": {"side": 0.1, "top": 0.0, "bottom": 0.0}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    (s, setup)
}

fn round_faces(b: &Body) -> Vec<usize> {
    (0..b.face_count())
        .filter(|i| matches!(solidcraft_kernel::face_surface(b, *i), Some(FaceSurface::Cylinder { .. } | FaceSurface::Cone { .. })))
        .collect()
}

/// The pieces of [`split_walls`]' hole wall, or of its cone, by name.
pub(crate) fn split_pieces(s: &Session, cone: bool) -> Vec<String> {
    let st = s.world_state().unwrap();
    let b = &st.bodies[0];
    let names = solidcraft_doc::naming::face_names(b);
    round_faces(&b.body)
        .into_iter()
        .filter(|i| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Cone { .. })) == cone)
        .map(|i| format_geometry_ref(&b.name, &names[i]))
        .collect()
}

/// A hole whose wall is two half faces is one hole, whichever half is named, or both: drilled,
/// thread milled, bored and measured once, all the way round (Iggy, 2026-12-22, from SurfCAM
/// comparison parts).
#[test]
fn a_hole_in_two_half_faces_is_one_whole_hole() {
    let (s, _) = split_walls();
    let halves = split_pieces(&s, false);
    assert!(halves.len() >= 2, "{halves:?}");
    let st = s.world_state().unwrap();
    let su = &s.doc.manufacture.setups[0];
    let frame = Frame::of_wcs(&su.wcs).unwrap();
    let read = |kind: Value| {
        let strategy: Strategy = serde_json::from_value(kind).unwrap();
        let (g, _, left) = geometry(&st, su, &frame, &strategy, None).unwrap();
        assert!(left.is_empty(), "{left:?}");
        g
    };
    for named in [&halves[..1], &halves[1..2], &halves[..]] {
        let drill = read(json!({"strategy": "drill", "holes": named, "cycle": {"cycle": "drill", "dwell_s": 0.0}}));
        assert_eq!(drill.holes.len(), 1, "{named:?}: {:?}", drill.holes);
        assert!((drill.holes[0].depth - 6.35).abs() < 1e-6, "{:?}", drill.holes[0]);
        // A chamfering drill is sized at the cone's top: still one hole, 1/2 in deep.
        let chamfer =
            read(json!({"strategy": "drill", "holes": named, "cycle": {"cycle": "drill", "dwell_s": 0.0}, "chamfer": {"by": "width", "width": 0.5}}));
        assert_eq!(chamfer.holes.len(), 1, "{named:?}: {:?}", chamfer.holes);
        assert!((chamfer.holes[0].depth - 12.7).abs() < 1e-6, "{:?}", chamfer.holes[0]);
        let thread = read(json!({"strategy": "thread_mill", "holes": named, "internal": true, "pitch": 1.0}));
        assert_eq!(thread.threads.len(), 1, "{named:?}: {:?}", thread.threads);
        let bore = read(json!({"strategy": "bore", "holes": named, "internal": true, "passes": passes(12.7, 0.0)}));
        assert_eq!((bore.bores.len(), bore.wall_loops.len()), (1, 0), "{named:?}: {:?}", bore.bores);
        let probe = read(json!({"strategy": "probe", "probe": "bore", "target": named}));
        assert_eq!(probe.probe_targets.len(), 1, "{named:?}: {:?}", probe.probe_targets);
        assert!(bore.bores[0].full && (bore.bores[0].diameter - 12.7).abs() < 1e-6, "{:?}", bore.bores[0]);
    }
}

/// A slot's round end that came in as two quarters is still a slot's end, never a whole bore: the
/// slot is bored round its own walls (Verify Vera, 2026-12-23).
#[test]
fn a_slot_end_in_two_pieces_is_not_a_whole_bore() {
    // Lengths are inches; points are mm. A 1/2 x 1 1/2 in slot through a 2 x 2 x 1/2 in block,
    // drawn as a slot, so each end is one face.
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "solid.box", json!({"length": 2, "width": 2, "height": 0.5, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "sketch.create", json!({"plane": "XY"}));
    run(&mut s, "sketch.slot.center_to_center", json!({"p0": [25.4, 12.7], "p1": [25.4, 38.1], "width": 0.5}));
    run(&mut s, "sketch.finish", json!({}));
    run(&mut s, "solid.extrude", json!({"distance": 0.5, "operation": "cut"}));
    let st = s.world_state().unwrap();
    let whole = &st.body("Part").unwrap().body;
    assert_eq!(round_faces(whole).len(), 2, "the slot's two ends");
    let (s, _) = split_through_step(whole, Vec3::new(0.0, 1.0, 0.0));
    let quarters = split_pieces(&s, false);
    assert_eq!(quarters.len(), 4, "{quarters:?}");
    let st = s.world_state().unwrap();
    let su = &s.doc.manufacture.setups[0];
    let frame = Frame::of_wcs(&su.wcs).unwrap();
    for named in [&quarters[..1], &quarters[..]] {
        let strategy: Strategy =
            serde_json::from_value(json!({"strategy": "bore", "holes": named, "internal": true, "passes": passes(12.7, 0.0)})).unwrap();
        let (g, _, left) = geometry(&st, su, &frame, &strategy, None).unwrap();
        assert!(left.is_empty(), "{left:?}");
        assert_eq!((g.bores.len(), g.wall_loops.len()), (0, 1), "{named:?}: {:?}", g.bores);
    }
}

/// Only pieces of one surface go together: a fillet running into another fillet, and a wall
/// under a cone, each stand for themselves.
#[test]
fn a_round_face_beside_a_different_round_is_not_taken_with_it() {
    use crate::cmd::manufacture_plane::whole_round_faces;
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "solid.box", json!({"length": 2, "width": 2, "height": 0.5, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    // Two upright corners at 1/4 in, then the top edge between them at 1/8 in: three rounds meet.
    run(&mut s, "solid.fillet", json!({"edges": [[0, 0, 6.35], [50.8, 0, 6.35]], "radius": 0.25, "body": "Part"}));
    run(&mut s, "solid.fillet", json!({"edges": [[25.4, 0, 12.7]], "radius": 0.125, "body": "Part"}));
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let round: Vec<usize> =
        (0..b.body.face_count()).filter(|i| !matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Plane { .. }))).collect();
    assert!(round.len() >= 3, "{round:?}");
    for f in round {
        assert_eq!(whole_round_faces(b, &[f]), vec![f]);
    }
    let (s, _) = split_walls();
    let st = s.world_state().unwrap();
    let b = &st.bodies[0];
    for f in round_faces(&b.body) {
        let kind = |i: usize| matches!(solidcraft_kernel::face_surface(&b.body, i), Some(FaceSurface::Cone { .. }));
        let pieces = whole_round_faces(b, &[f]);
        assert!(pieces.len() >= 2 && pieces.iter().all(|p| kind(*p) == kind(f)), "{f}: {pieces:?}");
    }
    // The table read once for the body says of each face what asking about it alone does.
    let table = b.face_pieces();
    assert_eq!(table.len(), b.body.face_count());
    for (f, pieces) in table.iter().enumerate() {
        let mut alone = solidcraft_kernel::with_same_surface(&b.body, &[f]);
        alone.sort_unstable();
        assert_eq!(*pieces, alone, "face {f}");
    }
}

/// How long reading 208 split holes takes, and how much of it finding the halves is: asked of the
/// body once (as now), and once a hole (as it first was).
#[test]
#[ignore = "a timing, run by hand"]
fn time_drilling_a_plate_of_split_holes() {
    use solidcraft_kernel::api::record::Plane;
    use solidcraft_kernel::{SplitTool, extrude, split_faces, step_export};
    let (nx, ny, pitch) = (16, 13, 12.7);
    let side = |n: i32| f64::from(n + 1) * pitch;
    let at = |n: i32| f64::from(n + 1) * pitch;
    let corners = [Vec2::new(0.0, 0.0), Vec2::new(side(nx), 0.0), Vec2::new(side(nx), side(ny)), Vec2::new(0.0, side(ny))];
    let holes = (0..nx).flat_map(|i| (0..ny).map(move |j| Loop2::circle(Vec2::new(at(i), at(j)), 3.175))).collect();
    let mut plate = extrude(&Plane::XY, &[Region2 { outer: Loop2::polygon(&corners), holes }], 0.0, 12.7).unwrap().pop().unwrap();
    for j in 0..ny {
        let row: Vec<usize> = round_faces(&plate)
            .into_iter()
            .filter(|f| {
                matches!(solidcraft_kernel::face_surface(&plate, *f), Some(FaceSurface::Cylinder { origin, .. }) if (origin.y - at(j)).abs() < 1e-6)
            })
            .collect();
        let along = Plane { origin: Vec3::new(0.0, at(j), 0.0), x: Vec3::new(1.0, 0.0, 0.0), y: Vec3::new(0.0, 0.0, 1.0) };
        plate = split_faces(&plate, &row, &SplitTool::Plane(along)).unwrap();
    }
    let dir = tempfile::Builder::new().prefix("solidcraft-plate-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap();
    let path = dir.path().join("Plate.step");
    std::fs::write(&path, step_export(&[&plate], "SolidCraft").unwrap()).unwrap();
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "file.insert_step", json!({"path": path.to_string_lossy()}));
    let name = s.world_state().unwrap().bodies[0].name.clone();
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    run(&mut s, "cam.setup.create", json!({"part_bodies": [name], "stock_around": {"side": 0.1, "top": 0.0, "bottom": 0.0}}));
    let halves = split_pieces(&s, false);
    let st = s.world_state().unwrap();
    let su = &s.doc.manufacture.setups[0];
    let frame = Frame::of_wcs(&su.wcs).unwrap();
    let b = &st.bodies[0];
    let timed = |what: &str, f: &dyn Fn() -> usize| {
        let t = std::time::Instant::now();
        let n = f();
        eprintln!("{what}: {:.3} s ({n})", t.elapsed().as_secs_f64());
    };
    let faces = round_faces(&b.body);
    timed("the halves, once a body", &|| b.face_pieces().len());
    timed("the halves, once a hole", &|| faces.iter().map(|f| solidcraft_kernel::with_same_surface(&b.body, &[*f]).len()).sum());
    timed("the halves of every face, from the table", &|| {
        faces.iter().map(|f| crate::cmd::manufacture_plane::whole_round_faces(b, &[*f]).len()).sum()
    });
    let mut one = Vec::new();
    for f in &faces {
        if crate::cmd::manufacture_plane::whole_round_faces(b, &[*f]).iter().min() == Some(f) {
            one.push(halves[faces.iter().position(|g| g == f).unwrap()].clone());
        }
    }
    for (what, holes) in [("one half of each", &one), ("both halves of each", &halves)] {
        let strategy: Strategy =
            serde_json::from_value(json!({"strategy": "drill", "holes": holes, "cycle": {"cycle": "drill", "dwell_s": 0.0}})).unwrap();
        timed(&format!("Drill's holes, {what} named"), &|| geometry(&st, su, &frame, &strategy, None).unwrap().0.holes.len());
    }
}
