//! Toolpath commands: geometry read from the design's exact faces, the session's toolpaths kept
//! until what they depend on changes, figures worked out by hand.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{Coolant, Finding, FindingKind, Move, MoveKind, Toolpath};
use solidcraft_kernel::FaceSurface;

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
    assert!((m["stock_top"].as_f64().unwrap() - 21.0).abs() < 1e-9);
    assert!(m["stock_bottom"].as_f64().unwrap().abs() < 1e-9);
    assert!(refused(&mut s, "cam.geometry.measure", json!({"setup": setup, "refs": ["Part::no such face"]})).contains("no such face"));
    assert!(refused(&mut s, "cam.geometry.measure", json!({"setup": setup, "refs": ["Nobody::F1"]})).contains("Nobody"));
}

#[test]
fn failures_name_the_operation_and_a_setup_reports_each() {
    let (mut s, setup) = plate();
    let hole = hole_face(&s);
    // A pocket on a hole wall is not a floor.
    let bad = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [hole], "passes": passes(20.0, 15.0)}));
    let face = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    assert!(refused(&mut s, "cam.operation.generate", json!({"operation": bad})).contains("not a flat face"));
    let g = run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    assert_eq!(g["failed"][0]["operation"], json!(bad));
    assert_eq!(g["generated"][0]["operation"], json!(face));
    assert!(refused(&mut s, "cam.operation.generate", json!({})).contains("exactly one"));
    assert!(refused(&mut s, "cam.operation.generate", json!({"operation": face, "setup": setup})).contains("exactly one"));
    // The post and simulation get the first failure by name.
    let e = setup_toolpaths(&mut s, &setup).unwrap_err().to_string();
    assert!(e.contains("Pocket") || e.contains("not a flat face"), "{e}");
    // Suppressing it leaves the setup's toolpaths, in order.
    run(&mut s, "cam.operation.update", json!({"operation": bad, "suppressed": true}));
    let all = setup_toolpaths(&mut s, &setup).unwrap();
    assert_eq!(all.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(), vec![face.clone()]);
    let shown = shown_toolpaths(&s);
    assert_eq!(shown.len(), 1);
    assert!(shown[0].paths.iter().any(|p| p.rapid) && shown[0].paths.iter().any(|p| !p.rapid));
}

pub(crate) fn mv(kind: MoveKind, to: [f64; 3]) -> Move {
    Move { kind, to, axis: [0.0, 0.0, 1.0], feed: 600.0 }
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
fn a_slot_runs_along_a_picked_straight_edge_and_a_curved_one_is_refused() {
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
                pts.len() > 2 && pts.iter().all(|p| (p.z - 20.0).abs() < 1e-9 && ((p.x - 45.0).powi(2) + (p.y - 20.0).powi(2) - 9.0).abs() < 1e-6)
            })
            .expect("rim");
        format_geometry_ref("Part", &names[i])
    };
    let curved = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "slot", "edges": [rim], "passes": passes(20.0, 18.0)}));
    assert!(refused(&mut s, "cam.operation.generate", json!({"operation": curved})).contains("curved"));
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

    // Geometry level to the WCS but not to the plane is refused: the pocket floor faces +Z, and
    // the left bottom edge runs along Y (the plane's tool axis).
    let floor = floor_face(&s);
    let pocket = add_op(&mut s, &setup, positional(json!({"strategy": "pocket2d", "faces": [floor], "passes": passes(0.0, -5.0)})));
    assert!(refused(&mut s, "cam.operation.generate", json!({"operation": pocket})).contains("does not face up the tool axis"));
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
    assert!(refused(&mut s, "cam.operation.generate", json!({"operation": contour})).contains("not level"));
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
        let on_rim = |p: &Vec3| (p.z - 20.0).abs() < 1e-9 && (((p.x - 45.0).powi(2) + (p.y - 20.0).powi(2)).sqrt() - 3.0).abs() < 1e-6;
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
        let r = ((m.to[0] - 45.0).powi(2) + (m.to[1] - 20.0).powi(2)).sqrt();
        assert!(r < 3.0, "{m:?} at {r} from the hole's centre");
    }
}

