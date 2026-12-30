//! 3+2 work planes: made from a face, X from an edge or the WCS, flipped, placed and checked
//! against a machine's rotary limits. Expected planes worked out by hand on a 60 x 40 x 20 plate.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_kernel::FaceSurface;

use super::*;
use crate::Session;
use crate::cmd::manufacture_toolpath::format_geometry_ref;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// `cam.work_plane` for a plane the machine can't turn to: given anyway (George's go-through
/// rule), with `reachable` false and why in the note. Returns the note.
fn unreachable(s: &mut Session, params: Value) -> String {
    let r = run(s, "cam.work_plane", params);
    assert_eq!(r["reachable"], json!(false), "{r}");
    assert!(r["rotary"].as_array().is_some_and(Vec::is_empty), "{r}");
    assert!(r["z_axis"].as_array().is_some_and(|z| z.len() == 3), "the plane is still given: {r}");
    r["note"].as_str().unwrap_or_default().to_string()
}

fn refused(s: &mut Session, id: &str, params: Value) -> String {
    match s.execute(id, &params) {
        Ok(v) => panic!("{id} {params} should be refused, gave {v}"),
        Err(e) => e.to_string(),
    }
}

/// A 60 x 40 x 20 plate from the origin up, with a 6 mm hole 10 deep down from the top at
/// (45, 20) and one through the right side (x = 60) at (y 20, z 10), 8 deep. One setup, WCS at
/// the design origin.
fn plate() -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 3, "height": 10, "base": [45, 20, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 3, "height": 8, "base": [60, 20, 10], "axis": [-1, 0, 0], "operation": "cut", "targets": ["Part"]}),
    );
    let setup = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    (s, setup)
}

fn face_named(s: &Session, pick: impl Fn(&FaceSurface) -> bool) -> String {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::face_names(b);
    let i = (0..names.len()).find(|i| solidcraft_kernel::face_surface(&b.body, *i).is_some_and(|f| pick(&f))).expect("face");
    format_geometry_ref("Part", &names[i])
}

fn face_index(s: &Session, pick: impl Fn(&FaceSurface) -> bool) -> usize {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    (0..solidcraft_doc::naming::face_names(b).len()).find(|i| solidcraft_kernel::face_surface(&b.body, *i).is_some_and(|f| pick(&f))).expect("face")
}

fn plane_facing(normal: [f64; 3]) -> impl Fn(&FaceSurface) -> bool {
    move |f| matches!(f, FaceSurface::Plane { normal: n, .. } if n.x * normal[0] + n.y * normal[1] + n.z * normal[2] > 0.999)
}

/// The edge of Part whose points all pass `on`.
fn edge_where(s: &Session, on: impl Fn(&Vec3) -> bool) -> (String, usize) {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::edge_names(b);
    let i = b.body.edge_faces_and_points().iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(&on)).expect("edge");
    (format_geometry_ref("Part", &names[i]), i)
}

fn three(v: &Value) -> [f64; 3] {
    let a: Vec<f64> = v.as_array().unwrap().iter().map(|c| c.as_f64().unwrap()).collect();
    [a[0], a[1], a[2]]
}

fn close(a: [f64; 3], b: [f64; 3]) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() < 1e-9)
}

fn add_machine(s: &mut Session, setup: &str, m: solidcraft_doc::manufacture::model::Machine) {
    let id = m.id.clone();
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines.push(m);
    run(s, "cam.setup.update", json!({"setup": setup, "machine": id}));
}

#[test]
fn a_side_face_gives_its_normal_the_wcs_origin_on_it_and_y_for_x() {
    let (mut s, setup) = plate();
    let right = face_named(&s, plane_facing([1.0, 0.0, 0.0]));
    let r = run(&mut s, "cam.work_plane", json!({"setup": setup, "face": right}));
    // Normal +X; the WCS origin moved along it onto x = 60; WCS X lies along the tool axis, so X
    // is the WCS Y.
    assert!(close(three(&r["z_axis"]), [1.0, 0.0, 0.0]), "{r}");
    assert!(close(three(&r["origin"]), [60.0, 0.0, 0.0]), "{r}");
    assert!(close(three(&r["x_axis"]), [0.0, 1.0, 0.0]), "{r}");
    assert!(r["note"].as_str().unwrap().contains("no machine"), "{r}");
    let flipped = run(&mut s, "cam.work_plane", json!({"setup": setup, "face": right, "flip": true}));
    assert!(close(three(&flipped["x_axis"]), [0.0, -1.0, 0.0]), "{flipped}");
    // The top face is the WCS itself, lifted to z = 20.
    let top = face_named(&s, plane_facing([0.0, 0.0, 1.0]));
    let r = run(&mut s, "cam.work_plane", json!({"setup": setup, "face": top}));
    assert!(close(three(&r["origin"]), [0.0, 0.0, 20.0]) && close(three(&r["x_axis"]), [1.0, 0.0, 0.0]), "{r}");
}

#[test]
fn x_follows_a_picked_edge_and_refuses_one_along_the_tool_axis() {
    let (mut s, setup) = plate();
    let right = face_named(&s, plane_facing([1.0, 0.0, 0.0]));
    // The upright edge at x = 60, y = 0: X along it, up or down as the edge runs.
    let (upright, _) = edge_where(&s, |p| (p.x - 60.0).abs() < 1e-9 && p.y.abs() < 1e-9);
    let r = run(&mut s, "cam.work_plane", json!({"setup": setup, "face": right, "x_edge": upright}));
    let x = three(&r["x_axis"]);
    assert!(close(x, [0.0, 0.0, 1.0]) || close(x, [0.0, 0.0, -1.0]), "{r}");
    // The bottom front edge runs along X, the tool axis.
    let (along, _) = edge_where(&s, |p| p.y.abs() < 1e-9 && p.z.abs() < 1e-9);
    let e = refused(&mut s, "cam.work_plane", json!({"setup": setup, "face": right, "x_edge": along}));
    assert!(e.contains("along the tool axis"), "{e}");
    let hole = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { .. }));
    let e = refused(&mut s, "cam.work_plane", json!({"setup": setup, "face": hole}));
    assert!(e.contains("not a flat face"), "{e}");
}

#[test]
fn the_machine_decides_what_can_be_reached() {
    let (mut s, setup) = plate();
    let right = face_named(&s, plane_facing([1.0, 0.0, 0.0]));
    let bottom = face_named(&s, plane_facing([0.0, 0.0, -1.0]));
    // No machine: a face pointing down is given with why it can't be reached; a side face is fine.
    let e = unreachable(&mut s, json!({"setup": setup, "face": bottom}));
    assert!(e.contains("points down"), "{e}");
    // The UMC-750: B -35..+120, so the side is B90 and the bottom (B180) is out of reach.
    add_machine(&mut s, &setup, solidcraft_cam_kinematics::umc_750());
    let r = run(&mut s, "cam.work_plane", json!({"setup": setup, "face": right}));
    let b = r["rotary"].as_array().unwrap().iter().find(|p| p["address"] == "B").expect("B");
    assert!((b["degrees"].as_f64().unwrap().abs() - 90.0).abs() < 1e-6, "{r}");
    assert!(r.get("note").is_none() && r["reachable"] == json!(true), "{r}");
    let e = unreachable(&mut s, json!({"setup": setup, "face": bottom}));
    assert!(e.contains("can't reach") && e.contains("outside the rotary limits"), "{e}");
    // A machine the kinematics can't model (one rotary table axis): the limits go unchecked
    // with a note, and a tool pointing down is marked out of reach.
    let mut fourth = solidcraft_cam_kinematics::umc_750();
    fourth.id = "hmc".into();
    fourth.name = "4th axis".into();
    fourth.table_axes.truncate(1);
    add_machine(&mut s, &setup, fourth);
    let r = run(&mut s, "cam.work_plane", json!({"setup": setup, "face": right}));
    assert!(r["note"].as_str().is_some_and(|n| n.contains("not checked")), "{r}");
    let e = unreachable(&mut s, json!({"setup": setup, "face": bottom}));
    assert!(e.contains("points down"), "{e}");
    // A three-axis machine reaches only the WCS Z.
    let mut vertical = solidcraft_cam_kinematics::umc_750();
    vertical.id = "vf2".into();
    vertical.name = "VF-2SS".into();
    vertical.table_axes.clear();
    add_machine(&mut s, &setup, vertical);
    let e = unreachable(&mut s, json!({"setup": setup, "face": right}));
    assert!(e.contains("no rotary axes"), "{e}");
    let top = face_named(&s, plane_facing([0.0, 0.0, 1.0]));
    assert_eq!(run(&mut s, "cam.work_plane", json!({"setup": setup, "face": top}))["reachable"], json!(true));
    // A given plane is checked the same way; an unusable one is still refused.
    let e = unreachable(&mut s, json!({"setup": setup, "plane": {"origin": [0, 0, 0], "x_axis": [0, 1, 0], "z_axis": [1, 0, 0]}}));
    assert!(e.contains("no rotary axes"), "{e}");
    let e = refused(&mut s, "cam.work_plane", json!({"setup": setup, "plane": {"origin": [0, 0, 0], "x_axis": [1, 0, 0], "z_axis": [1, 0, 0]}}));
    assert!(e.contains("right angles"), "{e}");
}

