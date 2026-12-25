//! Two revisions of made-up parts, compared face by face on real solids. What comes out is judged
//! by the change itself, and by laying points of every face found the same on the other solid.

use cad_geom::rev_match::{Limits, Matches, Measured, State, compare};
use cad_geom::rev_place::placings;
use cad_geom::rigid::Rigid3;
use cad_geom::vec_geom::Vec3Geom;
use serde_json::{Value, json};
use solidcraft_kernel::query::Query;
use solidcraft_kernel::{Body, FaceSurface, face_surface};
use solidcraft_kernel_api::Vec3;

use super::rev_solid::RevSolid;
use crate::Session;

const IN: f64 = 25.4;
/// .0001 and .001 in.
const LIMITS: Limits = Limits { same: 1e-4 * IN, near: 1e-3 * IN };

/// The body the steps make, in a design in millimetres.
fn made(steps: &[(&str, Value)]) -> Body {
    let mut s = Session::default();
    s.execute("document.units", &json!({"units": "mm"})).unwrap();
    for (id, p) in steps {
        s.execute(id, p).unwrap_or_else(|e| panic!("{id} {p}: {e}"));
    }
    let st = s.model.state();
    assert_eq!(st.bodies.len(), 1, "{:?}", st.bodies.iter().map(|b| &b.name).collect::<Vec<_>>());
    st.bodies[0].body.clone()
}

fn boxed(l: f64, w: f64, h: f64) -> (&'static str, Value) {
    ("solid.box", json!({"length": l, "width": w, "height": h, "corner": [0, 0, 0], "body_name": "Part"}))
}

fn cut_box(size: [f64; 3], corner: [f64; 3]) -> (&'static str, Value) {
    ("solid.box", json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "cut", "targets": ["Part"]}))
}

fn round(r: f64, h: f64, base: [f64; 3], how: &str) -> (&'static str, Value) {
    ("solid.cylinder", json!({"radius": r, "height": h, "base": base, "axis": [0, 0, 1], "operation": how, "targets": ["Part"]}))
}

fn hole(x: f64, y: f64, r: f64) -> (&'static str, Value) {
    round(r, 200.0, [x, y, -50.0], "cut")
}

fn moved(axis: [f64; 3], angle: f64, by: [f64; 3]) -> (&'static str, Value) {
    ("solid.move", json!({"bodies": ["Part"], "axis": axis, "angle": format!("{angle} deg"), "origin": [0, 0, 0], "translate": by}))
}

/// A plate with a step, a pocket with round corners, three holes, a boss, a rounded edge and one
/// rounded by a growing radius (a free-form face).
fn plate() -> Vec<(&'static str, Value)> {
    vec![
        boxed(150.0, 100.0, 30.0),
        cut_box([40.0, 100.0, 12.0], [110.0, 0.0, 18.0]),
        cut_box([50.0, 30.0, 10.0], [15.0, 55.0, 20.0]),
        ("solid.fillet", json!({"edges": [[15.0, 55.0, 25.0], [65.0, 55.0, 25.0], [15.0, 85.0, 25.0], [65.0, 85.0, 25.0]], "radius": 6})),
        hole(90.0, 20.0, 5.0),
        hole(90.0, 80.0, 5.0),
        hole(130.0, 30.0, 8.0),
        round(9.0, 12.0, [130.0, 75.0, 18.0], "join"),
        ("solid.fillet", json!({"edges": [[60.0, 0.0, 30.0]], "radius": 4, "type": "variable", "radius2": 8, "start": [0.0, 0.0, 30.0]})),
        ("solid.fillet", json!({"edges": [[0.0, 50.0, 0.0]], "radius": 5})),
    ]
}

fn at_home(a: &Body, b: &Body) -> Matches {
    let (a, b) = (RevSolid::of(a).unwrap(), RevSolid::of(b).unwrap());
    compare(&a, &b, &Rigid3::IDENTITY, LIMITS)
}

fn changed(m: &[cad_geom::rev_match::FaceMatch]) -> usize {
    m.iter().filter(|m| !m.state.unchanged()).count()
}

fn faces_of(b: &Body, want: impl Fn(FaceSurface) -> bool) -> Vec<usize> {
    (0..b.face_count()).filter(|f| face_surface(b, *f).is_some_and(&want)).collect()
}

fn round_of(r: f64) -> impl Fn(FaceSurface) -> bool {
    move |s| matches!(s, FaceSurface::Cylinder { radius, .. } if (radius - r).abs() < 1e-6)
}

