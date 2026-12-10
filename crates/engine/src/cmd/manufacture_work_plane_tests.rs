use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_kernel::FaceSurface;

use super::super::manufacture_toolpath::tests::{add_op, face_named, passes, plate, run};
use crate::Session;

fn refused(s: &mut Session, id: &str, params: Value) -> String {
    match s.execute(id, &params) {
        Ok(v) => panic!("{id} {params} should be refused, gave {v}"),
        Err(e) => e.to_string(),
    }
}

fn near3(a: &Value, b: [f64; 3]) -> bool {
    (0..3).all(|i| (a[i].as_f64().unwrap() - b[i]).abs() < 1e-6)
}

fn flat_face(s: &Session, n: [f64; 3]) -> String {
    // The outermost flat face facing `n` (a pocket wall can face the same way further in).
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::face_names(b);
    let reach = |i: usize| match solidcraft_kernel::face_surface(&b.body, i) {
        Some(FaceSurface::Plane { normal, point }) => {
            let v = normal.vec();
            ((v.x - n[0]).abs() < 1e-9 && (v.y - n[1]).abs() < 1e-9 && (v.z - n[2]).abs() < 1e-9).then(|| point.x * n[0] + point.y * n[1] + point.z * n[2])
        }
        _ => None,
    };
    let i = (0..names.len()).filter_map(|i| reach(i).map(|r| (i, r))).max_by(|a, b| a.1.total_cmp(&b.1)).expect("face").0;
    super::super::manufacture_toolpath::format_geometry_ref("Part", &names[i])
}

/// The plate with a 5 mm hole 8 deep into its +X side at (y 10, z 10), its top far corner cut off
/// 18 mm back along each edge (room for the 10 mm cutter) (a face leaning out along (1, 1, 1)), and the setup on the UMC-750.
fn umc_plate() -> (Session, String) {
    let (mut s, setup) = plate();
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 2.5, "height": 8, "base": [60, 10, 10], "axis": [-1, 0, 0], "operation": "cut", "targets": ["Part"]}),
    );
    run(&mut s, "solid.vertex_chamfer", json!({"vertices": [[60, 40, 20]], "distance": 18, "body": "Part"}));
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines.push(solidcraft_cam_kinematics::umc_750());
    run(&mut s, "cam.setup.update", json!({"setup": setup, "machine": "haas-umc-750"}));
    (s, setup)
}

fn rotary(v: &Value, address: &str) -> f64 {
    v["rotaries"].as_array().unwrap().iter().find(|r| r["address"] == address).unwrap()["degrees"].as_f64().unwrap()
}

#[test]
fn a_face_gives_the_plane_square_to_it_and_the_angles_the_umc_turns_to() {
    let (mut s, setup) = umc_plate();
    let wcs = s.doc.manufacture.setup(&setup).unwrap().wcs.clone();
    assert!(wcs.x_axis == [1.0, 0.0, 0.0] && wcs.z_axis == [0.0, 0.0, 1.0], "the plate's WCS is the design's axes: {wcs:?}");
    // The +X side: tool axis +X, through the face (design x 60), X along the WCS Y (the WCS X is
    // square to the face). B a quarter turn.
    let side = flat_face(&s, [1.0, 0.0, 0.0]);
    let p = run(&mut s, "cam.work_plane.from_face", json!({"setup": setup, "face": side}));
    assert!(near3(&p["z_axis"], [1.0, 0.0, 0.0]) && near3(&p["x_axis"], [0.0, 1.0, 0.0]), "{p}");
    assert!((p["origin"][0].as_f64().unwrap() - (60.0 - wcs.origin[0])).abs() < 1e-9, "{p}");
    assert_eq!((p["flat"].as_bool(), p["reachable"].as_bool()), (Some(false), Some(true)), "{p}");
    assert!((rotary(&p, "B").abs() - 90.0).abs() < 1e-6, "{p}");
    // The leaning corner face: B tips it 54.7356° (acos 1/√3), with a C turn as well.
    let corner =
        face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, .. } if normal.vec().x > 0.1 && normal.vec().y > 0.1 && normal.vec().z > 0.1));
    let p = run(&mut s, "cam.work_plane.from_face", json!({"setup": setup, "face": corner}));
    let k = 1.0 / 3f64.sqrt();
    assert!(near3(&p["z_axis"], [k, k, k]), "{p}");
    assert!((rotary(&p, "B").abs() - (1.0 / 3f64.sqrt()).acos().to_degrees()).abs() < 1e-6, "{p}");
    assert!(rotary(&p, "C").abs() > 1.0, "{p}");
    // X is the WCS X laid onto the face, so it is square to the tool axis.
    let x: Vec<f64> = (0..3).map(|i| p["x_axis"][i].as_f64().unwrap()).collect();
    assert!((x[0] * k + x[1] * k + x[2] * k).abs() < 1e-9 && x[0] > 0.0, "{p}");
    // The top: already square to the spindle.
    let top = flat_face(&s, [0.0, 0.0, 1.0]);
    let p = run(&mut s, "cam.work_plane.from_face", json!({"setup": setup, "face": top}));
    assert_eq!(p["flat"].as_bool(), Some(true), "{p}");
    // The bottom: B would have to go past its travel. Said in plain words, not refused.
    let bottom = flat_face(&s, [0.0, 0.0, -1.0]);
    let p = run(&mut s, "cam.work_plane.from_face", json!({"setup": setup, "face": bottom}));
    assert_eq!(p["reachable"].as_bool(), Some(false), "{p}");
    assert!(p["why"].as_str().unwrap().contains("can't turn this face up to the spindle within its travel (B -35° to 120°"), "{p}");
    // A face that is not flat is refused by name.
    let hole = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 3.0).abs() < 1e-9));
    assert!(refused(&mut s, "cam.work_plane.from_face", json!({"setup": setup, "face": hole})).contains("is not a flat face"));
}