/// Typed angles stand the tool where the machine's own rotaries put it, the same as the face square to
/// it, and X runs as on a face. A machine with no two rotaries to type takes none.
#[test]
fn typed_angles_set_the_tool_axis_as_the_face_does() {
    let (mut s, setup) = plate();
    let named = |s: &Session| rotary_addresses(&s.doc.manufacture, &setup);
    assert_eq!(named(&s), Some(['B', 'C']), "no machine named: the shop's trunnions");
    add_machine(&mut s, &setup, solidcraft_cam_kinematics::umc_750());
    assert_eq!(named(&s), Some(['B', 'C']));
    for normal in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]] {
        let face = face_named(&s, plane_facing(normal));
        let by_face = run(&mut s, "cam.work_plane", json!({"setup": setup, "face": face}));
        let at: Vec<f64> = by_face["rotary"].as_array().unwrap().iter().map(|p| p["degrees"].as_f64().unwrap()).collect();
        let typed = run(&mut s, "cam.work_plane", json!({"setup": setup, "angles": at}));
        for key in ["x_axis", "z_axis"] {
            assert!(close(three(&typed[key]), three(&by_face[key])), "{normal:?} {key}: {typed} and {by_face}");
        }
        assert_eq!((three(&typed["origin"]), &typed["reachable"]), ([0.0; 3], &json!(true)));
        let round = run(&mut s, "cam.work_plane", json!({"setup": setup, "angles": at, "flip": true}));
        assert!(close(three(&round["x_axis"]), three(&by_face["x_axis"]).map(|c| -c)), "{round}");
    }
    let level = run(&mut s, "cam.work_plane", json!({"setup": setup, "angles": [0, 30]}));
    assert!(close(three(&level["z_axis"]), [0.0, 0.0, 1.0]), "C alone turns the part, not the tool: {level}");
    let e = unreachable(&mut s, json!({"setup": setup, "angles": [170, 0]}));
    assert!(e.contains("outside the rotary limits"), "{e}");
    let e = refused(&mut s, "cam.work_plane", json!({"setup": setup, "angles": [30, 0], "plane": {"origin": [0, 0, 0], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]}}));
    assert!(e.contains("exactly one"), "{e}");
    let mut vertical = solidcraft_cam_kinematics::umc_750();
    vertical.id = "vf2".into();
    vertical.table_axes.clear();
    add_machine(&mut s, &setup, vertical);
    assert_eq!(named(&s), None);
    let e = refused(&mut s, "cam.work_plane", json!({"setup": setup, "angles": [30, 0]}));
    assert!(e.contains("no two rotary axes"), "{e}");
}

#[test]
fn points_rays_and_levels_follow_the_plane() {
    let (s, setup) = plate();
    let plane: Plane = ([60.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]);
    // Plane Y = Z x X = (1,0,0) x (0,1,0) = (0,0,1).
    let p = plane_to_design(&s, &setup, Some(&plane), [5.0, 7.0, 2.0]).unwrap();
    assert!(close([p.x, p.y, p.z], [62.0, 5.0, 7.0]), "{p:?}");
    let q = plane_to_design(&s, &setup, None, [5.0, 7.0, 2.0]).unwrap();
    assert!(close([q.x, q.y, q.z], [5.0, 7.0, 2.0]), "{q:?}");
    // A ray from x = 100 straight back down -X meets the plane's Z = 0 at its (y, z).
    let hit = plane_ray(&s, &setup, Some(&plane), Vec3::new(100.0, 12.0, 9.0), Vec3::new(-1.0, 0.0, 0.0), 0.0).unwrap();
    assert!((hit[0] - 12.0).abs() < 1e-9 && (hit[1] - 9.0).abs() < 1e-9, "{hit:?}");
    assert!(plane_ray(&s, &setup, Some(&plane), Vec3::new(100.0, 12.0, 9.0), Vec3::new(0.0, 1.0, 0.0), 0.0).is_none());

    let st = s.world_state().unwrap();
    let right = face_index(&s, plane_facing([1.0, 0.0, 0.0]));
    let top = face_index(&s, plane_facing([0.0, 0.0, 1.0]));
    let side_hole = face_index(&s, |f| matches!(f, FaceSurface::Cylinder { axis, .. } if axis.x.abs() > 0.99));
    let top_hole = face_index(&s, |f| matches!(f, FaceSurface::Cylinder { axis, .. } if axis.z.abs() > 0.99));
    assert_eq!(face_level(&st, &s, &setup, Some(&plane), "Part", right), FaceLevel::Facing);
    assert_eq!(face_level(&st, &s, &setup, Some(&plane), "Part", top), FaceLevel::Other);
    assert_eq!(face_level(&st, &s, &setup, Some(&plane), "Part", side_hole), FaceLevel::Along);
    assert_eq!(face_level(&st, &s, &setup, Some(&plane), "Part", top_hole), FaceLevel::Other);
    assert_eq!(face_level(&st, &s, &setup, None, "Part", top), FaceLevel::Facing);
    assert_eq!(face_level(&st, &s, &setup, None, "Part", top_hole), FaceLevel::Along);
    // The upright edge at x = 60, y = 0 is level to the side plane, not to the WCS.
    let (_, upright) = edge_where(&s, |p| (p.x - 60.0).abs() < 1e-9 && p.y.abs() < 1e-9);
    assert!(edge_is_level(&st, &s, &setup, Some(&plane), "Part", upright));
    assert!(!edge_is_level(&st, &s, &setup, None, "Part", upright));
    // Why a click was not taken (George, 2026-12-10): with the tool on the side plane the top is
    // turned a right angle from it, the right side faces it, the left side points away, and a
    // hole's wall is not flat.
    let left = face_index(&s, plane_facing([-1.0, 0.0, 0.0]));
    let tilt = |plane: Option<&Plane>, f: usize| face_tilt(&st, &s, &setup, plane, "Part", f);
    assert!((tilt(Some(&plane), top).unwrap() - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
    assert!(tilt(Some(&plane), right).unwrap().abs() < 1e-9);
    assert!((tilt(Some(&plane), left).unwrap() - std::f64::consts::PI).abs() < 1e-9);
    assert!(tilt(None, top).unwrap().abs() < 1e-9);
    assert_eq!(tilt(None, top_hole), None);
}

#[test]
fn an_edge_click_stands_for_its_whole_level_loop() {
    let (s, setup) = plate();
    let st = s.world_state().unwrap();
    let top_z = st.body("Part").unwrap().body.edge_faces_and_points().iter().flat_map(|(_, p)| p.iter().map(|q| q.z)).fold(f64::MIN, f64::max);
    // The top front edge: the top face's outer loop, four edges, all level.
    let (_, front) = edge_where(&s, |p| p.y.abs() < 1e-9 && (p.z - top_z).abs() < 1e-9);
    let lp = edge_loop(&st, &s, &setup, None, "Part", front);
    assert_eq!(lp.len(), 4, "{lp:?}");
    assert!(lp.contains(&front));
    assert!(lp.iter().all(|e| edge_is_level(&st, &s, &setup, None, "Part", *e)));
    // An upright corner edge lies in no level loop: it stays alone.
    let (_, upright) = edge_where(&s, |p| (p.x - 60.0).abs() < 1e-9 && p.y.abs() < 1e-9);
    assert_eq!(edge_loop(&st, &s, &setup, None, "Part", upright), vec![upright]);
    // Seen from the side plane, the same upright edge is level, and so is the right face's loop.
    let plane: Plane = ([60.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]);
    assert_eq!(edge_loop(&st, &s, &setup, Some(&plane), "Part", upright).len(), 4);
}

#[test]
fn a_wall_click_stands_for_its_floor_side_or_top_loop() {
    let (s, setup) = plate();
    let st = s.world_state().unwrap();
    let pts = st.body("Part").unwrap().body.edge_faces_and_points();
    let z_of = |lp: &[usize]| lp.iter().map(|e| pts[*e].1[0].z).collect::<Vec<_>>();
    // The front wall: its floor side is the bottom outline, its top the top face's outer loop.
    let front = face_index(&s, plane_facing([0.0, -1.0, 0.0]));
    let low = wall_click(&st, &s, &setup, None, "Part", front, false).unwrap();
    assert_eq!(low.len(), 4, "{low:?}");
    assert!(z_of(&low).iter().all(|z| z.abs() < 1e-9), "{:?}", z_of(&low));
    let high = wall_click(&st, &s, &setup, None, "Part", front, true).unwrap();
    assert_eq!(high.len(), 4, "{high:?}");
    assert!(z_of(&high).iter().all(|z| (z - 20.0).abs() < 1e-9), "{:?}", z_of(&high));
    // The blind hole's wall: its floor side is the round edge 10 mm down.
    let hole = face_index(&s, |f| matches!(f, FaceSurface::Cylinder { axis, .. } if axis.z.abs() > 0.99));
    let ring = wall_click(&st, &s, &setup, None, "Part", hole, false).unwrap();
    assert!(!ring.is_empty() && z_of(&ring).iter().all(|z| (z - 10.0).abs() < 1e-9), "{:?}", z_of(&ring));
    // The top face is a floor and the bottom an underside: a click on either stands for no loop.
    let top = face_index(&s, plane_facing([0.0, 0.0, 1.0]));
    assert_eq!(wall_click(&st, &s, &setup, None, "Part", top, false), Err(NotAWall::Floor));
    let bottom = face_index(&s, plane_facing([0.0, 0.0, -1.0]));
    assert_eq!(wall_click(&st, &s, &setup, None, "Part", bottom, false), Err(NotAWall::Underside));
}

/// Never a gouge (Verify Vera on the picking plan): a drafted-open wall stands for its bottom
/// loop, an overhanging one for its top loop, a wall leaning past [`WALL_DRAFT_MAX`] for none.
/// A 60 x 40 x 20 block with two tapered holes 8 deep from the top, radius 6 at one end and 4 at
/// the other (14 degrees off the axis): at x 15 wide at the top, at x 45 wide at the bottom.
#[test]
fn a_drafted_wall_follows_its_bottom_and_an_overhang_its_top() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(
        &mut s,
        "solid.cone",
        json!({"base": [15, 20, 20], "axis": [0, 0, -1], "radius": 6, "top_radius": 4, "height": 8, "operation": "cut", "targets": ["Part"]}),
    );
    run(
        &mut s,
        "solid.cone",
        json!({"base": [45, 20, 12], "axis": [0, 0, 1], "radius": 6, "top_radius": 4, "height": 8, "operation": "cut", "targets": ["Part"]}),
    );
    let setup = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let pts = b.body.edge_faces_and_points();
    let cone_at = |x: f64| {
        (0..solidcraft_doc::naming::face_names(b).len())
            .find(|i| {
                matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Cone { .. }))
                    && b.body
                        .topology()
                        .face_edge_loops(*i)
                        .unwrap_or_default()
                        .iter()
                        .flatten()
                        .any(|(e, _)| pts[*e as usize].1.iter().all(|p| ((p.x - x).powi(2) + (p.y - 20.0).powi(2)).sqrt() < 7.0))
            })
            .expect("cone")
    };
    let z_of = |lp: &[usize]| lp.iter().map(|e| pts[*e].1[0].z).collect::<Vec<_>>();
    let drafted = wall_click(&st, &s, &setup, None, "Part", cone_at(15.0), false).unwrap();
    assert!(z_of(&drafted).iter().all(|z| (z - 12.0).abs() < 1e-6), "the bottom: {:?}", z_of(&drafted));
    let overhang = wall_click(&st, &s, &setup, None, "Part", cone_at(45.0), false).unwrap();
    assert!(z_of(&overhang).iter().all(|z| (z - 20.0).abs() < 1e-6), "the top: {:?}", z_of(&overhang));
    // A chamfer takes the top either way.
    let top = wall_click(&st, &s, &setup, None, "Part", cone_at(15.0), true).unwrap();
    assert!(z_of(&top).iter().all(|z| (z - 20.0).abs() < 1e-6), "{:?}", z_of(&top));
}

