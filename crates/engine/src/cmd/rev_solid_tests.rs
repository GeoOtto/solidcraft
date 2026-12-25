//! Two revisions of made-up parts, compared face by face on real solids. What comes out is judged
//! by the change itself, and by laying points of every face found the same on the other solid.

use cad_geom::rev_changes::{Also, Change, Kind, What, changes};
use cad_geom::rev_match::{Limits, Matches, Measured, State, compare};
use cad_geom::rev_place::placings;
use cad_geom::rigid::Rigid3;
use cad_geom::vec_geom::Vec3Geom;
use serde_json::{Value, json};
use solidcraft_kernel::query::Query;
use solidcraft_kernel::{Body, FaceSurface, face_surface};

use super::manufacture_casting_feature::FeatureMap;
use super::rev_solid::{RevSolid, face_reads};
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

fn solid(b: &Body) -> Option<RevSolid<'_>> {
    RevSolid::of(b, face_reads(b, &|| false).unwrap())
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
    let (a, b) = (solid(a).unwrap(), solid(b).unwrap());
    compare(&a, &b, &Rigid3::IDENTITY, LIMITS, &|| false).unwrap()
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
        let [p, q, r] = t.map(|i| mesh.positions[i as usize]);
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
        let (x, y) = (solid(&a).unwrap(), solid(&b).unwrap());
        let all = placings(&x, &y, LIMITS, 0.05, &|| false).unwrap();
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
    let (x, y) = (solid(&a).unwrap(), solid(&b).unwrap());
    let as_they_lie = compare(&x, &y, &Rigid3::IDENTITY, LIMITS, &|| false).unwrap();
    assert!(changed(&as_they_lie.old) > 4);
    let all = placings(&x, &y, LIMITS, 0.05, &|| false).unwrap();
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
    let slight: Vec<f64> = m.old.iter().filter_map(|m| (m.state == State::Slight).then_some(m.apart / IN)).collect();
    assert!(!slight.is_empty() && slight.iter().all(|d| (d - 2e-4).abs() < 2e-6), "{slight:?}");
    // The two flats it goes through only end elsewhere.
    let rest: Vec<_> = m.old.iter().filter(|m| !m.state.unchanged() && m.state != State::Slight).collect();
    assert!(rest.len() == 2 && rest.iter().all(|m| m.state == State::Outline && !m.off(LIMITS)), "{rest:?}");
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
    let (x, y) = (solid(&a).unwrap(), solid(&b).unwrap());
    let all = placings(&x, &y, LIMITS, 0.05, &|| false).unwrap();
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

fn told(a: &Body, b: &Body) -> Vec<Change> {
    let (x, y) = (solid(a).unwrap(), solid(b).unwrap());
    let (f, g) = (FeatureMap::of(a), FeatureMap::of(b));
    let p = placings(&x, &y, LIMITS, 0.05, &|| false).unwrap().remove(0);
    assert!(p.lined_up(), "no list is shown: {:.3} the same, {:.3} in place", p.share, p.in_place);
    let list = changes(x.shape(), y.shape(), &p.matches, &p.motion, LIMITS, &|i| f.feature(i), &|i| g.feature(i));
    // Every changed face is in a row, and only those that ended differently are beside one.
    for (m, side) in [(&p.matches.old, 0), (&p.matches.new, 1)] {
        for (i, m) in m.iter().enumerate().filter(|(_, m)| !m.state.unchanged() && m.state != State::Outline) {
            let rows = list.iter().filter(|c| [&c.old, &c.new][side].as_ref().is_some_and(|p| p.faces.contains(&i))).count();
            assert_eq!(rows, 1, "face {i} ({m:?}) in {list:#?}");
        }
    }
    list
}

/// A row in inches, to the ten thousandth.
fn line(c: &Change) -> String {
    let n = |x: f64| format!("{:.4}", x / IN);
    let kind = |p: &Option<cad_geom::rev_changes::Part>| {
        p.as_ref().map_or("-".to_owned(), |p| match p.kind {
            Kind::Hole(d) => format!("hole {}", n(d)),
            Kind::Boss(d) => format!("boss {}", n(d)),
            Kind::Slot(w, l) => format!("slot {} x {}", n(w), n(l)),
            Kind::Pocket(w, l) => format!("pocket {} x {}", n(w), n(l)),
            Kind::Pad(w, l) => format!("pad {} x {}", n(w), n(l)),
            Kind::Round(r) => format!("round {}", n(r)),
            k => format!("{k:?}").to_lowercase(),
        })
    };
    let what = match c.what {
        What::Moved(v) => format!("moved {} {} {}", n(v.x + 0.0), n(v.y + 0.0), n(v.z + 0.0)).replace("-0.0000", "0.0000"),
        What::Resized(a, b) => format!("{} to {}", n(a), n(b)),
        What::Offset { out: d, .. } => format!("out {}", n(d)),
        What::Slight { by: d, .. } => format!("slight {}", n(d)),
        w => format!("{w:?}").to_lowercase(),
    };
    let also = |a: &Also| match a {
        Also::Size(a, b) => format!(", {} to {}", n(*a), n(*b)),
        Also::Depth(Some(d)) => format!(", deeper {}", n(*d)),
        Also::Depth(None) => ", depth".to_owned(),
        a => format!(", {a:?}").to_lowercase(),
    };
    format!("{} > {}: {what}{}", kind(&c.old), kind(&c.new), c.also.iter().map(also).collect::<String>())
}

fn lines(a: &Body, b: &Body) -> Vec<String> {
    let mut l: Vec<String> = told(a, b).iter().map(line).collect();
    l.sort();
    l
}

/// The part of the picture the shop chose from: a pocket moved, a bore bigger, a step higher, a
/// hole more, a slot gone, and six holes that stay.
fn revision(new: bool) -> Vec<(&'static str, Value)> {
    let i = |x: f64| x * IN;
    let step = if new { 1.05 } else { 1.0 };
    let x = if new { 0.85 } else { 0.7 };
    let h = |x: f64, y: f64, d: f64| hole(i(x), i(y), i(d) / 2.0);
    let corners: Vec<[f64; 3]> = [x, x + 1.7].iter().flat_map(|x| [1.9, 3.3].map(|y| [i(*x), i(y), i(1.2)])).collect();
    let mut steps = vec![
        boxed(i(6.0), i(4.0), i(1.5)),
        cut_box([i(1.3), i(4.0), i(1.5)], [i(4.7), 0.0, i(step)]),
        cut_box([i(1.7), i(1.4), i(0.6)], [i(x), i(1.9), i(0.9)]),
        ("solid.fillet", json!({"edges": corners, "radius": i(0.25)})),
        h(3.55, 2.1, if new { 1.125 } else { 1.0 }),
        h(0.35, 0.35, 0.266),
        h(0.35, 3.65, 0.266),
        h(4.3, 0.35, 0.266),
        h(4.3, 3.65, 0.266),
        h(5.4, 1.0, 0.3125),
        h(5.4, 3.0, 0.3125),
    ];
    steps.push(if new { h(5.4, 2.0, 0.5) } else { cut_box([i(1.6), i(0.375), i(0.4)], [i(0.8), i(0.75), i(1.1)]) });
    steps
}

