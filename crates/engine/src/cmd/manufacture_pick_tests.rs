//! Picking a setup's axes by clicking faces and edges.

use solidcraft_derive::json;

use super::*;
use crate::Session;

fn part() -> Session {
    let mut s = Session::default();
    s.execute("solid.box", &json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    s
}

#[test]
fn a_box_face_gives_its_outward_normal_and_an_edge_runs_away_from_the_click() {
    let s = part();
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let faces = b.body.face_count();
    let normals: Vec<[f64; 3]> = (0..faces).map(|i| direction(&st, Clicked::Face { body: "Part", index: i }).unwrap()).collect();
    for want in [[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0]] {
        assert_eq!(normals.iter().filter(|n| **n == want).count(), 1, "{want:?} in {normals:?}");
    }
    // Each straight edge, clicked near either end, points to the other end.
    let edges = b.body.edge_faces_and_points();
    for (i, (_, pts)) in edges.iter().enumerate() {
        let (a, e) = (pts[0], pts[pts.len() - 1]);
        let from_a = direction(&st, Clicked::Edge { body: "Part", index: i, near: [a.x, a.y, a.z] }).unwrap();
        let from_e = direction(&st, Clicked::Edge { body: "Part", index: i, near: [e.x, e.y, e.z] }).unwrap();
        assert_eq!(from_a.map(|c| -c), from_e);
        let d = [e.x - a.x, e.y - a.y, e.z - a.z];
        assert!(dot(d, from_a) > 0.0, "{i}: {from_a:?} runs from the clicked end");
    }
    assert!(direction(&st, Clicked::Face { body: "Nope", index: 0 }).is_err());
    assert!(direction(&st, Clicked::Face { body: "Part", index: 999 }).is_err());
    assert!(direction(&st, Clicked::Edge { body: "Part", index: 999, near: [0.0; 3] }).is_err());
}

#[test]
fn an_edge_picked_by_name_gives_the_clicked_direction_and_a_round_edge_is_refused() {
    let mut s = part();
    s.execute("solid.cylinder", &json!({"radius": 5, "height": 10, "base": [100, 0, 0], "operation": "new", "body_name": "Pin"})).unwrap();
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::edge_names(b);
    let edges = b.body.edge_faces_and_points();
    assert_eq!(names.len(), edges.len());
    for (name, (_, pts)) in names.iter().zip(&edges) {
        let i = names.iter().position(|n| n == name).unwrap();
        let near = [pts[0].x, pts[0].y, pts[0].z];
        let by_name = direction(&st, Clicked::Edge { body: "Part", index: i, near }).unwrap();
        // On the exact line the direction is a whole axis of the box, to the last digit.
        assert_eq!(by_name.iter().filter(|c| c.abs() == 1.0).count(), 1, "{name}: {by_name:?}");
        assert_eq!(by_name.iter().filter(|c| **c == 0.0).count(), 2, "{name}: {by_name:?}");
    }
    let pin = st.body("Pin").unwrap();
    let round = (0..pin.body.edge_faces_and_points().len()).find(|i| solidcraft_kernel::edge_circle(&pin.body, *i).is_some()).unwrap();
    let e = direction(&st, Clicked::Edge { body: "Pin", index: round, near: [100.0, 0.0, 0.0] }).unwrap_err();
    assert!(e.contains("straight edge"), "{e}");
}

#[test]
fn x_is_laid_square_to_the_tool_axis_and_refused_along_it() {
    assert_eq!(x_square_to([0.0, 0.0, 1.0], [1.0, 0.0, 0.5]), Some([1.0, 0.0, 0.0]));
    assert_eq!(x_square_to([0.0, 0.0, 1.0], [0.0, 0.0, -1.0]), None);
    assert_eq!(x_square_to([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]), None);
    assert_eq!(x_for([1.0, 0.0, 0.0], Some([1.0, 0.0, 0.0])), Some([0.0, 1.0, 0.0]));
    assert_eq!(x_for([0.0, 0.0, -1.0], Some([0.0, -1.0, 0.0])), Some([0.0, -1.0, 0.0]));
    assert_eq!(x_for([f64::NAN, 0.0, 1.0], None), None);
    // Zero's height: a flat face square to the tool axis, either way up.
    let s = part();
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let faces: Vec<[f64; 3]> = (0..b.body.face_count()).map(|i| direction(&st, Clicked::Face { body: "Part", index: i }).unwrap()).collect();
    let top = faces.iter().position(|n| *n == [0.0, 0.0, 1.0]).unwrap();
    let side = faces.iter().position(|n| *n == [1.0, 0.0, 0.0]).unwrap();
    assert!(zero_face(&st, "Part", top, [0.0, 0.0, 1.0]).is_ok());
    assert!(zero_face(&st, "Part", top, [0.0, 0.0, -1.0]).is_ok());
    assert!(zero_face(&st, "Part", side, [0.0, 0.0, 1.0]).unwrap_err().contains("not square"));
}

#[test]
fn the_preview_is_the_setup_the_form_would_make_and_changes_nothing() {
    let mut s = part();
    let p =
        json!({"stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.5}, "wcs": {"origin_at": {"at": "stock", "x": "min", "y": "min", "z": "max"}}});
    let v = preview(&s, &p).unwrap();
    assert!(s.doc.manufacture.setups.is_empty(), "a preview makes nothing");
    assert_eq!((v.stock_edges.len(), v.stock_faces.len()), (12, 6));
    assert_eq!((v.x, v.y, v.z), ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]));
    s.execute("cam.setup.create", &p).unwrap();
    assert_eq!(s.doc.manufacture.setups[0].wcs.origin, v.origin);
    // Every stock corner the preview draws is a corner of the stock the setup got.
    let st = &s.doc.manufacture.setups[0];
    let Stock::Box { min, max, .. } = st.stock else { panic!("box") };
    for [a, _] in &v.stock_edges {
        let q = super::super::manufacture::to_wcs(&st.wcs, *a);
        for k in 0..3 {
            assert!((q[k] - min[k]).abs() < 1e-9 || (q[k] - max[k]).abs() < 1e-9, "{q:?}");
        }
    }
    // An edit's preview; a round stock; a bad call is refused in the command's words.
    let id = s.doc.manufacture.setups[0].id.clone();
    let v = preview(&s, &json!({"setup": id, "stock_around": {"shape": "cylinder", "side": 1.0}})).unwrap();
    assert_eq!(v.stock_edges.len(), 2 * ROUND_SIDES + 4);
    assert!(preview(&s, &json!({"setup": "nope"})).unwrap_err().contains("no setup"));
    // A picked zero says what it is.
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let vertex = solidcraft_doc::naming::vertex_names(b)[0].clone();
    let face = solidcraft_doc::naming::face_names(b)[0].clone();
    assert_eq!(zero_kind(&st, &format!("Part::{vertex}")), Some(Zero::Corner));
    assert_eq!(zero_kind(&st, &format!("Part::{face}")), Some(Zero::FaceHeight));
    assert_eq!(zero_kind(&st, "Part::nothing"), None);
}

/// George, from the Preview: "the dovetail doesn't show on my stock".
#[test]
fn a_dovetail_stock_is_drawn_with_its_tenon_under_the_block() {
    let s = part();
    // 60 x 40 x 30 with a 0.080 in tenon along X: 25 wide at the block, 45 degree flanks.
    let h = 2.032;
    let tenon = json!({"width": 25.0, "height": h, "angle": std::f64::consts::FRAC_PI_4, "along": "x"});
    let p = json!({"stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 40, 0], "tenon": tenon}});
    let v = preview(&s, &p).unwrap();
    assert_eq!((v.stock_edges.len(), v.stock_faces.len()), (12 + 10, 6 + 5));
    // The block stops at the tenon's top; the tenon is centered across Y and 25 wide there, and
    // wider by its height each side at the stock's bottom.
    let block_bottom = v.stock_edges[..12].iter().flatten().map(|q| q[2]).fold(f64::INFINITY, f64::min);
    assert!((block_bottom - (-30.0 + h)).abs() < 1e-9, "{block_bottom}");
    let ys = |z: f64| -> Vec<f64> { v.stock_edges[12..].iter().flatten().filter(|q| (q[2] - z).abs() < 1e-9).map(|q| q[1]).collect() };
    let (top, bottom) = (ys(-30.0 + h), ys(-30.0));
    let span = |v: &[f64]| (v.iter().copied().fold(f64::INFINITY, f64::min), v.iter().copied().fold(f64::NEG_INFINITY, f64::max));
    assert!((span(&top).0 - 7.5).abs() < 1e-9 && (span(&top).1 - 32.5).abs() < 1e-9, "{top:?}");
    assert!((span(&bottom).0 - (7.5 - h)).abs() < 1e-9 && (span(&bottom).1 - (32.5 + h)).abs() < 1e-9, "{bottom:?}");
    // Along Y instead, with straight flanks.
    let p =
        json!({"stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 40, 0], "tenon": {"width": 25.0, "height": h, "angle": 0.0, "along": "y"}}});
    let v = preview(&s, &p).unwrap();
    assert!(v.stock_edges[12..].iter().flatten().all(|q| (q[0] - 17.5).abs() < 1e-9 || (q[0] - 42.5).abs() < 1e-9));
}