/// A wall whose bottom edges go round two loops stands for neither (Verify Vera): the front wall
/// of a 60 x 40 x 20 block with a 10 wide, 5 high slot cut right across its underside.
#[test]
fn a_wall_on_two_loops_asks_for_an_edge() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 10, "width": 40, "height": 5, "corner": [25, 0, 0], "operation": "cut", "targets": ["Part"]}));
    let setup = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    let st = s.world_state().unwrap();
    let front = face_index(&s, plane_facing([0.0, -1.0, 0.0]));
    assert_eq!(wall_click(&st, &s, &setup, None, "Part", front, false), Err(NotAWall::TwoLoops));
    assert!(wall_click(&st, &s, &setup, None, "Part", front, true).is_ok(), "its top is one loop");
}

/// `body`'s faces that read as a modelled chamfer in `setup`'s WCS, with their size.
fn chamfers(s: &Session, setup: &str) -> Vec<(usize, ChamferFace)> {
    let st = s.world_state().unwrap();
    let n = solidcraft_doc::naming::face_names(st.body("Part").unwrap()).len();
    (0..n).filter_map(|i| chamfer_face(&st, s, setup, None, "Part", i).map(|c| (i, c))).collect()
}

/// A 60 x 40 x 20 plate with an 8 mm hole right through at (20, 20), both its mouths chamfered
/// 1 mm, and the bottom front edge chamfered 1 mm (Vera, #237): only the top countersink faces a
/// tool coming down Z, so only it is a chamfer, 1 wide, 1 high, 45 degrees from the axis.
#[test]
fn only_chamfers_facing_the_tool_count_and_a_countersink_has_its_size() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 4, "height": 20, "base": [20, 20, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    run(&mut s, "solid.chamfer", json!({"edges": [[24, 20, 20], [24, 20, 0], [30, 0, 0]], "distance": 1, "body": "Part"}));
    let setup = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let cone = |up: bool| {
        (0..solidcraft_doc::naming::face_names(b).len())
            .find(|i| {
                matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Cone { .. }))
                    && b.body
                        .edge_faces_and_points()
                        .iter()
                        .any(|(fs, pts)| fs.contains(&(*i as u32)) && pts.iter().all(|p| if up { p.z > 19.0 - 1e-6 } else { p.z < 1.0 + 1e-6 }))
            })
            .expect("cone")
    };
    let (top, bottom) = (cone(true), cone(false));
    let down_plane = face_index(&s, |f| matches!(f, FaceSurface::Plane { normal, .. } if normal.z < -0.5 && normal.z > -0.9));
    assert_eq!(chamfer_face(&st, &s, &setup, None, "Part", bottom), None, "the hole's bottom mouth faces down");
    assert_eq!(chamfer_face(&st, &s, &setup, None, "Part", down_plane), None, "the bottom edge's chamfer faces down");
    let c = chamfer_face(&st, &s, &setup, None, "Part", top).expect("the countersink");
    assert!((c.width - 1.0).abs() < 1e-6 && (c.height - 1.0).abs() < 1e-6, "{c:?}");
    assert!((c.angle - std::f64::consts::FRAC_PI_4).abs() < 1e-6, "{c:?}");
    assert_eq!(chamfers(&s, &setup).iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![top], "nothing else");
    let (edges, _) = chamfer_edges(&st, &s, &setup, None, "Part", top).expect("its wall edge");
    let all = b.body.edge_faces_and_points();
    assert!(!edges.is_empty() && edges.iter().all(|e| all[*e].1.iter().all(|p| (p.z - 19.0).abs() < 1e-6)), "the hole's edge at the chamfer's foot");

    // A drilling's pick of the hole (its wall, or the countersink's top edge) finds the
    // countersink, 1 wide out from the wall (Vera, 2026-12-07).
    let wall = face_index(&s, |f| matches!(f, FaceSurface::Cylinder { .. }));
    assert_eq!(hole_countersink(&st, &s, &setup, None, "Part", Some(wall), None).map(|c| c.width), Some(c.width));
    let rim = all.iter().position(|(fs, pts)| fs.contains(&(top as u32)) && pts.iter().all(|p| (p.z - 20.0).abs() < 1e-6)).expect("top edge");
    assert_eq!(hole_countersink(&st, &s, &setup, None, "Part", None, Some(rim)).map(|c| c.width), Some(c.width));
    let side = face_index(&s, |f| matches!(f, FaceSurface::Plane { normal, .. } if normal.x > 0.9));
    assert_eq!(hole_countersink(&st, &s, &setup, None, "Part", Some(side), None), None, "no countersink beside a side face");
}

/// A 40 x 30 x 10 boss with its four upright corners rounded 5 mm and its whole top edge
/// chamfered 1 mm (Vera, #237): four flat chamfer faces and four cone corners are one chamfer, and
/// a click on any of them picks the same closed ring of eight wall-side edges at z 9.
#[test]
fn a_boss_chamfer_of_flats_and_cone_corners_is_one_closed_ring() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.fillet", json!({"edges": [[0, 0, 5], [40, 0, 5], [40, 30, 5], [0, 30, 5]], "radius": 5}));
    let k = 5.0 - 5.0 * std::f64::consts::FRAC_1_SQRT_2;
    let tops = [
        [20.0, 0.0, 10.0],
        [40.0, 15.0, 10.0],
        [20.0, 30.0, 10.0],
        [0.0, 15.0, 10.0],
        [k, k, 10.0],
        [40.0 - k, k, 10.0],
        [40.0 - k, 30.0 - k, 10.0],
        [k, 30.0 - k, 10.0],
    ];
    run(&mut s, "solid.chamfer", json!({"edges": tops, "distance": 1, "body": "Part"}));
    let setup = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let found = chamfers(&s, &setup);
    let cones = found.iter().filter(|(i, _)| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Cone { .. }))).count();
    assert_eq!((found.len(), cones), (8, 4), "four flats and four cone corners: {found:?}");
    let all = b.body.edge_faces_and_points();
    let mut rings = found.iter().map(|(i, _)| chamfer_edges(&st, &s, &setup, None, "Part", *i).expect("a ring").0);
    let ring = rings.next().unwrap();
    assert!(rings.all(|r| r == ring), "every face of the chamfer gives the same ring");
    assert_eq!(ring.len(), 8, "four straight edges and four arcs");
    assert!(ring.iter().all(|e| all[*e].1.iter().all(|p| (p.z - 9.0).abs() < 1e-6)), "all at the chamfer's foot");
    // Closed: every end point of the ring is shared by exactly two of its edges.
    let ends: Vec<Vec3> = ring.iter().flat_map(|e| [all[*e].1[0], *all[*e].1.last().unwrap()]).collect();
    for p in &ends {
        assert_eq!(
            ends.iter().filter(|q| ((q.x - p.x).powi(2) + (q.y - p.y).powi(2) + (q.z - p.z).powi(2)).sqrt() < 1e-6).count(),
            2,
            "an open end at {p:?}"
        );
    }
}

