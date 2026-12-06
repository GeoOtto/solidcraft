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

/// The plate turned over for a second setup: origin at the plate's back top corner, X along the
/// design's X, Z down (so Y = Z × X runs along the design's -Y).
fn flipped(s: &mut Session, stock: Value) -> String {
    run(
        s,
        "cam.setup.create",
        json!({"op_number": 20, "part_bodies": ["Part"], "stock": stock,
        "wcs": {"origin": [0.0, 40.0, 20.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, -1.0]}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn a_setup_taking_the_earlier_setups_stock_measures_and_faces_it_from_its_own_wcs() {
    let (mut s, first) = plate();
    let second = flipped(&mut s, json!({"kind": "from_setup", "setup": first}));
    // The first setup's stock is [-2, -2, 0]..[62, 42, 21]. Seen from the flipped WCS a design
    // point p is (p.x, 40 - p.y, 20 - p.z): X -2..62, Y -2..42, Z -1..20.
    let m = run(&mut s, "cam.geometry.measure", json!({"setup": second, "refs": []}));
    assert!((m["stock_top"].as_f64().unwrap() - 20.0).abs() < 1e-9, "{m}");
    // Its box bottom (z −1) is OP10's unfaced top: OP20 sits on whatever OP10 left there, so the
    // bottom is not known and not given.
    assert!(m["stock_bottom"].is_null(), "{m}");
    // Facing the turned-over plate covers that outline: before, it was refused as a body stock.
    let face = add_op(&mut s, &second, json!({"kind": "three_axis", "strategy": "face", "passes": passes(20.0, 19.0)}));
    let g = run(&mut s, "cam.operation.generate", json!({"operation": face}));
    assert_eq!(g["generated"][0]["reused"], json!(false));
    let cuts: Vec<[f64; 3]> = moves_of(&mut s, &face).iter().filter(|m| m.kind != MoveKind::Rapid).map(|m| m.to).collect();
    let (lo, hi) = cuts
        .iter()
        .fold(([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]), |(lo, hi), p| ([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])]));
    // Rows run past the stock by more than the tool's radius (5) at both ends, and rows cover Y.
    assert!(lo[0] < -2.0 - 5.0 && hi[0] > 62.0 + 5.0, "{lo:?} {hi:?}");
    assert!(lo[1] <= -2.0 + 5.0 && hi[1] >= 42.0 - 5.0, "{lo:?} {hi:?}");
    assert!(cuts.iter().all(|p| p[2] <= 20.0 + 1e-9 && p[2] >= 19.0 - 1e-9));
    // Kept while nothing changes; remade when the first setup's stock changes.
    let again = run(&mut s, "cam.operation.generate", json!({"operation": face}));
    assert_eq!(again["generated"][0]["reused"], json!(true));
    run(&mut s, "cam.setup.update", json!({"setup": first, "stock": {"kind": "box", "min": [-2.0, -2.0, 0.0], "max": [62.0, 42.0, 25.0]}}));
    let after = run(&mut s, "cam.operation.generate", json!({"operation": face}));
    assert_eq!(after["generated"][0]["reused"], json!(false));
}

#[test]
fn a_body_stock_is_measured_by_its_exact_box_and_followed_through_later_setups() {
    let (mut s, first) = plate();
    run(&mut s, "solid.box", json!({"length": 70, "width": 50, "height": 30, "corner": [-5, -5, -4], "operation": "new", "body_name": "Blank"}));
    run(&mut s, "cam.setup.update", json!({"setup": first, "stock": {"kind": "body", "body": "Blank"}}));
    let m = run(&mut s, "cam.geometry.measure", json!({"setup": first, "refs": []}));
    assert!((m["stock_top"].as_f64().unwrap() - 26.0).abs() < 1e-9 && (m["stock_bottom"].as_f64().unwrap() + 4.0).abs() < 1e-9, "{m}");
    // Turned over, the blank's bottom (z -4) is the top: 20 - (-4) = 24.
    let second = flipped(&mut s, json!({"kind": "from_setup", "setup": first}));
    let m = run(&mut s, "cam.geometry.measure", json!({"setup": second, "refs": []}));
    assert!((m["stock_top"].as_f64().unwrap() - 24.0).abs() < 1e-9 && m["stock_bottom"].is_null(), "{m}");
    let face = add_op(&mut s, &second, json!({"kind": "three_axis", "strategy": "face", "passes": passes(24.0, 23.0)}));
    assert_eq!(run(&mut s, "cam.operation.generate", json!({"operation": face}))["generated"][0]["reused"], json!(false));
    assert_eq!(run(&mut s, "cam.operation.generate", json!({"operation": face}))["generated"][0]["reused"], json!(true));
    // Changing the blank remakes the second setup's facing, two setups away.
    run(&mut s, "solid.box", json!({"length": 70, "width": 50, "height": 2, "corner": [-5, -5, -6], "operation": "join", "targets": ["Blank"]}));
    assert_eq!(run(&mut s, "cam.operation.generate", json!({"operation": face}))["generated"][0]["reused"], json!(false));
    let m = run(&mut s, "cam.geometry.measure", json!({"setup": second, "refs": []}));
    assert!((m["stock_top"].as_f64().unwrap() - 26.0).abs() < 1e-9, "{m}");
}

#[test]
fn a_stock_chain_that_comes_back_on_itself_is_refused_by_name() {
    let (mut s, first) = plate();
    let second = flipped(&mut s, json!({"kind": "from_setup", "setup": first}));
    run(&mut s, "cam.setup.update", json!({"setup": first, "stock": {"kind": "from_setup", "setup": second}}));
    let face = add_op(&mut s, &second, json!({"kind": "three_axis", "strategy": "face", "passes": passes(20.0, 19.0)}));
    assert!(refused(&mut s, "cam.operation.generate", json!({"operation": face})).contains("comes back to itself"));
    assert!(refused(&mut s, "cam.geometry.measure", json!({"setup": second, "refs": []})).contains("comes back to itself"));
}

#[test]
fn a_flipped_setup_on_a_faced_top_gives_no_stock_bottom() {
    // OP10's stock is 2 mm taller than the part on top (z 0..22). OP10 faces it to z 20 and OP20
    // turns it over onto that face. Seen from OP20 the box bottom is z −2 (the unfaced top), 2 mm
    // below the face the part sits on: a cut "to stock bottom" would run 2 mm into the parallels.
    let (mut s, first) = plate();
    run(&mut s, "cam.setup.update", json!({"setup": first, "stock": {"kind": "box", "min": [-2.0, -2.0, 0.0], "max": [62.0, 42.0, 22.0]}}));
    let m = run(&mut s, "cam.geometry.measure", json!({"setup": first, "refs": []}));
    assert!(m["stock_bottom"].as_f64().unwrap().abs() < 1e-9, "OP10's own box bottom is exact: {m}");
    let second = flipped(&mut s, json!({"kind": "from_setup", "setup": first}));
    let m = run(&mut s, "cam.geometry.measure", json!({"setup": second, "refs": []}));
    assert!((m["stock_top"].as_f64().unwrap() - 20.0).abs() < 1e-9, "{m}");
    assert!(m["stock_bottom"].is_null(), "{m}");
    // A body stock in a tilted WCS: its exact box's corners reach below it, so no bottom either.
    run(&mut s, "solid.box", json!({"length": 70, "width": 50, "height": 30, "corner": [-5, -5, -4], "operation": "new", "body_name": "Blank"}));
    let tilted = run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 30, "part_bodies": ["Part"], "stock": {"kind": "body", "body": "Blank"},
        "wcs": {"origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, -0.6, 0.8]}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let m = run(&mut s, "cam.geometry.measure", json!({"setup": tilted, "refs": []}));
    assert!(m["stock_top"].is_number() && m["stock_bottom"].is_null(), "{m}");
}

#[test]
fn saw_cuts_between_setups_trim_the_measured_stock_and_never_give_a_bottom() {
    // OP10's stock is [-2, -2, 0]..[62, 42, 21]; OP20 is flipped, so a design point p is
    // (p.x, 40 - p.y, 20 - p.z) there: X -2..62, Z -1..20.
    let (mut s, first) = plate();
    // The design's bottom sawn off below z 5 (OP20's top side): OP20's stock top is 20 - 5 = 15.
    // The end past x 50 sawn off too: facing must not reach for it, but the measure shows only Z.
    let second = flipped(
        &mut s,
        json!({"kind": "from_setup", "setup": first, "cuts": [
            {"point": [0.0, 0.0, 5.0], "normal": [0.0, 0.0, -1.0]},
            {"point": [50.0, 0.0, 0.0], "normal": [1.0, 0.0, 0.0]}]}),
    );
    let m = run(&mut s, "cam.geometry.measure", json!({"setup": second, "refs": []}));
    assert!((m["stock_top"].as_f64().unwrap() - 15.0).abs() < 1e-9, "{m}");
    assert!(m["stock_bottom"].is_null(), "{m}");
    // OP10's top sawn off above z 18, the side OP20 sits on: the real bottom rises, the box
    // bottom would not, so still no bottom; the top is unchanged. A slanted cut changes nothing.
    let third = flipped(
        &mut s,
        json!({"kind": "from_setup", "setup": first, "cuts": [
            {"point": [0.0, 0.0, 18.0], "normal": [0.0, 0.0, 1.0]},
            {"point": [30.0, 20.0, 10.0], "normal": [0.0, 0.6, -0.8]}]}),
    );
    let m = run(&mut s, "cam.geometry.measure", json!({"setup": third, "refs": []}));
    assert!((m["stock_top"].as_f64().unwrap() - 20.0).abs() < 1e-9, "{m}");
    assert!(m["stock_bottom"].is_null(), "{m}");
    // Cuts that take everything are refused by name.
    let gone = flipped(&mut s, json!({"kind": "from_setup", "setup": first, "cuts": [{"point": [0.0, 0.0, 30.0], "normal": [0.0, 0.0, -1.0]}]}));
    let e = refused(&mut s, "cam.geometry.measure", json!({"setup": gone, "refs": []}));
    assert!(e.contains("leave no stock"), "{e}");
}