#[test]
fn a_chamfer_picked_at_two_heights_cuts_each_loop_at_its_own() {
    // George (2026-12-07): picks at several heights were all cut at the first pick's. The hole's
    // top edge (Z 20) and an edge of the pocket floor (Z 15) in one chamfer: the hole's rim is
    // cut 20 - d down and the floor's loop 15 - d (only the heights are checked here).
    let (mut s, setup) = plate();
    let mut mill = end_mill("T2");
    mill["kind"] = json!("chamfer_mill");
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let edge = |s: &Session, on: &dyn Fn(&Vec3) -> bool| {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let edges = b.body.edge_faces_and_points();
        let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(on)).expect("edge");
        format_geometry_ref("Part", &names[i])
    };
    let rim = edge(&s, &|p| (p.z - 20.0).abs() < 1e-9 && (((p.x - 45.0).powi(2) + (p.y - 20.0).powi(2)).sqrt() - 3.0).abs() < 1e-6);
    let floor = edge(&s, &|p| (p.z - 15.0).abs() < 1e-9 && (p.y - 10.0).abs() < 1e-9);
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T2", "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0,
               "kind": {"kind": "three_axis", "strategy": "chamfer2d", "edges": [rim, floor], "width": 0.5, "tip_offset": 0.5}}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let cuts: Vec<Move> = moves_of(&mut s, &op).into_iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).collect();
    let hole_z: Vec<f64> = cuts.iter().filter(|m| ((m.to[0] - 45.0).powi(2) + (m.to[1] - 20.0).powi(2)).sqrt() < 3.0).map(|m| m.to[2]).collect();
    let floor_z: Vec<f64> = cuts.iter().filter(|m| m.to[0] < 35.0).map(|m| m.to[2]).collect();
    let low = |zs: &[f64]| zs.iter().copied().fold(f64::INFINITY, f64::min);
    let (h, f) = (low(&hole_z), low(&floor_z));
    assert!(h > 18.0 && h < 20.0, "hole rim cut at {h}");
    assert!((f - (h - 5.0)).abs() < 1e-6, "floor loop cut at {f}, the rim at {h}");
}

/// Every edge of the plate's front face (y = 0).
fn front_face_edges(s: &Session) -> Vec<String> {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::edge_names(b);
    let edges = b.body.edge_faces_and_points();
    let found: Vec<String> = (0..edges.len())
        .filter(|&i| edges[i].1.len() >= 2 && edges[i].1.iter().all(|p| p.y.abs() < 1e-9))
        .map(|i| format_geometry_ref("Part", &names[i]))
        .collect();
    assert_eq!(found.len(), 4, "{found:?}");
    found
}

#[test]
fn every_edge_of_a_side_face_finds_its_loop_even_through_a_turned_work_plane() {
    let (mut s, setup) = plate();
    let edges = front_face_edges(&s);
    // The front face seen square on, and through a work plane turned 37° about its normal.
    let a = 37f64.to_radians();
    for x_axis in [[1.0, 0.0, 0.0], [a.cos(), 0.0, a.sin()]] {
        for edge in &edges {
            let strategy = json!({"strategy": "contour2d", "edges": [edge], "passes": passes(0.0, -1.0), "side": "outside"});
            let kind = json!({"kind": "positional", "origin": [0.0, 0.0, 0.0], "x_axis": x_axis, "z_axis": [0.0, -1.0, 0.0], "strategy": strategy});
            let op = add_op(&mut s, &setup, kind);
            let made = s.execute("cam.operation.generate", &json!({"operation": op}));
            assert!(made.is_ok(), "{edge} with X {x_axis:?}: {made:?}");
        }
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
    let rim = part_edge(&s, |p| (p.z - 19.5).abs() < 1e-9 && (((p.x - 45.0).powi(2) + (p.y - 20.0).powi(2)).sqrt() - 3.0).abs() < 1e-6);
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
        let (g, _, findings) = geometry(&st, su, &frame, strategy, mfg.tool("T2").unwrap()).unwrap();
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
    }
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(made["generated"][0]["findings"].as_array().unwrap().is_empty(), "{made}");
    // A 60° mill on a 45° chamfer is said, not refused.
    let other = chamfer(&mut s, "T3", json!([front]));
    let made = run(&mut s, "cam.operation.generate", json!({"operation": other}));
    let said = made["generated"][0]["findings"].to_string();
    assert!(said.contains("45.0° from vertical") && said.contains("this 60° chamfer mill cuts 30.0°") && said.contains("Simulate"), "{said}");
}

#[test]
fn a_holes_round_top_edge_reads_as_its_centre_height_and_diameter() {
    let (s, _) = plate();
    let rim = part_edge(&s, |p| (p.z - 20.0).abs() < 1e-9 && (((p.x - 45.0).powi(2) + (p.y - 20.0).powi(2)).sqrt() - 3.0).abs() < 1e-6);
    let front = part_edge(&s, |p| p.y.abs() < 1e-9 && (p.z - 20.0).abs() < 1e-9);
    let st = s.world_state().unwrap();
    let su = &s.doc.manufacture.setups[0];
    let frame = Frame::of_wcs(&su.wcs).unwrap();
    let (b, i) = locate(&st, &su.part_bodies, &rim, RefKind::Edge).unwrap();
    let (at, top, d) = hole_rim(&frame, b, i, &rim).unwrap();
    assert!((at.x - 45.0).abs() < 1e-9 && (at.y - 20.0).abs() < 1e-9 && (top - 20.0).abs() < 1e-9 && (d - 6.0).abs() < 1e-9, "{at:?} {top} {d}");
    let (b, i) = locate(&st, &su.part_bodies, &front, RefKind::Edge).unwrap();
    assert!(hole_rim(&frame, b, i, &front).unwrap_err().contains("not round"));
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