/// The 2.5D tests' plate (60 x 40 x 20, a 20 x 20 x 5 pocket cut into the top at x, y 10..30,
/// a tool T1 of 10 mm, stock around it) with a 5 mm hole 8 deep into the +X side at (y 10,
/// z 10), the top far corner cut off 18 mm back along each edge (a face leaning out along
/// (1, 1, 1), room for the 10 mm cutter), and the setup on the UMC-750.
fn umc_plate() -> (Session, String) {
    let (mut s, setup) = super::super::manufacture_toolpath::tests::plate();
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 2.5, "height": 8, "base": [60, 10, 10], "axis": [-1, 0, 0], "operation": "cut", "targets": ["Part"]}),
    );
    run(&mut s, "solid.vertex_chamfer", json!({"vertices": [[60, 40, 20]], "distance": 18, "body": "Part"}));
    add_machine(&mut s, &setup, solidcraft_cam_kinematics::umc_750());
    (s, setup)
}

/// The flat face of Part facing `normal` whose plane passes nearest `through`.
fn flat_face_at(s: &Session, normal: [f64; 3], through: [f64; 3]) -> String {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::face_names(b);
    let off = |i: usize| match solidcraft_kernel::face_surface(&b.body, i) {
        Some(FaceSurface::Plane { normal: n, point }) => {
            let n = n.vec();
            (n.x * normal[0] + n.y * normal[1] + n.z * normal[2] > 0.999)
                .then(|| (n.x * (point.x - through[0]) + n.y * (point.y - through[1]) + n.z * (point.z - through[2])).abs())
        }
        _ => None,
    };
    let i = (0..names.len()).filter_map(|i| off(i).map(|d| (i, d))).min_by(|a, b| a.1.total_cmp(&b.1)).expect("face").0;
    format_geometry_ref("Part", &names[i])
}

fn rotary_of(r: &Value, address: &str) -> f64 {
    r["rotary"].as_array().unwrap().iter().find(|p| p["address"] == address).and_then(|p| p["degrees"].as_f64()).expect("rotary")
}

#[test]
fn the_tool_axis_points_out_of_the_material_on_faces_made_by_cuts_and_chamfers() {
    // Verify Vera (#444): a face a cut or chamfer made can hold its surface reversed; the tool
    // axis must still be its outward side, or the tool would come at the part from inside it.
    let (mut s, setup) = umc_plate();
    let wcs = s.doc.manufacture.setup(&setup).unwrap().wcs.clone();
    assert!(wcs.x_axis == [1.0, 0.0, 0.0] && wcs.z_axis == [0.0, 0.0, 1.0], "the plate's WCS is the design's axes: {wcs:?}");
    let k = 1.0 / 3f64.sqrt();
    // (face's outward normal, a point inside the face, design coordinates)
    let faces = [
        ([k, k, k], [54.0, 34.0, 14.0], "the chamfer"),
        ([1.0, 0.0, 0.0], [10.0, 20.0, 17.5], "the pocket's wall at x 10"),
        ([0.0, 0.0, 1.0], [20.0, 20.0, 15.0], "the pocket's floor"),
        ([1.0, 0.0, 0.0], [60.0, 30.0, 5.0], "the +X side"),
    ];
    for (normal, on, what) in faces {
        let face = flat_face_at(&s, normal, on);
        let r = run(&mut s, "cam.work_plane", json!({"setup": setup, "face": face}));
        let z = three(&r["z_axis"]);
        let st = s.world_state().unwrap();
        let b = &st.body("Part").unwrap().body;
        let at = |d: f64| b.classify_point(solidcraft_kernel::api::record::Vec3::new(on[0] + z[0] * d, on[1] + z[1] * d, on[2] + z[2] * d)).unwrap();
        assert_eq!(at(1.0), solidcraft_kernel::PointClass::Outside, "{what}: 1 mm along the tool axis must be air: {r}");
        assert_eq!(at(-1.0), solidcraft_kernel::PointClass::Inside, "{what}: 1 mm back along the tool axis must be the part: {r}");
    }
    // B's sign, not its size (the command rounds to a thousandth of a degree): B turns about
    // (0, -1, 0), so the +X side comes up at B+90 and the leaning chamfer at B+54.736 (the B-
    // answers are past the -35 limit).
    let side = flat_face_at(&s, [1.0, 0.0, 0.0], [60.0, 30.0, 5.0]);
    let r = run(&mut s, "cam.work_plane", json!({"setup": setup, "face": side}));
    assert!((rotary_of(&r, "B") - 90.0).abs() < 1e-6, "{r}");
    let corner = flat_face_at(&s, [k, k, k], [54.0, 34.0, 14.0]);
    let r = run(&mut s, "cam.work_plane", json!({"setup": setup, "face": corner}));
    assert!((rotary_of(&r, "B") - k.acos().to_degrees()).abs() < 1e-3, "{r}");
}

/// A tilted toolpath on a machine with no rotary table is never left clear: Simulate names it as
/// not checked, beside a straight one that is, and on a UMC it says nothing of the sort.
#[test]
fn a_tilted_toolpath_the_machine_cant_reach_is_marked_as_not_checked() {
    use super::super::manufacture_toolpath::tests::{add_op, passes};
    let (mut s, setup) = umc_plate();
    let side_hole = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 2.5).abs() < 1e-9));
    let side = flat_face_at(&s, [1.0, 0.0, 0.0], [60.0, 30.0, 5.0]);
    let p = run(&mut s, "cam.work_plane", json!({"setup": setup, "face": side}));
    let drill = json!({"strategy": "drill", "holes": [side_hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}});
    let kind = |x: Value, z: Value| json!({"kind": "positional", "origin": p["origin"], "x_axis": x, "z_axis": z, "strategy": drill});
    let tilted = add_op(&mut s, &setup, kind(p["x_axis"].clone(), p["z_axis"].clone()));
    let straight = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(0.5, 0.0)}));
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let marked = |s: &mut Session| -> Vec<(String, String)> {
        let r = run(s, "cam.simulate", json!({"setup": setup}));
        let all = r["unchecked_operations"].as_array().cloned().unwrap_or_default();
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let on_it: Vec<_> = all.iter().map(|u| (text(&u["operation"]), text(&u["why"]))).filter(|(_, w)| w.contains("on the machine")).collect();
        // Said in the setup's own list and in red too, or the bar would still read as clear.
        assert!(on_it.iter().all(|(_, w)| r["unchecked"].to_string().contains(w) && r["alerts"].to_string().contains(w)), "{r}");
        on_it
    };
    assert!(marked(&mut s).is_empty());
    add_machine(&mut s, &setup, super::super::manufacture_output::tests::vf2());
    let said = marked(&mut s);
    assert!(said.len() == 1 && said[0].0 == tilted && said[0].0 != straight, "{said:?}");
    assert!(said[0].1.contains("Haas VF-2SS has no rotary table, and the tool is tilted"), "{said:?}");
    // Nor on a table that tilts, but not as far.
    let mut short = solidcraft_cam_kinematics::umc_750();
    short.id = "short".into();
    let b = short.table_axes.iter_mut().find(|a| a.address == 'B').unwrap();
    (b.limits.min, b.limits.max) = (Some(-0.5), Some(0.5));
    add_machine(&mut s, &setup, short);
    let said = marked(&mut s);
    assert!(said.len() == 1 && said[0].0 == tilted && said[0].1.contains("outside the rotary limits"), "{said:?}");
}