#[test]
fn a_revision_is_told_in_five_rows() {
    let (a, b) = (made(&revision(false)), made(&revision(true)));
    let rows = [
        "- > hole 0.5000: new",
        "flat > flat: out 0.0500",
        "hole 1.0000 > hole 1.1250: 1.0000 to 1.1250",
        "pocket 1.4000 x 1.7000 > pocket 1.4000 x 1.7000: moved 0.1500 0.0000 0.0000",
        "slot 0.3750 x 1.6000 > -: gone",
    ];
    assert_eq!(lines(&a, &b), rows);
    // The other way round, and with the new one brought in turned over.
    let back = [
        "flat > flat: out -0.0500",
        "hole 0.5000 > -: gone",
        "hole 1.1250 > hole 1.0000: 1.1250 to 1.0000",
        "pocket 1.4000 x 1.7000 > pocket 1.4000 x 1.7000: moved -0.1500 0.0000 0.0000",
        "- > slot 0.3750 x 1.6000: new",
    ];
    let mut back = back.map(str::to_owned);
    back.sort();
    assert_eq!(lines(&b, &a), back);
    let mut turned = revision(true);
    turned.push(moved([1.0, 0.0, 0.0], 180.0, [40.0, 7.0, 3.0]));
    let turned = lines(&a, &made(&turned));
    assert_eq!((turned.len(), &turned[1], &turned[4]), (5, &rows[1].to_owned(), &rows[4].to_owned()), "{turned:?}");
}

#[test]
fn small_and_shape_changes_are_told() {
    let base = |r: f64, deep: f64, long: f64| {
        made(&[
            boxed(100.0, 80.0, 30.0),
            hole(80.0, 20.0, r),
            cut_box([long, 20.0, deep], [10.0, 40.0, 30.0 - deep]),
            round(6.0, 40.0, [80.0, 60.0, 0.0], "join"),
        ])
    };
    let a = base(5.0, 10.0, 30.0);
    assert_eq!(lines(&a, &base(5.0 + 2e-4 * IN, 10.0, 30.0)), ["hole 0.3937 > hole 0.3941: slight 0.0002"]);
    assert_eq!(lines(&a, &base(5.0, 10.0 + 0.05 * IN, 30.0)), ["pocket 0.7874 x 1.1811 > pocket 0.7874 x 1.1811: out -0.0500"]);
    assert_eq!(lines(&a, &base(5.0, 10.0, 30.0 + 0.1 * IN)), ["pocket 0.7874 x 1.1811 > pocket 0.7874 x 1.2811: reshaped"]);
    assert!(lines(&a, &a).is_empty());
}

/// A blind hole as drawn on a print: flat, or with a drill point and a chamfer.
fn blind(x: f64, d: f64, deep: f64, point: bool) -> Body {
    let mut steps = vec![boxed(100.0, 80.0, 40.0), hole(80.0, 20.0, 3.0), round(d / 2.0, 50.0, [x, 40.0, 40.0 - deep], "cut")];
    if point {
        let r = d / 2.0;
        steps.push((
            "solid.cone",
            json!({"base": [x, 40.0, 40.0 - deep], "axis": [0, 0, -1], "radius": r, "height": r * 0.6, "operation": "cut", "targets": ["Part"]}),
        ));
    }
    made(&steps)
}

#[test]
fn a_depth_that_changed_is_never_left_out() {
    let i = |x: f64| x * IN;
    let a = blind(40.0, i(0.5), i(0.75), false);
    assert_eq!(lines(&a, &blind(40.0, i(0.531), i(0.75), false)), ["hole 0.5000 > hole 0.5310: 0.5000 to 0.5310"]);
    assert_eq!(lines(&a, &blind(40.0, i(0.531), i(1.0), false)), ["hole 0.5000 > hole 0.5310: 0.5000 to 0.5310, deeper 0.2500"]);
    // The floor, hardly deeper, is told on its own with its amount.
    assert_eq!(
        lines(&a, &blind(40.0, i(0.531), i(0.7502), false)),
        ["hole 0.5000 > hole 0.5310: 0.5000 to 0.5310, deeper 0.0002", "hole 0.5000 > hole 0.5310: slight 0.0002"]
    );
    assert_eq!(lines(&a, &blind(40.0, i(0.5), i(1.25), false)), ["hole 0.5000 > hole 0.5000: out -0.5000"]);
    let a = blind(40.0, i(0.5), i(0.75), true);
    assert_eq!(lines(&a, &blind(40.0, i(0.5), i(1.0), true)), ["hole 0.5000 > hole 0.5000: out -0.2500"]);
    assert_eq!(lines(&a, &blind(40.0, i(0.5), i(0.5), true)), ["hole 0.5000 > hole 0.5000: out 0.2500"]);
    assert_eq!(lines(&a, &blind(40.0, i(0.531), i(0.75), true)), ["hole 0.5000 > hole 0.5310: 0.5000 to 0.5310"]);
    assert_eq!(lines(&a, &blind(40.0, i(0.531), i(0.75), false)), ["hole 0.5000 > hole 0.5310: 0.5000 to 0.5310, shape"]);
}

#[test]
fn a_size_that_changed_on_a_moved_hole_is_said() {
    let i = |x: f64| x * IN;
    let (x, to) = (40.0, 40.0 + i(0.15));
    let a = blind(x, i(0.5), i(0.75), false);
    let moved = "hole 0.5000 > hole 0.5000: moved 0.1500 0.0000 0.0000";
    assert_eq!(lines(&a, &blind(to, i(0.5), i(0.75), false)), [moved]);
    assert_eq!(lines(&a, &blind(to, i(0.5015), i(0.75), false)), ["hole 0.5000 > hole 0.5015: moved 0.1500 0.0000 0.0000, 0.5000 to 0.5015"]);
    let l = lines(&a, &blind(to, i(0.5), i(0.7505), false));
    assert!(
        matches!(l.as_slice(), [l, floor] if l.ends_with("moved 0.1500 0.0000 0.0000, deeper 0.0005") && floor.ends_with("slight 0.0005")),
        "{l:?}"
    );
    // Entered through a sloped top, with a drill point: only the wall's lower end is cut square.
    let sloped = |x: f64, deep: f64| {
        let r = i(0.25);
        made(&[
            boxed(100.0, 80.0, 40.0),
            hole(80.0, 60.0, 3.0),
            ("solid.chamfer", json!({"edges": [[50.0, 0.0, 40.0]], "distance": 20})),
            round(r, 50.0, [x, 10.0, 25.0 - deep], "cut"),
            (
                "solid.cone",
                json!({"base": [x, 10.0, 25.0 - deep], "axis": [0, 0, -1], "radius": r, "height": r * 0.6, "operation": "cut", "targets": ["Part"]}),
            ),
        ])
    };
    let l = lines(&sloped(x, i(0.3)), &sloped(to, i(0.3005)));
    assert!(l.iter().any(|l| l.ends_with("moved 0.1500 0.0000 0.0000, deeper 0.0005")), "{l:?}");
    let l = lines(&sloped(x, i(0.3)), &sloped(to, i(0.3)));
    assert_eq!(l, [moved]);
    let pocket = |x: f64, wide: f64| made(&[boxed(100.0, 80.0, 40.0), hole(80.0, 20.0, 3.0), cut_box([20.0, wide, 10.0], [x, 40.0, 30.0])]);
    let l = lines(&pocket(20.0, 15.0), &pocket(20.0 + i(0.15), 15.0 + i(0.0008)));
    // The wall hardly off its old place is told on its own with its amount.
    assert!(matches!(l.as_slice(), [l, wall] if l.ends_with(", sides") && wall.ends_with("slight 0.0008")), "{l:?}");
    let l = lines(&pocket(20.0, 15.0), &pocket(20.0 + i(0.15), 15.0));
    assert!(matches!(l.as_slice(), [l] if l.contains("moved 0.1500") && !l.ends_with("shape")), "{l:?}");
}

