use serde_json::json;
use solidcraft_kernel::Body;
use solidcraft_kernel_api::Vec3;

use super::{LENGTH, print_of, print_of_mesh, shape_print};

fn block(size: [f64; 3], at: [f64; 3]) -> Body {
    let hi = Vec3::new(at[0] + size[0], at[1] + size[1], at[2] + size[2]);
    solidcraft_kernel::box_solid(Vec3::new(at[0], at[1], at[2]), hi).unwrap()
}

fn moved(body: &Body, by: f64) -> Body {
    let m = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [by, 0.0, 0.0, 1.0]];
    solidcraft_kernel::transform_matrix(body, m).unwrap()
}

#[test]
fn a_shape_has_the_same_print_made_again_and_another_once_it_changes_or_moves() {
    let print = |b: &Body| shape_print(b).unwrap();
    let was = print(&block([40.0, 30.0, 20.0], [0.0; 3]));
    assert_eq!(was.len(), 64);
    assert_eq!(was, print(&block([40.0, 30.0, 20.0], [0.0; 3])));
    // The last digits of another computer are no change; a ten-thousandth of a millimeter is.
    assert_eq!(was, print(&moved(&block([40.0, 30.0, 20.0], [0.0; 3]), 1e-12)));
    assert_ne!(was, print(&moved(&block([40.0, 30.0, 20.0], [0.0; 3]), 1e-4)));
    assert_ne!(was, print(&block([40.0, 30.0, 20.0001], [0.0; 3])));
    let round = |r: f64| print(&solidcraft_kernel::cylinder(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), r, 10.0).unwrap());
    assert_eq!(round(5.0), round(5.0 + 1e-13));
    assert_ne!(round(5.0), round(5.0001));
}

#[test]
fn lengths_are_counted_coarser_than_directions_and_no_drawing_size_falls_between_two_counts() {
    let print = |v: serde_json::Value| print_of(&v).unwrap();
    assert_eq!(print(json!({"origin": [1.0, 2.0, 3.0]})), print(json!({"origin": [1.0 + 1e-9, 2.0, 3.0]})));
    assert_ne!(print(json!({"origin": [1.0, 2.0, 3.0]})), print(json!({"origin": [1.0 + 2e-5, 2.0, 3.0]})));
    assert_ne!(print(json!({"x_axis": [1.0, 0.0, 0.0]})), print(json!({"x_axis": [1.0, 1e-9, 0.0]})));
    assert_eq!(print(json!({"x_axis": [1.0, 0.0, 0.0]})), print(json!({"x_axis": [1.0, -1e-15, -0.0]})));
    // A profile is placed by a matrix that can make it bigger.
    let profile = |x: f64| print(json!({"profile": {"kind": "line", "points": [[x]]}, "radius": 1.0}));
    assert_ne!(profile(1.0), profile(1.0 + 1e-9));
    assert_eq!(print(json!({"profile": {}, "radius": 1.0})), print(json!({"profile": {}, "radius": 1.0 + 1e-9})));
    // A number too big to count is itself.
    assert_ne!(print(json!({"weight": 1e30})), print(json!({"weight": 1.0000001e30})));
    // Every 64th of an inch and every ten-thousandth, to 20 in, well off the edge between two.
    for step in [25.4 / 64.0, 0.00254] {
        let n = (508.0 / step) as i32;
        let near = (1..=n).map(|k| ((f64::from(k) * step / LENGTH).fract() - 0.5).abs()).fold(1.0, f64::min);
        assert!(near > 1e-7, "{step}: {near}");
    }
}

#[test]
fn a_mesh_body_goes_by_its_triangles_as_they_are_and_an_exact_one_never_does() {
    let wedge = |x: f64| {
        let corners = [[0.0, 0.0, 0.0], [x, 0.0, 0.0], [0.0, 10.0, 0.0], [0.0, 0.0, 10.0]].map(|[x, y, z]| Vec3::new(x, y, z));
        solidcraft_kernel::mesh_body(&corners, &[[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]]).unwrap()
    };
    assert!(wedge(10.0).is_mesh());
    assert_eq!(shape_print(&wedge(10.0)), print_of_mesh(&wedge(10.0)));
    assert_eq!(shape_print(&wedge(10.0)), shape_print(&wedge(10.0)));
    assert_ne!(shape_print(&wedge(10.0)), shape_print(&wedge(10.0 + 1e-12)), "nothing is rounded");
    let exact = block([40.0, 30.0, 20.0], [0.0; 3]);
    assert!(!exact.is_mesh() && print_of_mesh(&exact).is_none() && shape_print(&exact).is_some());
}