#[test]
fn a_setup_tilted_from_faces_generates_and_posts_through_dwo_on_the_umc() {
    use super::super::manufacture_toolpath::tests::{add_op, passes};
    let (mut s, setup) = umc_plate();
    let plane_of = |s: &mut Session, face: &str| {
        let p = run(s, "cam.work_plane", json!({"setup": setup, "face": face}));
        json!({"kind": "positional", "origin": p["origin"].clone(), "x_axis": p["x_axis"].clone(), "z_axis": p["z_axis"].clone()})
    };
    // The leaning chamfer cleared flat (a pocket on its own face, 0.5 mm down to the face), and
    // the side hole drilled square into the +X side.
    let k = 1.0 / 3f64.sqrt();
    let corner = flat_face_at(&s, [k, k, k], [54.0, 34.0, 14.0]);
    let mut pocket = plane_of(&mut s, &corner);
    pocket["strategy"] = json!({"strategy": "pocket2d", "faces": [corner], "passes": passes(0.5, 0.0)});
    let pocket = add_op(&mut s, &setup, pocket);
    let side_hole = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 2.5).abs() < 1e-9));
    let side = flat_face_at(&s, [1.0, 0.0, 0.0], [60.0, 30.0, 5.0]);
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
    // A block is the code alone, whether or not the post numbers its lines (N55 G254).
    let block_is = |l: &str, code: &str| {
        let words: Vec<&str> = l.split_whitespace().filter(|w| !w.strip_prefix('N').is_some_and(|n| n.parse::<u64>().is_ok())).collect();
        words == [code]
    };
    let dwo: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| block_is(l, "G254")).map(|(i, _)| i).collect();
    assert_eq!(dwo.len(), 2, "{text}");
    assert!(lines.iter().filter(|l| block_is(l, "G255")).count() >= 2, "{text}");
    let turn_before = |i: usize| lines[..i].iter().rev().find(|l| l.contains('B')).copied().unwrap_or("");
    let b_of = |line: &str| line.split_whitespace().find_map(|w| w.strip_prefix('B')).and_then(|v| v.parse::<f64>().ok()).unwrap_or(f64::NAN);
    // Signed: both faces come up on the B+ side (see the test above).
    let tips: Vec<f64> = dwo.iter().map(|&i| b_of(turn_before(i))).collect();
    let lean = k.acos().to_degrees();
    assert!(tips.iter().any(|b| (b - lean).abs() < 1e-3) && tips.iter().any(|b| (b - 90.0).abs() < 1e-3), "{tips:?}\n{text}");
    // After G254 the plane's first point comes as X Y, then Z on its own block.
    for &i in &dwo {
        let next: Vec<&str> = lines[i + 1..].iter().copied().take(3).collect();
        assert!(next.iter().any(|l| l.contains('X') && l.contains('Y') && !l.contains('Z')), "{next:?}\n{text}");
    }
    // In 3+2 C stays within ±180°, so no G28 unwind between turns (that is only written past
    // ±180°, Setting 108); the program ends with the rotaries home.
    assert!(!text.contains("G28 C"), "{text}");
    let end = lines.iter().rposition(|l| l.contains("M30")).unwrap();
    assert!(lines[..end].iter().rev().take(6).any(|l| l.contains("B0.") && l.contains("C0.")), "{text}");
}

/// Bill 2026-12-16 (a closed slot): a straight wall of an imported part, flat but kept
/// as a B-spline patch, picked nothing in a Bore. A flat wall is read by the kernel's flatness
/// test whatever surface holds it: the plate's four sides, recorded again as bilinear B-spline
/// patches through the same plane (with the side hole's floor, square to X), are walls to the
/// tool axis; its top and bottom are not, and a side is no wall to an axis leaning across it.
#[test]
fn a_flat_wall_held_as_a_spline_is_a_wall() {
    use solidcraft_kernel::api::record::brep::Surface;
    let (s, _) = plate();
    let st = s.world_state().unwrap();
    let mut record = st.body("Part").unwrap().body.record().clone();
    let mut sides = Vec::new();
    for (i, face) in record.faces.iter_mut().enumerate() {
        let Surface::Plane { origin: o, u_axis: u, v_axis: v } = face.surface else { continue };
        if u[2].abs() < 1e-9 && v[2].abs() < 1e-9 {
            continue; // level: the top, the bottom, the top hole's floor
        }
        let [[u0, u1], [v0, v1]] = face.domain;
        let at = |a: f64, b: f64| [o[0] + a * u[0] + b * v[0], o[1] + a * u[1] + b * v[1], o[2] + a * u[2] + b * v[2]];
        face.surface = Surface::Spline {
            u_knots: vec![u0, u0, u1, u1],
            v_knots: vec![v0, v0, v1, v1],
            points: vec![vec![at(u0, v0), at(u0, v1)], vec![at(u1, v0), at(u1, v1)]],
        };
        sides.push(i);
    }
    assert_eq!(sides.len(), 5, "four sides and the side hole's floor");
    let body = solidcraft_kernel::Body::from_record(record).unwrap();
    let z = [0.0, 0.0, 1.0];
    let walls: Vec<usize> = (0..body.face_count()).filter(|f| flat_wall(&body, *f, z)).collect();
    for f in &sides {
        assert!(solidcraft_kernel::face_surface(&body, *f).is_none(), "face {f} is held as a spline");
    }
    assert_eq!(walls, sides, "the walls");
    let lean = [0.0, 1e-3, 1.0];
    let n = (lean[1] * lean[1] + 1.0f64).sqrt();
    let lean = [0.0, lean[1] / n, 1.0 / n];
    assert!(sides.iter().filter(|f| flat_wall(&body, **f, lean)).count() < sides.len(), "a leaning axis");
}

/// The faces a dragged height snaps to: the plate's top (20) and the blind hole's floor (10) in
/// the WCS, its bottom face facing away; on the right side's plane, that face (0) and the side
/// hole's floor 8 in (-8).
#[test]
fn a_dragged_height_snaps_to_the_floors_and_tops_the_tool_faces() {
    let (s, setup) = plate();
    let st = s.world_state().unwrap();
    let near = |got: Vec<f64>, want: &[f64]| got.len() == want.len() && got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6);
    let wcs = facing_heights(&st, &s, &setup, None);
    assert!(near(wcs.clone(), &[10.0, 20.0]), "{wcs:?}");
    let plane: Plane = ([60.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]);
    let side = facing_heights(&st, &s, &setup, Some(&plane));
    assert!(near(side.clone(), &[-8.0, 0.0]), "{side:?}");
    assert!(facing_heights(&st, &s, "no such setup", None).is_empty());
}

/// A straight piece for [`walk_chain`]: from `a` to `b`.
fn piece(a: [f64; 3], b: [f64; 3]) -> Option<ChainEnds> {
    Some(ChainEnds { at: [a, b], out: [sub(b, a), sub(a, b)], side: None })
}

/// A chain runs on through smooth joins (whichever way round each piece is held) and stops at
/// a corner, at a fork, at a free end and where `ok` refuses; a closed chain comes back round.
#[test]
fn a_chain_follows_smooth_joins_and_stops_at_corners_forks_and_ends() {
    let mut edges =
        vec![piece([0.0, 0.0, 0.0], [10.0, 0.0, 0.0]), piece([20.0, 0.0, 0.0], [10.0, 0.0, 0.0]), piece([20.0, 0.0, 0.0], [20.0, 10.0, 0.0])];
    assert_eq!(walk_chain(&edges, 0, |_| true).edges, vec![0, 1], "on through the turned piece, then a corner");
    // Started from the other piece, held the other way round, the walk runs back along it: the same
    // edges, listed the way the clicked one runs.
    assert_eq!(walk_chain(&edges, 1, |_| true).edges, vec![1, 0]);
    assert_eq!(walk_chain(&edges, 0, |e| e != 1).edges, vec![0], "refused");
    edges.push(piece([20.0, 0.0, 0.0], [30.0, 0.0, 0.0]));
    assert_eq!(walk_chain(&edges, 0, |_| true).edges, vec![0, 1, 3], "on past the corner");
    edges.push(Some(ChainEnds { at: [[20.0, 0.0, 0.0], [30.0, 2.0, 0.0]], out: [[1.0, 0.0, 0.0], [-1.0, -0.4, 0.0]], side: None }));
    assert_eq!(walk_chain(&edges, 0, |_| true).edges, vec![0, 1], "two smooth ways on: a fork stops it");
    // Four quarter circles: closed, so the walk comes back round to the first.
    let quarter = |k: f64| {
        let (a, b) = (k * std::f64::consts::FRAC_PI_2, (k + 1.0) * std::f64::consts::FRAC_PI_2);
        let p = |t: f64| [10.0 * t.det_cos(), 10.0 * t.det_sin(), 0.0];
        let tan = |t: f64| [-t.det_sin(), t.det_cos(), 0.0];
        Some(ChainEnds { at: [p(a), p(b)], out: [tan(a), scale(tan(b), -1.0)], side: None })
    };
    let ring: Vec<_> = (0..4).map(|k| quarter(f64::from(k))).collect();
    let round = walk_chain(&ring, 2, |_| true);
    assert!(round.closed && !round.capped, "{round:?}");
    let mut taken = round.edges.clone();
    taken.sort_unstable();
    assert_eq!(taken, vec![0, 1, 2, 3]);
    assert!(round.reversed.iter().all(|r| !r), "every quarter runs start to end");
    assert!(!walk_chain(&edges, 0, |_| true).closed);
}