/// Two holes swapped for two others as near: no pairing is guessed. The plate isn't square, or a
/// quarter turn would lay both on their partners.
#[test]
fn equally_good_partners_are_not_paired() {
    let two =
        |x: f64, y: f64| made(&[boxed(100.0, 110.0, 20.0), hole(50.0 - x, 50.0 - y, 4.0), hole(50.0 + x, 50.0 + y, 4.0), hole(20.0, 45.0, 3.0)]);
    let l = lines(&two(20.0, 0.0), &two(0.0, 20.0));
    assert_eq!(l.iter().filter(|l| l.ends_with("new")).count(), 2, "{l:?}");
    assert_eq!(l.iter().filter(|l| l.ends_with("gone")).count(), 2, "{l:?}");
}

/// A side that bows by .020 in over 30 in between the same two corners: the flats it ends are not
/// the same, although every corner is where it was.
#[test]
fn a_side_that_bows_between_the_same_corners_changes_the_flats_it_ends() {
    let (l, bow) = (30.0 * IN, 0.02 * IN);
    let a = made(&[boxed(l, 100.0, 20.0)]);
    let r = (l * l / 4.0 + bow * bow) / (2.0 * bow);
    let b = made(&[boxed(l, 100.0, 20.0), round(r, 200.0, [l / 2.0, 100.0 - bow + r, -50.0], "cut")]);
    assert_eq!((a.face_count(), b.face_count()), (6, 6));
    let m = at_home(&a, &b);
    let count = |s: State| m.old.iter().filter(|m| m.state == s).count();
    assert_eq!((count(State::Outline), count(State::Same), count(State::Changed)), (2, 3, 1), "{m:?}");
    agrees(&a, &b, &m, &Rigid3::IDENTITY);
}

/// The same with a side drawn as a spline.
#[test]
fn two_splines_between_the_same_corners_are_told_apart() {
    let part = |up: f64| {
        made(&[
            ("sketch.create", json!({"plane": "XY"})),
            ("sketch.spline.control_point", json!({"points": [[0, 80], [100, 80.0 + up], [200, 80.0 - up], [300, 80]]})),
            ("sketch.line", json!({"points": [[300, 80], [300, 0], [0, 0], [0, 80]]})),
            ("sketch.finish", json!({})),
            ("solid.extrude", json!({"distance": 20})),
        ])
    };
    let a = part(5.0);
    assert!(at_home(&a, &part(5.0)).old.iter().all(|m| m.state.unchanged()));
    let m = at_home(&a, &part(5.0 + 0.04 * IN));
    let count = |s: State| m.old.iter().filter(|m| m.state == s).count();
    assert_eq!((count(State::Outline), count(State::Same), count(State::Changed)), (2, 3, 1), "{m:?}");
}

/// A bore .0005 in bigger that a new cross hole breaks into: its size is told, not only that
/// something beside it changed.
#[test]
fn a_bore_a_little_bigger_with_a_new_cross_hole_is_told_by_its_size() {
    let cross = (
        "solid.cylinder",
        json!({"radius": 3.0, "height": 60.0, "base": [50.0, -10.0, 15.0], "axis": [0, 1, 0], "operation": "cut", "targets": ["Part"]}),
    );
    let a = made(&[boxed(100.0, 80.0, 30.0), hole(50.0, 30.0, 12.0)]);
    let b = made(&[boxed(100.0, 80.0, 30.0), hole(50.0, 30.0, 12.0 + 2.5e-4 * IN), cross]);
    let m = at_home(&a, &b);
    for f in faces_of(&a, round_of(12.0)) {
        assert!(m.old[f].state == State::Outline && (m.old[f].apart - 2.5e-4 * IN).abs() < 1e-6, "{:?}", m.old[f]);
    }
    let l = lines(&a, &b);
    assert!(l.iter().any(|l| l.ends_with("slight 0.0003") || l.ends_with("slight 0.0002")) && l.iter().any(|l| l.ends_with("new")), "{l:?}");
}

/// A free-form face that starts as it was and ends another shape is changed, not a face that only
/// ends elsewhere.
#[test]
fn a_free_form_face_that_changed_in_part_is_changed() {
    let part = |r: f64| {
        made(&[
            boxed(150.0, 100.0, 30.0),
            ("solid.fillet", json!({"edges": [[60.0, 0.0, 30.0]], "radius": 4, "type": "variable", "radius2": r, "start": [0.0, 0.0, 30.0]})),
        ])
    };
    let (a, b) = (part(8.0), part(8.5));
    let m = at_home(&a, &b);
    let free: Vec<usize> = (0..a.face_count()).filter(|f| face_surface(&a, *f).is_none()).collect();
    assert_eq!(free.len(), 1);
    assert!(m.old[free[0]].state == State::Changed, "{:?}", m.old[free[0]]);
    assert_eq!(lines(&a, &b).iter().filter(|l| l.ends_with("reshaped")).count(), 1, "{:?}", lines(&a, &b));
}

/// Two bodies of one design through the command: the rows, and what it refuses.
#[test]
fn the_command_tells_two_revisions_apart() {
    let mut s = Session::default();
    s.execute("document.units", &json!({"units": "mm"})).unwrap();
    for (name, r) in [("Rev A", 5.0), ("Rev B", 6.0)] {
        s.execute("solid.box", &json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "body_name": name})).unwrap();
        s.execute(
            "solid.cylinder",
            &json!({"radius": r, "height": 200.0, "base": [20, 15, -50], "axis": [0, 0, 1], "operation": "cut", "targets": [name]}),
        )
        .unwrap();
    }
    let r = s.execute("inspect.compare_revs", &json!({"old": "Rev A", "new": "Rev B"})).unwrap();
    assert_eq!((&r["lined_up"], &r["loose"], &r["placings"][0]["as_it_lies"]), (&json!(true), &json!(false), &json!(true)), "{r}");
    assert_eq!(r["changes"].as_array().unwrap().len(), 1, "{r}");
    let c = &r["changes"][0];
    assert_eq!((&c["what"], &c["old"]["kind"]), (&json!("resized"), &json!("hole")), "{r}");
    assert!((c["to_mm"].as_f64().unwrap() - 12.0).abs() < 1e-9 && r["unexplained_volume_mm3"].is_null(), "{r}");
    let same = s.execute("inspect.compare_revs", &json!({})).unwrap();
    assert_eq!(same["old"], "Rev A");
    for p in [json!({"old": "Rev A"}), json!({"old": "Rev A", "new": "Rev A"}), json!({"old": "Rev A", "new": "Rev B", "placing": 9})] {
        assert!(s.execute("inspect.compare_revs", &p).is_err(), "{p}");
    }
}

/// A blend round the foot of a tilted boss is a free-form face that runs all round and meets
/// itself, as many a casting has.
#[test]
fn a_blend_round_a_tilted_boss_is_told_as_it_is() {
    let part = |x: f64, r: f64| {
        // The foot of a boss tilted along Y: its two sides on the plate are 8 mm out along X.
        let boss = |x: f64| {
            ("solid.cylinder", json!({"radius": 8, "height": 25, "base": [x, 20, 35], "axis": [0, 0.2, 1], "operation": "join", "targets": ["Part"]}))
        };
        let blend = |x: f64, r: f64| ("solid.fillet", json!({"edges": [[x + 8.0, 21.0, 40.0]], "radius": r}));
        made(&[boxed(150.0, 60.0, 40.0), hole(140.0, 50.0, 3.0), boss(20.0), blend(20.0, 2.0), boss(60.0), blend(60.0, r), boss(x), blend(x, 2.0)])
    };
    let a = part(100.0, 2.0);
    assert!(faces_of(&a, |s| matches!(s, FaceSurface::Torus { .. })).is_empty());
    assert!(lines(&a, &part(100.0, 2.0)).is_empty());
    let l = lines(&a, &part(103.81, 2.0));
    assert!(!l.is_empty() && l.iter().all(|l| l.contains("moved 0.1500 0.0000 0.0000")), "{l:?}");
    let l = lines(&a, &part(100.0, 3.0));
    assert!(!l.is_empty() && l.iter().all(|l| l.contains("reshaped")), "{l:?}");
}

