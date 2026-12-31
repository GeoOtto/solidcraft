use serde_json::{Value, json};
use solidcraft_engine::Session;
use solidcraft_engine::cmd::manufacture_toolpath::format_geometry_ref;

use super::*;

const UP: [f64; 3] = [0.0, 0.0, 1.0];

/// A 60 x 40 x 20 block with a 10 mm hole through it, and a print of its sizes: 1 the hole, 2 the
/// length, 3 the height, 4 where the hole is. All OK'd but those in `left`.
fn job(left: &[u32]) -> Session {
    let mut s = Session::default();
    let mut run = |id: &str, params: Value| s.execute(id, &params).unwrap_or_else(|e| panic!("{id}: {e}"));
    run("solid.box", json!({"length": 60, "width": 40, "height": 20, "body_name": "Part"}));
    run("solid.cylinder", json!({"radius": 5, "height": 20, "base": [18, 15, 0], "axis": [0, 0, 1], "operation": "cut"}));
    let dim = |n: u32, kind: &str, v: f64| json!({"number": n, "page": 1, "kind": kind, "value": v, "places": 1, "deviations": [0.1, -0.1], "lines": [format!("{v:.1}")]});
    let params = json!({
        "callouts": [dim(1, "hole", 10.0), dim(2, "dimension", 60.0), dim(3, "dimension", 20.0), dim(4, "dimension", 18.0)],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "TEST-1"},
        "print": {"file": "test.pdf"},
        "units": "mm",
    });
    let plane = run("print.to_model", params)["plane"].as_u64().unwrap();
    let rows: Vec<Value> = (1..=4).filter(|n| !left.contains(n)).map(|n| json!({"number": n})).collect();
    let done = run("print.accept", json!({"plane": plane, "rows": rows}));
    assert_eq!(done["accepted"].as_array().map(Vec::len), Some(rows.len()), "{done}");
    s
}

/// The reference of the face `is` says yes to, by its surface.
fn face(s: &Session, is: impl Fn(&FaceSurface) -> bool) -> String {
    let st = s.world_state().unwrap();
    let b = &st.bodies[0];
    let index = (0..b.body.face_count()).find(|k| face_surface(&b.body, *k).is_some_and(|f| is(&f))).unwrap();
    format_geometry_ref(&b.name, &naming::face_names(b)[index])
}

fn flat(s: &Session, way: [f64; 3]) -> String {
    face(s, |f| matches!(f, FaceSurface::Plane { normal, .. } if affine::distance_along([0.0; 3], arr((*normal).into()), way) > 0.999))
}

fn of(s: &Session, refs: &[String]) -> Option<String> {
    numbers(&s.doc.manufacture, &s.world_state().unwrap(), UP, refs)
}

#[test]
fn a_toolpath_takes_the_number_of_what_it_makes_first() {
    let s = job(&[]);
    let hole = face(&s, |f| matches!(f, FaceSurface::Cylinder { .. }));
    assert_eq!(of(&s, std::slice::from_ref(&hole)).as_deref(), Some("1"), "its size, never where it is");
    assert_eq!(of(&s, &[flat(&s, [1.0, 0.0, 0.0])]).as_deref(), Some("2"));
    assert_eq!(of(&s, &[flat(&s, UP)]).as_deref(), Some("3"));
    assert_eq!(of(&s, &[flat(&s, UP), flat(&s, [1.0, 0.0, 0.0])]).as_deref(), Some("2"), "how wide before how deep");
    assert_eq!(of(&s, &[flat(&s, [0.0, 1.0, 0.0])]), None, "nothing on the print says it");
    assert_eq!(of(&s, &[]), None);
}

#[test]
fn only_okd_dims_count_and_a_part_with_no_print_has_none() {
    let s = job(&[1]);
    let hole = face(&s, |f| matches!(f, FaceSurface::Cylinder { .. }));
    assert_eq!(of(&s, &[hole]), None);
    let mut bare = Session::default();
    bare.execute("solid.box", &json!({"length": 10, "width": 10, "height": 10})).unwrap();
    assert_eq!(of(&bare, &[flat(&bare, UP)]), None);
}

/// Two or three are listed; of more, the one with the tightest limits.
#[test]
fn many_dims_are_not_all_listed() {
    let mut s = job(&[]);
    let side = flat(&s, [1.0, 0.0, 0.0]);
    let more = |s: &mut Session, n: u32, tol: f64| {
        let rows = &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).prints[0].rows;
        let mut row = rows.iter().find(|r| r.number == 2).unwrap().clone();
        row.number = n;
        if let Some(size) = &mut row.size {
            (size.upper, size.lower) = (Some(60.0 + tol), Some(60.0 - tol));
        }
        rows.push(row);
    };
    more(&mut s, 50, 0.01);
    assert_eq!(of(&s, std::slice::from_ref(&side)).as_deref(), Some("2, 50"));
    more(&mut s, 51, 0.3);
    more(&mut s, 52, 0.3);
    assert_eq!(of(&s, &[side]).as_deref(), Some("50"));
}

#[test]
fn the_numbers_come_off_a_name_again() {
    for (name, bare) in [
        ("EM .5 Contour 43", "EM .5 Contour"),
        ("EM .5 Contour 43, 44", "EM .5 Contour"),
        ("EM .5 Contour 4, 43, 44", "EM .5 Contour"),
        ("EM .5 Contour", "EM .5 Contour"),
        ("Contour43", "Contour43"),
        ("43", "43"),
        ("", ""),
    ] {
        assert_eq!(without(name), bare, "{name}");
    }
}