/// A 60 x 40 x 20 block with a slot 10 wide and 5 deep cut in from its right side (x = 60), its
/// closed end's corners rounded r 4, and the slot's top edges chamfered 1 mm. The chamfer's
/// lower edge (z 19, where it meets the slot wall) lies on no level face loop: one click on it
/// runs round the slot's end and stops where the slot comes out at the side.
#[test]
fn an_open_slots_edge_chains_round_its_end_and_stops_at_the_side() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 21, "width": 10, "height": 5, "corner": [40, 15, 15], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "solid.fillet", json!({"edges": [[40, 15, 17], [40, 25, 17]], "radius": 4, "body": "Part"}));
    let tops = json!([[50, 15, 20], [41.172, 16.172, 20], [40, 20, 20], [41.172, 23.828, 20], [50, 25, 20]]);
    run(&mut s, "solid.chamfer", json!({"edges": tops, "distance": 1, "body": "Part"}));
    let setup = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    let (_, edge) = edge_where(&s, |p| (p.y - 15.0).abs() < 1e-6 && (p.z - 19.0).abs() < 1e-6 && p.x > 43.0);
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let pts = b.body.edge_faces_and_points();
    assert_eq!(edge_loop(&st, &s, &setup, None, "Part", edge), vec![edge], "no level face loop through it");
    let found = edge_chain(&st, &s, &setup, None, "Part", edge, true);
    assert!(!found.closed && !found.capped, "{found:?}");
    let chain = found.edges.clone();
    let all: Vec<Vec3> = chain.iter().flat_map(|e| pts[*e].1.clone()).collect();
    assert!(chain.len() >= 3, "{chain:?}");
    assert!(all.iter().all(|p| (p.z - 19.0).abs() < 1e-6), "level at z 19");
    assert!(all.iter().any(|p| (p.x - 40.0).abs() < 1e-6), "round the slot's end");
    assert!(all.iter().all(|p| p.x <= 60.0 + 1e-6), "stops at the side");
    let near = |x: f64, y: f64| all.iter().any(|p| (p.x - x).abs() < 1e-6 && (p.y - y).abs() < 1e-6);
    assert!(near(60.0, 15.0) && near(60.0, 25.0), "both ends at the side");
    assert_eq!(edge_chain(&st, &s, &setup, None, "Part", edge, false).edges.len(), chain.len(), "the side's edges turn a corner");
    // Either end clicked gives the same edges (listed the way the clicked one runs).
    let (first, last) = (chain[0], chain[chain.len() - 1]);
    for e in [first, last] {
        let again = edge_chain(&st, &s, &setup, None, "Part", e, true);
        let mut a = again.edges.clone();
        let mut b = chain.clone();
        a.sort_unstable();
        b.sort_unstable();
        assert_eq!(a, b, "clicked on {e}");
    }
    // Run along in order: each edge starts where the one before it ended.
    for w in 0..chain.len() - 1 {
        let end = |i: usize, start: bool| {
            let p = &pts[found.edges[i]].1;
            let at_start = start != found.reversed[i];
            if at_start { p[0] } else { p[p.len() - 1] }
        };
        let (p, q) = (end(w, false), end(w + 1, true));
        assert!((p.x - q.x).abs() + (p.y - q.y).abs() + (p.z - q.z).abs() < 1e-5, "joined in order at {w}");
    }
}

/// A 60 x 40 x 20 block stepped down to z 10 past x 30, its front left corner rounded r 5. The run
/// along its front goes down the step and round the corner at the height it is at there.
#[test]
fn a_run_seen_from_above_goes_over_a_step_and_stays_up_round_a_corner() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 30, "width": 40, "height": 10, "corner": [30, 0, 10], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "solid.fillet", json!({"edges": [[0, 0, 10]], "radius": 5, "body": "Part"}));
    let setup = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    let front = |p: &Vec3| p.y.abs() < 1e-6;
    let (_, high) = edge_where(&s, |p| front(p) && (p.z - 20.0).abs() < 1e-6);
    let (_, low) = edge_where(&s, |p| front(p) && (p.z - 10.0).abs() < 1e-6);
    let (_, post) = edge_where(&s, |p| front(p) && (p.x - 30.0).abs() < 1e-6);
    let st = s.world_state().unwrap();
    let pts = st.body("Part").unwrap().body.edge_faces_and_points();
    let mut found: Vec<Vec<usize>> = [high, low].iter().map(|e| stepped_run(&st, &s, &setup, None, "Part", *e)).collect();
    assert!(found[0].windows(3).any(|w| w == [high, post, low] || w == [low, post, high]), "in order along the front: {found:?}");
    found.iter_mut().for_each(|f| f.sort_unstable());
    assert_eq!(found[0], found[1], "either side of the step gives the same run");
    let all: Vec<Vec3> = found[0].iter().flat_map(|e| pts[*e].1.clone()).collect();
    assert_eq!(found[0].len(), 5, "the side, the round corner and the front in two, with the step: {all:?}");
    assert!(all.iter().all(|p| p.z > 10.0 - 1e-6 && (p.x > 30.0 - 1e-6 || p.z > 20.0 - 1e-6)), "never the foot of the wall: {all:?}");
    let mut by_post = stepped_run(&st, &s, &setup, None, "Part", post);
    by_post.sort_unstable();
    assert_eq!(by_post, found[0], "the step's upright edge gives the run that goes along it");
    let (_, corner) = edge_where(&s, |p| (p.x - 60.0).abs() < 1e-6 && front(p));
    assert_eq!(stepped_run(&st, &s, &setup, None, "Part", corner), vec![corner], "a block's own corner has no run along it");
    assert_eq!(open_run(&st, &s, &setup, None, "Part", high).len(), 3, "at one height it ends at the step");
}

/// A 60 x 40 x 20 block whose top right edge is chamfered 10 into a slope down to x 60 at z 10,
/// and the slope's top edge rounded r 5. Along the front face, the top line, the round and the
/// slope join smoothly: a trace (`level` off) clicked on the slope climbs over the round to the
/// top line and stops at the block's corners; a contour (`level` on) takes the slope alone.
#[test]
fn a_trace_chain_climbs_over_a_round() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.chamfer", json!({"edges": [[60, 20, 20]], "distance": 10, "body": "Part"}));
    run(&mut s, "solid.fillet", json!({"edges": [[50, 20, 20]], "radius": 5, "body": "Part"}));
    let setup = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    let (_, slope) = edge_where(&s, |p| p.y.abs() < 1e-6 && (p.x + p.z - 70.0).abs() < 1e-6);
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let pts = b.body.edge_faces_and_points();
    let chain = edge_chain(&st, &s, &setup, None, "Part", slope, false).edges;
    let all: Vec<Vec3> = chain.iter().flat_map(|e| pts[*e].1.clone()).collect();
    assert!(chain.len() >= 3, "slope, round, top: {chain:?}");
    assert!(all.iter().all(|p| p.y.abs() < 1e-6), "along the front");
    let near = |x: f64, z: f64| all.iter().any(|p| (p.x - x).abs() < 1e-6 && (p.z - z).abs() < 1e-6);
    assert!(near(0.0, 20.0) && near(60.0, 10.0), "from corner to corner");
    assert_eq!(edge_chain(&st, &s, &setup, None, "Part", slope, true).edges, vec![slope], "a level chain can't climb");
}

/// A piece reversed in the walk (held end to start) still runs on smoothly, and is marked
/// reversed; a level chain stops where the metal moves to the other side of the walk; a run
/// of nearly level pieces stops once it has drifted [`LEVEL_MM`] off the first's height; and
/// a walk stops at [`CHAIN_CAP`] edges (Verify Vera on #566).
#[test]
fn a_chain_keeps_its_side_and_height_marks_its_sense_and_stops_at_the_cap() {
    let sided = |a: [f64; 3], b: [f64; 3], side: i8| Some(ChainEnds { at: [a, b], out: [sub(b, a), sub(a, b)], side: Some(side) });
    // 0 runs +x with the metal on its left; 1 is held backwards (its own left is the walk's
    // right), so its -1 is the walk's +1; 2 has the metal on the walk's right.
    let edges = vec![
        sided([0.0, 0.0, 0.0], [10.0, 0.0, 0.0], 1),
        sided([20.0, 0.0, 0.0], [10.0, 0.0, 0.0], -1),
        sided([20.0, 0.0, 0.0], [30.0, 0.0, 0.0], -1),
    ];
    let c = walk_chain(&edges, 0, |_| true);
    assert_eq!(c.edges, vec![0, 1], "the side flips at 2");
    assert_eq!(c.reversed, vec![false, true]);
    let from_end = walk_chain(&edges, 1, |_| true);
    assert_eq!(from_end.edges, vec![1, 0], "the same edges from its other end, listed the way that one runs");
    // Each piece falls 0.4 of LEVEL_MM: level on its own, but the third is past LEVEL_MM below
    // the first's height.
    let drop = 0.4 * LEVEL_MM;
    let falling: Vec<Option<ChainEnds>> =
        (0..20).map(|k| piece([10.0 * f64::from(k), 0.0, -drop * f64::from(k)], [10.0 * f64::from(k + 1), 0.0, -drop * f64::from(k + 1)])).collect();
    let range = |e: usize| [-drop * (e as f64 + 1.0), -drop * e as f64];
    assert!(range(0)[1] - range(0)[0] <= LEVEL_MM, "each piece is level on its own");
    let c = walk_chain(&falling, 0, |e| level_with(range(e), 0.0));
    assert_eq!(c.edges, vec![0, 1], "stops before drifting off");
    // A long straight run stops at the cap.
    let long: Vec<Option<ChainEnds>> = (0..CHAIN_CAP + 10).map(|k| piece([k as f64, 0.0, 0.0], [k as f64 + 1.0, 0.0, 0.0])).collect();
    let c = walk_chain(&long, 0, |_| true);
    assert!(c.capped && c.edges.len() == CHAIN_CAP && !c.closed, "{} edges", c.edges.len());
}