#[test]
fn a_stop_is_heard_at_the_next_face() {
    let a = made(&[boxed(60.0, 40.0, 20.0), hole(20.0, 20.0, 3.0)]);
    let asked = std::cell::Cell::new(0);
    let third = || {
        asked.set(asked.get() + 1);
        asked.get() > 2
    };
    assert!(face_reads(&a, &third).is_none());
    assert_eq!(asked.get(), 3);
    assert!(face_reads(&a, &|| false).is_some_and(|r| r.len() == a.face_count()));
    // Asked at once, nothing is compared; the caller's own answer is heard on the other threads.
    assert!(matches!(super::rev_compare::compare_rev_bodies(&a, &a, &|| true), Ok(None)));
    // On one core the caller itself is asked before every face, not only between the bodies.
    asked.set(0);
    let alone = solidcraft_cam_par::with_threads(1, || super::rev_compare::compare_rev_bodies(&a, &a, &third));
    assert!(matches!(alone, Ok(None)) && asked.get() == 3, "{}", asked.get());
}

/// A plate 6 x 4 x 1 in with the steps `cuts`, sizes in inches.
fn with_cuts(cuts: &[(&'static str, Value)]) -> Body {
    let mut steps = vec![boxed(6.0 * IN, 4.0 * IN, IN), hole(5.5 * IN, 3.5 * IN, 0.1 * IN)];
    steps.extend(cuts.iter().cloned());
    made(&steps)
}

/// A hole from the top, `deep` in (all the way when that is over 1), in inches.
fn drilled(x: f64, y: f64, d: f64, deep: f64) -> (&'static str, Value) {
    round(0.5 * d * IN, 3.0 * IN, [x * IN, y * IN, (1.0 - deep) * IN], "cut")
}

/// A slot with round ends from the top, its middle line from `x` to `x + run` at `y`.
fn milled(x: f64, y: f64, run: f64, wide: f64, deep: f64) -> Vec<(&'static str, Value)> {
    let floor = (1.0 - deep) * IN;
    vec![
        cut_box([run * IN, wide * IN, 3.0 * IN], [x * IN, (y - 0.5 * wide) * IN, floor]),
        round(0.5 * wide * IN, 3.0 * IN, [x * IN, y * IN, floor], "cut"),
        round(0.5 * wide * IN, 3.0 * IN, [(x + run) * IN, y * IN, floor], "cut"),
    ]
}

/// Everything that changed on a hole is in its one row (Bill's trial of small-42).
#[test]
fn all_that_changed_on_a_hole_is_in_its_row() {
    let one = |d: f64, to: [f64; 3], deep: [f64; 2]| {
        lines(&with_cuts(&[drilled(2.0, 2.0, 0.375, deep[0])]), &with_cuts(&[drilled(to[0], to[1], d, deep[1])]))
    };
    let at = [2.0625, 2.0312, 0.0];
    let moved = "moved 0.0625 0.0312 0.0000";
    for deep in [0.5, 2.0] {
        assert_eq!(one(0.405, at, [deep; 2]), [format!("hole 0.3750 > hole 0.4050: {moved}, 0.3750 to 0.4050")]);
        assert_eq!(one(0.377, [2.002, 2.0, 0.0], [deep; 2]), ["hole 0.3750 > hole 0.3770: moved 0.0020 0.0000 0.0000, 0.3750 to 0.3770"]);
    }
    assert_eq!(one(0.405, at, [0.5, 0.75]), [format!("hole 0.3750 > hole 0.4050: {moved}, 0.3750 to 0.4050, deeper 0.2500")]);
    assert_eq!(one(0.375, at, [0.5, 0.75]), [format!("hole 0.3750 > hole 0.3750: {moved}, deeper 0.2500")]);
    assert_eq!(one(0.405, [2.0, 2.0, 0.0], [0.5, 0.25]), ["hole 0.3750 > hole 0.4050: 0.3750 to 0.4050, deeper -0.2500"]);
    assert_eq!(one(0.375, [2.0, 2.0, 0.0], [0.5, 2.0]), ["hole 0.3750 > hole 0.3750: through(true)"]);
    assert_eq!(one(0.375, [2.0, 2.0, 0.0], [2.0, 0.5]), ["hole 0.3750 > hole 0.3750: through(false)"]);
    assert_eq!(one(0.405, at, [0.5, 2.0]), [format!("hole 0.3750 > hole 0.4050: {moved}, 0.3750 to 0.4050, through(true)")]);
    assert_eq!(one(0.375, at, [2.0, 0.5]), [format!("hole 0.3750 > hole 0.3750: {moved}, through(false)")]);
}

/// A step or a chamfer more or less on a hole that stays is a change of that hole.
#[test]
fn a_step_or_a_chamfer_more_is_told_on_its_hole() {
    let plain = with_cuts(&[drilled(2.0, 2.0, 0.266, 2.0)]);
    let step = |d: f64, deep: f64, thru: f64| with_cuts(&[drilled(2.0, 2.0, thru, 2.0), drilled(2.0, 2.0, d, deep)]);
    let l = lines(&plain, &step(0.45, 0.25, 0.266));
    assert!(matches!(l.as_slice(), [l] if !l.ends_with("gone")), "{l:?}");
    for (d, deep, thru) in [(0.5, 0.25, 0.266), (0.45, 0.3, 0.266), (0.45, 0.25, 0.281), (0.5, 0.3, 0.281)] {
        let l = lines(&step(0.45, 0.25, 0.266), &step(d, deep, thru)).join("; ");
        for (changed, said) in [(d > 0.45, "0.4500 to 0.5000"), (thru > 0.27, "0.2660 to 0.2810")] {
            assert_eq!(l.contains(said), changed, "{d} {deep} {thru}: {l}");
        }
        assert_eq!(deep > 0.26, l.contains("out -0.0500") || l.contains("depth") || l.contains("deeper 0.0500"), "{d} {deep} {thru}: {l}");
        assert!(!l.contains("new") && !l.contains("gone"), "{l}");
    }
    let sunk = |wide: f64| {
        with_cuts(&[drilled(2.0, 2.0, 0.266, 2.0), ("solid.chamfer", json!({"edges": [[(2.0 + 0.133) * IN, 2.0 * IN, IN]], "distance": wide * IN}))])
    };
    let l = lines(&sunk(0.03), &sunk(0.06));
    assert!(!l.is_empty() && l.iter().all(|l| !l.ends_with("new") && !l.ends_with("gone")), "{l:?}");
}

/// The same for slots and pockets, longer, wider, deeper, moved and cut through.
#[test]
fn all_that_changed_on_a_slot_is_in_its_row() {
    let slot = |x: f64, y: f64, run: f64, wide: f64, deep: f64| with_cuts(&milled(x, y, run, wide, deep));
    let a = slot(2.0, 2.0, 1.125, 0.375, 0.25);
    let row = |b: &Body| {
        let l = lines(&a, b);
        assert_eq!(l.len(), 1, "{l:?}");
        l[0].strip_prefix("slot 0.3750 x 1.5000 > ").unwrap_or_else(|| panic!("{l:?}")).to_owned()
    };
    assert_eq!(row(&slot(2.0, 2.0, 1.375, 0.375, 0.25)), "slot 0.3750 x 1.7500: reshaped");
    assert_eq!(row(&slot(1.875, 2.0, 1.375, 0.375, 0.25)), "slot 0.3750 x 1.7500: reshaped");
    assert_eq!(row(&slot(2.0, 2.0, 1.375, 0.375, 0.35)), "slot 0.3750 x 1.7500: reshaped, deeper 0.1000");
    assert_eq!(row(&slot(2.0, 2.0, 1.125, 0.375, 0.35)), "slot 0.3750 x 1.5000: out -0.1000");
    assert_eq!(row(&slot(2.0625, 2.0312, 1.125, 0.375, 0.35)), "slot 0.3750 x 1.5000: moved 0.0625 0.0312 0.0000, deeper 0.1000");
    assert_eq!(row(&slot(2.0, 2.0312, 1.375, 0.375, 0.25)), "slot 0.3750 x 1.7500: moved 0.0000 0.0312 0.0000, sides");
    assert_eq!(row(&slot(2.0, 2.0, 1.125, 0.375, 2.0)), "slot 0.3750 x 1.5000: through(true)");
    assert_eq!(row(&slot(1.9375, 2.0, 1.25, 0.5, 0.25)), "slot 0.5000 x 1.7500: reshaped");
    let pocket = |x: f64, w: f64, l: f64, deep: f64, r: f64| {
        let corners: Vec<[f64; 3]> = [x, x + l].iter().flat_map(|x| [1.0, 1.0 + w].map(|y| [x * IN, y * IN, 0.95 * IN])).collect();
        with_cuts(&[
            cut_box([l * IN, w * IN, 3.0 * IN], [x * IN, IN, (1.0 - deep) * IN]),
            ("solid.fillet", json!({"edges": corners, "radius": r * IN})),
        ])
    };
    let a = pocket(2.0, 1.0, 1.5, 0.25, 0.125);
    let row = |b: &Body| lines(&a, b);
    assert_eq!(row(&pocket(2.0, 1.0, 1.75, 0.35, 0.125)), ["pocket 1.0000 x 1.5000 > pocket 1.0000 x 1.7500: reshaped, deeper 0.1000"]);
    assert_eq!(
        row(&pocket(2.1, 1.0, 1.5, 0.35, 0.125)),
        ["pocket 1.0000 x 1.5000 > pocket 1.0000 x 1.5000: moved 0.1000 0.0000 0.0000, deeper 0.1000"]
    );
    let l = row(&pocket(2.0, 1.0, 1.75, 0.35, 0.25));
    assert!(matches!(l.as_slice(), [l] if l.ends_with("reshaped, deeper 0.1000, shape")), "{l:?}");
    let l = row(&pocket(2.1, 1.0, 1.5, 0.25, 0.25));
    assert!(matches!(l.as_slice(), [l] if l.ends_with("moved 0.1000 0.0000 0.0000, shape")), "{l:?}");
}

/// Sixteen holes of one size, all moved alike in a block that stayed: that is what is told, also
/// for a few, and not that the block moved round them.
#[test]
fn a_whole_pattern_that_moved_is_told_hole_by_hole() {
    for count in [4_usize, 8, 16, 60] {
        let part = |by: [f64; 2]| {
            let mut steps = vec![boxed(12.0 * IN, 8.0 * IN, IN)];
            steps.extend((0..count).map(|i| hole((1.0 + (i % 10) as f64 + by[0]) * IN, (1.0 + (i / 10) as f64 + by[1]) * IN, 0.1875 * IN)));
            made(&steps)
        };
        let l = lines(&part([0.0; 2]), &part([0.0625, 0.0312]));
        assert_eq!(l.len(), count, "{l:?}");
        assert!(l.iter().all(|l| l.ends_with("moved 0.0625 0.0312 0.0000")), "{l:?}");
    }
}

/// Plates of holes and slots, each changed in ways picked at random: a row says every change of its
/// feature and no other, either way round.
#[test]
fn whatever_changes_on_a_feature_is_said_and_nothing_else() {
    let mut seed = 20_261_226_u64;
    let mut roll = move |n: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % n
    };
    // Where, how wide, how deep (2 is all the way), and how long a slot's middle line is.
    type Cut = [f64; 5];
    let plate = |cuts: &[Cut]| {
        let steps: Vec<_> = cuts
            .iter()
            .flat_map(|[x, y, d, deep, run]| if *run > 0.0 { milled(*x, *y, *run, *d, *deep) } else { vec![drilled(*x, *y, *d, *deep)] })
            .collect();
        with_cuts(&steps)
    };
    let check = |list: &[Change], old: &[Cut], new: &[Cut]| {
        let changed = old.iter().zip(new).filter(|(a, b)| a != b).count();
        assert_eq!(list.len(), changed, "{old:?} {new:?} {:#?}", list.iter().map(line).collect::<Vec<_>>());
        for (a, b) in old.iter().zip(new).filter(|(a, b)| a != b) {
            let middle = |c: &Cut| (c[0] + 0.5 * c[4], c[1]);
            let near = |c: &&Change| {
                let at = c.old.as_ref().unwrap().at;
                let (x, y) = middle(a);
                (at.x / IN - x).abs() < 0.5 * (a[2] + a[4]) + 0.01 && (at.y / IN - y).abs() < 0.4
            };
            let rows: Vec<&Change> = list.iter().filter(near).collect();
            assert_eq!(rows.len(), 1, "{a:?} {b:?} {list:#?}");
            let c = rows[0];
            let is = |x: f64, y: f64| (x - y).abs() < 1e-6;
            let (mut moved, mut size, mut deeper, mut through) = ([0.0; 2], None, 0.0, None);
            let mut sides = false;
            match c.what {
                What::Moved(v) => moved = [v.x / IN, v.y / IN],
                What::Resized(p, q) => size = Some((p / IN, q / IN)),
                What::Offset { out, .. } => deeper = -out / IN,
                What::Through(t) => through = Some(t),
                What::Reshaped => sides = true,
                w => panic!("{w:?} for {a:?} {b:?}"),
            }
            for also in &c.also {
                match also {
                    Also::Size(p, q) => size = Some((p / IN, q / IN)),
                    Also::Depth(Some(d)) => deeper = d / IN,
                    Also::Through(t) => through = Some(*t),
                    Also::Sides => sides = true,
                    also => panic!("{also:?} for {a:?} {b:?}"),
                }
            }
            let slot = a[4] > 0.0;
            // Both ends of a slot elsewhere: it moved.
            let went = [(b[0] - 0.5 * b[2]) - (a[0] - 0.5 * a[2]), (b[0] + b[4] + 0.5 * b[2]) - (a[0] + a[4] + 0.5 * a[2])];
            let x = match went {
                [l, h] if slot && (is(l, 0.0) || is(h, 0.0)) => 0.0,
                [l, h] if slot => 0.5 * (l + h),
                _ => b[0] - a[0],
            };
            assert!(is(moved[0], x) && is(moved[1], b[1] - a[1]), "{a:?} {b:?} {c:?}");
            assert_eq!(sides, slot && (!is(a[2], b[2]) || !is(a[4], b[4])), "{a:?} {b:?} {c:?}");
            let grew = !slot && a[2] != b[2];
            assert!(size.is_some() == grew && size.is_none_or(|(p, q)| is(p, a[2]) && is(q, b[2])), "{a:?} {b:?} {c:?}");
            let open = [a[3] > 1.0, b[3] > 1.0];
            assert_eq!(through, (open[0] != open[1]).then_some(open[1]), "{a:?} {b:?} {c:?}");
            assert!(is(deeper, if open[0] || open[1] { 0.0 } else { b[3] - a[3] }), "{a:?} {b:?} {c:?}");
        }
    };
    for _ in 0..10 {
        let old: Vec<Cut> = (0..8_u32)
            .map(|i| {
                let (x, y) = (0.5 + 1.3 * f64::from(i % 4), 1.0 + 1.5 * f64::from(i / 4));
                let deep = [0.25, 0.5, 2.0][roll(3) as usize];
                [x, y, 0.25 + 0.0625 * roll(3) as f64, deep, if roll(2) == 0 { 0.0 } else { 0.5 }]
            })
            .collect();
        let new: Vec<Cut> = old
            .iter()
            .map(|c| {
                let mut c = *c;
                c[0] += [0.0, 0.0625, -0.002][roll(3) as usize];
                c[1] += [0.0, 0.0312][roll(2) as usize];
                c[2] += [0.0, 0.03, 0.003][roll(3) as usize];
                c[3] = [c[3], c[3], 0.35, 2.0][roll(4) as usize];
                c[4] += if c[4] > 0.0 { [0.0, 0.25][roll(2) as usize] } else { 0.0 };
                c
            })
            .collect();
        let (a, b) = (plate(&old), plate(&new));
        check(&told(&a, &b), &old, &new);
        check(&told(&b, &a), &new, &old);
    }
}

/// A keyway or a flat in a bore, changed alone or with the bore, is told; one that only went
/// along with its bore is not told as another shape.
#[test]
fn a_keyway_or_a_flat_that_changed_is_told() {
    // The bore's place and size, the keyway's width, its depth past the bore, and whether it is on
    // the side.
    let keyed = |x: f64, d: f64, wide: f64, deep: f64, side: bool| {
        let (r, half) = (0.5 * d, 0.5 * wide);
        let (size, corner) = if side { ([r + deep, wide], [x, 2.0 - half]) } else { ([wide, r + deep], [x - half, 2.0]) };
        with_cuts(&[drilled(x, 2.0, d, 2.0), cut_box([size[0] * IN, size[1] * IN, 3.0 * IN], [corner[0] * IN, corner[1] * IN, -IN])])
    };
    let a = keyed(2.0, 1.0, 0.25, 0.1, false);
    let row = |b: &Body| {
        let l = lines(&a, b);
        assert!(l.len() == 1 && l[0].starts_with("hole 1.0000 > hole 1.0"), "{l:?}");
        l[0].clone()
    };
    for (said, b) in [
        ("reshaped", keyed(2.0, 1.0, 0.25, 0.15, false)),
        ("reshaped", keyed(2.0, 1.0, 0.3125, 0.1, false)),
        ("reshaped", keyed(2.0, 1.0, 0.25, 0.1, true)),
        ("1.0000 to 1.0050, shape", keyed(2.0, 1.005, 0.25, 0.15, false)),
        ("moved 0.0500 0.0000 0.0000, shape", keyed(2.05, 1.0, 0.3125, 0.1, false)),
        ("moved 0.0500 0.0000 0.0000, shape", keyed(2.05, 1.0, 0.25, 0.1, true)),
    ] {
        let l = row(&b);
        assert!(l.ends_with(&format!(": {said}")), "{said}: {l}");
    }
    let l = row(&keyed(2.05, 1.0, 0.25, 0.1, false));
    assert!(l.ends_with("moved 0.0500 0.0000 0.0000"), "{l}");
    // A bore with a flat, as for a D shaft.
    let flat = |x: f64, d: f64, off: f64| {
        let mut steps = vec![boxed(3.0 * IN, 3.0 * IN, IN), hole(2.7 * IN, 2.5 * IN, 0.1 * IN), drilled(x, 1.5, d, 2.0)];
        steps.push(("solid.box", json!({"length": d * IN, "width": 0.5 * IN, "height": IN, "corner": [(x - 0.5 * d) * IN, (1.5 + off) * IN, 0.0], "operation": "join", "targets": ["Part"]})));
        made(&steps)
    };
    let a = flat(1.5, 1.0, 0.4);
    let row = |b: &Body| lines(&a, b);
    assert_eq!(row(&flat(1.5, 1.0, 0.35)), ["hole 1.0000 > hole 1.0000: reshaped"]);
    assert_eq!(row(&flat(1.55, 1.0, 0.35)), ["hole 1.0000 > hole 1.0000: moved 0.0500 0.0000 0.0000, shape"]);
    let l = row(&flat(1.55, 1.0, 0.4));
    assert!(matches!(l.as_slice(), [l] if l.ends_with("moved 0.0500 0.0000 0.0000")), "{l:?}");
}

/// A plate turned end for end that keeps its outside is lined up by its holes; the same block with
/// quite other holes is told by them.
#[test]
fn a_block_that_holds_its_outside_two_ways_is_lined_up_by_what_is_in_it() {
    let block = |holes: &[[f64; 2]], half: bool| {
        let mut steps = vec![boxed(6.0 * IN, 4.0 * IN, IN)];
        steps.extend(holes.iter().map(|[x, y]| hole(x * IN, y * IN, 0.1875 * IN)));
        if half {
            steps.push(moved([0.0, 0.0, 1.0], 180.0, [6.0 * IN, 4.0 * IN, 0.0]));
        }
        made(&steps)
    };
    let six = [[1.0, 1.0], [2.2, 0.8], [3.7, 1.1], [1.4, 2.6], [2.9, 3.2], [5.1, 2.9]];
    let mut other = six;
    other[3][0] += 0.0625;
    let l = lines(&block(&six, false), &block(&other, true));
    assert!(matches!(l.as_slice(), [l] if l.contains("moved -0.0625 0.0000 0.0000")), "{l:?}");
    let others = [[0.6, 3.4], [4.6, 0.5], [5.4, 1.6], [4.3, 2.2]];
    let l = lines(&block(&six, false), &block(&others, false));
    // One of a size may stand for another.
    let count = |s: &str| l.iter().filter(|l| l.contains(s)).count();
    assert_eq!((count("gone") + count("moved"), count("new") + count("moved")), (6, 4), "{l:?}");
}

/// A through hole is as deep as the part is thick: a thinner plate is not told on each hole.
#[test]
fn a_moved_hole_in_a_thinner_plate_is_only_moved() {
    let plate = |thick: f64, x: f64| made(&[boxed(150.0, 100.0, thick), hole(x, 30.0, 5.0), hole(120.0, 80.0, 4.0), hole(20.0, 70.0, 3.0)]);
    let l = lines(&plate(20.0, 50.0), &plate(18.73, 52.54));
    assert_eq!(l, ["flat > flat: out -0.0500", "hole 0.3937 > hole 0.3937: moved 0.1000 0.0000 0.0000"]);
}

/// A keyway that stops partway down its bore: its end is told, whatever else changed; and a keyed
/// bore made through goes through.
#[test]
fn a_keyway_that_stops_partway_is_told() {
    // The bore's place, size and depth, and how far down the keyway goes.
    let keyed = |x: f64, d: f64, deep: f64, key: f64| {
        with_cuts(&[drilled(x, 2.0, d, deep), cut_box([0.25 * IN, 0.6 * IN, 3.0 * IN], [(x - 0.125) * IN, 2.0 * IN, (1.0 - key) * IN])])
    };
    let a = keyed(2.0, 1.0, 2.0, 0.5);
    for (said, b) in [
        ("out -0.1000", keyed(2.0, 1.0, 2.0, 0.6)),
        ("moved 0.0500 0.0000 0.0000, deeper 0.1000", keyed(2.05, 1.0, 2.0, 0.6)),
        ("1.0000 to 1.0050, deeper 0.1000", keyed(2.0, 1.005, 2.0, 0.6)),
        ("moved 0.0500 0.0000 0.0000", keyed(2.05, 1.0, 2.0, 0.5)),
    ] {
        let l = lines(&a, &b);
        assert!(matches!(l.as_slice(), [l] if l.ends_with(&format!(": {said}"))), "{said}: {l:?}");
    }
    let l = lines(&keyed(2.0, 1.0, 0.7, 0.7), &keyed(2.0, 1.0, 2.0, 2.0));
    assert!(matches!(l.as_slice(), [l] if l.contains("through")), "{l:?}");
    let l = lines(&keyed(2.0, 1.0, 0.7, 0.4), &keyed(2.0, 1.0, 0.8, 0.4));
    assert!(matches!(l.as_slice(), [l] if l.contains("0.1000") && !l.contains("depth") && !l.contains("shape")), "{l:?}");
}

/// A blind bore made deeper with its keyway: the keyway's own end is named.
#[test]
fn a_keyway_that_went_deeper_with_its_bore_is_told() {
    let keyed = |deep: f64, key: f64| {
        with_cuts(&[drilled(2.0, 2.0, 1.0, deep), cut_box([0.25 * IN, 0.6 * IN, 3.0 * IN], [1.875 * IN, 2.0 * IN, (1.0 - key) * IN])])
    };
    let l = lines(&keyed(0.7, 0.4), &keyed(0.8, 0.5));
    assert_eq!(l, ["hole 1.0000 > hole 1.0000: out -0.1000, depth"]);
    let l = lines(&keyed(0.7, 0.4), &keyed(0.8, 0.4));
    assert_eq!(l, ["hole 1.0000 > hole 1.0000: out -0.1000"]);
}

/// A boss or a pad that moved has moved, its top with it, also further than it is wide.
#[test]
fn a_boss_or_a_pad_is_told_in_one_row() {
    let on = |more: &[(&'static str, Value)]| {
        let mut steps = vec![boxed(6.0 * IN, 4.0 * IN, IN), hole(5.5 * IN, 3.5 * IN, 0.1 * IN)];
        steps.extend(more.iter().cloned());
        made(&steps)
    };
    let boss = |x: f64| on(&[round(0.25 * IN, 1.5 * IN, [x * IN, 2.0 * IN, 0.0], "join")]);
    let block = |x: f64, y: f64, l: f64, high: f64| {
        (
            "solid.box",
            json!({"length": l * IN, "width": 0.5 * IN, "height": (1.0 + high) * IN, "corner": [x * IN, y * IN, 0.0], "operation": "join", "targets": ["Part"]}),
        )
    };
    let one = |a: &Body, b: &Body, said: &str| {
        let l = lines(a, b);
        assert!(matches!(l.as_slice(), [l] if l == said), "{said}: {l:?}");
    };
    one(&boss(2.0), &boss(3.0), "boss 0.5000 > boss 0.5000: moved 1.0000 0.0000 0.0000");
    one(&boss(2.0), &boss(2.05), "boss 0.5000 > boss 0.5000: moved 0.0500 0.0000 0.0000");
    let pad = |x: f64, l: f64, high: f64| on(&[block(x, 1.0, l, high), block(1.0, 2.5, 1.0, 0.5)]);
    let a = pad(1.0, 0.75, 0.5);
    one(&a, &pad(2.5, 0.75, 0.5), "pad 0.5000 x 0.7500 > pad 0.5000 x 0.7500: moved 1.5000 0.0000 0.0000");
    one(&a, &pad(1.05, 0.75, 0.5), "pad 0.5000 x 0.7500 > pad 0.5000 x 0.7500: moved 0.0500 0.0000 0.0000");
    one(&a, &pad(1.0, 0.75, 0.55), "flat > flat: out 0.0500");
    let l = lines(&a, &pad(2.0, 0.75, 0.5005));
    assert_eq!(l, ["flat > flat: moved 1.0000 0.0000 0.0005", "pad 0.5000 x 0.7500 > pad 0.5000 x 0.7500: moved 1.0000 0.0000 0.0000"]);
    one(&a, &pad(1.0, 0.8, 0.5), "pad 0.5000 x 0.7500 > pad 0.5000 x 0.8000: reshaped");
    let l = lines(&a, &pad(1.05, 0.8, 0.55));
    assert_eq!(l, ["flat > flat: out 0.0500", "pad 0.5000 x 0.7500 > pad 0.5000 x 0.8000: moved 0.0750 0.0000 0.0000, sides"]);
    // The face it stands on lower as well.
    let l = lines(
        &a,
        &made(&[boxed(6.0 * IN, 4.0 * IN, 0.95 * IN), hole(5.5 * IN, 3.5 * IN, 0.1 * IN), block(1.05, 1.0, 0.75, 0.5), block(1.0, 2.5, 1.0, 0.5)]),
    );
    assert_eq!(l, ["flat > flat: out -0.0500", "pad 0.5000 x 0.7500 > pad 0.5000 x 0.7500: moved 0.0500 0.0000 0.0000"]);
    let both = on(&[block(1.05, 1.0, 0.75, 0.5), block(1.1, 2.5, 1.0, 0.5)]);
    assert_eq!(
        lines(&a, &both),
        [
            "pad 0.5000 x 0.7500 > pad 0.5000 x 0.7500: moved 0.0500 0.0000 0.0000",
            "pad 0.5000 x 1.0000 > pad 0.5000 x 1.0000: moved 0.1000 0.0000 0.0000"
        ]
    );
    // With a round at its foot.
    let foot = |x: f64, r: f64| {
        let mut steps = vec![boxed(6.0 * IN, 4.0 * IN, IN), hole(5.5 * IN, 3.5 * IN, 0.1 * IN), block(x, 1.0, 0.75, 0.5)];
        steps.push(("solid.fillet", json!({"edges": [[(x + 0.375) * IN, IN, IN], [(x + 0.375) * IN, 1.5 * IN, IN], [x * IN, 1.25 * IN, IN], [(x + 0.75) * IN, 1.25 * IN, IN]], "radius": r * IN})));
        made(&steps)
    };
    let f = foot(1.0, 0.0625);
    one(&f, &foot(1.5, 0.0625), "pad 0.5000 x 0.7500 > pad 0.5000 x 0.7500: moved 0.5000 0.0000 0.0000");
    one(&f, &foot(1.0, 0.09375), "pad 0.5000 x 0.7500 > pad 0.5000 x 0.7500: reshaped");
    one(&f, &foot(1.05, 0.09375), "pad 0.5000 x 0.7500 > pad 0.5000 x 0.7500: moved 0.0500 0.0000 0.0000, shape");
}

/// A hollow that got longer keeps its word on both sides.
#[test]
fn a_hollow_that_grew_keeps_its_word() {
    let cut = |l: f64, deep: f64| with_cuts(&[cut_box([l * IN, 0.5 * IN, 3.0 * IN], [IN, IN, (1.0 - deep) * IN])]);
    let l = lines(&cut(1.0, 0.25), &cut(1.25, 0.375));
    assert_eq!(l, ["slot 0.5000 x 1.0000 > slot 0.5000 x 1.2500: reshaped, deeper 0.1250"]);
    let l = lines(&cut(0.75, 0.25), &cut(1.25, 0.25));
    assert_eq!(l, ["pocket 0.5000 x 0.7500 > pocket 0.5000 x 1.2500: reshaped"]);
}

/// A bore with a keyway partway down it that goes on, stops elsewhere, moves or grows with it: one
/// row for the bore, by how much where one amount says it.
#[test]
fn a_keyway_that_got_longer_is_told_by_how_much() {
    let bored = |x: f64, wide: f64, deep: f64, key: f64| {
        with_cuts(&[drilled(x, 2.0, wide, deep), cut_box([0.25 * IN, 0.6 * IN, 3.0 * IN], [(x - 0.125) * IN, 2.0 * IN, (1.0 - key) * IN])])
    };
    let keyed = |x: f64, key: f64| bored(x, 1.0, 2.0, key);
    let hole = "hole 1.0000 > hole 1.0000:";
    for (a, b, said) in [
        (keyed(2.0, 0.5), keyed(2.0, 2.0), format!("{hole} reshaped")),
        (keyed(2.0, 2.0), keyed(2.0, 0.5), format!("{hole} reshaped")),
        (keyed(2.0, 0.5), keyed(2.05, 2.0), format!("{hole} moved 0.0500 0.0000 0.0000, shape")),
        (keyed(2.0, 0.5), keyed(2.05, 0.6), format!("{hole} moved 0.0500 0.0000 0.0000, deeper 0.1000")),
        (keyed(2.0, 0.5), keyed(2.05, 0.4), format!("{hole} moved 0.0500 0.0000 0.0000, deeper -0.1000")),
        (keyed(2.0, 0.5), bored(2.0, 1.005, 2.0, 0.6), "hole 1.0000 > hole 1.0050: 1.0000 to 1.0050, deeper 0.1000".into()),
        // The bore has a depth of its own there, and it is not that which changed.
        (bored(2.0, 1.0, 0.7, 0.5), bored(2.05, 1.0, 0.7, 0.6), format!("{hole} moved 0.0500 0.0000 0.0000, depth")),
    ] {
        assert_eq!(lines(&a, &b), [said]);
    }
}

/// A plate a little thinner with its bore moved and little else to go by, wherever the new one lies.
#[test]
fn a_thinner_plate_with_few_holes_is_lined_up() {
    let part = |h: f64, x: f64, small: &[[f64; 2]], away: bool| {
        let mut all = vec![boxed(6.0 * IN, 4.0 * IN, h * IN), hole(x * IN, 2.0 * IN, 0.5 * IN)];
        all.extend(small.iter().map(|[x, y]| hole(x * IN, y * IN, 0.125 * IN)));
        if away {
            all.push(moved([0.0, 0.0, 1.0], 40.0, [200.0, 0.0, 3.0]));
        }
        made(&all)
    };
    for small in [&[[5.0, 1.0], [5.0, 3.0]][..], &[[1.0, 1.0], [5.0, 3.0]], &[[1.0, 2.0], [5.0, 2.0]], &[[0.5, 0.5], [5.5, 0.5]], &[]] {
        for away in [false, true] {
            let l = lines(&part(1.0, 2.5, small, false), &part(0.95, 2.55, small, away));
            // As the new one lies: of two ways round that fit alike, the less turned.
            let way = if away { "0.0383 0.0321 0.0000" } else { "0.0500 0.0000 0.0000" };
            let said = ["flat > flat: out -0.0500".to_owned(), format!("hole 1.0000 > hole 1.0000: moved {way}")];
            assert_eq!(l, said, "{small:?} {away}");
        }
    }
}

/// Two small holes, a bore that moved and one size of the block
/// changed: hardly a face is the same, but the block is, wherever the new one was drawn. A block
/// with two sizes changed that shares a corner is another part.
#[test]
fn a_block_with_one_size_changed_is_the_same_block() {
    let part = |[l, w, h]: [f64; 3], more: f64, away: f64| {
        let mut all = vec![boxed(l * IN, w * IN, h * IN), hole((2.3 + more) * IN, 1.7 * IN, 0.6 * IN), hole(0.6 * IN, 0.6 * IN, 0.125 * IN)];
        all.push(hole(5.1 * IN, 3.2 * IN, 0.1875 * IN));
        if away != 0.0 {
            all.push(moved([0.0, 0.0, 1.0], 0.0, [away, 0.0, 0.0]));
        }
        made(&all)
    };
    let old = part([6.0, 4.0, 0.75], 0.0, 0.0);
    for away in [0.0, 8.0 * IN] {
        for (size, by) in [([6.0, 4.0, 0.7], "-0.0500"), ([6.1, 4.0, 0.75], "0.1000")] {
            let said = [format!("flat > flat: out {by}"), "hole 1.2000 > hole 1.2000: moved 0.0600 0.0000 0.0000".to_owned()];
            assert_eq!(lines(&old, &part(size, 0.06, away)), said, "{size:?} {away}");
        }
    }
    // Drawn standing on its side, or a quarter turn round: the side that changed faces another way.
    let laid = |[l, w, h]: [f64; 3], more: f64, turn: Option<[f64; 3]>| {
        let mut all = vec![boxed(l * IN, w * IN, h * IN), hole((2.3 + more) * IN, 1.7 * IN, 0.6 * IN), hole(0.6 * IN, 0.6 * IN, 0.125 * IN)];
        all.push(hole(5.1 * IN, 3.2 * IN, 0.1875 * IN));
        all.extend(turn.map(|axis| moved(axis, 90.0, [IN, 0.0, 0.0])));
        made(&all)
    };
    for size in [[6.0, 4.0, 0.7], [6.1, 4.0, 0.75]] {
        for axis in [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            let new = laid(size, 0.06, Some(axis));
            for (a, b) in [(&old, &new), (&new, &old)] {
                let l = lines(a, b);
                assert!(l.len() == 2 && l[0].starts_with("flat > flat: out") && l[1].starts_with("hole 1.2000 > hole 1.2000: moved"), "{size:?} {axis:?}: {l:?}");
            }
        }
    }
    // A pocket in its top tells which face stayed: the pocket is as it was, whichever is the old one.
    let deep = |h: f64, more: f64, z: f64| {
        made(&[
            boxed(6.0 * IN, 4.0 * IN, h * IN),
            hole((2.3 + more) * IN, 1.7 * IN, 0.6 * IN),
            hole(0.6 * IN, 0.6 * IN, 0.125 * IN),
            cut_box([IN, 1.5 * IN, IN], [4.2 * IN, IN, (h - 0.25) * IN]),
            moved([0.0, 0.0, 1.0], 0.0, [0.0, 0.0, z * IN]),
        ])
    };
    for z in [0.0, -0.05, 1.0] {
        let (a, b) = (deep(0.75, 0.0, 0.0), deep(0.8, 0.06, z));
        for (a, b, by) in [(&a, &b, "0.0600"), (&b, &a, "-0.0600")] {
            let l = lines(a, b);
            assert!(l.len() == 2 && l.iter().all(|l| !l.contains("pocket")) && l[1].ends_with(&format!("moved {by} 0.0000 0.0000")), "{z}: {l:?}");
        }
    }
    // The other way round, and another part of the same outline, are not it.
    let other = |h: f64, at: &[[f64; 3]]| {
        let mut all = vec![boxed(6.0 * IN, 4.0 * IN, h * IN)];
        all.extend(at.iter().map(|[x, y, r]| hole(x * IN, y * IN, r * IN)));
        made(&all)
    };
    let ours = [[2.3, 1.7, 0.6], [0.6, 0.6, 0.125], [5.1, 3.2, 0.1875]];
    let turned = ours.map(|[x, y, r]| [6.0 - x + if r == 0.6 { 0.06 } else { 0.0 }, 4.0 - y, r]);
    let theirs = [[3.4, 2.1, 0.5], [1.1, 3.3, 0.2], [4.6, 0.9, 0.16]];
    let a = other(0.75, &ours);
    for (b, same) in [(other(0.7, &turned), true), (other(0.7, &theirs), false)] {
        for (a, b) in [(&a, &b), (&b, &a)] {
            let all = placings(&solid(a).unwrap(), &solid(b).unwrap(), LIMITS, 0.05, &|| false).unwrap();
            assert_eq!(all[0].lined_up(), same, "{:.3} {:.3}", all[0].share, all[0].in_place);
            assert!(!same || (all[0].motion.x.x + 1.0).abs() < 1e-6 && all.iter().skip(1).all(|p| p.motion.x.x < -0.5 || !p.lined_up()), "{:?}", all[0].motion);
        }
    }
    let block = |l: f64, w: f64| made(&[boxed(l * IN, w * IN, 0.75 * IN), hole(IN, IN, 0.3 * IN)]);
    let (a, b) = (block(6.0, 4.0), block(4.5, 3.0));
    let all = placings(&solid(&a).unwrap(), &solid(&b).unwrap(), LIMITS, 0.05, &|| false).unwrap();
    assert!(!all[0].one_size, "{:?}", all[0].motion);
}