/// Points of every face of `a` found unchanged, from its display mesh (which the comparison never
/// reads), lie on `b` with the material on the same side.
fn unchanged_lies_on(a: &Body, m: &[cad_geom::rev_match::FaceMatch], b: &Body, to: &Rigid3) {
    let (qa, qb) = (Query::of(a), Query::of(b));
    let mut asked = vec![0; a.face_count()];
    let mesh = a.mesh(&solidcraft_kernel::MeshTolerance::chord(0.2)).unwrap();
    for (t, f) in mesh.triangles.iter().zip(&mesh.tri_face) {
        let f = *f as usize;
        if !m[f].state.unchanged() || asked[f] >= 25 {
            continue;
        }
        asked[f] += 1;
        let [p, q, r] = t.map(|i| Vec3::from(mesh.positions[i as usize]));
        let flat = (p + q + r) * (1.0 / 3.0);
        // The middle of a facet of a round face lies off the face.
        let Some(uv) = qa.face_uv(f, flat, 0.5) else { continue };
        let (Some(at), Some(n)) = (qa.face_point(f, uv), qa.face_normal(f, uv)) else { continue };
        if !qa.face_contains(f, at, 1e-4) {
            continue;
        }
        let (at, n) = (to.point(at), to.vector(n));
        let on = qb.faces_at(at, LIMITS.same + 1e-4);
        assert!(
            on.iter().any(|(_, g)| m[f].with.contains(g) && qb.face_uv(*g, at, 0.01).and_then(|uv| qb.face_normal(*g, uv)).is_some_and(|k| k.dot(n) > 0.9)),
            "face {f} ({:?}) is not there at {at:?}: {on:?}",
            m[f]
        );
    }
}

fn agrees(a: &Body, b: &Body, m: &Matches, to: &Rigid3) {
    unchanged_lies_on(a, &m.old, b, to);
    unchanged_lies_on(b, &m.new, a, &to.inverse());
}

#[test]
fn a_part_is_all_the_same_as_itself() {
    let (a, b) = (made(&plate()), made(&plate()));
    let m = at_home(&a, &b);
    assert!(m.old.iter().chain(&m.new).all(|m| m.state == State::Same), "{m:?}");
    // A free-form face is among them.
    assert!((0..a.face_count()).any(|f| face_surface(&a, f).is_none()));
}

/// Written to a file and read back, turned over and carried off, it is still all the same, and
/// how it was carried comes out.
#[test]
fn a_part_turned_and_carried_off_is_found_and_is_all_the_same() {
    let a = made(&plate());
    for (axis, angle, by) in
        [([1.0, 2.0, -0.5], 77.0, [300.0, -4.0, 12.5]), ([1.0, 0.0, 0.0], 90.0, [0.0, 0.0, 0.0]), ([0.0, 0.0, 1.0], 0.0, [0.5, 0.0, 0.0])]
    {
        let mut steps = plate();
        steps.push(moved(axis, angle, by));
        let b = made(&steps);
        let (x, y) = (RevSolid::of(&a).unwrap(), RevSolid::of(&b).unwrap());
        let all = placings(&x, &y, LIMITS, 0.05);
        let m = &all[0].matches;
        assert!(m.old.iter().chain(&m.new).all(|m| m.state.unchanged()), "{axis:?}: {:?}", all[0]);
        assert_eq!(all.len(), 1);
        agrees(&a, &b, m, &all[0].motion);
    }
}

/// 30 in long and turned so little that the far end moves .006 in: told, not taken for a change.
#[test]
fn a_long_part_turned_by_a_hair_is_lined_up() {
    let long = |angle: f64| {
        made(&[
            boxed(762.0, 80.0, 20.0),
            hole(40.0, 30.0, 6.0),
            hole(700.0, 55.0, 4.0),
            hole(300.0, 20.0, 9.0),
            moved([0.0, 0.0, 1.0], angle, [0.0, 0.0, 0.0]),
        ])
    };
    let (a, b) = (long(0.0), long(0.0115));
    let (x, y) = (RevSolid::of(&a).unwrap(), RevSolid::of(&b).unwrap());
    let as_they_lie = compare(&x, &y, &Rigid3::IDENTITY, LIMITS);
    assert!(changed(&as_they_lie.old) > 4);
    let all = placings(&x, &y, LIMITS, 0.05);
    assert_eq!(changed(&all[0].matches.old), 0, "{:?}", all[0]);
}

/// The two halves of one cylinder have the same outline, area and volume.
#[test]
fn half_a_cylinder_is_not_the_other_half() {
    let half = |y: f64| {
        made(&[
            ("solid.cylinder", json!({"radius": 20, "height": 30, "base": [0, 0, 0], "axis": [0, 0, 1], "body_name": "Part"})),
            cut_box([60.0, 30.0, 40.0], [-30.0, y, -5.0]),
        ])
    };
    let (a, b) = (half(0.0), half(-30.0));
    let m = at_home(&a, &b);
    for f in faces_of(&a, |s| matches!(s, FaceSurface::Cylinder { .. })) {
        assert_eq!(m.old[f].state, State::Changed);
    }
}

/// A hole through a block and the pin that fits it have one wall, with the metal on two sides.
#[test]
fn a_pin_is_not_the_hole_it_fits() {
    let block = made(&[boxed(60.0, 60.0, 20.0), hole(30.0, 30.0, 10.0)]);
    let pin = made(&[("solid.cylinder", json!({"radius": 10, "height": 20, "base": [30, 30, 0], "axis": [0, 0, 1], "body_name": "Part"}))]);
    let m = at_home(&block, &pin);
    assert!(m.old.iter().chain(&m.new).all(|m| !m.state.unchanged()), "{m:?}");
    for f in faces_of(&block, round_of(10.0)) {
        assert_eq!(m.old[f].state, State::Changed);
    }
}