/// A cylinder's seam (one face on both sides) is never taken into a chain: a trace clicked on
/// a hole's top edge keeps off the seam line running down its wall.
#[test]
fn a_chain_never_runs_up_a_seam() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 5, "height": 30, "base": [20, 20, 25], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    let setup = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let q = solidcraft_kernel::query::Query::of(&b.body);
    let pts = b.body.edge_faces_and_points();
    let seams: Vec<usize> = (0..pts.len())
        .filter(|e| {
            let fs = q.edge_faces(*e);
            fs.len() == 2 && fs[0] == fs[1]
        })
        .collect();
    let top = (0..pts.len())
        .find(|e| pts[*e].1.iter().all(|p| (p.z - 20.0).abs() < 1e-6 && ((p.x - 20.0).powi(2) + (p.y - 20.0).powi(2) - 25.0).abs() < 1e-3));
    let Some(top) = top else { panic!("no hole top edge") };
    for e in &seams {
        assert!(!edge_chain(&st, &s, &setup, None, "Part", top, false).edges.contains(e), "seam {e} taken");
    }
    // The circle is a loop of itself, which a contour runs inside; seen from the side it isn't level.
    let ring = Chain { edges: vec![top], reversed: vec![false], closed: true, capped: false };
    for level in [true, false] {
        assert_eq!(edge_chain(&st, &s, &setup, None, "Part", top, level), ring);
    }
    assert_eq!(contours_inside(&st, &s, &setup, None, "Part", top), Some(true));
    let outer = (0..pts.len()).find(|e| pts[*e].1.iter().all(|p| (p.z - 20.0).abs() < 1e-6 && p.y.abs() < 1e-6));
    let picks = [("Part", outer.expect("the block's top front edge")), ("Gone", 0), ("Part", top)];
    assert_eq!(contours_inside_each(&st, &s, &setup, None, &picks), [Some(false), None, Some(true)], "each its own answer, in order");
    let side: Plane = ([0.0; 3], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]);
    assert_eq!(edge_chain(&st, &s, &setup, Some(&side), "Part", top, true), Chain::one(top));
    assert_eq!(edge_chain(&st, &s, &setup, Some(&side), "Part", top, false), ring);
}

/// A body's edges are read once however many holes ask for them (a Drill form on a plate with 100
/// holes held the window a quarter second: every edge read again for each hole), and again once
/// the part has changed.
#[test]
fn a_parts_edges_are_read_once_and_again_once_it_changes() {
    let mut s = Session::default();
    run(&mut s, "component.create", json!({"name": "Plate", "grounded": false}));
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 10, "body_name": "Part"}));
    let block = s.doc.features.last().unwrap().id;
    run(&mut s, "component.activate", json!({"component": "root"}));
    let read = |s: &Session| {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let points = b.edge_points();
        assert_eq!(*points, b.body.edge_faces_and_points());
        assert!(std::sync::Arc::ptr_eq(&points, &b.edge_points()));
        points
    };
    let before = read(&s);
    assert!(std::sync::Arc::ptr_eq(&before, &read(&s)), "kept from one look to the next");
    run(&mut s, "timeline.edit", json!({"feature": block, "set": {"height": 24}}));
    let after = read(&s);
    assert_eq!(after.len(), before.len());
    let top = |all: &[(Vec<u32>, Vec<Vec3>)]| all.iter().flat_map(|(_, p)| p).map(|p| p.z).fold(f64::MIN, f64::max);
    assert!((top(&before) - 10.0).abs() < 1e-9 && (top(&after) - 24.0).abs() < 1e-9);
    // Moved by a Move feature, then with its component: read where it stands each time.
    run(&mut s, "solid.move", json!({"bodies": ["Part"], "translate": [0, 0, 5]}));
    assert!((top(&read(&s)) - 29.0).abs() < 1e-9);
    run(&mut s, "occurrence.move", json!({"occurrence": "Plate:1", "translate": [0, 0, 100]}));
    assert!((top(&read(&s)) - 129.0).abs() < 1e-9);
}

