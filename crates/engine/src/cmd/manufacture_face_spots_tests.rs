//! The spots text lines up with on a face, worked out by hand on small plates.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_kernel::FaceSurface;

use super::*;
use crate::cmd::manufacture_toolpath::format_geometry_ref;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn setup(s: &mut Session) -> String {
    run(s, "cam.setup.create", json!({"part_bodies": ["Part"], "wcs": {"origin": [0, 0, 20], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]}}))["setup"]
        .as_str()
        .unwrap()
        .to_string()
}

/// The flat face looking along `n` whose plane is `at` along it.
fn face(s: &Session, n: [f64; 3], at: f64) -> String {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let i = (0..b.body.face_count())
        .find(|i| match solidcraft_kernel::face_surface(&b.body, *i) {
            Some(FaceSurface::Plane { normal, point }) => {
                let v = arr(normal.vec());
                let h = point.x * n[0] + point.y * n[1] + point.z * n[2];
                (0..3).all(|k| (v[k] - n[k]).abs() < 1e-9) && (h - at).abs() < 1e-9
            }
            _ => false,
        })
        .expect("face");
    format_geometry_ref("Part", &solidcraft_doc::naming::face_names(b)[i])
}

fn near(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6
}

fn of(spots: &Spots, kind: SpotKind) -> Vec<[f64; 2]> {
    spots.points.iter().filter(|s| s.kind == kind).map(|s| s.at).collect()
}

/// A 60 x 40 x 20 plate from the design's zero, with a round hole at (45, 20) and a 10 x 6 pocket
/// from (10, 5): the zero of the setup is over the design's zero, on the top.
fn plate() -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 3, "height": 10, "base": [45, 20, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    run(&mut s, "solid.box", json!({"length": 10, "width": 6, "height": 5, "corner": [10, 5, 15], "operation": "cut", "targets": ["Part"]}));
    let id = setup(&mut s);
    (s, id)
}

#[test]
fn a_plates_top_offers_its_middle_holes_corners_and_edges() {
    let (s, setup) = plate();
    let st = s.world_state().unwrap();
    let top = face(&s, [0.0, 0.0, 1.0], 20.0);
    let got = face_spots(&st, &s, &setup, None, &top, 0.0).unwrap();
    assert!(got.middle_on_face);
    assert!(near(got.spots.middle().unwrap(), [30.0, 20.0]), "{got:?}");
    let circles = of(&got.spots, SpotKind::Circle);
    assert!(circles.len() == 1 && near(circles[0], [45.0, 20.0]), "{circles:?}");
    let shapes = of(&got.spots, SpotKind::Shape);
    assert!(shapes.len() == 1 && near(shapes[0], [15.0, 8.0]), "{shapes:?}");
    // Four corners of the plate and four of the pocket, and as many straight edges.
    assert_eq!(of(&got.spots, SpotKind::Corner).len(), 8);
    assert!(of(&got.spots, SpotKind::Corner).iter().any(|c| near(*c, [60.0, 40.0])));
    assert_eq!(got.spots.edges.len(), 8);
    // The middle is the same whichever way the text reads.
    for angle in [std::f64::consts::FRAC_PI_2, 0.3, -2.0] {
        let turned = face_spots(&st, &s, &setup, None, &top, angle).unwrap();
        assert!(near(turned.spots.middle().unwrap(), [30.0, 20.0]), "{angle}: {turned:?}");
    }
    assert_eq!(face_spots(&st, &s, "no such setup", None, &top, 0.0), None);
    assert_eq!(face_spots(&st, &s, &setup, None, "Part::no such face", 0.0), None);
    assert_eq!(face_spots(&st, &s, &setup, None, &top, f64::NAN), None);
    // A click on the face is told where it is in the plane.
    assert_eq!(design_to_plane(&s, &setup, None, Vec3::new(12.0, 7.0, 20.0)), Some([12.0, 7.0, 0.0]));
}

/// The setup's zero away from the design's, and a side face in its own work plane.
#[test]
fn the_middle_is_in_the_setups_and_the_work_planes_own_coordinates() {
    let (mut s, _) = plate();
    let moved =
        run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "wcs": {"origin": [60, 40, 20], "x_axis": [0, 1, 0], "z_axis": [0, 0, 1]}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let st = s.world_state().unwrap();
    // X runs along the design's Y and Y against its X: (30, 20) is 20 back and 30 across.
    let got = face_spots(&st, &s, &moved, None, &face(&s, [0.0, 0.0, 1.0], 20.0), 0.0).unwrap();
    assert!(near(got.spots.middle().unwrap(), [-20.0, 30.0]), "{got:?}");
    // The right side, seen from +X with its zero at the plate's lower front corner there.
    let zero = setup(&mut s);
    let st = s.world_state().unwrap();
    let plane: Plane = ([60.0, 0.0, -20.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]);
    let got = face_spots(&st, &s, &zero, Some(&plane), &face(&s, [1.0, 0.0, 0.0], 60.0), 0.0).unwrap();
    assert!(near(got.spots.middle().unwrap(), [20.0, 10.0]) && got.middle_on_face, "{got:?}");
}

/// A round face's middle is its center exactly, and the middle of a ring is not on the ring.
#[test]
fn a_rings_middle_is_in_its_hole() {
    let mut s = Session::default();
    run(&mut s, "solid.cylinder", json!({"radius": 15, "height": 20, "base": [7, 3, 0], "axis": [0, 0, 1], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.cylinder", json!({"radius": 5, "height": 20, "base": [7, 3, 0], "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}));
    let setup = setup(&mut s);
    let st = s.world_state().unwrap();
    let got = face_spots(&st, &s, &setup, None, &face(&s, [0.0, 0.0, 1.0], 20.0), 0.7).unwrap();
    assert!(near(got.spots.middle().unwrap(), [7.0, 3.0]) && !got.middle_on_face, "{got:?}");
    assert!(near(of(&got.spots, SpotKind::Circle)[0], [7.0, 3.0]));
}
