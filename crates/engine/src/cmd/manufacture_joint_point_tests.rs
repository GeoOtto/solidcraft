//! New joint points clicked on a plate standing under the stock.

use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::FixtureDef;

use super::*;
use crate::Session;

const IN: f64 = 25.4;

fn near(a: Point, b: Point) -> bool {
    a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 1e-6)
}

#[test]
fn a_click_on_a_plate_makes_a_joint_point_on_its_face_or_at_its_hole() {
    let dir = tempfile::Builder::new().prefix("solidcraft-joint-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap();
    let mut s = Session::default();
    let plate = json!({"folder": dir.path().to_string_lossy(), "name": "P", "length": 8.0 * IN, "width": 8.0 * IN, "thickness": 1.5 * IN});
    let made = s.execute("cam.fixtures.new_plate", &plate).unwrap();
    let def: FixtureDef = serde_json::from_value(made["fixture"].clone()).unwrap();
    // The setup's zero is off the design's, and turned a quarter: X is the design's Y.
    let p = json!({
        "stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]},
        "origin": [500, 0, 0], "x_axis": [0, 1, 0], "z_axis": [0, 0, 1],
        "workholding": [{"def": def, "config": {}}],
    });
    let preview = super::super::manufacture_pick::preview(&s, &p).unwrap();
    let (setup, stock_box) = &**preview.made.as_ref().unwrap();
    let design = |p: Point| from_wcs(&setup.wcs, p);
    let turned = |d: Point| {
        let (a, b) = (design(d), design([0.0; 3]));
        [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
    };
    let click = |at: Point, dir_: Point| joint_from_click(setup, *stock_box, dir.path(), design(at), turned(dir_));

    // The plate's top is under the middle of the stock's bottom, (30, 25, -30).
    let top = click([110.0, 45.0, 100.0], [0.0, 0.0, -1.0]).unwrap().unwrap();
    assert!(!top.hole && top.on == def.id && (top.off[0] - 80.0).abs() < 1e-6 && (top.off[1] - 20.0).abs() < 1e-6, "{top:?}");
    assert!(near(top.shown(top.off).unwrap(), design([110.0, 45.0, -30.0])), "{:?}", top.shown(top.off));
    // Typed from the middle of the face: the plate's own joint point there, turned with the setup.
    assert!(near(top.shown([0.0, 0.0]).unwrap(), design([30.0, 25.0, -30.0])));
    assert!(near(top.frame([10.0, 0.0]).origin, [10.0, 0.0, 1.5 * IN]), "{:?}", top.frame([10.0, 0.0]));
    assert!(near(top.frame([0.0; 2]).z_axis, [0.0, 0.0, 1.0]));
    // The plate is 8 in square: 3.9 in from its middle is on it, 4.1 in is past its edge.
    assert!(top.on_its_face(dir.path(), top.off) && top.on_its_face(dir.path(), [3.9 * IN, -3.9 * IN]));
    assert!(!top.on_its_face(dir.path(), [4.1 * IN, 0.0]));

    // What it can snap to: the plate's middle, four corners and the middles of its four edges.
    let mut snaps = top.clone();
    snaps.read_spots(dir.path(), None);
    let has = |j: &NewJoint, kind: SpotKind, off: [f64; 2]| {
        j.spots.iter().any(|s| s.kind == kind && (s.off[0] - off[0]).abs() < 1e-6 && (s.off[1] - off[1]).abs() < 1e-6)
    };
    assert!(has(&snaps, SpotKind::FaceMiddle, [0.0; 2]), "{:?}", snaps.spots);
    for (x, y) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
        assert!(has(&snaps, SpotKind::Corner, [x * 4.0 * IN, y * 4.0 * IN]), "{:?}", snaps.spots);
        let edge = if x == y { [x * 4.0 * IN, 0.0] } else { [0.0, y * 4.0 * IN] };
        assert!(has(&snaps, SpotKind::EdgeMiddle, edge), "{:?}", snaps.spots);
    }
    // Read once for a face: the next click on it takes what the last one read.
    let mut again = click([60.0, 45.0, 100.0], [0.0, 0.0, -1.0]).unwrap().unwrap();
    again.read_spots(Path::new("nowhere"), Some(&snaps));
    assert_eq!(again.spots, snaps.spots);

    // Up into a stud hole, onto its counterbore's wall: at the hole's middle, on the bottom face.
    let bottom = -30.0 - 1.5 * IN;
    let hole = click([30.0 + 48.0, 25.0 + 48.0, bottom - 1.0], [1.0, 0.0, 0.3]).unwrap().unwrap();
    assert!(hole.hole && hole.off == [0.0, 0.0], "{hole:?}");
    assert!(near(hole.shown([0.0; 2]).unwrap(), design([78.0, 73.0, bottom])), "{:?}", hole.shown([0.0; 2]));
    assert!(near(hole.frame([0.0; 2]).z_axis, [0.0, 0.0, -1.0]) && hole.on_its_face(dir.path(), [0.0; 2]));
    let mut at_hole = hole.clone();
    at_hole.read_spots(dir.path(), Some(&snaps));
    assert_eq!(at_hole.spots, [JointSpot { off: [0.0; 2], kind: SpotKind::Circle }]);
    // Typed over a stud hole from beside it on the bottom face: nothing of that face is there.
    let under = click([30.0, 25.0, bottom - 100.0], [0.0, 0.0, 1.0]).unwrap().unwrap();
    assert!(!under.hole && under.on_its_face(dir.path(), under.off));
    let (x, y) = (under.frame([1.0, 0.0]).origin, under.frame([0.0, 1.0]).origin);
    let over = [48.0 * x[0].signum(), 48.0 * y[1].signum()];
    assert!(!under.on_its_face(dir.path(), over), "{under:?}");
    let mut below = under.clone();
    below.read_spots(dir.path(), Some(&snaps));
    assert!(has(&below, SpotKind::Circle, over), "{:?}", below.spots);

    // Straight down it, onto the counterbore's floor beside the smaller hole: the same hole.
    let floor = click([78.0 + 6.0, 73.0, bottom - 100.0], [0.0, 0.0, 1.0]).unwrap().unwrap();
    assert!(floor.hole, "{floor:?}");
    assert!(near(floor.shown([0.0; 2]).unwrap(), design([78.0, 73.0, bottom])), "{:?}", floor.shown([0.0; 2]));

    // Past the plate: nothing.
    assert_eq!(click([300.0, 25.0, 100.0], [0.0, 0.0, -1.0]).unwrap(), None);
}

#[test]
fn a_joint_point_taken_out_of_the_library_is_said_in_red_while_something_stands_on_it() {
    let dir = tempfile::Builder::new().prefix("solidcraft-joint-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap();
    let mut s = Session::default();
    let mut plate = |name: &str| -> FixtureDef {
        let p = json!({"folder": dir.path().to_string_lossy(), "name": name, "length": 6.0 * IN, "width": 6.0 * IN, "thickness": IN});
        serde_json::from_value(s.execute("cam.fixtures.new_plate", &p).unwrap()["fixture"].clone()).unwrap()
    };
    let (mut low, top) = (plate("Low"), plate("Top"));
    // The setup's copy has one more joint point than the library's.
    low.stations.push(Frame { origin: [50.0, 0.0, IN], ..low.stations[0] });
    let last = low.stations.len();
    let solids = |station: usize| {
        let p = json!({
            "stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]},
            "workholding": [{"def": low, "config": {}}, {"def": top, "config": {"on": {"fixture": low.id, "station": station}}}],
        });
        let made = super::super::manufacture_pick::preview(&s, &p).unwrap().made.unwrap();
        super::super::manufacture_fixture_solids::fixture_solids(&made.0, Some(dir.path()), made.1, &|| false).unwrap().unchecked
    };
    assert!(solids(1).iter().all(|u| !u.reason.contains("taken out")), "{:?}", solids(1));
    let red = solids(last);
    assert!(red.iter().any(|u| u.fixture == low.id && u.reason.contains("taken out")), "{red:?}");
}

#[test]
fn a_plates_rounded_corner_is_not_taken_for_a_hole() {
    let mut s = Session::default();
    s.execute("solid.box", &json!({"length": 40, "width": 30, "height": 10, "body_name": "Plate"})).unwrap();
    s.execute("solid.fillet", &json!({"edges": [[40, 30, 5]], "radius": 6})).unwrap();
    s.execute("solid.cylinder", &json!({"radius": 5, "height": 10, "base": [100, 0, 0], "operation": "new", "body_name": "Pin"})).unwrap();
    s.execute("solid.cylinder", &json!({"radius": 4, "height": 30, "base": [15, 15, -10], "operation": "cut"})).unwrap();
    // A hole another hole runs into is still a hole; one a slot opens along its side is not.
    s.execute("solid.box", &json!({"length": 80, "width": 40, "height": 20, "corner": [0, 100, 0], "operation": "new", "body_name": "Crossed"}))
        .unwrap();
    s.execute("solid.cylinder", &json!({"radius": 6, "height": 40, "base": [20, 120, -10], "operation": "cut"})).unwrap();
    s.execute("solid.cylinder", &json!({"radius": 3, "height": 25, "base": [20, 95, 10], "axis": [0, 1, 0], "operation": "cut"})).unwrap();
    s.execute("solid.box", &json!({"length": 80, "width": 40, "height": 20, "corner": [0, 200, 0], "operation": "new", "body_name": "Slotted"}))
        .unwrap();
    s.execute("solid.cylinder", &json!({"radius": 6, "height": 40, "base": [20, 220, -10], "operation": "cut"})).unwrap();
    s.execute("solid.box", &json!({"length": 4, "width": 30, "height": 40, "corner": [18, 195, -10], "operation": "cut"})).unwrap();
    let state = s.world_state().unwrap();
    let round = |name: &str| -> Vec<(bool, f64)> {
        let body = &state.bodies.iter().find(|b| b.name == name).unwrap().body;
        (0..body.face_count())
            .filter_map(|f| match solidcraft_kernel::face_surface(body, f) {
                Some(solidcraft_kernel::FaceSurface::Cylinder { radius, .. }) => Some((is_hole(body, f), radius)),
                _ => None,
            })
            .collect()
    };
    let plate = round("Plate");
    assert!(plate.iter().any(|(_, r)| *r > 5.0) && plate.iter().any(|(_, r)| *r < 5.0), "{plate:?}");
    assert!(plate.iter().all(|(hole, r)| *hole == (*r < 5.0)), "{plate:?}");
    let crossed = round("Crossed");
    assert!(crossed.iter().any(|(hole, r)| *hole && *r > 5.0) && crossed.iter().all(|(hole, r)| *hole || *r < 5.0), "{crossed:?}");
    assert!(!round("Slotted").is_empty() && round("Slotted").iter().all(|(hole, _)| !hole), "{:?}", round("Slotted"));
    assert!(!round("Pin").is_empty() && round("Pin").iter().all(|(hole, _)| *hole));
}