/// Neither the area nor the volume of the part changes when a hole moves.
#[test]
fn a_hole_moved_is_found_with_nothing_else_touched() {
    let mut steps = plate();
    let a = made(&steps);
    steps[4] = hole(92.0, 20.0, 5.0);
    let b = made(&steps);
    let m = at_home(&a, &b);
    // Its wall, and the two flats it goes through.
    let walls = faces_of(&a, round_of(5.0)).into_iter().filter(|f| m.old[*f].state == State::Changed).count();
    assert!(walls >= 1 && changed(&m.old) == walls + 2, "{:?}", m.old);
    agrees(&a, &b, &m, &Rigid3::IDENTITY);
}

/// A hole .0004 in bigger says so, by its own amount.
#[test]
fn a_hole_a_little_bigger_says_how_much() {
    let mut steps = plate();
    let a = made(&steps);
    steps[4] = hole(90.0, 20.0, 5.0 + 2e-4 * IN);
    let b = made(&steps);
    let m = at_home(&a, &b);
    let slight: Vec<f64> = m.old.iter().filter_map(|m| if let State::Slight(d) = m.state { Some(d / IN) } else { None }).collect();
    assert!(!slight.is_empty() && slight.iter().all(|d| (d - 2e-4).abs() < 2e-6), "{slight:?}");
    assert!(m.old.iter().all(|m| m.state.unchanged() || matches!(m.state, State::Slight(_))));
}

/// A hollow inside, seen from nowhere, is a change.
#[test]
fn a_hollow_inside_is_found() {
    let a = made(&[boxed(80.0, 60.0, 40.0)]);
    let b = made(&[boxed(80.0, 60.0, 40.0), cut_box([20.0, 20.0, 10.0], [30.0, 20.0, 15.0])]);
    let m = at_home(&a, &b);
    assert_eq!((changed(&m.old), changed(&m.new)), (0, 6));
}

/// One end longer: it stays lined up on everything else.
#[test]
fn a_longer_end_is_the_only_change() {
    let mut steps = plate();
    let a = made(&steps);
    steps[0] = boxed(160.0, 100.0, 30.0);
    steps[1] = cut_box([50.0, 100.0, 12.0], [110.0, 0.0, 18.0]);
    steps.push(moved([0.0, 0.0, 1.0], 31.0, [7.0, 0.0, 0.0]));
    let b = made(&steps);
    let (x, y) = (RevSolid::of(&a).unwrap(), RevSolid::of(&b).unwrap());
    let all = placings(&x, &y, LIMITS, 0.05);
    let m = &all[0].matches;
    // The end itself, and the step, the bottom and two sides that run to it.
    assert_eq!((changed(&m.old), m.old.iter().filter(|m| m.state == State::Changed).count()), (5, 1), "{:?}", all[0]);
    agrees(&a, &b, m, &all[0].motion);
}

/// Changes at random places: whatever is called the same lies on the other revision, both ways
/// round, and a revision with no change left out is never all the same.
#[test]
fn nothing_called_the_same_has_changed() {
    let mut seed = 20_261_225_u64;
    let mut next = |lo: f64, hi: f64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        lo + (hi - lo) * ((seed >> 33) as f64 / (1_u64 << 31) as f64)
    };
    let a = made(&plate());
    for k in 0..12 {
        let mut steps = plate();
        for _ in 0..1 + k % 3 {
            let (x, y, r) = (next(5.0, 145.0), next(5.0, 95.0), next(1.0, 9.0));
            steps.push(match k % 4 {
                0 => hole(x, y, r),
                1 => round(r, 40.0, [x, y, next(2.0, 25.0)], "cut"),
                2 => cut_box([r, 2.0 * r, 40.0], [x, y, next(2.0, 25.0)]),
                _ => round(r, next(31.0, 40.0), [x.clamp(10.0, 140.0), y.clamp(10.0, 90.0), 0.0], "join"),
            });
        }
        let b = made(&steps);
        let m = at_home(&a, &b);
        assert!(changed(&m.new) > 0, "{:?}", &steps[10..]);
        agrees(&a, &b, &m, &Rigid3::IDENTITY);
    }
}

/// The judge of the tests above is not blind: with every face called the same, it finds the hole
/// that moved.
#[test]
#[should_panic(expected = "is not there at")]
fn a_wrong_answer_is_caught() {
    let mut steps = plate();
    let a = made(&steps);
    steps[4] = hole(92.0, 20.0, 5.0);
    let b = made(&steps);
    let mut m = at_home(&a, &b);
    for f in &mut m.old {
        f.state = State::Same;
    }
    agrees(&a, &b, &m, &Rigid3::IDENTITY);
}