#[test]
fn a_setup_tilted_from_faces_generates_and_posts_through_dwo_on_the_umc() {
    let (mut s, setup) = umc_plate();
    let plane_of = |s: &mut Session, face: &str| {
        let p = run(s, "cam.work_plane.from_face", json!({"setup": setup, "face": face}));
        json!({"kind": "positional", "origin": p["origin"].clone(), "x_axis": p["x_axis"].clone(), "z_axis": p["z_axis"].clone()})
    };
    // The corner face cleared flat (a pocket on its own face, 0.5 mm down to the face), and the
    // side hole drilled square into the +X side.
    let corner =
        face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, .. } if normal.vec().x > 0.1 && normal.vec().y > 0.1 && normal.vec().z > 0.1));
    let mut pocket = plane_of(&mut s, &corner);
    pocket["strategy"] = json!({"strategy": "pocket2d", "faces": [corner], "passes": passes(0.5, 0.0)});
    let pocket = add_op(&mut s, &setup, pocket);
    let side_hole = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 2.5).abs() < 1e-9));
    let side = flat_face(&s, [1.0, 0.0, 0.0]);
    let mut drill = plane_of(&mut s, &side);
    drill["strategy"] = json!({"strategy": "drill", "holes": [side_hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}});
    let drill = add_op(&mut s, &setup, drill);
    let g = run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    assert!(g["failed"].as_array().is_none_or(Vec::is_empty), "{g}");
    for op in [&pocket, &drill] {
        let t = run(&mut s, "cam.toolpath", json!({"operation": op}));
        assert!(t["toolpath"]["work_plane"].is_array() && t["stats"]["moves"].as_u64().unwrap() >= 2, "{t}");
        let findings = t["toolpath"]["findings"].as_array().unwrap();
        assert!(findings.iter().all(|f| f["kind"]["kind"] != "not_generated"), "{t}");
    }
    let dir = std::env::temp_dir().join(format!("solidcraft-3plus2-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join("op10.nc");
    let r = run(&mut s, "cam.post", json!({"setup": setup, "path": file.to_string_lossy()}));
    let text = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{r}: {e}"));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(r["alerts"].as_array().is_none_or(|a| a.iter().all(|a| !a.as_str().unwrap_or("").contains("left out"))), "{r}\n{text}");
    let lines: Vec<&str> = text.lines().collect();
    // Each tilted operation: the table turns (B and C with the work offset), then G254, and G255
    // before the next turn and at the end.
    let dwo: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.trim() == "G254").map(|(i, _)| i).collect();
    assert_eq!(dwo.len(), 2, "{text}");
    assert!(lines.iter().filter(|l| l.trim() == "G255").count() >= 2, "{text}");
    let turn_before = |i: usize| lines[..i].iter().rev().find(|l| l.contains('B')).copied().unwrap_or("");
    let b_of = |line: &str| line.split_whitespace().find_map(|w| w.strip_prefix('B')).and_then(|v| v.parse::<f64>().ok()).unwrap_or(f64::NAN);
    let tips: Vec<f64> = dwo.iter().map(|&i| b_of(turn_before(i)).abs()).collect();
    let lean = (1.0 / 3f64.sqrt()).acos().to_degrees();
    assert!(tips.iter().any(|b| (b - lean).abs() < 1e-3) && tips.iter().any(|b| (b - 90.0).abs() < 1e-3), "{tips:?}\n{text}");
    // After G254 the plane's first point comes as X Y, then Z on its own block (Haas: both must
    // follow G254 before cutting).
    for &i in &dwo {
        let next: Vec<&str> = lines[i + 1..].iter().copied().take(3).collect();
        assert!(next.iter().any(|l| l.contains('X') && l.contains('Y') && !l.contains('Z')), "{next:?}\n{text}");
    }
    // The program ends with the rotaries home, the short way: no turn back through wound turns.
    let end = lines.iter().rposition(|l| l.contains("M30")).unwrap();
    assert!(lines[..end].iter().rev().take(6).any(|l| l.contains("B0.") && l.contains("C0.")), "{text}");
}