/// How far a hole is open below it, told quickly from the faces' boxes where nothing can be in the
/// way (a plate of 200 holes held the drill's form for seconds) and by asking the faces with lines
/// where something can: both ways of telling give the same answer, whatever is in or under the hole.
#[test]
fn what_is_under_a_hole_is_the_same_told_by_boxes_or_by_lines() {
    use crate::cmd::manufacture_toolpath::open_under_by;
    use cad_geom::det::DetMath;
    // On a 40 x 40 plate from Z10 to Z20 with a 10 hole at 20, 20.
    let block = |name: &str, at: [f64; 3], size: [f64; 3], operation: &str| {
        let mut p = json!({"length": size[0], "width": size[1], "height": size[2], "corner": at, "operation": operation});
        if operation == "new" {
            p["body_name"] = json!(name);
        } else {
            p["targets"] = json!([name]);
        }
        ("solid.box", p)
    };
    let round = |d: f64, h: f64, base: [f64; 3], axis: [f64; 3]| {
        ("solid.cylinder", json!({"diameter": d, "height": h, "base": base, "axis": axis, "operation": "cut", "targets": ["Part"]}))
    };
    let pin = ("solid.cylinder", json!({"diameter": 10, "height": 10, "base": [20, 20, 10], "operation": "new", "body_name": "Pin"}));
    let chamfer = ("solid.chamfer", json!({"edges": [[25, 20, 10]], "distance": 1, "body": "Part"}));
    let up = [0.0, 0.0, 1.0];
    let all = || vec![1e6];
    // What is done to the plate, the other body, and the answers where they are plain by hand: one
    // for every wall of the hole, or each wall's own from the lowest up.
    type Case = (&'static str, Vec<(&'static str, Value)>, Option<&'static str>, Vec<f64>);
    let cases: Vec<Case> = vec![
        ("nothing", vec![], None, all()),
        ("a flange under it", vec![block("Under", [0.0, 0.0, 0.0], [40.0, 40.0, 4.0], "new")], Some("Under"), vec![6.0]),
        ("a second plate flush under it", vec![block("Under", [0.0, 0.0, 0.0], [40.0, 40.0, 10.0], "new")], Some("Under"), vec![0.0]),
        ("a block under the plate, clear of it", vec![block("Beside", [30.0, 0.0, 0.0], [10.0, 10.0, 10.0], "new")], Some("Beside"), all()),
        ("a block standing in it, flush both ways", vec![block("In", [18.0, 18.0, 10.0], [4.0, 4.0, 10.0], "new")], Some("In"), vec![0.0]),
        ("a pin that fills it", vec![pin], Some("Pin"), vec![0.0]),
        // It closes the hole: the short wall under it is open below, the one over it is blind.
        ("a web right across it", vec![block("Part", [14.0, 14.0, 11.0], [12.0, 12.0, 2.0], "join")], None, vec![1e6, 0.0]),
        ("a web in its lower half", vec![block("Part", [14.0, 17.0, 11.0], [12.0, 6.0, 2.0], "join")], None, vec![0.0]),
        ("a cross bar", vec![block("Part", [0.0, 19.0, 12.0], [40.0, 2.0, 2.0], "join")], None, vec![0.0]),
        ("a cross hole low in it", vec![round(4.0, 40.0, [0.0, 20.0, 13.0], [1.0, 0.0, 0.0])], None, all()),
        ("a cross hole breaking the bottom", vec![round(4.0, 40.0, [0.0, 20.0, 11.0], [1.0, 0.0, 0.0])], None, vec![]),
        ("a chamfer at its bottom", vec![chamfer], None, vec![]),
        ("a bigger hole up from the bottom", vec![round(16.0, 4.0, [20.0, 20.0, 10.0], up)], None, vec![]),
        ("a foot of the plate, clear of it", vec![block("Part", [0.0, 0.0, 0.0], [5.0, 5.0, 10.0], "join")], None, all()),
        (
            "a foot of the plate under it",
            vec![block("Part", [0.0, 0.0, 0.0], [40.0, 40.0, 3.0], "join"), block("Part", [0.0, 0.0, 0.0], [5.0, 5.0, 10.0], "join")],
            None,
            vec![7.0],
        ),
    ];
    let tilt = 0.35_f64;
    let lean = [tilt.det_sin(), 0.0, tilt.det_cos()];
    let turned = ([5.0, 3.0, 2.0], [0.8, 0.6, 0.0], up);
    let mut wrong = Vec::new();
    // Drilled square to the plate, square with the setup turned, and leaning over in a tilted plane.
    for (way, axis, plane) in
        [("square", up, None), ("turned", up, Some(turned)), ("leaning", lean, Some(([0.0; 3], [tilt.det_cos(), 0.0, -tilt.det_sin()], lean)))]
    {
        for (what, more, other, open) in &cases {
            let mut s = Session::default();
            let (id, plate) = block("Part", [0.0, 0.0, 10.0], [40.0, 40.0, 10.0], "new");
            run(&mut s, id, plate);
            let long = if way == "leaning" { 40.0 } else { 10.0 };
            let base = if way == "leaning" { [20.0 - 15.0 * lean[0], 20.0, 15.0 - 15.0 * lean[2]] } else { [20.0, 20.0, 10.0] };
            let (id, hole) = round(10.0, long, base, axis);
            run(&mut s, id, hole);
            let mut made = true;
            for (id, p) in more {
                // Leaning, a chamfer's edge is elsewhere: that one is only drilled square.
                made &= *id != "solid.chamfer" || way != "leaning";
                if made {
                    run(&mut s, id, p.clone());
                }
            }
            if !made {
                continue;
            }
            let bodies: Vec<&str> = std::iter::once("Part").chain(*other).collect();
            let setup = run(&mut s, "cam.setup.create", json!({"part_bodies": bodies}))["setup"].as_str().unwrap().to_string();
            let st = s.world_state().unwrap();
            let b = st.body("Part").unwrap();
            let names = solidcraft_doc::naming::face_names(b);
            let setup = s.doc.manufacture.setup(&setup).unwrap();
            // The hole's walls from the lowest up, each with how high it reaches.
            let mut walls: Vec<(usize, [f64; 2])> = (0..names.len())
                .filter(|f| {
                    matches!(solidcraft_kernel::face_surface(&b.body, *f), Some(FaceSurface::Cylinder { axis: a, radius, .. })
                        if (radius - 5.0).abs() < 1e-6 && (a.x * axis[0] + a.y * axis[1] + a.z * axis[2]).abs() > 0.999)
                })
                .map(|f| {
                    let edges = b.edge_points();
                    let of = edges.iter().filter(|(faces, _)| faces.iter().any(|x| *x as usize == f));
                    let z = of.flat_map(|(_, points)| points.iter().map(|p| p.z));
                    (f, z.fold([f64::MAX, f64::MIN], |[l, h], z| [l.min(z), h.max(z)]))
                })
                .collect();
            walls.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]));
            let mut read = 0;
            for (nth, (f, [low, high])) in walls.iter().enumerate() {
                let hole = [format_geometry_ref("Part", &names[*f])];
                let stop = std::sync::atomic::AtomicBool::new(false);
                let told = |by_boxes: bool| open_under_by(&st, setup, plane.as_ref(), &hole, &stop, by_boxes).map(|open| open[0]);
                let (boxes, lines) = (told(true), told(false));
                let wall = format!("{way}, {what}, wall Z{low:.3} to Z{high:.3}");
                if boxes != lines {
                    wrong.push(format!("{wall}: {boxes:?} by boxes, {lines:?} by lines"));
                }
                read += usize::from(lines.is_some());
                if let (Some(open), Some(got), true) = (open.get(nth).or(open.last()), lines, way != "leaning")
                    && (got - open).abs() > 1e-6
                {
                    wrong.push(format!("{wall}: {got}, not {open}"));
                }
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
                assert_eq!(open_under_by(&st, setup, plane.as_ref(), &hole, &stop, true), None);
            }
            if read == 0 {
                wrong.push(format!("{way}, {what}: no wall read"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Which holes a tool can only reach through the part (Bill, 2026-12-25: a new drilling took the
/// hole under a web by itself and went through the web): on a 40 x 40 plate from Z10 to Z20.
#[test]
fn a_hole_with_part_over_it_is_told_from_one_a_tool_gets_to() {
    use crate::cmd::manufacture_toolpath::holes_under_metal;
    let mut s = Session::default();
    let block = |at: [f64; 3], size: [f64; 3], operation: &str| {
        let mut p = json!({"length": size[0], "width": size[1], "height": size[2], "corner": at, "operation": operation});
        p[if operation == "new" { "body_name" } else { "targets" }] = if operation == "new" { json!("Part") } else { json!(["Part"]) };
        p
    };
    run(&mut s, "solid.box", block([0.0, 0.0, 10.0], [40.0, 40.0, 10.0], "new"));
    let mut round = |d: f64, h: f64, at: [f64; 3]| {
        run(&mut s, "solid.cylinder", json!({"diameter": d, "height": h, "base": at, "operation": "cut", "targets": ["Part"]}));
    };
    round(5.0, 10.0, [6.0, 6.0, 10.0]); // through
    round(5.0, 6.0, [16.0, 6.0, 14.0]); // blind, from above
    round(5.0, 6.0, [26.0, 6.0, 10.0]); // blind, from below
    round(5.0, 6.0, [6.0, 20.0, 10.0]); // through, under a bigger bore
    round(9.0, 4.0, [6.0, 20.0, 16.0]);
    round(5.0, 6.0, [20.0, 20.0, 10.0]); // through, under a smaller bore
    round(3.0, 4.0, [20.0, 20.0, 16.0]);
    round(5.0, 10.0, [33.0, 33.0, 10.0]); // closed by a web from Z13 to Z15
    round(5.0, 10.0, [34.0, 14.0, 10.0]); // through, countersunk from above
    run(&mut s, "solid.box", block([29.0, 29.0, 13.0], [8.0, 8.0, 2.0], "join"));
    run(&mut s, "solid.chamfer", json!({"edges": [[36.5, 14, 20]], "distance": 2, "body": "Part"}));
    let setup = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::face_names(b);
    let setup = s.doc.manufacture.setup(&setup).unwrap();
    // Every 5 mm wall by where it stands and its lowest point, from above and with the part turned over.
    let mut walls = Vec::new();
    for (f, name) in names.iter().enumerate() {
        let Some(FaceSurface::Cylinder { origin, radius, .. }) = solidcraft_kernel::face_surface(&b.body, f) else { continue };
        if (radius - 2.5).abs() < 1e-6 {
            let edges = b.edge_points();
            let of = edges.iter().filter(|(faces, _)| faces.iter().any(|x| *x as usize == f));
            let low = of.flat_map(|(_, points)| points.iter().map(|p| p.z)).fold(f64::MAX, f64::min);
            walls.push(([origin.x, origin.y, low].map(|v| (v * 1000.0).round() / 1000.0), format_geometry_ref("Part", name)));
        }
    }
    let refs: Vec<String> = walls.iter().map(|(_, r)| r.clone()).collect();
    let stop = std::sync::atomic::AtomicBool::new(false);
    let covered = |plane| -> Vec<[f64; 3]> {
        let mut out: Vec<[f64; 3]> =
            holes_under_metal(&st, setup, plane, &refs, &stop).unwrap().into_iter().zip(&walls).filter(|(c, _)| *c).map(|(_, (at, _))| *at).collect();
        out.sort_by(|a, b| a.partial_cmp(b).unwrap());
        out.dedup();
        out
    };
    assert_eq!(covered(None), [[20.0, 20.0, 10.0], [26.0, 6.0, 10.0], [33.0, 33.0, 10.0]]);
    let over = ([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]);
    assert_eq!(covered(Some(&over)), [[16.0, 6.0, 14.0], [33.0, 33.0, 15.0]]);
}

/// The way passes run by what is clicked (George, 2026-12-25): along the edge, the wall or the hole.
#[test]
fn passes_run_along_the_edge_or_face_clicked() {
    let (mut s, setup) = plate();
    let degrees = |s: &Session, body: &str, plane: Option<&Plane>, pick: RunsAlong| {
        pass_angle(&s.world_state().unwrap(), s, &setup, plane, body, pick).map(|a| a.to_degrees())
    };
    let is = |got: Option<f64>, want: f64| assert!(got.is_some_and(|g| (g - want).abs() < 1e-6), "{got:?}, not {want}");
    // The plate's edges along X and Y; the one standing up and a hole's rim give none.
    let edge = |s: &Session, on: fn(&Vec3) -> bool| RunsAlong::Edge(edge_where(s, on).1);
    is(degrees(&s, "Part", None, edge(&s, |q| q.y.abs() < 1e-9 && (q.z - 20.0).abs() < 1e-9)), 0.0);
    is(degrees(&s, "Part", None, edge(&s, |q| q.x.abs() < 1e-9 && (q.z - 20.0).abs() < 1e-9)), 90.0);
    assert_eq!(degrees(&s, "Part", None, edge(&s, |q| q.x.abs() < 1e-9 && q.y.abs() < 1e-9)), None);
    let rim = edge(&s, |q| ((q.x - 45.0).hypot(q.y - 20.0) - 3.0).abs() < 1e-6 && (q.z - 20.0).abs() < 1e-9);
    assert_eq!(degrees(&s, "Part", None, rim), None);
    // A wall: along it. The top: along its longest side. The hole lying down: along it; the one standing: none.
    let face = |s: &Session, pick: &dyn Fn(&FaceSurface) -> bool| RunsAlong::Face(face_index(s, pick));
    is(degrees(&s, "Part", None, face(&s, &plane_facing([1.0, 0.0, 0.0]))), 90.0);
    is(degrees(&s, "Part", None, face(&s, &plane_facing([0.0, 0.0, 1.0]))), 0.0);
    is(degrees(&s, "Part", None, face(&s, &|f| matches!(f, FaceSurface::Cylinder { axis, .. } if axis.x.abs() > 0.9))), 0.0);
    assert_eq!(degrees(&s, "Part", None, face(&s, &|f| matches!(f, FaceSurface::Cylinder { axis, .. } if axis.z.abs() > 0.9))), None);
    // On a plane looking along X, with Y for its X: the top's edge along Y is at 0.
    let side = ([60.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]);
    is(degrees(&s, "Part", Some(&side), edge(&s, |q| q.x.abs() < 1e-9 && (q.z - 20.0).abs() < 1e-9)), 0.0);
    // A zero turned a quarter: X runs along the design's Y.
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].wcs.x_axis = [0.0, 1.0, 0.0];
    is(degrees(&s, "Part", None, edge(&s, |q| q.x.abs() < 1e-9 && (q.z - 20.0).abs() < 1e-9)), 0.0);
}
