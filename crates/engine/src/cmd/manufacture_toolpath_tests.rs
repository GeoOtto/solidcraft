//! Toolpath commands: geometry read from the design's exact faces, the session's toolpaths kept
//! until what they depend on changes, figures worked out by hand.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{Coolant, Finding, FindingKind, Move, MoveKind, Toolpath};
use solidcraft_kernel::FaceSurface;

use super::*;
use crate::Session;

/// What `strategy` cuts on the setup's own part.
fn geometry(
    st: &ModelState,
    setup: &Setup,
    frame: &Frame,
    strategy: &Strategy,
    tool: &Tool,
) -> std::result::Result<(Geometry, Vec<String>, Vec<Finding>), String> {
    super::geometry_of(st, setup, &setup.part_bodies, frame, strategy, tool, Stop::NEVER)
}

/// A toolpath's stats without the time it took to generate, which differs on every run.
fn stats(v: &Value) -> Value {
    let mut s = v["stats"].clone();
    if let Some(o) = s.as_object_mut() {
        o.remove("generate_time_s");
    }
    s
}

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

/// The kinds of the findings of the first toolpath `generated`.
fn kinds_said(generated: &Value) -> Vec<&str> {
    generated["generated"][0]["findings"].as_array().unwrap().iter().map(|f| f["kind"].as_str().unwrap()).collect()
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

pub(crate) fn hole_face(s: &Session) -> String {
    face_named(s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 3.0).abs() < 1e-9))
}

/// The edge along the plate's front bottom (y = 0, z = 0).
pub(crate) fn front_bottom_edge(s: &Session) -> String {
    front_edge(s, 0.0)
}

/// The edge along the plate's front at `z`.
pub(crate) fn front_edge(s: &Session, z: f64) -> String {
    edge_along(s, 0.0, z)
}

/// The plate's edge along X at `y` and `z`.
pub(crate) fn edge_along(s: &Session, y: f64, z: f64) -> String {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::edge_names(b);
    let edges = b.body.edge_faces_and_points();
    let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(|p| (p.z - z).abs() < 1e-9 && (p.y - y).abs() < 1e-9)).expect("edge");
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

/// `op`'s findings once generated, as (kind, why): `why` is the finding's `why` words, if any.
fn findings_of(s: &mut Session, op: &str) -> Vec<(String, String)> {
    let g = run(s, "cam.operation.generate", json!({"operation": op}));
    let found = g["generated"][0]["findings"].as_array().cloned().unwrap_or_default();
    found.iter().map(|f| (f["kind"].as_str().unwrap_or("").to_string(), f["why"].as_str().unwrap_or("").to_string())).collect()
}

pub(crate) fn moves_of(s: &mut Session, op: &str) -> Vec<Move> {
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
fn adaptive_from_outside_on_a_floor_closed_in_by_walls_says_it_goes_down_into_it() {
    // Bill's face 31, a counterbore floor: a floor with walls all round it is cut itself, from
    // inside (Iggy 2026-12-16; George's SurfCAM bar, 2026-12-22), and says so; the plate's top
    // (the part's outline) says nothing; without From outside nothing either.
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let top = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 20.0).abs() < 1e-9));
    let notes = |s: &mut Session, face: &str, outside: bool| -> usize {
        let op = add_op(
            s,
            &setup,
            json!({"kind": "three_axis", "strategy": "adaptive2d", "faces": [face], "passes": passes(20.0, 15.0), "optimal_load": 1.0, "from_outside": outside}),
        );
        let st = s.world_state().unwrap();
        let mfg = &s.doc.manufacture;
        let (si, oi) = mfg.find_operation(&op).unwrap();
        let o = &mfg.setups[si].operations[oi];
        let frame = Frame::of_operation(&mfg.setups[si].wcs, o).unwrap();
        let (_, _, left) = geometry(&st, &mfg.setups[si], &frame, strategy_of(o).unwrap(), mfg.tool(&o.tool).unwrap()).unwrap();
        left.iter().filter(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("closed in by the part's walls"))).count()
    };
    assert_eq!(notes(&mut s, &floor, true), 1);
    assert_eq!(notes(&mut s, &top, true), 0);
    assert_eq!(notes(&mut s, &floor, false), 0);
}

#[test]
fn a_picked_floor_open_on_two_sides_is_cut_off_both() {
    // George's SurfCAM bar (2026-12-22): a floor open on two sides, picked for a 2D Adaptive from
    // outside. It cleared round the part and left the floor, said nothing, and the drills after
    // it came down through the stock at rapid. A slot 20 wide, 5 deep, right across the plate:
    // cut off both its ends, up to its walls and no farther.
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 20, "width": 50, "height": 5, "corner": [20, -5, 15], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let up = |z: f64| move |f: &FaceSurface| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - z).abs() < 1e-9);
    let (floor, top) = (face_named(&s, up(15.0)), face_named(&s, up(20.0)));
    let left = |s: &mut Session, strategy: &str, face: &str, bottom: f64, outside: bool| -> Vec<String> {
        let mut kind = json!({"kind": "three_axis", "strategy": strategy, "faces": [face], "passes": passes(20.0, bottom)});
        if strategy == "adaptive2d" {
            kind["optimal_load"] = json!(1.0);
            kind["from_outside"] = json!(outside);
        }
        let op = add_op(s, &setup, kind);
        let g = run(s, "cam.operation.generate", json!({"operation": op}));
        let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        found
            .into_iter()
            .filter(|f| f.kind.holds_post())
            .filter_map(|f| if let FindingKind::PickLeftOut { why, .. } = f.kind { Some(why) } else { None })
            .collect()
    };
    let none = Vec::<String>::new();
    for (strategy, outside) in [("adaptive2d", true), ("adaptive2d", false), ("pocket2d", false)] {
        assert_eq!(left(&mut s, strategy, &floor, 15.0, outside), none, "{strategy} {outside}");
        let op = s.doc.manufacture.setups[0].operations.last().unwrap().id.clone();
        let deep: Vec<Move> = moves_of(&mut s, &op).into_iter().filter(|m| m.to[2] < 19.0).collect();
        // The setup's zero is the stock's corner or the part's: read the slot from the moves' own box.
        let (y0, y1) = deep.iter().fold((f64::MAX, f64::MIN), |(a, b), m| (a.min(m.to[1]), b.max(m.to[1])));
        let (x0, x1) = deep
            .iter()
            .filter(|m| m.to[1] > y0 + 12.0 && m.to[1] < y1 - 12.0)
            .fold((f64::MAX, f64::MIN), |(a, b), m| (a.min(m.to[0]), b.max(m.to[0])));
        assert!(y1 - y0 > 40.0 && x1 - x0 < 20.0, "{strategy} {outside}: {x0} {x1} {y0} {y1}");
    }
    // Nor does a top the stock is cleared round.
    assert_eq!(left(&mut s, "adaptive2d", &top, 2.0, true), Vec::<String>::new());
    // Set .010 in into that floor on purpose, in red: its open ends are still run off.
    let absolute = |z: f64| json!({"from": {"kind": "absolute"}, "offset": z});
    let into = json!({"from": {"kind": "face", "face": floor}, "offset": -0.254});
    let mut p = passes(20.0, 14.746);
    p["height_refs"] = json!({"top": absolute(20.0), "bottom": into, "clearance": absolute(35.0), "retract": absolute(25.0)});
    for kind in [json!({"strategy": "pocket2d"}), json!({"strategy": "adaptive2d", "optimal_load": 1.0, "from_outside": false})] {
        let mut kind = kind;
        (kind["kind"], kind["faces"], kind["passes"]) = (json!("three_axis"), json!([floor]), p.clone());
        let op = add_op(&mut s, &setup, kind);
        let found = findings_of(&mut s, &op);
        assert_eq!(found.iter().filter(|(kind, _)| kind == "part_not_kept").count(), 1, "{found:?}");
        let ys: Vec<f64> = moves_of(&mut s, &op).iter().filter(|m| (m.to[2] - 14.746).abs() < 1e-6).map(|m| m.to[1]).collect();
        let (y0, y1) = ys.iter().fold((f64::MAX, f64::MIN), |(a, b), y| (a.min(*y), b.max(*y)));
        assert!(y1 - y0 > 40.0, "{y0} {y1}");
    }
}

#[test]
fn two_picked_floors_at_two_heights_are_each_cut_to_their_own() {
    // The bottom is one height for every pick: the higher floor was cut out down to it.
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 20, "width": 20, "height": 12, "corner": [35, 10, 8], "operation": "cut", "targets": ["Part"]}));
    let up = |z: f64| move |f: &FaceSurface| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - z).abs() < 1e-9);
    let picks = [face_named(&s, up(15.0)), face_named(&s, up(8.0))];
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": picks, "passes": passes(20.0, 8.0)}));
    let found = findings_of(&mut s, &op);
    assert_eq!(
        found.iter().map(|(kind, _)| kind.as_str()).filter(|k| ["left_uncut", "pick_left_out", "not_made"].contains(k)).count(),
        1,
        "{found:?}"
    );
    let cuts: Vec<Move> = moves_of(&mut s, &op).into_iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).collect();
    let at =
        |z: f64| cuts.iter().filter(|m| (m.to[2] - z).abs() < 1e-9).map(|m| m.to[0]).fold((f64::MAX, f64::MIN), |(a, b), x| (a.min(x), b.max(x)));
    let (low, high) = (at(8.0), at(15.0));
    // The two are 25 apart; the deep one is passed at 15 on no level of its own.
    assert!((low.0 - high.0 - 25.0).abs() < 1e-3 && (low.1 - high.1 - 25.0).abs() < 1e-3, "{low:?} {high:?}");
}

#[test]
fn a_picked_floor_over_the_bottom_is_never_cut_below() {
    // SurfCAM row 215 (2026-12-24): the floor in the middle of the part picked for a 2D Adaptive
    // from outside, the bottom below it. That cleared the middle opening to the bottom, .75 in
    // under the finished floor, and left the outside. Such a floor is the part that stays: the
    // same cut as with the part's top picked. Cleared from inside, it stops at the floor, in red.
    let closed = plate();
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 20, "width": 50, "height": 5, "corner": [20, -5, 15], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let around = json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}});
    let setup = run(&mut s, "cam.setup.create", around)["setup"].as_str().unwrap().to_string();
    for (mut s, setup) in [closed, (s, setup)] {
        let up = |z: f64| move |f: &FaceSurface| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - z).abs() < 1e-9);
        let (floor, top) = (face_named(&s, up(15.0)), face_named(&s, up(20.0)));
        let mut cut = |strategy: &str, face: &str, bottom: f64, outside: bool| -> (Vec<Finding>, Vec<Move>) {
            let mut kind = json!({"kind": "three_axis", "strategy": strategy, "faces": [face], "passes": passes(20.0, bottom)});
            if strategy == "adaptive2d" {
                kind["optimal_load"] = json!(1.0);
                kind["from_outside"] = json!(outside);
            }
            let op = add_op(&mut s, &setup, kind);
            let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
            let found = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
            (found, moves_of(&mut s, &op).into_iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).collect())
        };
        let low = |cuts: &[Move]| cuts.iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
        let (found, round_floor) = cut("adaptive2d", &floor, 5.0, true);
        let (_, round_top) = cut("adaptive2d", &top, 5.0, true);
        assert!(!round_floor.is_empty() && low(&round_floor) == 5.0, "the outside is cut to the bottom");
        // Nowhere over the part, but for what the top picked cuts as well.
        let spread = |cuts: &[Move], axis: usize| cuts.iter().map(|m| m.to[axis]).fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
        let inner: Vec<_> = (0..2).map(|a| spread(&round_top, a)).map(|(a, b)| (a + 14.0, b - 14.0)).collect();
        let over = |cuts: &[Move]| cuts.iter().filter(|m| m.to[2] < 20.0 && (0..2).all(|a| m.to[a] > inner[a].0 && m.to[a] < inner[a].1)).count();
        assert_eq!((over(&round_top), over(&round_floor)), (0, 0));
        let red: Vec<_> = found.iter().filter(|f| matches!(f.kind, FindingKind::PickLeftOut { .. } | FindingKind::LeftUncut { .. })).collect();
        assert!(red.is_empty(), "{red:?}");
        let said = |f: &Finding| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("leaves that floor"));
        assert_eq!(found.iter().filter(|f| said(f)).count(), 1, "{found:?}");
        // From inside: to the floor and no deeper, however deep the bottom.
        for strategy in ["adaptive2d", "pocket2d"] {
            let (at_floor, on) = cut(strategy, &floor, 15.0, false);
            let (below, deep) = cut(strategy, &floor, 5.0, false);
            assert_eq!((low(&on), low(&deep)), (15.0, 15.0), "{strategy}");
            assert_eq!(on.len(), deep.len(), "{strategy}: the same cut");
            let held = |found: &[Finding]| {
                found.iter().filter(|f| matches!(&f.kind, FindingKind::LeftUncut { lengths, .. } if *lengths == [5.0, 15.0])).count()
            };
            assert_eq!((held(&at_floor), held(&below)), (0, 1), "{strategy}: {below:?}");
        }
    }
}

#[test]
fn a_corner_radius_to_leave_is_left_where_the_part_is_drawn_sharp_only() {
    // A pocket 50 x 30, 8 deep, drawn sharp at the floor and then with a radius of its own there.
    for drawn in [None, Some(2.0)] {
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 70, "width": 50, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
        run(&mut s, "solid.box", json!({"length": 50, "width": 30, "height": 8, "corner": [10, 10, 12], "operation": "cut", "targets": ["Part"]}));
        if let Some(r) = drawn {
            run(&mut s, "solid.fillet", json!({"edges": [[35, 10, 12], [35, 40, 12], [10, 25, 12], [60, 25, 12]], "radius": r, "body": "Part"}));
        }
        run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
        let around = json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 0.0, "top": 0.0, "bottom": 0.0}});
        let setup = run(&mut s, "cam.setup.create", around)["setup"].as_str().unwrap().to_string();
        let floor =
            face_named(&s, |f: &FaceSurface| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 12.0).abs() < 1e-9));
        let mut cut = |corner: Option<f64>| {
            let mut kind = json!({"kind": "three_axis", "strategy": "adaptive2d", "faces": [floor], "passes": passes(20.0, 12.0), "optimal_load": 1.0, "from_outside": false});
            if let Some(r) = corner {
                kind["corner_to_leave"] = json!(r);
            }
            let op = add_op(&mut s, &setup, kind);
            let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
            let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
            let own = found.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("its own radius")));
            (moves_of(&mut s, &op), own)
        };
        let (plain, _) = cut(None);
        let (left, own) = cut(Some(3.0));
        // How far the tool's middle goes at the floor.
        let out = |m: &[Move]| m.iter().filter(|m| (m.to[2] - 12.0).abs() < 1e-9).map(|m| m.to[0]).fold(f64::MIN, f64::max);
        match drawn {
            None => {
                assert!(!own && (out(&plain) - out(&left) - 3.0).abs() < 1e-3, "{} {}", out(&plain), out(&left));
                assert!(left.iter().any(|m| m.to[2] > 12.01 && m.to[2] < 15.0 && m.to[0] > out(&left) + 1.0), "stepped up to the wall");
            }
            Some(_) => assert!(own && plain == left, "it keeps the radius it is drawn with, and says so: {own} {} {}", plain.len(), left.len()),
        }
    }
}

#[test]
fn a_corner_radius_to_leave_needs_a_floor_for_the_walls_to_meet() {
    // A block standing on a wider base 8 thick: cleared round its top down to the base there is a corner
    // to leave a radius in. Down to 4 over the base, or past the bottom of a plain block, there is none.
    for (base, bottom, corner) in [(true, 8.0, true), (true, 12.0, false), (false, -0.5, false)] {
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "corner": [20, 20, 0], "operation": "new", "body_name": "Part"}));
        if base {
            run(&mut s, "solid.box", json!({"length": 80, "width": 70, "height": 8, "corner": [0, 0, 0], "operation": "join", "targets": ["Part"]}));
        }
        run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
        let around = json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 0.0, "bottom": 1.0}});
        let setup = run(&mut s, "cam.setup.create", around)["setup"].as_str().unwrap().to_string();
        let top =
            face_named(&s, |f: &FaceSurface| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 20.0).abs() < 1e-9));
        let op = add_op(
            &mut s,
            &setup,
            json!({"kind": "three_axis", "strategy": "adaptive2d", "faces": [top], "passes": passes(20.0, bottom), "optimal_load": 1.0, "from_outside": true, "corner_to_leave": 3.0}),
        );
        let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
        let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        let none = found.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("no floor at the bottom")));
        assert_eq!(none, !corner, "{base} {bottom}: {found:?}");
        // How near the block the tool's middle comes at the bottom: its radius, and what the corner takes.
        let off = |v: f64, low: f64, high: f64| (low - v).max(v - high).max(0.0);
        let moves = moves_of(&mut s, &op);
        let low = moves.iter().filter(|m| (m.to[2] - bottom).abs() < 1e-9).map(|m| off(m.to[0], 20.0, 60.0).hypot(off(m.to[1], 20.0, 50.0)));
        let near = low.fold(f64::INFINITY, f64::min);
        let least = end_mill("T1")["diameter"].as_f64().unwrap() / 2.0 + if corner { 3.0 } else { 0.0 };
        assert!((near - least).abs() < 0.05, "{base} {bottom}: {near} off the block, not {least}");
    }
}

#[test]
fn a_picked_floor_is_cleared_straight_across_its_holes_and_round_its_boss() {
    // The 13.75 round SurfCAM part (2026-12-23): a 2D Pocket picked by its floor kept every hole
    // in that floor as a wall, so a post of stock stood over each one, not drilled yet, and
    // nothing said so. A pocket 60 x 40, 5 deep, with a through hole, a hole with a pin of the part
    // standing in it above the floor, a boss, and a hole half in the pocket's wall below the floor.
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 80, "width": 60, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 5, "corner": [10, 10, 15], "operation": "cut", "targets": ["Part"]}));
    let mut round = |x: f64, y: f64, r: f64, base: f64, up: f64, operation: &str| {
        let p =
            json!({"radius": r, "height": up.abs(), "base": [x, y, base], "axis": [0, 0, up.signum()], "operation": operation, "targets": ["Part"]});
        run(&mut s, "solid.cylinder", p);
    };
    round(22.0, 22.0, 6.0, 15.0, -15.0, "cut");
    round(40.0, 40.0, 5.0, 15.0, -6.0, "cut");
    round(40.0, 40.0, 2.0, 9.0, 9.0, "join");
    round(58.0, 28.0, 3.0, 15.0, 4.0, "join");
    // Its middle 1 inside the wall at x 10: a bite out of the floor's outline.
    round(11.0, 38.0, 6.0, 15.0, -8.0, "cut");
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 0.0, "top": 0.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let floor = floor_face(&s);
    for strategy in ["pocket2d", "adaptive2d"] {
        let mut kind = json!({"kind": "three_axis", "strategy": strategy, "faces": [&floor], "passes": passes(20.0, 15.0)});
        if strategy == "adaptive2d" {
            kind["optimal_load"] = json!(1.0);
            kind["from_outside"] = json!(false);
        }
        let op = add_op(&mut s, &setup, kind);
        let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
        let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        let moves = moves_of(&mut s, &op);
        let deep: Vec<[f64; 2]> = moves.iter().filter(|m| m.to[2] < 15.0 + 1e-6).map(|m| [m.to[0], m.to[1]]).collect();
        assert!(!deep.is_empty(), "{strategy}: {found:?}");
        let ends = |x: f64, y: f64| deep.iter().fold(f64::MAX, |d, p| d.min(((p[0] - x).powi(2) + (p[1] - y).powi(2)).sqrt()));
        // Nearer the open hole's middle than the tool's 5 mm radius, and off the pin and the boss
        // by it (their arcs' ends lie on the arcs).
        let across = |x: f64, y: f64, r: f64| {
            deep.windows(2).any(|w| {
                let (ux, uy) = (w[1][0] - w[0][0], w[1][1] - w[0][1]);
                let l = ux * ux + uy * uy;
                let t = if l > 0.0 { (((x - w[0][0]) * ux + (y - w[0][1]) * uy) / l).clamp(0.0, 1.0) } else { 0.0 };
                (w[0][0] + ux * t - x).powi(2) + (w[0][1] + uy * t - y).powi(2) < r * r
            })
        };
        assert!(across(22.0, 22.0, 5.0), "{strategy}: a post stands over the hole");
        // The wall is 5 off the tool's centre at x 15.
        assert!(across(15.0, 38.0, 0.5), "{strategy}: a post stands over the hole in the wall");
        assert!(deep.iter().all(|p| p[0] > 14.99), "{strategy}: into the wall");
        assert!((6.99..8.0).contains(&ends(40.0, 40.0)), "{strategy}: pin {}", ends(40.0, 40.0));
        assert!((7.99..9.0).contains(&ends(58.0, 28.0)), "{strategy}: boss {}", ends(58.0, 28.0));
        assert!(!found.iter().any(|f| matches!(f.kind, FindingKind::PickLeftOut { .. })), "{strategy}: {found:?}");
    }
}

/// Whether a move at z 15 or below passes within `r` of (`x`, `y`).
fn deep_near(moves: &[Move], x: f64, y: f64, r: f64) -> bool {
    let from: Vec<&Move> = moves.iter().filter(|m| !matches!(m.kind, MoveKind::Section { .. })).collect();
    from.windows(2).filter(|w| w.iter().all(|m| m.to[2] < 15.0 + 1e-6)).any(|w| {
        let (a, b) = (w[0].to, w[1].to);
        let near = |p: [f64; 2]| (p[0] - x).powi(2) + (p[1] - y).powi(2) < r * r;
        let at = |t: f64| match w[1].kind {
            MoveKind::Arc { center: c, ccw, .. } => {
                let (start, end) = ((a[1] - c[1]).atan2(a[0] - c[0]), (b[1] - c[1]).atan2(b[0] - c[0]));
                let turn = if ccw { (end - start).rem_euclid(std::f64::consts::TAU) } else { -(start - end).rem_euclid(std::f64::consts::TAU) };
                let (radius, angle) = ((a[0] - c[0]).hypot(a[1] - c[1]), start + turn * t);
                [c[0] + radius * angle.cos(), c[1] + radius * angle.sin()]
            }
            _ => [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t],
        };
        (0..=200).any(|k| near(at(f64::from(k) / 200.0)))
    })
}

#[test]
fn a_curved_slots_floor_is_cut_and_not_the_bore_it_runs_round() {
    // Verify Vera, 2026-12-23: the slot's inner side is an arc round the part's middle, which is
    // the wall and the bore, none of it the floor's.
    let mut s = Session::default();
    let round = |s: &mut Session, r: f64, base: f64, height: f64, operation: &str, name: &str| {
        let targets = if operation == "cut" { json!(["Part"]) } else { json!([]) };
        let p = json!({"radius": r, "height": height, "base": [0, 0, base], "axis": [0, 0, 1], "operation": operation, "body_name": name, "targets": targets});
        run(s, "solid.cylinder", p);
    };
    round(&mut s, 45.0, 0.0, 20.0, "new", "Part");
    run(&mut s, "solid.box", json!({"length": 32, "width": 60, "height": 5, "corner": [0, -30, 15], "operation": "cut", "targets": ["Part"]}));
    round(&mut s, 16.0, 15.0, 5.0, "join", "Post");
    round(&mut s, 10.0, 0.0, 20.0, "cut", "Bore");
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 0.0, "top": 0.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
    let moves = moves_of(&mut s, &op);
    assert!(deep_near(&moves, 24.0, 0.0, 4.0), "{found:?}");
    assert!(!deep_near(&moves, 0.0, 0.0, 15.0), "over the bore");
    assert!(!found.iter().any(|f| matches!(f.kind, FindingKind::PickLeftOut { .. })), "{found:?}");
}

#[test]
fn from_outside_clears_an_inside_corner_radius_of_the_picked_top() {
    // Verify Vera, 2026-12-23: from outside the pick is the part that stays, and its inside corner
    // is an arc no hole is behind.
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 60, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 20, "width": 30, "height": 20, "corner": [40, 30, 0], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "solid.box", json!({"length": 30, "width": 20, "height": 20, "corner": [30, 40, 0], "operation": "cut", "targets": ["Part"]}));
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 10, "height": 20, "base": [40, 40, 0], "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}),
    );
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 0.0, "top": 0.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let top = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 20.0).abs() < 1e-9));
    let kind = json!({"kind": "three_axis", "strategy": "adaptive2d", "faces": [top], "passes": passes(20.0, 15.0), "optimal_load": 1.0, "from_outside": true});
    let op = add_op(&mut s, &setup, kind);
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    // The tool's 5 mm radius in the 10 mm corner: its center runs 5 round (40, 40).
    let at = 40.0 - 5.0 * std::f64::consts::FRAC_1_SQRT_2;
    assert!(deep_near(&moves_of(&mut s, &op), at, at, 0.5), "stock stands in the inside corner: {g}");
}

/// A slot across the part cut .010 in into its floor on purpose: where an open end slopes out below
/// the floor, the part stands past it and the end is cut as a wall, and one line says so with its
/// place. An upright end says nothing.
#[test]
fn an_open_end_that_slopes_out_below_a_floor_cut_into_is_said() {
    for sloped in [false, true] {
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
        if sloped {
            let up = json!({"origin": [0, 0, 20], "normal": [0, 0, 1]});
            run(&mut s, "solid.draft", json!({"faces": [[30, 0, 10]], "angle": "10 deg", "neutral": up}));
        }
        run(&mut s, "solid.box", json!({"length": 20, "width": 70, "height": 5, "corner": [20, -15, 15], "operation": "cut", "targets": ["Part"]}));
        run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
        let around = json!({"side": 2.0, "top": 1.0, "bottom": 0.0});
        let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": around}));
        let setup = setup["setup"].as_str().unwrap().to_string();
        let floor = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 15.0).abs() < 1e-9));
        let absolute = |z: f64| json!({"from": {"kind": "absolute"}, "offset": z});
        let into = json!({"from": {"kind": "face", "face": floor}, "offset": -0.254});
        let mut p = passes(20.0, 14.746);
        p["height_refs"] = json!({"top": absolute(20.0), "bottom": into, "clearance": absolute(35.0), "retract": absolute(25.0)});
        let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": p}));
        let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
        let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        let said = found.iter().filter(|f| format!("{:?}", f.kind).contains("stands out past this open side")).count();
        assert_eq!(said, usize::from(sloped), "{found:?}");
    }
}

#[test]
fn a_contour_inside_a_slot_across_the_part_reads_its_open_ends_and_runs_off_them() {
    // A look-alike of the trial part: a slot 20 wide, 5 deep, right across the plate,
    // contoured inside by its walls' floor edges. The floor's two ends are the part's open edge:
    // the passes run each wall out past the stock (2 round the plate), not round the floor.
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 20, "width": 50, "height": 5, "corner": [20, -5, 15], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let wall = |x: f64| move |p: &Vec3| (p.x - x).abs() < 1e-6 && (p.z - 15.0).abs() < 1e-6;
    let edges = [edge_where(&s, wall(20.0)), edge_where(&s, wall(40.0))];
    let op = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "passes": passes(20.0, 15.0), "side": "inside"}),
    );
    let g = geometry_of(&s, &op).unwrap();
    assert_eq!(g.open_sides.len(), 2, "{:?}", g.open_sides);
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let frame = Frame::of_wcs(&s.doc.manufacture.setups[0].wcs).unwrap();
    // Design y of every cut at the floor.
    let ys: Vec<f64> = moves_of(&mut s, &op)
        .iter()
        .filter(|m| matches!(m.kind, MoveKind::Linear))
        .map(|m| frame.point_out(m.to))
        .filter(|p| (p[2] - 15.0).abs() < 1e-6)
        .map(|p| p[1])
        .collect();
    let (lo, hi) = (ys.iter().copied().fold(f64::INFINITY, f64::min), ys.iter().copied().fold(f64::NEG_INFINITY, f64::max));
    assert!(lo < -2.0 && hi > 42.0, "the floor cuts run y {lo} to {hi}");
}

#[test]
fn adaptive_from_outside_keeps_off_the_part_below_the_picked_top() {
    // A look-alike of the trial part: a slot across the top splits the top face in two;
    // From outside on those two faces cleared the floor under the slot, 0.95 mm into the part,
    // with no warning. The whole part is kept: no cut below the slot floor comes within the
    // tool's radius of the plate's outline.
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 20, "width": 50, "height": 5, "corner": [20, -5, 15], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let tops: Vec<String> = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::face_names(b);
        (0..names.len())
            .filter(|i| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Plane { normal, point }) if normal.z > 0.99 && (point.z - 20.0).abs() < 1e-9))
            .map(|i| format_geometry_ref("Part", &names[i]))
            .collect()
    };
    assert_eq!(tops.len(), 2, "the slot splits the top in two");
    let op = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "adaptive2d", "faces": tops, "passes": passes(20.0, 2.0), "optimal_load": 1.0, "from_outside": true}),
    );
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    // Verify Vera: the true distance to the plate's outline, sampled every 0.5 mm along each cut.
    let r = 5.0 - 1e-3;
    let clear = |x: f64, y: f64| (-x).max(x - 60.0).max(0.0).det_hypot((-y).max(y - 40.0).max(0.0));
    let mut low = 0;
    let mut at = [f64::NAN; 3];
    for m in moves_of(&mut s, &op) {
        let to = m.to;
        if !matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. }) && to[2] < 15.0 - 1e-6 {
            low += 1;
            let mut points = vec![to];
            if at[0].is_finite() {
                match &m.kind {
                    MoveKind::Arc { center, normal, ccw } => {
                        let (a0, a1) = ((at[1] - center[1]).atan2(at[0] - center[0]), (to[1] - center[1]).atan2(to[0] - center[0]));
                        let rho = (at[0] - center[0]).hypot(at[1] - center[1]);
                        let turn = if *ccw == (normal[2] > 0.0) { 1.0 } else { -1.0 };
                        let mut sweep = (turn * (a1 - a0)).rem_euclid(std::f64::consts::TAU);
                        if sweep < 1e-9 {
                            sweep = std::f64::consts::TAU;
                        }
                        let n = ((rho * sweep / 0.5).ceil() as usize).max(1);
                        points.extend((0..n).map(|i| {
                            let a = a0 + turn * sweep * i as f64 / n as f64;
                            [center[0] + rho * a.cos(), center[1] + rho * a.sin(), at[2] + (to[2] - at[2]) * i as f64 / n as f64]
                        }));
                    }
                    _ => {
                        let n = (((to[0] - at[0]).hypot(to[1] - at[1]) / 0.5).ceil() as usize).max(1);
                        points.extend((0..n).map(|i| {
                            let t = i as f64 / n as f64;
                            [at[0] + (to[0] - at[0]) * t, at[1] + (to[1] - at[1]) * t, at[2] + (to[2] - at[2]) * t]
                        }));
                    }
                }
            }
            for p in points.into_iter().filter(|p| p[2] < 15.0 - 1e-6) {
                assert!(clear(p[0], p[1]) >= r, "a cut below the slot floor at {p:?} comes into the part");
            }
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = to;
        }
    }
    assert!(low > 0, "the levels below the slot floor are cut round the part");
}

#[test]
fn adaptive_from_outside_names_a_mesh_part_body_it_cannot_keep_off_in_red() {
    // Verify Vera on #539: a part body whose shape can't be read (a mesh) is named red, holding
    // Post, and the rest is still cut; Simulate does not re-check our own cuts for the part.
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    let dir = std::env::temp_dir().join(format!("solidcraft-outside-mesh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let stl = dir.join("block.stl");
    let mut block = Session::default();
    run(&mut block, "solid.box", json!({"length": 10, "width": 10, "height": 10, "corner": [80, 0, 0], "body_name": "Block"}));
    run(&mut block, "file.export", json!({"path": stl.to_string_lossy()}));
    run(&mut s, "file.insert_mesh", json!({"path": stl.to_string_lossy()}));
    let _ = std::fs::remove_dir_all(&dir);
    let mesh = s.world_state().unwrap().bodies.iter().find(|b| b.body.is_mesh()).map(|b| b.name.clone()).expect("the mesh body");
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let setup = run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 10, "part_bodies": ["Part", mesh.clone()], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let top = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 20.0).abs() < 1e-9));
    let op = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "adaptive2d", "faces": [top], "passes": passes(20.0, 15.0), "optimal_load": 1.0, "from_outside": true}),
    );
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let findings = made["generated"][0]["findings"].as_array().cloned().unwrap_or_default();
    let red: Vec<_> = findings.iter().filter(|f| f["kind"] == "part_not_kept").collect();
    assert_eq!(red.len(), 1, "{made}");
    assert_eq!(red[0]["body"].as_str(), Some(mesh.as_str()), "{made}");
    assert!(made["generated"][0]["stats"]["cutting_length"].as_f64().unwrap_or(0.0) > 0.0, "the rest is cut: {made}");
}

#[test]
fn a_floor_is_cut_into_only_where_the_bottom_is_set_from_it() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let absolute = |z: f64| json!({"from": {"kind": "absolute"}, "offset": z});
    // Each way to say how deep, and how low it cuts, with the red lines it gives.
    let mut cut = |bottom: f64, stock: f64, from: Option<f64>| -> (f64, usize, usize) {
        let mut p = passes(20.0, bottom);
        p["axial_stock_to_leave"] = json!(stock);
        if let Some(offset) = from {
            let bottom = json!({"from": {"kind": "face", "face": floor}, "offset": offset});
            p["height_refs"] = json!({"top": absolute(20.0), "bottom": bottom, "clearance": absolute(35.0), "retract": absolute(25.0)});
        }
        let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": p}));
        let found = findings_of(&mut s, &op);
        let low = moves_of(&mut s, &op).iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
        let count = |k: &str| found.iter().filter(|(kind, _)| kind == k).count();
        assert!(count("pick_left_out") + count("not_made") == 0, "{found:?}");
        (low, count("left_uncut"), count("part_not_kept"))
    };
    assert_eq!(cut(14.75, 0.0, None), (15.0, 1, 0), "typed below it: stops at the floor");
    assert_eq!(cut(14.75, 0.0, Some(-0.25)), (14.75, 0, 1), "set below that very floor: cut, and said");
    // With stock left on the floor, what counts is where the cut ends.
    assert_eq!(cut(15.0, 0.5, None), (15.5, 0, 0));
    assert_eq!(cut(14.5, 0.5, None), (15.0, 0, 0));
    assert_eq!(cut(14.0, 0.5, None), (15.5, 1, 0));

    // On a tilted plane the floor and the bottom are both heights in that plane.
    run(&mut s, "solid.box", json!({"length": 20, "width": 5, "height": 12, "corner": [20, 0, 2], "operation": "cut", "targets": ["Part"]}));
    let side = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.y < -0.99 && (point.y - 5.0).abs() < 1e-9));
    let op = add_op(&mut s, &setup, positional(json!({"strategy": "pocket2d", "faces": [side], "passes": passes(0.0, -8.0)})));
    let found = findings_of(&mut s, &op);
    assert_eq!(found.iter().filter(|(kind, _)| kind == "left_uncut").count(), 1, "{found:?}");
    assert_eq!(moves_of(&mut s, &op).iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min), -5.0);
}

/// From outside in stock left by another setup, or given as a body, clears round the part as in a
/// box, and the picked floor stays: the picks themselves were cleared, down into the part (Fern,
/// 2026-12-24).
#[test]
fn from_outside_carried_or_body_stock_is_cleared_round_the_part_and_the_picked_floor_stays() {
    let (mut s, first) = plate();
    let floor = floor_face(&s);
    run(&mut s, "solid.box", json!({"length": 64, "width": 44, "height": 21, "corner": [-2, -2, 0], "operation": "new", "body_name": "Blank"}));
    for stock in [json!({"kind": "from_setup", "setup": first}), json!({"kind": "body", "body": "Blank"})] {
        let setup =
            run(&mut s, "cam.setup.create", json!({"op_number": 20, "part_bodies": ["Part"], "stock": stock}))["setup"].as_str().unwrap().to_string();
        let kind = json!({"kind": "three_axis", "strategy": "adaptive2d", "faces": [floor], "passes": passes(20.0, 5.0), "optimal_load": 1.0, "from_outside": true});
        let op = add_op(&mut s, &setup, kind);
        findings_of(&mut s, &op);
        let moves = moves_of(&mut s, &op);
        assert_eq!(moves.iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min), 5.0, "{stock}");
        // The 10 mm tool's edge never comes over the 60 x 40 part below its top, between moves too.
        for w in moves.windows(2) {
            let (a, b) = (w[0].to, w[1].to);
            for k in 0..=20 {
                let t = f64::from(k) / 20.0;
                let [mut x, mut y, z] = std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t);
                // On the arc itself, not its chord.
                if let MoveKind::Arc { center: c, ccw, .. } = w[1].kind {
                    let (from, to) = ((a[1] - c[1]).det_atan2(a[0] - c[0]), (b[1] - c[1]).det_atan2(b[0] - c[0]));
                    let turn = if ccw { (to - from).rem_euclid(std::f64::consts::TAU) } else { -(from - to).rem_euclid(std::f64::consts::TAU) };
                    let r = (a[0] - c[0]).det_hypot(a[1] - c[1]);
                    (x, y) = (c[0] + r * (from + t * turn).det_cos(), c[1] + r * (from + t * turn).det_sin());
                }
                let off = (-x).max(x - 60.0).max(0.0).det_hypot((-y).max(y - 40.0).max(0.0));
                assert!(z > 20.0 - 1e-9 || off > 5.0 - 0.02, "{stock}: {:?} to {:?}", w[0], w[1]);
            }
        }
    }
}

#[test]
fn from_outside_each_picked_floor_is_judged_by_its_own_height() {
    // A step on the part's side at the bottom, and the middle pocket's floor over it: the step is
    // cleared with the outside, the middle floor stays.
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 15, "width": 50, "height": 15, "corner": [50, -5, 5], "operation": "cut", "targets": ["Part"]}));
    let step = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 5.0).abs() < 1e-9));
    let middle = floor_face(&s);
    for faces in [[&step, &middle], [&middle, &step]] {
        let kind = json!({"kind": "three_axis", "strategy": "adaptive2d", "faces": faces, "optimal_load": 1.0, "from_outside": true, "passes": passes(20.0, 5.0)});
        let op = add_op(&mut s, &setup, kind);
        let found = findings_of(&mut s, &op);
        assert!(!found.iter().any(|(k, _)| ["pick_left_out", "left_uncut", "not_made"].contains(&k.as_str())), "{found:?}");
        // Along each straight cut, every tenth of it.
        let moves = moves_of(&mut s, &op);
        let points: Vec<[f64; 3]> = moves
            .windows(2)
            .filter(|w| w[1].kind == MoveKind::Linear)
            .flat_map(|w| (0..=10).map(|k| [0, 1, 2].map(|a| w[0].to[a] + 0.1 * f64::from(k) * (w[1].to[a] - w[0].to[a]))))
            .collect();
        let within =
            |x: (f64, f64), y: (f64, f64)| points.iter().filter(|p| p[2] < 20.0 && p[0] > x.0 && p[0] < x.1 && p[1] > y.0 && p[1] < y.1).count();
        assert!(within((53.0, 60.0), (5.0, 35.0)) > 0, "the step is cleared");
        assert_eq!(within((1.0, 49.0), (1.0, 39.0)), 0, "nothing over the part");
    }
}

#[test]
fn a_pocket_on_a_picked_floor_stays_inside_it_and_is_kept_until_the_design_changes() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert_eq!(g["generated"][0]["reused"], json!(false));
    let stats = &g["generated"][0]["stats"];
    assert_eq!(kinds_said(&g), ["straight_into_stock"], "a plain pocket with no ramp says how it comes in");
    assert!((stats["z_min"].as_f64().unwrap() - 15.0).abs() < 1e-9, "{stats}");
    assert!(stats["cutting_length"].as_f64().unwrap() > 0.0);
    let took = stats["generate_time_s"].as_f64().unwrap();
    assert!(took > 0.0, "the time it took to make is kept: {stats}");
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
    assert_eq!(again["generated"][0]["stats"]["generate_time_s"].as_f64(), Some(took), "taken again, it keeps the time it was made in");
    assert_eq!(shown_toolpaths(&s)[0].generate_time_s, took);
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

/// The edge of "Part" at height `z` along y = `y`.
fn level_edge_at(s: &Session, y: f64, z: f64) -> String {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::edge_names(b);
    let edges = b.body.edge_faces_and_points();
    let at = |pts: &[Vec3]| pts.len() >= 2 && pts.iter().all(|p| (p.z - z).abs() < 1e-9 && (p.y - y).abs() < 1e-9);
    let i = edges.iter().position(|(_, pts)| at(pts)).expect("edge");
    format_geometry_ref("Part", &names[i])
}

/// A through opening has no floor to pick: its bottom edge loop is the area cleared (George's
/// comparison parts, 2026-12-22). An opening smaller higher up is cleared only as wide as the
/// tool comes down through, and a note says the wider part below stays. Inside the loop round the
/// part itself only its opening is cleared; with none, that pick is left out and says why.
#[test]
fn a_pocket_clears_inside_a_picked_edge_loop() {
    // The opening is 1.0 x 1.0 in at the bottom; `neck` in from each side over the top half.
    for (neck, reach) in [(0.0, 7.7), (2.54, 5.16)] {
        let mut s = Session::default();
        let block = |s: &mut Session, corner: [f64; 3], size: [f64; 3], operation: &str| {
            let mut p = json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": operation});
            if operation == "new" {
                p["body_name"] = json!("Part");
            } else {
                p["targets"] = json!(["Part"]);
            }
            run(s, "solid.box", p);
        };
        block(&mut s, [0.0; 3], [76.2, 50.8, 25.4], "new");
        block(&mut s, [12.7, 12.7, 0.0], [25.4, 25.4, 12.7], "cut");
        block(&mut s, [12.7 + neck, 12.7 + neck, 12.7], [25.4 - 2.0 * neck, 25.4 - 2.0 * neck, 12.7], "cut");
        run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
        let setup =
            run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 0.0, "bottom": 0.0}}))
                ["setup"]
                .as_str()
                .unwrap()
                .to_string();
        let opening = level_edge_at(&s, 12.7, 0.0);
        // From outside too: walls all round, so the loop is cleared like a closed-in floor.
        for (strategy, outside) in [("pocket2d", false), ("adaptive2d", false), ("adaptive2d", true)] {
            let kind = |pick: &str| {
                let mut kind = json!({"kind": "three_axis", "strategy": strategy, "faces": [pick], "passes": passes(25.4, 0.0)});
                if strategy == "adaptive2d" {
                    kind["optimal_load"] = json!(1.0);
                    kind["from_outside"] = json!(outside);
                }
                kind
            };
            let op = add_op(&mut s, &setup, kind(&opening));
            let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
            let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
            assert!(!found.iter().any(|f| matches!(f.kind, FindingKind::PickLeftOut { .. } | FindingKind::NotMade { .. })), "{strategy}: {found:?}");
            assert_eq!(notes(&found, "wider below"), usize::from(neck > 0.0), "{strategy} neck {neck}: {found:?}");
            // The 10 mm tool's middle stays 5 mm inside the opening where it is narrowest, and
            // reaches there on every side at the bottom.
            let below: Vec<[f64; 3]> = moves_of(&mut s, &op)
                .iter()
                .filter(|m| m.to[2] < 25.4 - 1e-6 && !matches!(m.kind, MoveKind::Section { .. }))
                .map(|m| m.to)
                .collect();
            for (axis, middle) in [(0, 25.4), (1, 25.4)] {
                let (lo, hi) = below.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p[axis]), hi.max(p[axis])));
                assert!((middle - lo - reach).abs() < 0.02 && (hi - middle - reach).abs() < 0.02, "{strategy} neck {neck}: {lo} to {hi}");
            }
            assert!(below.iter().any(|p| p[2].abs() < 1e-6), "{strategy}: down to the bottom");

            // From outside, a loop round the part is the part that stays.
            if outside {
                continue;
            }
            let round_the_part = level_edge_at(&s, 0.0, 0.0);
            let op = add_op(&mut s, &setup, kind(&round_the_part));
            let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
            let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
            // The opening is inside that loop too, so it is what is left to clear.
            assert!(!found.iter().any(|f| matches!(f.kind, FindingKind::PickLeftOut { .. })), "{strategy}: {found:?}");
            for m in moves_of(&mut s, &op).iter().filter(|m| m.to[2] < 25.4 - 1e-6 && !matches!(m.kind, MoveKind::Section { .. })) {
                assert!((m.to[0] - 25.4).abs() <= reach + 0.02 && (m.to[1] - 25.4).abs() <= reach + 0.02, "{strategy}: {m:?}");
            }
        }
    }
    // Round a part with no opening there is nothing to clear.
    let (mut s, setup) = plate();
    let round = front_bottom_edge(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [round], "passes": passes(20.0, 0.0)}));
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let found = g["generated"][0]["findings"].to_string();
    assert!(found.contains("goes round the part itself"), "{found}");
}

/// What the form says of a tool in the picks before Generate, and what Generate then says. The
/// plate's 20 x 20 pocket has four sharp corners: a 10 mm tool goes in it, a 24 mm one can't.
#[test]
fn a_tool_that_does_not_fit_the_picks_is_told_before_generate_and_by_it() {
    let (mut s, setup) = plate();
    let mut big = end_mill("T2");
    big["number"] = json!(2);
    big["diameter"] = json!(24.0);
    run(&mut s, "cam.tools.add", json!({"tools": [big]}));
    let floor = floor_face(&s);
    for (tool, fits) in [("T1", true), ("T2", false)] {
        let kind = json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)});
        let unsaved: OperationKind = serde_json::from_value(kind.clone()).unwrap();
        let said = picks_fit(&s, &setup, None, tool, &unsaved).unwrap().fit;
        assert_eq!((said.pockets, said.sharp, said.shut.is_none()), (1, if fits { 4 } else { 0 }, fits), "{tool}: {said:?}");
        assert!(said.shut.is_none_or(|(n, wide)| n == 1 && (wide - 20.0).abs() < 0.01), "{tool}: {said:?}");
        let op = add_op_with(&mut s, &setup, tool, kind);
        assert_eq!(picks_fit(&s, &setup, Some(&op), tool, &unsaved).map(|r| r.fit), Some(said), "{tool}: the same once it is saved");
        let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
        let refused = g["generated"][0]["findings"].to_string().contains("fits nowhere in the picked area");
        assert_eq!(refused, !fits, "{tool}: {g}");
    }
}

/// Whole loops picked with Open chain on are told the same as with it off: a hole on its inside,
/// where the 10 mm tool doesn't go in, and the outline round the part, where nothing is too narrow.
#[test]
fn a_whole_loop_is_told_a_tool_too_big_with_open_chain_on_too() {
    let (mut s, setup) = block_with_openings(&[]);
    run(&mut s, "solid.cylinder", json!({"radius": 4, "height": 30, "base": [38, 25, -2], "operation": "cut", "targets": ["Part"]}));
    let hole = edge_where(&s, |p| p.z.abs() < 1e-6 && ((p.x - 38.0).hypot(p.y - 25.0) - 4.0).abs() < 1e-6);
    let round = level_edge_at(&s, 0.0, 0.0);
    let said = |edges: &[&String], side: &str, open: bool| {
        let kind =
            json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "passes": passes(25.4, 0.0), "side": side, "open_chain": open});
        picks_fit(&s, &setup, None, "T1", &serde_json::from_value(kind).unwrap()).map(|r| r.fit)
    };
    let closed = said(&[&hole], "inside", false).unwrap();
    assert!(closed.shut.is_some_and(|(n, wide)| n == 1 && (wide - 8.0).abs() < 0.01), "{closed:?}");
    assert_eq!(said(&[&hole], "outside", true), Some(closed));
    assert!(said(&[&round], "outside", true).is_none_or(|f| f.shut.is_none()), "one side of the outline is an open run");
}

/// One click on a bore's round edge clears the bore (Fusion comparison part 3's center roughing,
/// 2026-12-23): the top edge and the bottom one, each a single edge.
#[test]
fn one_round_edge_is_a_whole_area_to_clear() {
    let (mut s, setup) = block_with_openings(&[]);
    run(&mut s, "solid.cylinder", json!({"radius": 15, "height": 30, "base": [38, 25, -2], "operation": "cut", "targets": ["Part"]}));
    let round = |s: &Session, z: f64| {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let on = |p: &Vec3| (p.z - z).abs() < 1e-6 && ((p.x - 38.0).powi(2) + (p.y - 25.0).powi(2) - 225.0).abs() < 1e-3;
        let i = b.body.edge_faces_and_points().iter().position(|(_, pts)| pts.len() > 2 && pts.iter().all(on)).expect("the round edge");
        format_geometry_ref("Part", &solidcraft_doc::naming::edge_names(b)[i])
    };
    for z in [0.0, 25.4] {
        let edge = round(&s, z);
        for strategy in EDGE_STRATEGIES {
            let (found, reach) = cut_inside(&mut s, &setup, strategy, &[&edge], (25.4, 0.0));
            assert_eq!(left_out(&found), Vec::<String>::new(), "{strategy:?} at {z}");
            let r = reach.expect("cut");
            assert!(r[0] > 27.98 && r[1] < 48.02 && r[2] > 14.98 && r[3] < 35.02, "{strategy:?} at {z}: {r:?}");
            assert!(r[1] - r[0] > 18.0 && r[3] - r[2] > 18.0, "{strategy:?} at {z}: {r:?}");
        }
    }
}

/// How many of `found` are notes holding `text`.
fn notes(found: &[Finding], text: &str) -> usize {
    found.iter().filter(|f| matches!(&f.kind, FindingKind::Note { text: t, .. } if t.contains(text))).count()
}

/// Why each pick of `found` was left out.
fn left_out(found: &[Finding]) -> Vec<String> {
    found.iter().filter_map(|f| if let FindingKind::PickLeftOut { why, .. } = &f.kind { Some(why.clone()) } else { None }).collect()
}

/// A 3 x 2 x 1 in block with square through holes, each (corner, side, from, to) in inches, and a
/// setup on it.
fn block_with_openings(openings: &[([f64; 2], f64, f64, f64)]) -> (Session, String) {
    let mut s = Session::default();
    let inch = 25.4;
    run(
        &mut s,
        "solid.box",
        json!({"length": 3.0 * inch, "width": 2.0 * inch, "height": inch, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}),
    );
    for (corner, side, from, to) in openings {
        run(
            &mut s,
            "solid.box",
            json!({"length": side * inch, "width": side * inch, "height": (to - from) * inch,
                   "corner": [corner[0] * inch, corner[1] * inch, from * inch], "operation": "cut", "targets": ["Part"]}),
        );
    }
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 0.0, "bottom": 0.0}}));
    let setup = setup["setup"].as_str().unwrap().to_string();
    (s, setup)
}

/// The findings of `strategy` on `picks`, and how far the tool's middle goes below the top:
/// the lowest and highest x and y. None when nothing is cut.
fn cut_inside(s: &mut Session, setup: &str, strategy: (&str, bool), picks: &[&str], heights: (f64, f64)) -> (Vec<Finding>, Option<[f64; 4]>) {
    let mut kind = json!({"kind": "three_axis", "strategy": strategy.0, "faces": picks, "passes": passes(heights.0, heights.1)});
    if strategy.0 == "adaptive2d" {
        kind["optimal_load"] = json!(1.0);
        kind["from_outside"] = json!(strategy.1);
    }
    let op = add_op(s, setup, kind);
    let g = run(s, "cam.operation.generate", json!({"operation": op}));
    let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
    if found.iter().any(|f| matches!(f.kind, FindingKind::NotMade { .. })) {
        return (found, None);
    }
    let mut reach: Option<[f64; 4]> = None;
    let mut last = [0.0; 3];
    for m in moves_of(s, &op).iter().filter(|m| !matches!(m.kind, MoveKind::Section { .. })) {
        if m.to[2] < heights.0 - 1e-6 {
            for [x, y] in along(last, m) {
                reach = Some(reach.map_or([x, x, y, y], |r| [r[0].min(x), r[1].max(x), r[2].min(y), r[3].max(y)]));
            }
        }
        last = m.to;
    }
    (found, reach)
}

/// Points of the move `m` from `last`: where it ends, and along the way of an arc.
fn along(last: [f64; 3], m: &solidcraft_doc::manufacture::model::Move) -> Vec<[f64; 2]> {
    let mut out = vec![[m.to[0], m.to[1]]];
    if let MoveKind::Arc { center, normal, ccw } = &m.kind {
        let angle = |p: [f64; 3]| (p[1] - center[1]).atan2(p[0] - center[0]);
        let turn = if *ccw == (normal[2] > 0.0) { 1.0 } else { -1.0 };
        let sweep = (turn * (angle(m.to) - angle(last))).rem_euclid(std::f64::consts::TAU);
        let radius = (last[0] - center[0]).hypot(last[1] - center[1]);
        out.extend((1..90).map(|i| {
            let a = angle(last) + turn * sweep * f64::from(i) / 90.0;
            [center[0] + radius * a.cos(), center[1] + radius * a.sin()]
        }));
    }
    out
}

const EDGE_STRATEGIES: [(&str, bool); 3] = [("pocket2d", false), ("adaptive2d", false), ("adaptive2d", true)];

/// The top edge of an opening is the easiest to click. A ledge lower down is never cut through:
/// the tool stays in what is open all the way to the bottom (Verify Vera, 2026-12-23).
#[test]
fn an_openings_top_edge_never_cuts_the_ledge_below_it() {
    // 1.0 in square down to the middle, .8 in square below it, both about (1.0, 1.0) in.
    let (mut s, setup) = block_with_openings(&[([0.5, 0.5], 1.0, 0.5, 1.0), ([0.6, 0.6], 0.8, 0.0, 0.5)]);
    let top = level_edge_at(&s, 12.7, 25.4);
    for strategy in EDGE_STRATEGIES {
        // Down to the bottom: inside the .8 in square. Down to the ledge: the whole 1.0 in.
        for (bottom, side) in [(0.0, 0.8), (12.7, 1.0)] {
            let (found, reach) = cut_inside(&mut s, &setup, strategy, &[&top], (25.4, bottom));
            assert_eq!(left_out(&found), Vec::<String>::new(), "{strategy:?} to {bottom}");
            assert_eq!(notes(&found, "wider below"), 0, "{strategy:?} to {bottom}: {found:?}");
            let half = side * 25.4 / 2.0 - 5.0;
            for (got, want) in reach.expect("cut").into_iter().zip([25.4 - half, 25.4 + half, 25.4 - half, 25.4 + half]) {
                assert!((got - want).abs() < 0.02, "{strategy:?} to {bottom}: {reach:?}");
            }
        }
    }
}

/// A boss standing in the opening is kept as well as the ledge round it: picked by the top edge,
/// the tool goes all the way round the boss between the two (Verify Vera, 2026-12-23).
#[test]
fn an_openings_top_edge_keeps_the_boss_and_the_ledge_inside_it() {
    let inch = 25.4;
    // 1.6 in square down to the middle, 1.4 in square on down to a .1 in floor, about (1.0, 1.0) in.
    let (mut s, setup) = block_with_openings(&[([0.2, 0.2], 1.6, 0.5, 1.0), ([0.3, 0.3], 1.4, 0.1, 0.5)]);
    let (floor, boss_top) = (0.1 * inch, 0.9 * inch);
    // The boss: .3 in square on the floor, its top .1 in under the picked edge.
    let (near, far) = (0.85 * inch, 1.15 * inch);
    run(
        &mut s,
        "solid.box",
        json!({"length": far - near, "width": far - near, "height": boss_top - floor, "corner": [near, near, floor],
               "operation": "join", "targets": ["Part"]}),
    );
    let top = level_edge_at(&s, 0.2 * inch, inch);
    for strategy in EDGE_STRATEGIES {
        let (found, reach) = cut_inside(&mut s, &setup, strategy, &[&top], (inch, floor));
        assert_eq!(left_out(&found), Vec::<String>::new(), "{strategy:?}: {found:?}");
        let half = 0.7 * inch - 5.0;
        for (got, want) in reach.expect("cut").into_iter().zip([inch - half, inch + half, inch - half, inch + half]) {
            assert!((got - want).abs() < 0.02, "{strategy:?}: {reach:?}");
        }
        let op = s.doc.manufacture.setups[0].operations.last().unwrap().id.clone();
        let (mut at, mut closest): (Option<[f64; 3]>, f64) = (None, f64::INFINITY);
        for m in moves_of(&mut s, &op).iter().filter(|m| !m.kind.is_marker()) {
            // A straight move is read along its length, an arc at its end.
            let from = at.replace(m.to).filter(|_| matches!(m.kind, MoveKind::Linear | MoveKind::Rapid)).unwrap_or(m.to);
            for k in 0..=50 {
                let [x, y, z] = [0, 1, 2].map(|i| from[i] + (m.to[i] - from[i]) * f64::from(k) / 50.0);
                if z < boss_top - 1e-6 {
                    let out = |v: f64| (near - v).max(v - far).max(0.0);
                    closest = closest.min(out(x).hypot(out(y)));
                }
            }
        }
        assert!((closest - 5.0).abs() < 0.02, "{strategy:?}: the tool's center comes within {closest} mm of the boss");
    }
}

/// A blind pocket named by an edge, its top or its floor's, is the pocket: cut over its whole
/// floor, from outside too. A bottom set below that floor is said, and nothing is cut.
#[test]
fn a_blind_pockets_edges_clear_its_floor() {
    let (mut s, setup) = plate();
    let (top, foot) = (level_edge_at(&s, 10.0, 20.0), level_edge_at(&s, 10.0, 15.0));
    for strategy in EDGE_STRATEGIES {
        for pick in [&top, &foot] {
            let (found, reach) = cut_inside(&mut s, &setup, strategy, &[pick], (20.0, 15.0));
            assert_eq!(left_out(&found), Vec::<String>::new(), "{strategy:?} {pick}");
            for (got, want) in reach.expect("cut").into_iter().zip([15.0, 25.0, 15.0, 25.0]) {
                assert!((got - want).abs() < 0.02, "{strategy:?} {pick}: {reach:?}");
            }
            let (found, reach) = cut_inside(&mut s, &setup, strategy, &[pick], (20.0, 13.0));
            let said = |f: &Finding| matches!(&f.kind, FindingKind::PickLeftOut { why, .. } | FindingKind::NotMade { why, .. } if why.contains("bottom is below the floor"));
            assert!(found.iter().any(said), "{strategy:?} {pick}: {found:?}");
            assert_eq!(reach, None, "{strategy:?} {pick}");
        }
    }
    // Nor under a slot open at both ends, by an edge of its floor.
    run(&mut s, "solid.box", json!({"length": 10, "width": 50, "height": 5, "corner": [31, -5, 15], "operation": "cut", "targets": ["Part"]}));
    let foot = edge_where(&s, |p| (p.x - 31.0).abs() < 1e-6 && (p.z - 15.0).abs() < 1e-6);
    for strategy in EDGE_STRATEGIES {
        let (found, reach) = cut_inside(&mut s, &setup, strategy, &[&foot], (20.0, 13.0));
        let said = |f: &Finding| matches!(&f.kind, FindingKind::PickLeftOut { why, .. } | FindingKind::NotMade { why, .. } if why.contains("bottom is below the floor"));
        assert!(found.iter().any(said), "{strategy:?}: {found:?}");
        assert_eq!(reach, None, "{strategy:?}");
    }
}

/// An opening the tool is too big for, picked beside one it cuts, is said in red (Verify Vera,
/// 2026-12-23).
#[test]
fn a_picked_edge_loop_too_small_for_the_tool_is_said() {
    // 1.0 in square, and .3 in square: the tool is .394 in.
    let (mut s, setup) = block_with_openings(&[([0.5, 0.5], 1.0, 0.0, 1.0), ([2.2, 0.6], 0.3, 0.0, 1.0)]);
    let (big, small) = (level_edge_at(&s, 12.7, 0.0), level_edge_at(&s, 0.6 * 25.4, 0.0));
    for strategy in EDGE_STRATEGIES {
        let (found, reach) = cut_inside(&mut s, &setup, strategy, &[&big, &small], (25.4, 0.0));
        let picks: Vec<&String> =
            found.iter().filter_map(|f| if let FindingKind::PickLeftOut { pick, .. } = &f.kind { Some(pick) } else { None }).collect();
        assert_eq!(picks, [&small], "{strategy:?}: {found:?}");
        assert!(reach.expect("the big one is cut")[1] < 38.1, "{strategy:?}: {reach:?}");
    }
}

/// Two edges of one loop are that loop once: round an opening, and round the part from outside.
#[test]
fn two_edges_of_one_loop_cut_as_one_edge_does() {
    let (mut s, setup) = block_with_openings(&[([0.5, 0.5], 1.0, 0.0, 1.0)]);
    for (edges, strategies) in [((12.7, 38.1), &EDGE_STRATEGIES[..]), ((0.0, 50.8), &EDGE_STRATEGIES[2..])] {
        let (a, b) = (level_edge_at(&s, edges.0, 0.0), level_edge_at(&s, edges.1, 0.0));
        for strategy in strategies {
            let mut moves = Vec::new();
            for picks in [vec![&a], vec![&a, &b]] {
                let mut kind = json!({"kind": "three_axis", "strategy": strategy.0, "faces": picks, "passes": passes(25.4, 20.0)});
                if strategy.0 == "adaptive2d" {
                    kind["optimal_load"] = json!(1.0);
                    kind["from_outside"] = json!(strategy.1);
                }
                let op = add_op(&mut s, &setup, kind);
                run(&mut s, "cam.operation.generate", json!({"operation": op}));
                moves.push(moves_of(&mut s, &op));
            }
            assert!(moves[0].len() > 4, "{strategy:?} {edges:?}");
            assert_eq!(moves[0], moves[1], "{strategy:?} {edges:?}");
        }
    }
}

#[test]
fn one_operations_stop_stops_it_alone() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    // The one that is made comes first, so it doesn't go by the stock the other leaves.
    let mut pocket = |bottom: f64| {
        add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, bottom)}))
    };
    let (b, a) = (pocket(16.0), pocket(15.0));
    let stops = [AtomicBool::new(true), AtomicBool::new(false)];
    let done = begin_generate_operations(&s, &[a.clone(), b.clone()]).unwrap().run_each(&stops, &|_, _| {});
    assert_eq!(done.stopped, vec![a.clone()]);
    let made = done.answer.unwrap();
    assert_eq!(made["generated"][0]["operation"], json!(b), "{made}");
    assert!(shown_toolpaths(&s).iter().all(|t| t.operation != a));
}

pub(crate) fn out_of_date(s: &Session) -> Vec<String> {
    statuses(s).iter().filter(|o| matches!(o.has, Has::OutOfDate { .. })).map(|o| o.operation.clone()).collect()
}

/// A stopped worker minutes from hearing its stop doesn't hold up the next Generate of the same
/// toolpath (George, 2026-12-24), and its end frees only what it still holds itself.
#[test]
fn a_toolpath_let_go_of_can_be_made_by_the_next() {
    const UID: u64 = u64::MAX - 7;
    let [deaf_ones, others, nexts] = [(); 3].map(|()| [AtomicBool::new(false), AtomicBool::new(false)]);
    let start = |op: &str, stop: &AtomicBool| Making::start(UID, op, Some(1), Some(stop));
    // Asked for "two", the worker is still at "one", which "two" reads.
    let (deaf, other) = (start("one", &deaf_ones[1]).unwrap(), start("three", &others[0]).unwrap());
    assert!(start("one", &nexts[0]).is_none(), "made once at a time");
    let_go_of(&nexts);
    assert!(start("one", &nexts[0]).is_none(), "another worker's");
    let_go_of(&deaf_ones);
    let next = start("one", &nexts[0]).expect("free");
    assert!(start("three", &nexts[1]).is_none(), "not let go of");
    drop(deaf);
    assert!(start("one", &nexts[1]).is_none(), "the next one's own");
    drop((next, other));
    assert!(start("one", &nexts[0]).is_some());
}

/// A toolpath edited in an open form is another one than that of its values before: the form's is
/// made while a Generate is still making the old one for a toolpath that rests on it.
#[test]
fn a_forms_edited_toolpath_does_not_wait_for_the_one_of_its_old_values() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let pocket = |bottom: f64| json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, bottom)});
    let a = add_op(&mut s, &setup, pocket(15.0));
    let key = |s: &Session| key_kept(s, &a, &Files::now(s)).map(|(key, _)| key);
    let old = Making::start(s.uid, &a, key(&s), None).unwrap();
    assert!(Making::start(s.uid, &a, key(&s), None).is_none(), "the same one is made once");
    let was = key(&s);
    run(&mut s, "cam.operation.update", json!({"operation": a, "kind": pocket(14.0)}));
    assert_ne!(key(&s), was);
    // Would wait for ever, with the old one still held.
    let stop = AtomicBool::new(false);
    let made = begin_generate_operations(&s, std::slice::from_ref(&a)).unwrap().run(&stop, &|_, _| {});
    assert!(made.answer.is_ok() && made.stopped.is_empty() && current_toolpath(&s, &a).is_some());
    drop(old);
}

/// A closed design's toolpaths go, and those of the designs still open stay.
#[test]
fn a_design_closed_lets_go_of_its_own_toolpaths() {
    let made = || {
        let (mut s, setup) = plate();
        add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
        run(&mut s, "cam.operation.generate", json!({"setup": setup}));
        assert_eq!(shown_toolpaths(&s).len(), 1);
        s
    };
    let (closed, open) = (made(), made());
    design_closed(closed.uid);
    assert!(store().iter().all(|e| e.session != closed.uid));
    assert_eq!(shown_toolpaths(&open).len(), 1);
}

#[test]
fn two_threads_asking_for_one_toolpath_at_once_make_it_once() {
    // Opening a file starts Generate and the in-process stock view together, and both asked
    // for every toolpath (Bill, 2026-12-19, on a big part: the whole setup made twice at once). The
    // second waits for the first and takes the toolpath it keeps.
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let jobs = [begin_generate_operations(&s, std::slice::from_ref(&op)).unwrap(), begin_generate_operations(&s, std::slice::from_ref(&op)).unwrap()];
    let answers: Vec<Value> = std::thread::scope(|scope| {
        let running: Vec<_> = jobs.into_iter().map(|job| scope.spawn(move || job.run(&AtomicBool::new(false), &|_, _| {}).answer.unwrap())).collect();
        running.into_iter().map(|r| r.join().unwrap()).collect()
    });
    let reused: Vec<bool> = answers.iter().map(|a| a["generated"][0]["reused"].as_bool().unwrap()).collect();
    assert_eq!(reused.iter().filter(|r| !**r).count(), 1, "made once, taken once: {answers:?}");
    assert_eq!(answers[0]["generated"][0]["stats"], answers[1]["generated"][0]["stats"]);
}

#[test]
fn a_new_clearance_on_the_setup_makes_only_the_toolpaths_that_follow_it_again() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    // The one with its own comes first: each goes by the stock the ones before it left.
    let mut pocket = |bottom: f64| {
        add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, bottom)}))
    };
    let (own, follows) = (pocket(16.0), pocket(15.0));
    // One with its own that starts from the holes drills before it left, which follow the setup's.
    run(&mut s, "cam.tools.add", json!({"tools": [tool_of("T2", 2, "flat_end_mill", 3.0)]}));
    let hole = hole_face(&s);
    let bore = json!({"kind": "three_axis", "strategy": "bore", "holes": [hole], "internal": true, "passes": passes(20.0, 12.0)});
    let bore = add_op_with(&mut s, &setup, "T2", bore);
    let avoid = |mm: f64| json!({"set": {"radial": mm, "axial": mm}});
    for op in [&own, &bore] {
        run(&mut s, "cam.operation.update", json!({"operation": op, "fixture_avoid": avoid(1.0)}));
    }
    for op in [&follows, &own, &bore] {
        run(&mut s, "cam.operation.generate", json!({"operation": op}));
    }
    assert!(out_of_date(&s).is_empty());
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_avoid": avoid(0.5)}));
    assert_eq!(out_of_date(&s), vec![follows, bore]);
}

#[test]
fn only_operations_generated_before_and_now_out_of_date_are_made_again_live() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let made = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let never = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 16.0)}));
    run(&mut s, "cam.operation.generate", json!({"operation": made}));
    assert!(out_of_date(&s).is_empty(), "made is current; never was never generated");
    // Live updates also make what was never generated: a design opened from a file has none.
    assert_eq!(operations_without_toolpath(&s), vec![never.clone()]);
    run(&mut s, "cam.operation.update", json!({"operation": made, "cutting_feed": 1200.0}));
    assert_eq!(out_of_date(&s), vec![made.clone()]);
    let done = begin_generate_operations(&s, &[made.clone(), "gone".into()]).unwrap().run(&AtomicBool::new(false), &|_, _| {});
    assert!(done.answer.is_ok() && done.stopped.is_empty());
    assert!(out_of_date(&s).is_empty());
    assert_eq!(run(&mut s, "cam.operation.generate", json!({"operation": made}))["generated"][0]["reused"], json!(true));
    // The depth of the passes follows the flutes (George, 2026-12-23): a tool with shorter ones is
    // another toolpath.
    let mut shorter = end_mill("T1");
    shorter["flute_length"] = json!(shorter["flute_length"].as_f64().unwrap() / 2.0);
    run(&mut s, "cam.tools.add", json!({"tools": [shorter]}));
    assert_eq!(out_of_date(&s), vec![made.clone()]);
    assert!(begin_generate_operations(&s, &["gone".into()]).is_err());
    let _ = never;
}

#[test]
fn an_out_of_date_toolpath_stays_drawn_until_its_new_one_is_made_but_never_a_drafts() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    assert!(out_of_date_toolpaths(&s).is_empty(), "never generated: nothing to draw");
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let old = shown_toolpaths(&s);
    assert!(out_of_date_toolpaths(&s).is_empty(), "current: drawn as usual");
    // An open form's draft with other values is made, then the saved operation goes out of date:
    // the last saved toolpath is the one drawn, faded, never the draft's.
    let saved = s.doc.manufacture.find_operation(&op).map(|(si, oi)| s.doc.manufacture.setups[si].operations[oi].clone()).unwrap();
    let mut draft = saved.clone();
    draft.cutting_feed = 1100.0;
    let done = begin_generate_draft(&s, &setup, &draft).unwrap().run(&AtomicBool::new(false), &|_, _| {});
    assert!(done.answer.is_ok(), "{:?}", done.answer.err());
    run(&mut s, "cam.operation.update", json!({"operation": op, "cutting_feed": 1200.0}));
    assert!(shown_toolpaths(&s).is_empty());
    let stale = out_of_date_toolpaths(&s);
    assert_eq!(stale.len(), 1);
    assert!(stale[0].operation == op && Arc::ptr_eq(&stale[0].paths, &old[0].paths), "the saved toolpath, not the draft's");
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(out_of_date_toolpaths(&s).is_empty(), "made again: drawn as usual");
}

#[test]
fn a_draft_that_ok_saved_is_the_toolpath_drawn_once_out_of_date() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let saved = s.doc.manufacture.find_operation(&op).map(|(si, oi)| s.doc.manufacture.setups[si].operations[oi].clone()).unwrap();
    let mut draft = saved.clone();
    draft.cutting_feed = 1100.0;
    let done = begin_generate_draft(&s, &setup, &draft).unwrap().run(&AtomicBool::new(false), &|_, _| {});
    assert!(done.answer.is_ok(), "{:?}", done.answer.err());
    let drafted = shown_draft(&s, &setup, &draft).unwrap();
    // OK saves the form's values: the draft's toolpath is the operation's.
    run(&mut s, "cam.operation.update", json!({"operation": op, "cutting_feed": 1100.0}));
    assert!(shown_toolpaths(&s).iter().any(|t| t.operation == op && Arc::ptr_eq(&t.paths, &drafted.paths)));
    // Out of date again: the OK'd toolpath is the one drawn faded, not the one before it.
    run(&mut s, "cam.operation.update", json!({"operation": op, "cutting_feed": 1200.0}));
    let stale = out_of_date_toolpaths(&s);
    assert_eq!(stale.len(), 1);
    assert!(Arc::ptr_eq(&stale[0].paths, &drafted.paths), "the OK'd draft's toolpath");
}

#[test]
fn an_open_forms_draft_is_made_without_touching_the_design_and_ok_reuses_it() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let saved = s.doc.manufacture.find_operation(&op).map(|(si, oi)| s.doc.manufacture.setups[si].operations[oi].clone()).unwrap();
    // The form changes the feed: nothing made for it yet.
    let mut draft = saved.clone();
    draft.cutting_feed = 1200.0;
    assert!(shown_draft(&s, &setup, &draft).is_none());
    let revision = s.doc_revision();
    let done = begin_generate_draft(&s, &setup, &draft).unwrap().run(&AtomicBool::new(false), &|_, _| {});
    assert!(done.answer.is_ok(), "{:?}", done.answer.err());
    // Shown for the form; the design and the saved operation's toolpath are untouched.
    assert!(shown_draft(&s, &setup, &draft).is_some_and(|t| t.operation == op && !t.paths.is_empty()));
    assert_eq!(s.doc_revision(), revision);
    assert!(shown_toolpaths(&s).is_empty(), "the saved operation is not made by its draft");
    assert!(shown_draft(&s, &setup, &saved).is_none());
    // OK saves the same values: the draft's toolpath is the operation's, not made again.
    run(&mut s, "cam.operation.update", json!({"operation": op, "cutting_feed": 1200.0}));
    assert_eq!(run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0]["reused"], json!(true));
    // A new operation's draft (id "draft") is made the same way, and the design has no such operation.
    let mut new = draft.clone();
    new.id = "draft".into();
    new.name = String::new();
    let done = begin_generate_draft(&s, &setup, &new).unwrap().run(&AtomicBool::new(false), &|_, _| {});
    assert!(done.answer.is_ok(), "{:?}", done.answer.err());
    assert!(shown_draft(&s, &setup, &new).is_some());
    assert!(s.doc.manufacture.find_operation("draft").is_none());
    // A stopped draft keeps nothing.
    new.cutting_feed = 900.0;
    let done = begin_generate_draft(&s, &setup, &new).unwrap().run(&AtomicBool::new(true), &|_, _| {});
    assert_eq!(done.stopped, vec!["draft".to_string()]);
    assert!(shown_draft(&s, &setup, &new).is_none());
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
fn a_hole_left_out_for_too_big_a_tool_is_drilled_once_the_drill_fits() {
    // Two holes the same size, the second beside another body of the part that stands over it.
    let (mut s, setup) = plate();
    let bore = json!({"radius": 3, "height": 10, "base": [54, 20, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]});
    run(&mut s, "solid.cylinder", bore);
    run(&mut s, "solid.box", json!({"length": 10, "width": 40, "height": 32, "corner": [60, 0, 0], "operation": "new", "body_name": "Rib"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "part_bodies": ["Part", "Rib"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [tool_of("T2", 2, "face_mill", 20.0), tool_of("T3", 3, "drill", 6.0)]}));
    let holes: Vec<String> = [45.0, 54.0]
        .map(|x| {
            face_named(
                &s,
                |f| matches!(f, FaceSurface::Cylinder { origin, radius, .. } if (origin.x - x).abs() < 1e-6 && (radius - 3.0).abs() < 1e-6),
            )
        })
        .to_vec();
    let op = add_op_with(
        &mut s,
        &setup,
        "T2",
        json!({"kind": "three_axis", "strategy": "drill", "holes": holes, "cycle": {"cycle": "drill", "dwell_s": 0.0}}),
    );
    let made = |s: &mut Session| {
        let g = run(s, "cam.operation.generate", json!({"operation": op}));
        let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        (moves_of(s, &op).iter().filter(|m| matches!(m.kind, MoveKind::Cycle { .. })).count(), found)
    };
    let part = |f: &Finding| matches!(f.kind, FindingKind::PartBlocked { .. } | FindingKind::DrillsIntoPart { .. });
    let wide = |found: &[Finding]| found.iter().filter(|f| matches!(f.kind, FindingKind::WiderThanHole { drill: false, .. })).count();
    let (cut, found) = made(&mut s);
    assert_eq!((cut, wide(&found), found.iter().any(part)), (1, 2, false), "{found:?}");
    // The right drill in the same toolpath: both holes, and none of those lines.
    run(&mut s, "cam.operation.update", json!({"operation": op, "tool": "T3"}));
    assert!(current_toolpath(&s, &op).is_none(), "the face mill's toolpath is out of date");
    let (cut, found) = made(&mut s);
    assert_eq!((cut, wide(&found), found.iter().any(part)), (2, 0, false), "{found:?}");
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

/// The cutting moves of `op` at height `z`.
fn cuts_at(s: &mut Session, op: &str, z: f64) -> Vec<[f64; 3]> {
    moves_of(s, op)
        .into_iter()
        .filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && (m.to[2] - z).abs() < 1e-9)
        .map(|m| m.to)
        .collect()
}

#[test]
fn an_open_chain_contour_cuts_only_the_picked_edge_on_its_air_side() {
    let (mut s, setup) = plate();
    let edge = front_bottom_edge(&s);
    let contour = |open: Option<bool>, side: &str| {
        let mut k = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge.clone()], "passes": passes(20.0, 0.0), "side": side});
        if let Some(o) = open {
            k["open_chain"] = json!(o);
        }
        k
    };
    // An older operation (no field): the one picked edge still means its whole loop.
    let old = add_op(&mut s, &setup, contour(None, "outside"));
    run(&mut s, "cam.operation.generate", json!({"operation": old}));
    assert!(cuts_at(&mut s, &old, 0.0).iter().any(|p| p[1] > 40.0), "the whole loop, back side included");
    // Open: the bottom edge has metal above it on the plate's side and air in front, so the air
    // side (Outside) is in front: the tool runs a radius in front, past the stock (2 each side).
    let open = add_op(&mut s, &setup, contour(Some(true), "outside"));
    run(&mut s, "cam.operation.generate", json!({"operation": open}));
    let c = cuts_at(&mut s, &open, 0.0);
    assert!(!c.is_empty());
    assert!(c.iter().all(|p| (p[1] + 5.0).abs() < 1e-6), "{c:?}");
    assert!(c.iter().any(|p| p[0] < -2.0 - 5.0) && c.iter().any(|p| p[0] > 62.0 + 5.0), "{c:?}");
    // On: on the edge itself.
    let on = add_op(&mut s, &setup, contour(Some(true), "on"));
    run(&mut s, "cam.operation.generate", json!({"operation": on}));
    let c = cuts_at(&mut s, &on, 0.0);
    assert!(!c.is_empty() && c.iter().all(|p| p[1].abs() < 1e-6), "{c:?}");
    // Inside of the bottom edge is the plate itself, standing over it: kept off, and said in red.
    let inside = add_op(&mut s, &setup, contour(Some(true), "inside"));
    let notes = findings_of(&mut s, &inside);
    assert!(!notes.is_empty() && notes.iter().all(|(k, _)| k != "pick_left_out"), "{notes:?}");
    assert!(cuts_at(&mut s, &inside, 0.0).iter().all(|p| p[1] < 5.0 || p[1] > 40.0 || p[0] < 0.0 || p[0] > 60.0), "into the plate");
}

/// A face held inside the plate's own top: off a raw block its passes go right across, stock and
/// all, and once the pocket in it is cut they go over that at rapid. Picked by its face or by its
/// outer edge it is the same outline, and a pick that isn't there is said and nothing else is faced.
#[test]
fn a_face_stays_inside_the_picked_outline_and_reads_what_is_cut_away() {
    let (mut s, setup) = plate();
    let top = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 20.0).abs() < 1e-6));
    let edge = edge_where(&s, |p| p.y.abs() < 1e-6 && (p.z - 20.0).abs() < 1e-6);
    let pocket = floor_face(&s);
    let mut p = passes(22.0, 15.0);
    p["ramp_angle"] = json!(0.05);
    // A tool small enough that going over the pocket is worth it.
    run(&mut s, "cam.tools.add", json!({"tools": [tool_of("T2", 2, "flat_end_mill", 3.0)]}));
    let mut f = passes(21.0, 20.0);
    f["stepover"] = json!(2.5);
    let kind = |picks: Value| json!({"kind": "three_axis", "strategy": "face", "passes": f, "outline": picks});
    let length = |s: &mut Session, op: &str| -> f64 {
        let g = run(s, "cam.operation.generate", json!({"setup": s.doc.manufacture.setups[0].id.clone()}));
        let t = g["generated"].as_array().unwrap().iter().find(|t| t["operation"] == json!(op)).unwrap().clone();
        assert_eq!(t["findings"], json!([]), "{t}");
        t["stats"]["cutting_length"].as_f64().unwrap()
    };
    let raw = add_op_with(&mut s, &setup, "T2", kind(json!([top.clone()])));
    let across = length(&mut s, &raw);
    run(&mut s, "cam.operation.delete", json!({"operation": raw}));
    add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [pocket], "passes": p}));
    let by_face = add_op_with(&mut s, &setup, "T2", kind(json!([top])));
    let hopped = length(&mut s, &by_face);
    run(&mut s, "cam.operation.delete", json!({"operation": by_face}));
    let by_edge = add_op_with(&mut s, &setup, "T2", kind(json!([edge])));
    let same = length(&mut s, &by_edge);
    assert!((same - hopped).abs() < 0.01 * hopped, "{same} by its edge, {hopped} by its face");
    // The pocket is 20 x 20, and a pass runs on past its side before it lifts.
    assert!(hopped < across - 10.0, "{hopped} with the pocket cut, {across} without");

    let gone = add_op_with(&mut s, &setup, "T2", kind(json!(["Part::not_there"])));
    let notes = findings_of(&mut s, &gone);
    assert!(notes.iter().any(|(k, _)| k == "pick_left_out"), "{notes:?}");
    assert!(cuts_at(&mut s, &gone, 20.0).is_empty());
}

/// A box, a circle, a chain of edges and a sketch each say how much of the top a face takes, and Offset
/// grows or shrinks it. The sketch is followed: changed, the toolpath is out of date.
#[test]
fn a_face_faces_the_box_circle_chain_or_sketch_drawn_for_it() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let rim: Vec<String> = [(10.0, true), (30.0, true), (10.0, false), (30.0, false)]
        .map(|(at, along_x)| edge_where(&s, |p| (p.z - 20.0).abs() < 1e-6 && ((if along_x { p.y } else { p.x }) - at).abs() < 1e-6))
        .to_vec();
    run(&mut s, "sketch.create", json!({"plane": "XY", "name": "Area"}));
    run(&mut s, "sketch.circle.center", json!({"center": [40, 20], "radius": 12}));
    run(&mut s, "sketch.finish", json!({}));
    let sketch = s.world_state().unwrap().sketches.last().unwrap().feature;
    run(&mut s, "cam.tools.add", json!({"tools": [tool_of("T2", 2, "flat_end_mill", 3.0)]}));
    let mut f = passes(21.0, 20.0);
    f["stepover"] = json!(2.0);
    let kind = |boundary: Value| json!({"kind": "three_axis", "strategy": "face", "passes": f, "direction": "along_x", "boundary": boundary});
    let around = json!({"what": "faces", "faces": [floor]});
    // How far the rows go in Y, past which half the tool still cuts.
    let rows = |s: &mut Session, boundary: Value| -> (String, [f64; 2]) {
        let op = add_op_with(s, &setup, "T2", kind(boundary));
        // The stock over the plate stands beside what is drawn: the tool comes down on it, and that is said.
        assert!(findings_of(s, &op).iter().all(|(kind, _)| kind == "note"));
        let cuts = cuts_at(s, &op, 20.0);
        assert!(!cuts.is_empty());
        // Each from the raw stock: what the one before faced would be left out.
        run(s, "cam.operation.update", json!({"operation": op, "suppressed": true}));
        (op, cuts.iter().fold([f64::MAX, f64::MIN], |[lo, hi], p| [lo.min(p[1]), hi.max(p[1])]))
    };
    let near = |got: [f64; 2], lo: f64, hi: f64| {
        // The outer rows cover the edge and stay within the tool's own width of it.
        assert!(got[0] <= lo + 1.5 + 1e-6 && got[0] >= lo - 1.6 && got[1] >= hi - 1.5 - 1e-6 && got[1] <= hi + 1.6, "{got:?} for {lo} to {hi}");
    };
    near(rows(&mut s, json!({"boundary": "box", "around": around, "offsets": [0.0, 0.0, 0.0, 0.0]})).1, 10.0, 30.0);
    near(rows(&mut s, json!({"boundary": "box", "around": around, "offsets": [0.0, 0.0, -6.0, 4.0]})).1, 16.0, 34.0);
    let round = 200f64.sqrt();
    near(rows(&mut s, json!({"boundary": "circle", "around": around, "offset": 0.0})).1, 20.0 - round, 20.0 + round);
    near(rows(&mut s, json!({"boundary": "chain", "edges": rim, "offset": -3.0})).1, 13.0, 27.0);
    let drawn = |offset: f64| json!({"boundary": "sketch", "sketch_curves": [{"sketch": sketch, "curves": []}], "offset": offset});
    near(rows(&mut s, drawn(3.0)).1, 5.0, 35.0);
    let (op, span) = rows(&mut s, drawn(0.0));
    near(span, 8.0, 32.0);
    run(&mut s, "cam.operation.update", json!({"operation": op, "suppressed": false}));
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let current = |s: &Session| super::shown_toolpaths(s).iter().any(|t| t.operation == op);
    assert!(current(&s));
    run(&mut s, "sketch.edit", json!({"sketch": "Area"}));
    run(&mut s, "sketch.line", json!({"points": [[0, 0], [3, 0]]}));
    run(&mut s, "sketch.finish", json!({}));
    assert!(!current(&s), "still current with its sketch changed");
}

/// A face takes only a boundary drawn for it, and not picks beside it.
#[test]
fn a_faces_boundary_is_one_of_four_and_goes_without_picks() {
    let (mut s, setup) = plate();
    let top = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 20.0).abs() < 1e-6));
    let whole = json!({"boundary": "box", "around": {"what": "part"}, "offsets": [0.0, 0.0, 0.0, 0.0]});
    for (boundary, outline, why) in [(json!({"boundary": "part"}), json!([]), "must be a"), (whole, json!([top]), "picks no `outline`")] {
        let kind = json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0), "outline": outline, "boundary": boundary});
        let e = s.execute("cam.operation.create", &json!({"setup": setup, "tool": "T1", "kind": kind})).unwrap_err().to_string();
        assert!(e.contains(why), "{e}");
    }
}

/// Inside along the top edge of a wall runs the tool on the flat behind the edge, and only a bottom
/// under that edge cuts into the part: then it says so in red, and is cut all the same.
#[test]
fn an_open_chain_inside_runs_over_the_flat_beside_the_edge() {
    let (mut s, setup) = plate();
    let edge = edge_where(&s, |p| p.y.abs() < 1e-6 && (p.z - 20.0).abs() < 1e-6);
    for (bottom, into) in [(20.0, false), (20.5, false), (19.0, true)] {
        let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge.clone()], "passes": passes(22.0, bottom),
                          "side": "inside", "open_chain": true});
        let op = add_op(&mut s, &setup, kind);
        let notes = findings_of(&mut s, &op);
        let c = cuts_at(&mut s, &op, bottom);
        assert!(c.iter().any(|p| (p[1] - 5.0).abs() < 1e-6) && c.iter().all(|p| p[1] > 5.0 - 1e-6), "a radius behind the edge at {bottom}: {c:?}");
        let red: Vec<_> = notes.iter().filter(|(k, _)| k == "part_not_kept").collect();
        assert_eq!(!red.is_empty(), into, "at {bottom}: {notes:?}");
        assert!(red.iter().all(|(_, why)| why.contains("0.0394 in below that edge")), "{red:?}");
    }
}

#[test]
fn an_open_chain_along_a_step_reads_the_floor_side_as_air() {
    let (mut s, setup) = plate();
    // The pocket floor's front edge (y = 10, z = 15): the wall stands on its front side, the floor
    // has air above it: Outside is the floor side, a radius back from the wall.
    let edge = edge_where(&s, |p| (p.z - 15.0).abs() < 1e-9 && (p.y - 10.0).abs() < 1e-9);
    let op = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(20.0, 15.0), "side": "outside", "open_chain": true}),
    );
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let c = cuts_at(&mut s, &op, 15.0);
    assert!(!c.is_empty() && c.iter().all(|p| (p[1] - 15.0).abs() < 1e-6), "{c:?}");
    // The pocket's side walls stand past both ends: the pass stops there and says so.
    assert!(c.iter().all(|p| p[0] > 10.0 && p[0] < 30.0), "{c:?}");
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(g.to_string().matches("stands past this end").count() >= 2, "{g}");
}

#[test]
fn an_open_chain_with_metal_on_both_sides_is_left_out_red() {
    let (mut s, _) = plate();
    // A second part body against the plate's front: the plate's front bottom edge then has metal
    // above it on both sides and air below on both, so no side reads as air.
    run(&mut s, "solid.box", json!({"length": 60, "width": 10, "height": 20, "corner": [0, -10, 0], "operation": "new", "body_name": "Block"}));
    let setup = run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 20, "part_bodies": ["Part", "Block"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let edge = front_bottom_edge(&s);
    let op = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(20.0, 0.0), "side": "outside", "open_chain": true}),
    );
    let notes = findings_of(&mut s, &op);
    assert!(notes.iter().any(|(k, t)| k == "pick_left_out" && t.contains("metal on both sides")), "{notes:?}");
}

/// From outside, with the bottom set below the floor inside a picked edge: an edge names no floor to
/// cut into, so nothing is cut there and it says to raise the bottom, for a floor closed in by walls
/// and for one open on three sides. At its floor each is cleared.
#[test]
fn from_outside_an_edge_whose_floor_is_over_the_bottom_is_left_out_and_said() {
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 15, "width": 50, "height": 15, "corner": [50, -5, 5], "operation": "cut", "targets": ["Part"]}));
    for (y, floor) in [(10.0, 15.0), (0.0, 5.0)] {
        let edge = level_edge_at(&s, y, floor);
        for (bottom, cut) in [(floor, true), (floor - 2.0, false)] {
            let mut kind = json!({"kind": "three_axis", "strategy": "adaptive2d", "faces": [edge], "passes": passes(20.0, bottom)});
            kind["optimal_load"] = json!(1.0);
            kind["from_outside"] = json!(true);
            let op = add_op(&mut s, &setup, kind);
            let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
            let found = g["generated"][0]["findings"].to_string();
            assert_eq!(found.contains("raise the bottom to that floor"), !cut, "edge at Y {y}, bottom {bottom}: {found}");
            let low = moves_of(&mut s, &op).iter().any(|m| m.to[2] < 20.0 - 1e-6 && !matches!(m.kind, MoveKind::Section { .. }));
            assert_eq!(low, cut, "edge at Y {y}, bottom {bottom}: {found}");
            // Else the next one says that this one was not made.
            run(&mut s, "cam.operation.delete", json!({"operation": op}));
        }
    }
}

/// Millimetres in an inch: the look-alike parts below are sized in inches.
const INCH: f64 = 25.4;

/// A setup round the design's one body, "Part", with .1 in of stock all round and on top.
fn inch_setup(s: &mut Session) -> String {
    run(s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let around = json!({"side": 0.1 * INCH, "top": 0.1 * INCH, "bottom": 0.0});
    run(s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": around}))["setup"].as_str().unwrap().to_string()
}

/// An open-chain contour of `edges` from the stock's top down to `bottom` (in), Outside.
fn open_contour(s: &mut Session, setup: &str, edges: &[String], top: f64, bottom: f64) -> String {
    let passes = passes(top * INCH, bottom * INCH);
    add_op(s, setup, json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "passes": passes, "side": "outside", "open_chain": true}))
}

#[test]
fn an_edge_name_reads_the_same_either_way_round() {
    let names: Vec<String> = ["A|B", "A|C", "A|C~2", "F1~2|F3", "F1|F3~2"].map(String::from).to_vec();
    assert_eq!(edge_named(&names, "A|B"), Some(0));
    assert_eq!(edge_named(&names, "B|A"), Some(0));
    assert_eq!(edge_named(&names, "C|A~2"), Some(2), "the number is the edge's");
    assert_eq!(edge_named(&names, "F1~2|F3"), Some(3), "as written comes first");
    assert_eq!(edge_named(&names, "F3|F1~2"), None, "two edges it could be");
    assert_eq!(edge_named(&names, "B|C"), None);
    // On a part: a contour finds its edge by the name turned round.
    let (mut s, setup) = plate();
    let edge = front_bottom_edge(&s);
    let (body, name) = parse_geometry_ref(&edge);
    let (a, b) = name.split_once('|').unwrap();
    let turned = format_geometry_ref(body.unwrap(), &format!("{b}|{a}"));
    let op = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "contour2d", "edges": [turned], "passes": passes(20.0, 0.0), "side": "outside", "open_chain": true}),
    );
    let notes = findings_of(&mut s, &op);
    assert!(!notes.iter().any(|(k, _)| k == "pick_left_out"), "{notes:?}");
    assert!(!cuts_at(&mut s, &op, 0.0).is_empty());
}

/// One straight edge picked at each end of a 3 x 1.5 x .5 in
/// block. Each end is cut on its own; the long sides are not.
#[test]
fn one_edge_picked_at_each_end_of_a_block_cuts_only_the_two_ends() {
    let mut s = Session::default();
    run(
        &mut s,
        "solid.box",
        json!({"length": 3.0 * INCH, "width": 1.5 * INCH, "height": 0.5 * INCH, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}),
    );
    let setup = inch_setup(&mut s);
    let ends = [0.0, 3.0 * INCH].map(|x| edge_where(&s, |p| p.z.abs() < 1e-9 && (p.x - x).abs() < 1e-9));
    let op = open_contour(&mut s, &setup, &ends, 0.5, 0.0);
    let notes = findings_of(&mut s, &op);
    assert!(!notes.iter().any(|(k, _)| k == "pick_left_out"), "{notes:?}");
    let c = cuts_at(&mut s, &op, 0.0);
    let r = 5.0;
    assert!(c.iter().any(|p| (p[0] + r).abs() < 1e-6) && c.iter().any(|p| (p[0] - 3.0 * INCH - r).abs() < 1e-6), "{c:?}");
    assert!(c.iter().all(|p| p[0] <= -r + 1e-6 || p[0] >= 3.0 * INCH + r - 1e-6), "nothing along the sides: {c:?}");
}

/// One bottom edge of a 6 x 4 x .5 in plate picked: that side is cut, 6 in and a run-out past the
/// stock at each end, never the 22 in all the way round.
#[test]
fn one_bottom_edge_of_a_plate_cuts_only_that_side() {
    let mut s = Session::default();
    run(
        &mut s,
        "solid.box",
        json!({"length": 6.0 * INCH, "width": 4.0 * INCH, "height": 0.5 * INCH, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}),
    );
    let setup = inch_setup(&mut s);
    let front = edge_where(&s, |p| p.z.abs() < 1e-9 && p.y.abs() < 1e-9);
    let op = open_contour(&mut s, &setup, &[front], 0.5, 0.0);
    let notes = findings_of(&mut s, &op);
    assert!(!notes.iter().any(|(k, _)| k == "pick_left_out"), "{notes:?}");
    let c = cuts_at(&mut s, &op, 0.0);
    assert!(!c.is_empty() && c.iter().all(|p| p[1] <= -5.0 + 1e-6), "only in front of the plate: {c:?}");
    let ends = c.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p[0]), hi.max(p[0])));
    // Past each end by the stock (.1 in), the tool's radius (5 mm) and 1 mm, no more.
    let past = 0.1 * INCH + 5.0 + 1.0;
    assert!(ends.0 <= 1e-6 && ends.0 >= -past - 1e-6 && ends.1 >= 6.0 * INCH - 1e-6 && ends.1 <= 6.0 * INCH + past + 1e-6, "{ends:?}");
}

/// Either edge of a bevel along the front of a 6 x 4 x .5 in plate, picked alone, is cut alone at its
/// own height: the lower one off the front wall, the upper one off the flat top's edge .1 in back.
#[test]
fn one_edge_of_a_bevel_cuts_only_along_the_bevel() {
    let mut s = Session::default();
    run(
        &mut s,
        "solid.box",
        json!({"length": 6.0 * INCH, "width": 4.0 * INCH, "height": 0.5 * INCH, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}),
    );
    run(&mut s, "solid.chamfer", json!({"edges": [[3.0 * INCH, 0, 0.5 * INCH]], "distance": 0.1 * INCH, "body": "Part"}));
    let setup = inch_setup(&mut s);
    for (y, z) in [(0.0, 0.4), (0.1, 0.5)] {
        let edge = edge_where(&s, |p| (p.z - z * INCH).abs() < 1e-6 && (p.y - y * INCH).abs() < 1e-6);
        let op = open_contour(&mut s, &setup, &[edge], 0.6, z);
        let notes = findings_of(&mut s, &op);
        assert!(!notes.iter().any(|(k, _)| k == "pick_left_out"), "{z}: {notes:?}");
        let c = cuts_at(&mut s, &op, z * INCH);
        assert!(!c.is_empty() && c.iter().all(|p| p[1] <= y * INCH - 5.0 + 1e-6), "{z}: only in front of the edge: {c:?}");
        let (lo, hi) = c.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p[0]), hi.max(p[0])));
        assert!(lo <= 1e-6 && hi >= 6.0 * INCH - 1e-6, "{z}: the whole edge: {lo} {hi}");
    }
}

/// A 2 x 1.5 x .5 in block, its corners rounded .375 and its
/// top edges rounded .125. Two of the arcs where the flat top runs into the radius are picked: the
/// metal is the same on both sides right beside them, so which way the radius falls away is read
/// further out, and only the two corners are cut.
#[test]
fn two_arcs_where_a_flat_top_runs_into_a_radius_are_cut_alone_on_the_outside() {
    let mut s = Session::default();
    let (l, w, h) = (2.0 * INCH, 1.5 * INCH, 0.5 * INCH);
    run(&mut s, "solid.box", json!({"length": l, "width": w, "height": h, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    let corners = json!([[0, 0, h / 2.0], [l, 0, h / 2.0], [l, w, h / 2.0], [0, w, h / 2.0]]);
    run(&mut s, "solid.fillet", json!({"edges": corners, "radius": 0.375 * INCH, "body": "Part"}));
    run(&mut s, "solid.fillet", json!({"edges": [[l / 2.0, 0, h]], "radius": 0.125 * INCH, "body": "Part", "tangent_chain": true}));
    let setup = inch_setup(&mut s);
    // The arcs at the left front and the right back corners, .25 in round their centres.
    let arc = |cx: f64, cy: f64| edge_where(&s, |p| (p.z - h).abs() < 1e-6 && ((p.x - cx).hypot(p.y - cy) - 0.25 * INCH).abs() < 1e-6);
    let (rx, ry) = (0.375 * INCH, 0.375 * INCH);
    let picks = [arc(rx, ry), arc(l - rx, w - ry)];
    let op = open_contour(&mut s, &setup, &picks, 0.6, 0.5);
    let notes = findings_of(&mut s, &op);
    assert!(!notes.iter().any(|(k, _)| k == "pick_left_out"), "{notes:?}");
    let c = cuts_at(&mut s, &op, h);
    assert!(!c.is_empty());
    // Outside: every point at least a tool radius off the arcs' centres' .25 in rounds, and
    // nothing at the other two corners.
    for p in &c {
        let off = (p[0] - rx).hypot(p[1] - ry).min((p[0] - l + rx).hypot(p[1] - w + ry));
        assert!(off >= 0.25 * INCH + 5.0 - 1e-6, "{p:?}");
    }
    assert!(!c.iter().any(|p| p[0] > l - rx && p[1] < ry) && !c.iter().any(|p| p[0] < rx && p[1] > w - ry), "{c:?}");
}

/// The floor of a pocket whose floor corner is rounded .0625 in: the metal rises on the wall side,
/// further out than the edge, so the tool goes on the floor side.
#[test]
fn an_edge_where_a_floor_runs_up_into_a_radius_is_cut_from_the_floor_side() {
    let mut s = Session::default();
    let (l, w, h) = (3.0 * INCH, 2.0 * INCH, 1.0 * INCH);
    run(&mut s, "solid.box", json!({"length": l, "width": w, "height": h, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    // A step .5 deep across the whole length of the front, 1 in wide.
    run(
        &mut s,
        "solid.box",
        json!({"length": l, "width": 1.0 * INCH, "height": 0.5 * INCH, "corner": [0, 0, 0.5 * INCH], "operation": "cut", "targets": ["Part"]}),
    );
    run(&mut s, "solid.fillet", json!({"edges": [[l / 2.0, 1.0 * INCH, 0.5 * INCH]], "radius": 0.0625 * INCH, "body": "Part"}));
    let setup = inch_setup(&mut s);
    let y = 0.9375 * INCH;
    let edge = edge_where(&s, |p| (p.z - 0.5 * INCH).abs() < 1e-6 && (p.y - y).abs() < 1e-6);
    let op = open_contour(&mut s, &setup, &[edge], 1.0, 0.5);
    let notes = findings_of(&mut s, &op);
    assert!(!notes.iter().any(|(k, _)| k == "pick_left_out"), "{notes:?}");
    let c = cuts_at(&mut s, &op, 0.5 * INCH);
    assert!(!c.is_empty() && c.iter().all(|p| p[1] <= y - 5.0 + 1e-6), "{c:?}");
}

/// Verify Vera on #577: a whole hole picked with an open run in one contour is cut inside the hole,
/// the run outside the plate, and the plate's whole outline from outside; Outside is each one's
/// air side. A hole picked alone the same. With Inside, the hole is cut and the outline is not.
#[test]
fn whole_loops_picked_with_open_chain_on_are_each_cut_on_their_own_air_side() {
    let mut s = Session::default();
    let (l, w, h, r) = (4.0 * INCH, 3.0 * INCH, 0.5 * INCH, 0.75 * INCH);
    run(&mut s, "solid.box", json!({"length": l, "width": w, "height": h, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.cylinder", json!({"radius": r, "height": h, "base": [l / 2.0, w / 2.0, 0], "operation": "cut", "targets": ["Part"]}));
    let setup = inch_setup(&mut s);
    let from_hole = |p: &[f64; 3]| (p[0] - l / 2.0).hypot(p[1] - w / 2.0);
    let low = |p: &Vec3| p.z.abs() < 1e-9;
    let hole = edge_where(&s, |p| low(p) && ((p.x - l / 2.0).hypot(p.y - w / 2.0) - r).abs() < 1e-6);
    let sides = [
        edge_where(&s, |p| low(p) && p.y.abs() < 1e-9),
        edge_where(&s, |p| low(p) && (p.x - l).abs() < 1e-9),
        edge_where(&s, |p| low(p) && (p.y - w).abs() < 1e-9),
        edge_where(&s, |p| low(p) && p.x.abs() < 1e-9),
    ];
    let mut cut = |edges: &[&String], side: &str| {
        let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "passes": passes(h, 0.0), "side": side, "open_chain": true});
        let op = add_op(&mut s, &setup, kind);
        let found = findings_of(&mut s, &op);
        let left_out = found.iter().filter(|(k, _)| k == "pick_left_out" || k == "part_blocked").count();
        let cuts = cuts_at(&mut s, &op, 0.0);
        for p in &cuts {
            let outside = p[0] < -5.0 + 1e-6 || p[0] > l + 5.0 - 1e-6 || p[1] < -5.0 + 1e-6 || p[1] > w + 5.0 - 1e-6;
            assert!(from_hole(p) <= r - 5.0 + 1e-6 || outside, "in the part at {p:?}");
        }
        (cuts.iter().any(|p| from_hole(p) < r), cuts.iter().any(|p| p[1] < 0.0), cuts.iter().any(|p| p[1] > w), left_out)
    };
    let all: Vec<&String> = sides.iter().chain([&hole]).collect();
    assert_eq!(cut(&[&hole, &sides[0]], "outside"), (true, true, false, 0), "the hole and one side");
    assert_eq!(cut(&[&hole], "outside"), (true, false, false, 0), "the hole alone");
    assert_eq!(cut(&all, "outside"), (true, true, true, 0), "the hole and the whole outline");
    assert_eq!(cut(&all, "inside"), (true, false, false, 1), "inside: the part stands in the outline's way, in red");
}

/// An angle probe that is not the first operation its setup runs carries a red finding naming
/// the one before it, kept toolpath or not; moved first, it doesn't (Verify Vera on #330).
#[test]
fn an_angle_probe_after_another_operation_is_said_in_red_until_it_runs_first() {
    let (mut s, setup) = plate();
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let east = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 60.0).abs() < 1e-9));
    let probe_op = |s: &mut Session, probe: &str| -> String {
        run(
            s,
            "cam.operation.create",
            json!({"setup": setup, "tool": "P", "kind": {"kind": "three_axis", "strategy": "probe", "probe": probe, "target": [east.clone()]},
                   "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"}),
        )["operation"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let side = probe_op(&mut s, "surface_x");
    let angle = probe_op(&mut s, "angle_x");
    let side_name = s.doc.manufacture.find_operation(&side).map(|(si, oi)| s.doc.manufacture.setups[si].operations[oi].name.clone()).unwrap();
    let findings = |s: &mut Session| -> Vec<Finding> {
        let g = run(s, "cam.operation.generate", json!({"operation": angle}));
        serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap()
    };
    let not_first = |f: &[Finding]| f.iter().filter(|f| matches!(&f.kind, FindingKind::AngleProbeNotFirst { .. })).cloned().collect::<Vec<_>>();
    let f = not_first(&findings(&mut s));
    assert!(matches!(&f[..], [Finding { kind: FindingKind::AngleProbeNotFirst { before }, .. }] if *before == side_name), "{f:?}");
    assert!(f[0].kind.holds_post());
    // The kept toolpath says it too when handed out again.
    assert_eq!(not_first(&findings(&mut s)).len(), 1);
    // Dragged before the side probe: nothing to say, though the toolpath is kept.
    run(&mut s, "cam.operation.move", json!({"operation": angle, "before": side}));
    assert!(not_first(&findings(&mut s)).is_empty());
    // The side probe after it is never named.
    let g = run(&mut s, "cam.operation.generate", json!({"operation": side}));
    let f: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
    assert!(not_first(&f).is_empty(), "{f:?}");
}

/// Fusion comparison part 8's circles: the edge between a straight cylinder and the radius above
/// it borders no flat face. It is level, so it is cut at its own height, Open chain on or off.
#[test]
fn a_circle_between_a_cylinder_and_a_radius_is_cut_round_at_its_own_height() {
    let mut s = Session::default();
    run(&mut s, "solid.cylinder", json!({"radius": 0.5 * INCH, "height": 1.0 * INCH, "base": [0, 0, 0], "body_name": "Part"}));
    run(&mut s, "solid.fillet", json!({"edges": [[0.5 * INCH, 0, 1.0 * INCH]], "radius": 0.125 * INCH, "body": "Part"}));
    let setup = inch_setup(&mut s);
    let z = 0.875 * INCH;
    let edge = edge_where(&s, |p| (p.z - z).abs() < 1e-6);
    for open in [true, false] {
        let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge.clone()], "passes": passes(1.0 * INCH, z),
                          "side": "outside", "open_chain": open});
        let op = add_op(&mut s, &setup, kind);
        let notes = findings_of(&mut s, &op);
        assert!(!notes.iter().any(|(k, _)| k == "pick_left_out" || k == "not_made"), "{notes:?}");
        let c = cuts_at(&mut s, &op, z);
        assert!(!c.is_empty() && c.iter().all(|p| (p[0].hypot(p[1]) - 0.5 * INCH - 5.0).abs() < 1e-6), "{c:?}");
    }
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
    assert!(m["part_bottom"].as_f64().unwrap().abs() < 1e-9);
    assert!((m["stock_top"].as_f64().unwrap() - 21.0).abs() < 1e-9);
    assert!(m["stock_bottom"].as_f64().unwrap().abs() < 1e-9);
    assert!(refused(&mut s, "cam.geometry.measure", json!({"setup": setup, "refs": ["Part::no such face"]})).contains("no such face"));
    assert!(refused(&mut s, "cam.geometry.measure", json!({"setup": setup, "refs": ["Nobody::F1"]})).contains("Nobody"));
}

/// Why `op` got no toolpath: Generate never refuses an operation, it gives an empty toolpath
/// carrying a [`FindingKind::NotMade`] (George, 2026-12-08).
pub(crate) fn not_generated(s: &mut Session, op: &str) -> String {
    let made = run(s, "cam.operation.generate", json!({"operation": op}));
    assert_eq!(made["failed"], json!([]), "{made}");
    assert_eq!(made["generated"][0]["stats"]["moves"], 0, "{made}");
    let t: Toolpath = serde_json::from_value(run(s, "cam.toolpath", json!({"operation": op}))["toolpath"].clone()).unwrap();
    assert!(t.moves.is_empty());
    t.findings
        .iter()
        .find_map(|f| match &f.kind {
            FindingKind::NotMade { why, .. } => Some(why.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no NotMade finding in {:?}", t.findings))
}

#[test]
fn an_operation_nothing_can_be_made_for_gives_an_empty_toolpath_saying_why() {
    let (mut s, setup) = plate();
    let hole = hole_face(&s);
    // A pocket on a hole wall is not a floor: the pick is left out, red, and nothing is cut
    // (George's go-through rule), never a refusal.
    let wall = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [hole], "passes": passes(20.0, 15.0)}));
    let found = findings_of(&mut s, &wall);
    assert!(found.iter().any(|(k, why)| k == "pick_left_out" && why.contains("not a flat face")), "{found:?}");
    assert!(found.iter().any(|(k, _)| k == "not_made"), "{found:?}");
    run(&mut s, "cam.operation.update", json!({"operation": wall, "suppressed": true}));
    // A strategy not written yet cuts nothing and says so, by name.
    let bad = add_op(&mut s, &setup, json!({"kind": "multi_axis", "strategy": "multi_axis_contour", "edges": []}));
    let face = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    assert!(not_generated(&mut s, &bad).contains("multi-axis"));
    // A setup's generate makes both: nothing failed, the bad one empty with its finding.
    let g = run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    assert_eq!(g["failed"], json!([]), "{g}");
    assert_eq!(g["generated"][0]["operation"], json!(bad));
    assert_eq!(g["generated"][0]["findings"][0]["kind"], "not_made", "{g}");
    assert_eq!(g["generated"][1]["operation"], json!(face));
    // Asking for no operation, or two things at once, is still a mistake in the call.
    assert!(refused(&mut s, "cam.operation.generate", json!({})).contains("exactly one"));
    assert!(refused(&mut s, "cam.operation.generate", json!({"operation": face, "setup": setup})).contains("exactly one"));
    // The post and simulation get every toolpath, the empty one too, in order: its finding
    // warns there.
    let all = setup_toolpaths(&mut s, &setup).unwrap();
    assert_eq!(all.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(), vec![bad.clone(), face.clone()]);
    assert!(all[0].1.moves.is_empty() && all[0].1.findings[0].kind.holds_post());
    // Its finding is drawn at its spot; only the face has paths.
    let shown = shown_toolpaths(&s);
    assert_eq!(shown.len(), 2);
    let empty = shown.iter().find(|t| t.operation == bad).unwrap();
    assert!(empty.paths.is_empty() && matches!(empty.findings[0].kind, FindingKind::NotMade { .. }));
    let faced = shown.iter().find(|t| t.operation == face).unwrap();
    assert!(faced.paths.iter().any(|p| p.rapid) && faced.paths.iter().any(|p| !p.rapid));
    // A tool taken out of the program: still a toolpath, saying so.
    let (si, oi) = s.doc.manufacture.find_operation(&face).unwrap();
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[si].operations[oi].tool = "T9".into();
    assert!(not_generated(&mut s, &face).contains("not in the program"));
}

#[test]
fn a_setups_toolpaths_key_is_set_once_all_are_made_and_changes_with_any_of_them() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let face = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    let pocket = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    assert_eq!(setup_toolpaths_key(&s, &setup), None, "nothing made yet");
    run(&mut s, "cam.operation.generate", json!({"operation": face}));
    assert_eq!(setup_toolpaths_key(&s, &setup), None, "the pocket is not made yet");
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let made = setup_toolpaths_key(&s, &setup).expect("all made");
    // Asked again with nothing changed, and a generate that reuses them: the same.
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    assert_eq!(setup_toolpaths_key(&s, &setup), Some(made));
    // An edit puts it out of date until made again, then it is a new key.
    run(
        &mut s,
        "cam.operation.update",
        json!({"operation": pocket, "kind": {"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 16.0)}}),
    );
    assert_eq!(setup_toolpaths_key(&s, &setup), None);
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let again = setup_toolpaths_key(&s, &setup).expect("made again");
    assert_ne!(again, made);
    // Suppressing one leaves the other's: a new key at once.
    run(&mut s, "cam.operation.update", json!({"operation": face, "suppressed": true}));
    assert!(setup_toolpaths_key(&s, &setup).is_some_and(|k| k != again));
    assert_eq!(setup_toolpaths_key(&s, "no such setup"), None);
}

pub(crate) fn mv(kind: MoveKind, to: [f64; 3]) -> Move {
    Move { role: solidcraft_doc::manufacture::model::MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed: 600.0 }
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
        control_profile: None,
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
fn a_slot_runs_along_a_picked_straight_edge_and_a_curved_one_is_left_out() {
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
    let found = findings_of(&mut s, &curved);
    assert!(found.iter().any(|(k, why)| k == "pick_left_out" && why.contains("curved")), "{found:?}");
    assert!(moves_of(&mut s, &curved).is_empty());
}

#[test]
fn engraving_is_made_by_its_own_crate_and_counted_by_its_strokes() {
    let (mut s, setup) = plate();
    let engrave = json!({"kind": "three_axis", "strategy": "engrave", "content": {"content": "text", "text": "I"}, "start": [5.0, 5.0], "top": 20.0,
        "face": null, "height": 4.0, "depth": 0.2, "angle": 0.0, "clearance": 2.0, "sharp_corners": false});
    let op = add_op(&mut s, &setup, engrave);
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let stats = &g["generated"][0]["stats"];
    // An "I" is cut at 0.2 deep below the face at 20. The stock left stands 1 over that face, and
    // the heights are lifted over it: the retract .2 in (26.08), the clearance .2 in more.
    assert!((stats["z_min"].as_f64().unwrap() - 19.8).abs() < 1e-9, "{stats}");
    assert!((stats["z_max"].as_f64().unwrap() - (21.0 + 2.0 * 5.08)).abs() < 1e-9, "{stats}");
    assert!(stats["cutting_length"].as_f64().unwrap() > 0.2);
    assert!(shown_toolpaths(&s).iter().any(|t| t.operation == op && t.paths.iter().any(|p| !p.rapid)));
}

/// A 3+2 operation tilted to come at the plate's front face (y = 0) from -Y: plane X is the
/// design's X, plane Y the design's Z, plane Z the design's -Y.
pub(crate) fn front_plane() -> Value {
    json!({"origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, -1.0, 0.0]})
}

pub(crate) fn positional(strategy: Value) -> Value {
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

    // Geometry level to the WCS but not to the plane is left out, red, and nothing is cut: the
    // pocket floor faces +Z, and the left bottom edge runs along Y (the plane's tool axis).
    let floor = floor_face(&s);
    let pocket = add_op(&mut s, &setup, positional(json!({"strategy": "pocket2d", "faces": [floor], "passes": passes(0.0, -5.0)})));
    let found = findings_of(&mut s, &pocket);
    assert!(found.iter().any(|(k, why)| k == "pick_left_out" && why.contains("does not face up the tool axis")), "{found:?}");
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
    // A contour's edges are read as joined loops: when they can't be, the whole op cuts nothing.
    let found = findings_of(&mut s, &contour);
    assert!(matches!(&found[..], [(k, why)] if k == "not_made" && why.contains("not level")), "{found:?}");
}

/// The strategy's own toolpath kept for `op`, as stored.
fn raw_of(s: &Session, op: &str) -> Arc<Toolpath> {
    store().iter().find(|e| e.session == s.uid && e.operation == op).map(|e| e.raw.clone()).expect("a kept toolpath")
}

#[test]
fn a_change_of_hand_edits_alone_runs_them_again_without_the_strategy() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let first = run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0].clone();
    let raw = raw_of(&s, &op);
    let pass = run(&mut s, "cam.toolpath.passes", json!({"operation": op}))["passes"][0].clone();
    let edit = run(&mut s, "cam.toolpath.edit.add", json!({"operation": op, "edit": {"edit": "reverse", "pass": pass}}))["edit"].clone();
    // The edit alone makes the toolpath out of date.
    assert!(refused(&mut s, "cam.toolpath", json!({"operation": op})).contains("generate it first"));
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0].clone();
    assert_eq!(g["reused"], json!(false));
    assert_eq!(g["edits"], json!(1));
    // The strategy did not run again: the same kept toolpath underneath.
    assert!(Arc::ptr_eq(&raw, &raw_of(&s, &op)));
    run(&mut s, "cam.toolpath.edit.update", json!({"operation": op, "edit": edit, "on": false}));
    let off = run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0].clone();
    assert_eq!((off["edits"].clone(), stats(&off)), (json!(0), stats(&first)));
    assert!(Arc::ptr_eq(&raw, &raw_of(&s, &op)));
    // Undo to before the edit was added: the unedited toolpath, still current.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let back = run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0].clone();
    assert_eq!(back["edits"], json!(0));
    assert_eq!(stats(&back), stats(&first));
    assert_eq!(back["reused"], json!(true), "{back}");
}

/// A 3D adaptive roughing operation over a 30 x 30 block with a 10 x 10 boss 6 high on it.
fn boss_rough(rest: bool) -> Value {
    json!({"kind": "three_axis", "strategy": "adaptive3d", "faces": [], "optimal_load": 2.0, "tolerance": 0.1, "rest": rest,
           "passes": {"top": 17.0, "bottom": 11.0, "stepdown": 3.0, "stepover": 4.0, "radial_stock_to_leave": 0.0,
                      "axial_stock_to_leave": 0.0, "clearance_height": 30.0, "retract_height": 22.0, "ramp_angle": null, "lead_radius": 0.0}})
}

fn boss() -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 30, "width": 30, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 6, "corner": [10, 10, 10], "operation": "join", "targets": ["Part"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    (s, setup)
}

/// A plate of `size` with a mm-scale block round it, both roughings of its outside as `kind`
/// makes them, the second resting on the first: the length each cuts and what the second says.
fn roughed_twice(size: [f64; 3], round: Value, kind: impl Fn(bool) -> Value) -> (Session, [f64; 2], Vec<String>) {
    let mut s = Session::default();
    run(
        &mut s,
        "solid.box",
        json!({"length": size[0], "width": size[1], "height": size[2], "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}),
    );
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": round}))["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let first = add_op(&mut s, &setup, kind(false));
    run(&mut s, "cam.operation.generate", json!({"operation": first}));
    let once = cut_length(&moves_of(&mut s, &first));
    let rest = add_op(&mut s, &setup, kind(true));
    run(&mut s, "cam.operation.generate", json!({"operation": rest}));
    let made = run(&mut s, "cam.toolpath", json!({"operation": rest}))["toolpath"].clone();
    let moves: Vec<Move> = serde_json::from_value(made["moves"].clone()).unwrap();
    let findings: Vec<Finding> = serde_json::from_value(made["findings"].clone()).unwrap();
    let said = findings.into_iter().filter_map(|f| if let FindingKind::Note { text, .. } = f.kind { Some(text) } else { None }).collect();
    (s, [once, cut_length(&moves)], said)
}

/// The grids of the stocks kept for `s` (`None`: the usual one).
fn cells_kept(s: &Session) -> Vec<Option<f64>> {
    stocks().iter().filter(|e| e.session == s.uid).map(|e| e.options.cell).collect()
}

/// A plate big enough that the usual grid can't tell its finished outside from stock left on it.
const BIG_PLATE: [f64; 3] = [240.0, 230.0, 10.0];

/// The rest stops over the floor the first one left round the part.
fn big_plate_rough(rest: bool) -> Value {
    let mut op = boss_rough(rest);
    op["passes"]["top"] = json!(10.0);
    op["passes"]["bottom"] = json!(if rest { 5.0 } else { 4.0 });
    op
}

/// Rest roughing after a roughing that finished the outside of a big plate leaves it alone. The
/// usual grid of so big a stock is too coarse to tell the finished wall from stock left on it: it was
/// gone round again in the air. What there is to cut is read from a finer stock of its own.
#[test]
fn rest_roughing_does_not_go_round_the_finished_outside_of_a_big_plate_again() {
    let (s, [once, again], said) = roughed_twice(BIG_PLATE, json!({"side": 4.0, "top": 0.0, "bottom": 0.0}), big_plate_rough);
    assert!(once > 900.0, "{once}");
    assert!(again < 1.0, "{again} of {once} mm cut again");
    assert!(!said.iter().any(|t| t == WALLS_AGAIN), "{said:?}");
    let cells = cells_kept(&s);
    assert!(matches!(cells[..], [None, Some(c)] if c > 0.3 && c < 0.36), "{cells:?}");
}

/// Where the finer stock can't be made, the walls are gone round again as the usual one shows
/// them, and that is said.
#[test]
fn a_finer_stock_that_cannot_be_made_goes_round_the_walls_and_says_so() {
    FINER_REFUSED.with(|f| f.set(true));
    let (s, [once, again], said) = roughed_twice(BIG_PLATE, json!({"side": 4.0, "top": 0.0, "bottom": 0.0}), big_plate_rough);
    FINER_REFUSED.with(|f| f.set(false));
    // Round the outside once at each of its two depths.
    assert!(again > 1800.0, "{again} after {once}");
    assert_eq!(said.iter().filter(|t| *t == WALLS_AGAIN).count(), 1, "{said:?}");
    assert_eq!(cells_kept(&s), vec![None]);
}

/// In a tilted view a far smaller stock is too coarse.
#[test]
fn a_tilted_rest_roughing_leaves_finished_walls_alone_too() {
    let (sin, cos) = 10.0_f64.to_radians().sin_cos();
    let kind = |tolerance: f64| {
        move |rest: bool| {
            let mut op = boss_rough(rest);
            op.as_object_mut().unwrap().remove("kind");
            op["tolerance"] = json!(tolerance);
            op["passes"]["top"] = json!(10.0);
            // Not much over the floor before: the walls lean, and .2 mm of them stands 1 mm up.
            op["passes"]["bottom"] = json!(if rest { 4.5 } else { 4.0 });
            op["passes"]["clearance_height"] = json!(60.0);
            op["passes"]["retract_height"] = json!(50.0);
            json!({"kind": "positional", "origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, -sin, cos], "strategy": op})
        }
    };
    let round = || json!({"side": 4.0, "top": 0.0, "bottom": 0.0});
    let (s, [once, again], said) = roughed_twice([100.0, 90.0, 10.0], round(), kind(0.1));
    assert!(once > 100.0, "{once}");
    assert!(again < 0.02 * once, "{again} of {once} mm cut again");
    assert!(!said.iter().any(|t| t == WALLS_AGAIN), "{said:?}");
    assert!(matches!(cells_kept(&s)[..], [None, Some(c)] if c > 0.1 && c < 0.16), "{:?}", cells_kept(&s));
    // At a tolerance this coarse no grid tells: as before, and said.
    let (s, _, said) = roughed_twice([100.0, 90.0, 10.0], round(), kind(0.4));
    assert_eq!(said.iter().filter(|t| *t == WALLS_AGAIN).count(), 1, "{said:?}");
    assert_eq!(cells_kept(&s), vec![None]);
}

/// A part whose walls the usual stock tells already reads that one alone.
#[test]
fn a_small_part_reads_the_usual_stock_alone() {
    let (mut s, setup) = boss();
    add_op(&mut s, &setup, boss_rough(false));
    let rest = add_op(&mut s, &setup, boss_rough(true));
    run(&mut s, "cam.operation.generate", json!({"operation": rest}));
    assert_eq!(cells_kept(&s), vec![None]);
}

/// Stock left on one wall of a big plate is cut, that wall alone, the same on any number of cores.
#[test]
fn stock_left_on_one_wall_of_a_big_plate_is_cut_and_the_other_walls_are_not() {
    let made = |cores: usize| {
        solidcraft_cam_par::with_threads(cores, || {
            let mut s = Session::default();
            for (name, length) in [("Part", 240.0), ("Wide", 240.76)] {
                run(
                    &mut s,
                    "solid.box",
                    json!({"length": length, "width": 230, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": name}),
                );
            }
            run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
            let about = json!({"side": 4.0, "top": 0.0, "bottom": 0.0});
            let one = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Wide"], "stock_around": about}));
            let one = one["setup"].as_str().unwrap().to_string();
            add_op(&mut s, &one, big_plate_rough(false));
            let from = json!({"op_number": 20, "part_bodies": ["Part"], "stock": {"kind": "from_setup", "setup": one}});
            let two = run(&mut s, "cam.setup.create", from)["setup"].as_str().unwrap().to_string();
            let rest = add_op(&mut s, &two, big_plate_rough(true));
            run(&mut s, "cam.operation.generate", json!({"operation": rest}));
            (moves_of(&mut s, &rest), s.doc.manufacture.setups[1].wcs.origin)
        })
    };
    let (moves, origin) = made(1);
    assert!(moves == made(4).0, "other moves on 4 cores");
    let cuts: Vec<[f64; 3]> = moves.iter().filter(|m| !matches!(m.kind, MoveKind::Rapid)).map(|m| m.to).collect();
    assert!(cut_length(&moves) > 2.0 * 230.0, "the stock left is cut at every level: {}", cut_length(&moves));
    // The tool, 5 mm in radius, stays at the wall at x = 240.
    let away = cuts.iter().filter(|p| p[0] + origin[0] < 240.0).count();
    assert_eq!(away, 0, "{origin:?} {:?}", cuts.iter().find(|p| p[0] + origin[0] < 240.0));
}

fn cut_length(moves: &[Move]) -> f64 {
    let mut at: Option<[f64; 3]> = None;
    let mut n = 0.0;
    for m in moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        if let Some(p) = at
            && !matches!(m.kind, MoveKind::Rapid)
        {
            n += ((m.to[0] - p[0]).powi(2) + (m.to[1] - p[1]).powi(2) + (m.to[2] - p[2]).powi(2)).sqrt();
        }
        at = Some(m.to);
    }
    n
}

#[test]
fn a_3d_strategy_is_made_by_the_3d_entry_and_rest_roughing_starts_from_the_stock_left() {
    let (mut s, setup) = boss();
    let first = add_op(&mut s, &setup, boss_rough(false));
    run(&mut s, "cam.operation.generate", json!({"operation": first}));
    let full = cut_length(&moves_of(&mut s, &first));
    assert!(full > 50.0, "the roughing cuts: {full}");
    // The same roughing again, resting on what the first left: next to nothing to cut (the
    // floor skin the conservative stock shows over a floor already cut is skipped).
    let rest = add_op(&mut s, &setup, boss_rough(true));
    run(&mut s, "cam.operation.generate", json!({"operation": rest}));
    let again = cut_length(&moves_of(&mut s, &rest));
    assert!(again < 0.05 * full, "rest {again} vs full {full}");
    // A rest after a shallower roughing still cuts the levels below it.
    let mut shallow = boss_rough(false);
    shallow["passes"]["bottom"] = json!(14.0);
    run(&mut s, "cam.operation.update", json!({"operation": first, "kind": shallow}));
    run(&mut s, "cam.operation.generate", json!({"operation": rest, "dependents": false}));
    let below = cut_length(&moves_of(&mut s, &rest));
    assert!(below > 0.1 * full && below < full, "rest {below} vs full {full}");
    // Only the rest operation reads the stock left.
    let (si, oi) = s.doc.manufacture.find_operation(&rest).unwrap();
    assert!(rest_chain(&s.doc.manufacture, si, oi).is_some());
    let (_, fi) = s.doc.manufacture.find_operation(&first).unwrap();
    assert!(rest_chain(&s.doc.manufacture, si, fi).is_none());
}

/// With only probing, a stop and an operation that is off before it, rest roughing is the first to
/// cut: made as if it came first, in from outside the stock.
#[test]
fn rest_roughing_after_ones_that_cut_nothing_is_made_as_if_it_came_first() {
    let alone = {
        let (mut s, setup) = boss();
        let rest = add_op(&mut s, &setup, boss_rough(true));
        run(&mut s, "cam.operation.generate", json!({"operation": rest}));
        moves_of(&mut s, &rest)
    };
    let (mut s, setup) = boss();
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let top = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 16.0).abs() < 1e-9));
    add_op_with(&mut s, &setup, "P", json!({"kind": "three_axis", "strategy": "probe", "probe": "surface_z", "target": [top]}));
    let stop = json!({"kind": "three_axis", "strategy": "manual_nc", "action": "stop"});
    run(&mut s, "cam.operation.create", json!({"setup": setup, "tool": "", "kind": stop, "spindle_rpm": 0.0, "cutting_feed": 0.0, "plunge_feed": 0.0}));
    let off = add_op(&mut s, &setup, boss_rough(false));
    run(&mut s, "cam.operation.update", json!({"operation": off, "suppressed": true}));
    let rest = add_op(&mut s, &setup, boss_rough(true));
    run(&mut s, "cam.operation.generate", json!({"operation": rest}));
    assert!(moves_of(&mut s, &rest) == alone, "other moves than with nothing before it");
    // On again, it cuts first: the rest is made again, from what it leaves.
    run(&mut s, "cam.operation.update", json!({"operation": off, "suppressed": false}));
    run(&mut s, "cam.operation.generate", json!({"operation": rest}));
    let (left, full) = (cut_length(&moves_of(&mut s, &rest)), cut_length(&alone));
    assert!(left < 0.05 * full, "rest {left} vs full {full}");
}

/// A 60 x 60 x 20 block with a 30 mm bore through its middle, roughed from a 64 x 64 x 21
/// block of the design (body "Blank") after the commands `blank`, or with none from box stock of
/// that size.
fn bored_from(blank: Option<&[(&str, Value)]>) -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 60, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.cylinder", json!({"radius": 15, "height": 20, "base": [30, 30, 0], "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}));
    let mut setup = json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}});
    if let Some(cuts) = blank {
        run(&mut s, "solid.box", json!({"length": 64, "width": 64, "height": 21, "corner": [-2, -2, 0], "operation": "new", "body_name": "Blank"}));
        for (command, params) in cuts {
            run(&mut s, command, params.clone());
        }
        setup = json!({"op_number": 10, "part_bodies": ["Part"], "stock": {"kind": "body", "body": "Blank"}});
    }
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let setup = run(&mut s, "cam.setup.create", setup)["setup"].as_str().unwrap().to_string();
    (s, setup)
}

/// 3D Adaptive over [`bored_from`]'s part, ramping in.
fn bored_rough(rest: bool) -> Value {
    json!({"kind": "three_axis", "strategy": "adaptive3d", "faces": [], "optimal_load": 2.0, "tolerance": 0.1, "rest": rest,
           "passes": {"top": 21.0, "bottom": 0.5, "stepdown": 7.0, "stepover": 4.0, "radial_stock_to_leave": 0.5,
                      "axial_stock_to_leave": 0.2, "clearance_height": 35.0, "retract_height": 26.0, "ramp_angle": 3f64.to_radians(), "lead_radius": 0.0}})
}

/// The toolpath `op` generates, and what it comes to: mm cut, lifts to the clearance or retract
/// height, and minutes of feeding.
fn roughed(s: &mut Session, setup: &str, rest: bool) -> (Toolpath, f64, usize, f64) {
    let op = add_op(s, setup, bored_rough(rest));
    run(s, "cam.operation.generate", json!({"operation": op}));
    let made = run(s, "cam.toolpath", json!({"operation": op}));
    let t: Toolpath = serde_json::from_value(made["toolpath"].clone()).unwrap();
    let (mut lifts, mut minutes, mut last) = (0, 0.0, t.moves[0].to);
    for m in &t.moves {
        lifts += usize::from(last[2] < 26.0 - 1e-6 && m.to[2] >= 26.0 - 1e-6);
        if !matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. }) && m.feed > 0.0 {
            minutes += (0..3).map(|k| (m.to[k] - last[k]).powi(2)).sum::<f64>().sqrt() / m.feed;
        }
        last = m.to;
    }
    let mm = cut_length(&t.moves);
    (t, mm, lifts, minutes)
}

fn straight_into_stock(t: &Toolpath) -> bool {
    t.findings.iter().any(|f| matches!(f.kind, FindingKind::StraightIntoStock { .. }))
}

fn same_moves(a: &Toolpath, b: &Toolpath) -> bool {
    a.moves.len() == b.moves.len() && a.moves.iter().zip(&b.moves).all(|(a, b)| a.to == b.to && a.kind == b.kind && a.feed == b.feed)
}

/// Bill's plate (2026-12-24): the stock body was drilled already, and the first 3D Adaptive of the
/// setup helixed down through the hole as if it were solid.
#[test]
fn a_first_3d_adaptive_from_a_predrilled_stock_body_leaves_its_hole_alone() {
    let drilled = [("solid.cylinder", json!({"radius": 11, "height": 21, "base": [30, 30, 0], "axis": [0, 0, 1], "operation": "cut", "targets": ["Blank"]}))];
    let (mut s, setup) = bored_from(Some(&drilled));
    let (rest, rest_mm, rest_lifts, _) = roughed(&mut s, &setup, true);
    // Rest off roughs the whole block as before: the same path as from the box round the part.
    let (off, off_mm, off_lifts, _) = roughed(&mut s, &setup, false);
    let (mut boxed, boxed_setup) = bored_from(None);
    let (block, ..) = roughed(&mut boxed, &boxed_setup, false);
    assert!(!straight_into_stock(&rest), "{:?}", rest.findings);
    // Nothing is cut with the whole tool (radius 5) inside the hole (radius 11).
    let in_the_hole = |t: &Toolpath| {
        let mut last = t.moves[0].to;
        let mut mm = 0.0;
        for m in &t.moves {
            let r = |p: [f64; 3]| (p[0] - 30.0).hypot(p[1] - 30.0);
            if !matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. }) && r(last) < 5.0 && r(m.to) < 5.0 {
                mm += (m.to[0] - last[0]).hypot(m.to[1] - last[1]);
            }
            last = m.to;
        }
        mm
    };
    assert!(!straight_into_stock(&off), "{:?}", off.findings);
    assert!(same_moves(&off, &block), "rest off goes another way than from box stock");
    assert!(in_the_hole(&off) > 20.0, "the whole block is helixed into: {}", in_the_hole(&off));
    assert!(in_the_hole(&rest) < 1.0, "cut in the air of the hole: {}", in_the_hole(&rest));
    assert!(rest_mm < off_mm && rest_lifts <= off_lifts, "{rest_mm} mm, {rest_lifts} lifts against {off_mm} mm, {off_lifts} lifts");
}

/// A casting: its corners rounded, its bore cored halfway down from the top.
#[test]
fn a_first_3d_adaptive_from_a_cored_casting_reads_its_real_outline() {
    let cast = [
        ("solid.cylinder", json!({"radius": 43, "height": 21, "base": [30, 30, 0], "axis": [0, 0, 1], "operation": "intersect", "targets": ["Blank"]})),
        ("solid.cylinder", json!({"radius": 11, "height": 12, "base": [30, 30, 9], "axis": [0, 0, 1], "operation": "cut", "targets": ["Blank"]})),
    ];
    let (mut s, setup) = bored_from(Some(&cast));
    let (rest, rest_mm, _, rest_min) = roughed(&mut s, &setup, true);
    let (off, off_mm, _, off_min) = roughed(&mut s, &setup, false);
    assert!(!straight_into_stock(&rest), "{:?}", rest.findings);
    assert!(!straight_into_stock(&off), "{:?}", off.findings);
    assert!(rest_min < off_min, "{rest_min} min, {rest_mm} mm against {off_min} min, {off_mm} mm");
    // The core's bottom is solid under z 9: the levels below it are still cut out to the bore.
    let deepest = rest.moves.iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
    assert!(deepest < 1.0, "{deepest}");
}

/// A stock body that can't be read (a mesh with a triangle of its top missing) is roughed as the box
/// around it, rest on or off, and a note says so where its shape was asked for.
#[test]
fn a_first_3d_adaptive_from_a_stock_body_that_can_t_be_read_roughs_its_box() {
    let (lo, hi) = ([-2.0, -2.0, 0.0], [62.0, 62.0, 21.0]);
    let at = |x: usize, y: usize, z: usize| Vec3::new([lo[0], hi[0]][x], [lo[1], hi[1]][y], [lo[2], hi[2]][z]);
    let corners: Vec<_> = (0..8).map(|k| at(k & 1, k >> 1 & 1, k >> 2)).collect();
    let closed = [[0, 2, 1], [1, 2, 3], [0, 1, 4], [1, 5, 4], [1, 3, 5], [3, 7, 5], [3, 2, 7], [2, 6, 7], [2, 0, 6], [0, 4, 6], [4, 5, 6], [5, 7, 6]];
    let open = solidcraft_kernel::mesh_body(&corners, &closed[..11]).unwrap();
    let (mut s, setup) = bored_from(Some(&[]));
    let last = s.model.results.last_mut().unwrap();
    let mut state = (*last.state).clone();
    let blank = state.bodies.iter_mut().find(|b| b.name == "Blank").unwrap();
    *blank = solidcraft_doc::ModelBody::new("Blank".into(), open, last.id);
    last.state = Arc::new(state);
    let (mut boxed, boxed_setup) = bored_from(None);
    for rest in [true, false] {
        let (got, ..) = roughed(&mut s, &setup, rest);
        let (plain, ..) = roughed(&mut boxed, &boxed_setup, rest);
        assert!(same_moves(&got, &plain), "rest {rest}: {} moves against {}", got.moves.len(), plain.moves.len());
        let said = got.findings.iter().any(|f| format!("{:?}", f.kind).contains("The box around the stock body was roughed"));
        assert_eq!(said, rest, "rest {rest}: {:?}", got.findings);
    }
}

/// A stock body that is a plain box is roughed as that box, rest on or off, move for move.
#[test]
fn a_first_3d_adaptive_from_a_plain_box_body_is_the_one_from_box_stock() {
    for rest in [true, false] {
        let (mut body, body_setup) = bored_from(Some(&[]));
        let (mut boxed, boxed_setup) = bored_from(None);
        let (a, ..) = roughed(&mut body, &body_setup, rest);
        let (b, ..) = roughed(&mut boxed, &boxed_setup, rest);
        assert!(same_moves(&a, &b), "rest {rest}: {} moves against {}", a.moves.len(), b.moves.len());
    }
}

#[test]
fn a_rest_toolpath_is_made_again_when_an_operation_before_it_changes() {
    let (mut s, setup) = boss();
    let first = add_op(&mut s, &setup, boss_rough(false));
    let rest = add_op(&mut s, &setup, boss_rough(true));
    let (rest_key, first_key) = (key_of(&s, &rest).unwrap().0, key_of(&s, &first).unwrap().0);
    // The first operation's stepdown changed: the rest operation's key moves too; the first's
    // own does not depend on what follows it.
    let mut changed = boss_rough(false);
    changed["passes"]["stepdown"] = json!(2.0);
    run(&mut s, "cam.operation.update", json!({"operation": first, "kind": changed}));
    assert_ne!(key_of(&s, &rest).unwrap().0, rest_key);
    assert_ne!(key_of(&s, &first).unwrap().0, first_key);
    let after_first = key_of(&s, &first).unwrap().0;
    let mut rest_changed = boss_rough(true);
    rest_changed["passes"]["stepdown"] = json!(2.0);
    run(&mut s, "cam.operation.update", json!({"operation": rest, "kind": rest_changed}));
    assert_eq!(key_of(&s, &first).unwrap().0, after_first);
}

#[test]
fn the_stock_before_a_rest_is_kept_while_nothing_before_it_changes_and_made_again_when_something_does() {
    let (mut s, setup) = boss();
    let first = add_op(&mut s, &setup, boss_rough(false));
    let rest = add_op(&mut s, &setup, boss_rough(true));
    run(&mut s, "cam.operation.generate", json!({"operation": rest}));
    // Which stocks are kept for this design, oldest first.
    let kept = |s: &Session| stocks().iter().filter(|e| e.session == s.uid).map(|e| Arc::as_ptr(&e.ends) as usize).collect::<Vec<_>>();
    let one = kept(&s);
    assert_eq!(one.len(), 1, "the stock the rest read is kept");
    // The rest operation's own feed changed: it is made again, on the very same stock.
    run(&mut s, "cam.operation.update", json!({"operation": rest, "cutting_feed": 900.0}));
    let again = run(&mut s, "cam.operation.generate", json!({"operation": rest}));
    assert_eq!(again["generated"][0]["reused"], json!(false), "{again}");
    assert_eq!(kept(&s), one, "nothing before it changed: no new stock");
    // The operation before it made again at another feed and speed: it cuts the same.
    run(&mut s, "cam.operation.update", json!({"operation": first, "cutting_feed": 777.0, "spindle_rpm": 7000.0, "name": "Same cut"}));
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    assert!(moves_of(&mut s, &first).iter().any(|m| m.feed == 777.0));
    assert_eq!(kept(&s), one, "a feed, a speed and a name cut nothing else");
    // Let go of, the stock is cut again, and the toolpath made on it is the same.
    let was = moves_of(&mut s, &rest);
    stocks().retain(|e| e.session != s.uid);
    run(&mut s, "cam.operation.update", json!({"operation": rest, "cutting_feed": 901.0}));
    run(&mut s, "cam.operation.generate", json!({"operation": rest}));
    let again = moves_of(&mut s, &rest);
    assert!(was.len() == again.len() && was.iter().zip(&again).all(|(a, b)| a.to == b.to && a.kind == b.kind), "another toolpath on the stock cut again");
    let one = kept(&s);
    // Those used longest ago go: past the most, or the memory, for the design being worked on (1),
    // then, past the memory for all, the other designs' first. Its last one always stays.
    let (ends, options, bytes) = stocks().iter().find(|e| e.session == s.uid).map(|e| (e.ends.clone(), e.options.clone(), e.bytes)).unwrap();
    // Every column of the setup's end holds 24 bytes in place (one interval, or a list's own size).
    let (nx, ny) = ends.setups[0].end.dexels.dims();
    assert!(bytes >= nx * ny * 24, "{bytes} for {nx} x {ny}");
    let left = |most: usize, design: usize, all: usize| {
        let stock = |session: u64, n: usize| KeptStock {
            session,
            setup: n.to_string(),
            setups: Vec::new(),
            bodies: Vec::new(),
            runs: Vec::new(),
            skipped: Vec::new(),
            options: options.clone(),
            ends: ends.clone(),
            bytes,
        };
        let mut many: Vec<KeptStock> = [(1, 0), (2, 0), (1, 1), (1, 2), (1, 3), (1, 4), (2, 1)].map(|(s, n)| stock(s, n)).into();
        trim_stocks(&mut many, 1, most, [design * bytes, all * bytes]);
        many.iter().map(|e| format!("{}.{}", e.session, e.setup)).collect::<Vec<_>>().join(" ")
    };
    assert_eq!(left(9, 7, 7), "1.0 2.0 1.1 1.2 1.3 1.4 2.1");
    assert_eq!(left(4, 7, 7), "2.0 1.1 1.2 1.3 1.4 2.1");
    assert_eq!(left(9, 3, 7), "2.0 1.2 1.3 1.4 2.1");
    assert_eq!(left(9, 7, 6), "1.0 1.1 1.2 1.3 1.4 2.1");
    assert_eq!(left(9, 7, 4), "1.1 1.2 1.3 1.4");
    assert_eq!(left(9, 3, 4), "1.2 1.3 1.4 2.1");
    assert_eq!(left(9, 0, 7), "2.0 1.4 2.1");
    assert_eq!(left(9, 0, 0), "1.4");
    // The operation before it changed: the stock is simulated again, and what the rest cuts
    // follows it (a shallower roughing leaves the levels below it).
    let full = cut_length(&moves_of(&mut s, &first));
    let mut shallow = boss_rough(false);
    shallow["passes"]["bottom"] = json!(14.0);
    run(&mut s, "cam.operation.update", json!({"operation": first, "kind": shallow}));
    run(&mut s, "cam.operation.generate", json!({"operation": rest}));
    let two = kept(&s);
    assert_eq!(two.len(), 2, "a new stock beside the old one");
    assert_eq!(two[0], one[0]);
    assert_ne!(two[1], one[0]);
    let below = cut_length(&moves_of(&mut s, &rest));
    assert!(below > 0.1 * full && below < full, "rest {below} vs full {full}");
}

/// George (2026-12-31): "when I changed something in the setup that didn't actually change anything,
/// it had to redo all of the generation and the stock". Whatever else a setup says, the same moves
/// in the same blank leave the same stock: nothing is cut again.
#[test]
fn a_setup_change_that_leaves_the_toolpaths_as_they_were_keeps_the_stock() {
    use solidcraft_doc::manufacture::model::{FixtureAvoid, WorkOffset};
    let (mut s, setup) = boss();
    add_op(&mut s, &setup, boss_rough(false));
    let rest = add_op(&mut s, &setup, boss_rough(true));
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let kept = |s: &Session| stocks().iter().filter(|e| e.session == s.uid).map(|e| Arc::as_ptr(&e.ends) as usize).collect::<Vec<_>>();
    let shown = |s: &Session| crate::cmd::manufacture_stock_view::stock_toolpaths(s, &rest);
    let (stock, picture) = (kept(&s), shown(&s));
    assert!(!stock.is_empty() && picture.is_cut());
    type Change = fn(&mut Setup);
    let changes: [(&str, Change); 6] = [
        ("op number", |su| su.op_number = Some(60)),
        ("work offset", |su| su.wcs.offset = WorkOffset::Standard { number: 57 }),
        ("material", |su| su.material_text = Some("6061".into())),
        ("fixture clearance", |su| su.fixture_avoid = Some(FixtureAvoid { radial: 9.0, axial: 9.0 })),
        ("made by", |su| su.made_by = Some("elsewhere".into())),
        ("name", |su| su.name = "OP60".into()),
    ];
    for (what, change) in changes {
        Arc::make_mut(&mut s.doc_mut().manufacture).setups.iter_mut().for_each(change);
        run(&mut s, "cam.operation.generate", json!({"setup": setup}));
        assert_eq!(kept(&s), stock, "{what}: the stock was cut again");
        assert!(shown(&s) == picture, "{what}: the picture was cut again");
    }
    // What a tool is called, was bought as and is numbered.
    let tools = |s: &mut Session, change: fn(&mut solidcraft_doc::manufacture::model::Tool)| {
        Arc::make_mut(&mut s.doc_mut().manufacture).tools.iter_mut().for_each(change);
    };
    tools(&mut s, |t| {
        (t.description, t.vendor, t.product_id) = ("Rougher".into(), Some("Shop".into()), Some("1".into()));
        (t.number, t.length_offset, t.diameter_offset) = (44, 44, 44);
    });
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    assert!(kept(&s) == stock && shown(&s) == picture, "a tool's description and number cut nothing");
    // Its shape, the blank and where the part stands in it do count.
    tools(&mut s, |t| t.body_length += 1.0);
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    assert!(kept(&s) != stock && shown(&s) != picture, "a longer tool");
    let (stock, picture) = (kept(&s), shown(&s));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "stock_around": {"side": 3.0, "top": 1.0, "bottom": 0.0}}));
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    assert!(kept(&s) != stock && shown(&s) != picture, "a bigger blank");
}

/// A copied roughing put the 12 toolpaths after it in line to be made again (George's OP50,
/// 2026-12-31). It leaves the same stock, so each is taken as it is once the copy is made; and
/// all are current at once when the copy is deleted before that.
#[test]
fn a_copied_roughing_leaves_those_after_it_as_they_were() {
    let (mut s, setup) = boss();
    let mut small = end_mill("T2");
    small["diameter"] = json!(4.0);
    small["shaft_diameter"] = json!(4.0);
    run(&mut s, "cam.tools.add", json!({"tools": [small]}));
    let mut first = boss_rough(true);
    first["passes"]["bottom"] = json!(14.0);
    let rough = add_op(&mut s, &setup, first);
    let mut rest = boss_rough(true);
    rest["optimal_load"] = json!(1.0);
    rest["passes"]["stepover"] = json!(1.5);
    let after = [add_op_with(&mut s, &setup, "T2", rest.clone()), add_op_with(&mut s, &setup, "T2", rest)];
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let was = after.each_ref().map(|o| current_toolpath(&s, o).unwrap());
    assert!(!was[0].moves.is_empty());
    let copy = run(&mut s, "cam.operation.duplicate", json!({"operation": rough}))["operation"].as_str().unwrap().to_string();
    assert!(after.iter().all(|o| current_toolpath(&s, o).is_none()), "not known before the copy is made");
    run(&mut s, "cam.operation.delete", json!({"operation": copy}));
    assert!(after.iter().zip(&was).all(|(o, w)| current_toolpath(&s, o).is_some_and(|t| Arc::ptr_eq(&t, w))), "the copy deleted");
    run(&mut s, "cam.operation.duplicate", json!({"operation": rough}));
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    // The copy finds nothing left to cut, and those after it say so: their moves are the same.
    assert!(after.iter().zip(&was).all(|(o, w)| current_toolpath(&s, o).unwrap().moves == w.moves), "the copy made");
}

/// George, 2026-12-31: "when I changed something in the setup that didn't actually change anything, it
/// had to redo all of the generation". Each change that leaves a toolpath current leaves it as it
/// is made from nothing with that change; OK with nothing changed is none.
#[test]
fn a_setup_change_no_toolpath_reads_leaves_them_current_and_as_they_would_be_made() {
    use solidcraft_doc::manufacture::model::{OffsetFrom, OffsetPlace, WorkOffset};
    let (mut s, setup) = plate();
    let (floor, hole) = (floor_face(&s), hole_face(&s));
    let top = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 20.0).abs() < 1e-9));
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let probe = add_op_with(&mut s, &setup, "P", json!({"kind": "three_axis", "strategy": "probe", "probe": "surface_z", "target": [top]}));
    let mut ops = vec![
        add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)})),
        add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)})),
        add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "peck", "peck": 2.0}})),
        add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "adaptive3d", "faces": [], "optimal_load": 2.0, "tolerance": 0.1, "rest": true,
            "passes": passes(21.0, 15.0)})),
    ];
    let cuts = ops.clone();
    ops.push(probe.clone());
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let made = |s: &Session, ops: &[String]| ops.iter().map(|o| current_toolpath(s, o).unwrap()).collect::<Vec<_>>();
    let as_made = |s: &Session| {
        let mut fresh = s.scratch();
        fresh.uid = u64::MAX - 77;
        store().retain(|e| e.session != fresh.uid);
        stocks().retain(|e| e.session != fresh.uid);
        run(&mut fresh, "cam.operation.generate", json!({"setup": setup}));
        made(&fresh, &ops)
    };
    type Change = fn(&mut Setup);
    // Those of the probe go by the work offset too.
    let changes: [(&str, bool, Change); 7] = [
        ("op number", true, |su| su.op_number = Some(60)),
        ("work offset", false, |su| su.wcs.offset = WorkOffset::Standard { number: 57 }),
        ("material", true, |su| (su.material, su.material_text) = (Some("aluminum".into()), Some("6061".into()))),
        ("made by", true, |su| su.made_by = Some("elsewhere".into())),
        ("how the stock was sized", true, |su| su.stock_rule = None),
        ("where the zero stands", true, |su| su.offset_place = Some(OffsetPlace { at: [-300.0, -200.0, -400.0], from: OffsetFrom::Typed })),
        ("name", true, |su| su.name = "OP60".into()),
    ];
    for (what, probe_too, change) in changes {
        let before = made(&s, &ops);
        Arc::make_mut(&mut s.doc_mut().manufacture).setups.iter_mut().for_each(change);
        let left = if probe_too { &ops } else { &cuts };
        for (o, was) in left.iter().zip(&before) {
            assert!(current_toolpath(&s, o).is_some_and(|t| Arc::ptr_eq(&t, was)), "{what}: {o} is to be made again");
        }
        assert_eq!(current_toolpath(&s, &probe).is_some(), probe_too, "{what}");
        for (was, is) in before.iter().zip(as_made(&s)) {
            assert!(was.moves == is.moves && was.findings == is.findings, "{what}: {} comes out another", is.operation);
        }
        run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    }
    // Another name typed, with the other values written back as they were.
    let before = made(&s, &ops);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "name": "OP60 side two", "op_number": 60, "wcs": {"offset": 57}}));
    assert!(made(&s, &ops).iter().zip(&before).all(|(a, b)| Arc::ptr_eq(a, b)), "only the name was changed");
    // What the moves do go by.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "stock_around": {"side": 3.0, "top": 2.0, "bottom": 0.0}}));
    assert!(ops.iter().any(|o| current_toolpath(&s, o).is_none()), "a bigger blank");
}

/// Verify Vera (2026-12-24): with machines picked, the setup after one never went on from its kept
/// stock, since the one asked for has both setups' spindles.
#[test]
fn a_kept_stock_is_gone_on_from_whatever_machine_the_setup_after_has() {
    let (mut s, setup) = boss();
    add_op(&mut s, &setup, boss_rough(false));
    let rest = add_op(&mut s, &setup, boss_rough(true));
    let next = run(&mut s, "cam.setup.create", json!({"name": "OP60"}))["setup"].as_str().unwrap().to_string();
    let (vf2, vm3) = (solidcraft_cam_kinematics::vf_2ss(), solidcraft_cam_kinematics::vm_3_2017());
    let m = Arc::make_mut(&mut s.doc_mut().manufacture);
    for su in &mut m.setups {
        su.machine = Some(if su.id == next { vm3.id.clone() } else { vf2.id.clone() });
    }
    m.machines = vec![vf2, vm3.clone()];
    run(&mut s, "cam.operation.generate", json!({"operation": rest}));
    let same = |s: &Session| {
        let all: Vec<usize> = (0..s.doc.manufacture.setups.len()).collect();
        let spindles = crate::cmd::manufacture_stock_check::spindles(&s.doc.manufacture, &all);
        assert_eq!(spindles.len(), 2);
        let sim = solidcraft_cam_sim::SimOptions { shortest: Some(crate::cmd::manufacture_stick_out::CLEARANCE), ..Default::default() };
        let now = ProcessOptions { model: StockModel::Conservative, spindles, sim, ..ProcessOptions::default() };
        let kept = stocks();
        let e = kept.iter().find(|e| e.session == s.uid).unwrap();
        assert_eq!(e.options.spindles.len(), 1);
        e.same_options(&now)
    };
    assert!(same(&s));
    // Its own setup on another machine: made again.
    Arc::make_mut(&mut s.doc_mut().manufacture).setups.iter_mut().for_each(|su| su.machine = Some(vm3.id.clone()));
    assert!(!same(&s));
}

#[test]
fn a_kept_stock_gone_on_from_is_the_stock_of_a_whole_run_on_one_core_and_on_all() {
    let (mut s, setup) = boss();
    // A shallower roughing, so the rest after it cuts and the stock after the rest differs.
    let mut shallow = boss_rough(false);
    shallow["passes"]["bottom"] = json!(14.0);
    let first = add_op(&mut s, &setup, shallow);
    let rest = add_op(&mut s, &setup, boss_rough(true));
    run(&mut s, "cam.operation.generate", json!({"operation": rest}));
    assert!(cut_length(&moves_of(&mut s, &rest)) > 0.0);
    let _ = first;
    // A second rest after the first: its stock is the kept one (after the roughing) gone on
    // from through the first rest.
    let last = add_op(&mut s, &setup, boss_rough(true));
    let st = s.world_state().unwrap();
    let (si, oi) = s.doc.manufacture.find_operation(&last).unwrap();
    let chain = rest_chain(&s.doc.manufacture, si, oi).unwrap();
    let forget = |s: &Session| stocks().retain(|e| e.session != s.uid);
    let ran = |s: &Session| stocks().iter().filter(|e| e.session == s.uid).map(KeptStock::ran).collect::<Vec<_>>();
    assert_eq!(ran(&s), vec![1], "the stock after the roughing is kept");
    let (gone_on, _) = stock_before(&s, &st, &chain, si, oi, Stop::NEVER).unwrap();
    assert_eq!(ran(&s), vec![1, 2], "and the one gone on from it beside it");
    for cores in [1, 4] {
        // Nothing kept: the whole job from the start.
        forget(&s);
        let (whole, _) = solidcraft_cam_par::with_threads(cores, || stock_before(&s, &st, &chain, si, oi, Stop::NEVER)).unwrap();
        assert_eq!(ran(&s), vec![2]);
        assert!(*whole == *gone_on, "{cores} cores: the stock gone on from a kept one is not the whole run's");
        // And gone on from the kept start again, on this many cores.
        forget(&s);
        let (ri, ro) = s.doc.manufacture.find_operation(&rest).unwrap();
        let before_rest = rest_chain(&s.doc.manufacture, ri, ro).unwrap();
        stock_before(&s, &st, &before_rest, ri, ro, Stop::NEVER).unwrap();
        assert_eq!(ran(&s), vec![1]);
        let (again, _) = solidcraft_cam_par::with_threads(cores, || stock_before(&s, &st, &chain, si, oi, Stop::NEVER)).unwrap();
        assert_eq!(ran(&s), vec![1, 2]);
        assert!(*again == *gone_on, "{cores} cores: gone on from a kept stock twice, two answers");
    }
}

#[test]
fn a_contour_stepping_in_is_trimmed_to_the_stock_before_it_the_same_on_one_core_and_on_four() {
    let (mut s, setup) = plate();
    let edge = front_bottom_edge(&s);
    // The stock stands 2 mm out from the plate. Six passes 1.5 mm apart leave 7.5, 6, 4.5, 3,
    // 1.5 and 0 mm: the first four never touch it, the last two run through it all round.
    let mut steps = passes(20.0, 0.0);
    steps["stepover"] = json!(1.5);
    let stepping = |stepovers: u32| {
        json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": steps, "side": "outside",
               "stepovers": stepovers})
    };
    let first = add_op(&mut s, &setup, stepping(6));
    // It reads its setup's own stock.
    let (si, fi) = s.doc.manufacture.find_operation(&first).unwrap();
    assert!(rest_chain(&s.doc.manufacture, si, fi).is_some());
    let one = add_op(&mut s, &setup, stepping(1));
    assert!(rest_chain(&s.doc.manufacture, si, fi + 1).is_none(), "one pass reads no stock");
    run(&mut s, "cam.operation.generate", json!({"operation": one}));
    let lap = cut_length(&moves_of(&mut s, &one));
    run(&mut s, "cam.operation.generate", json!({"operation": first}));
    let trimmed = moves_of(&mut s, &first);
    let cut = cut_length(&trimmed);
    assert!(cut > 1.9 * lap && cut < 2.2 * lap, "{cut} for laps of {lap}");
    // Those four are left out at each of the 8 depths, as they should be: nothing is said.
    let left_out = |s: &mut Session, op: &str| -> Vec<String> {
        let t = run(s, "cam.toolpath", json!({"operation": op}));
        let t: Toolpath = serde_json::from_value(t["toolpath"].clone()).unwrap();
        let notes = t.findings.iter().map(|f| format!("{:?}", f.kind));
        notes.filter(|n| n.contains("left out") || n.contains("Nothing to cut")).collect()
    };
    assert!(left_out(&mut s, &first).is_empty());
    assert!(left_out(&mut s, &one).is_empty());
    // The same again finds nothing left but its own last lap, and follows the one before it.
    let second = add_op(&mut s, &setup, stepping(6));
    run(&mut s, "cam.operation.generate", json!({"operation": second}));
    let again = cut_length(&moves_of(&mut s, &second));
    assert!((again - lap).abs() < 0.01 * lap, "{again} for a lap of {lap}");
    let key = key_of(&s, &second).unwrap().0;
    run(&mut s, "cam.operation.update", json!({"operation": first, "kind": stepping(5)}));
    assert_ne!(key_of(&s, &second).unwrap().0, key);
    run(&mut s, "cam.operation.update", json!({"operation": first, "kind": stepping(6)}));
    for cores in [1, 4] {
        store().retain(|e| e.session != s.uid);
        stocks().retain(|e| e.session != s.uid);
        solidcraft_cam_par::with_threads(cores, || run(&mut s, "cam.operation.generate", json!({"operation": first})));
        assert_eq!(moves_of(&mut s, &first), trimmed, "{cores} cores");
    }
}

/// The rest operation's findings that name an operation before it as left out.
fn rest_skipped(s: &mut Session, rest: &str) -> Vec<(String, String)> {
    run(s, "cam.operation.generate", json!({"operation": rest}));
    let t = run(s, "cam.toolpath", json!({"operation": rest}));
    let t: Toolpath = serde_json::from_value(t["toolpath"].clone()).unwrap();
    assert!(cut_length(&t.moves) > 0.0, "the rest toolpath still comes out");
    t.findings
        .into_iter()
        .filter_map(|f| match f.kind {
            FindingKind::RestSkipped { operation, why } => Some((operation, why)),
            _ => None,
        })
        .collect()
}

#[test]
fn an_operation_before_a_rest_that_cannot_be_made_counts_as_cutting_nothing() {
    let (mut s, setup) = boss();
    let first = add_op(&mut s, &setup, boss_rough(false));
    let rest = add_op(&mut s, &setup, boss_rough(true));
    // The first made unmakeable: a pocket on a face the part does not have.
    let (si, oi) = s.doc.manufacture.find_operation(&first).unwrap();
    let name = s.doc.manufacture.setups[si].operations[oi].name.clone();
    let broken: solidcraft_doc::manufacture::model::OperationKind =
        serde_json::from_value(json!({"kind": "three_axis", "strategy": "pocket2d", "faces": ["Part::no such face"], "passes": passes(17.0, 11.0)}))
            .unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[si].operations[oi].kind = broken;
    let skipped = rest_skipped(&mut s, &rest);
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert_eq!(skipped[0].0, name);
}

#[test]
fn a_probe_before_a_rest_that_cannot_be_made_is_not_named_since_it_cuts_nothing() {
    let (mut s, setup) = boss();
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    // One that cuts part of the way down before it, so there is something to rest from.
    let mut shallow = boss_rough(false);
    shallow["passes"] = passes(17.0, 14.0);
    add_op(&mut s, &setup, shallow);
    let probe = json!({"kind": "three_axis", "strategy": "probe", "probe": "surface_x", "target": ["Part::no such face"]});
    let probe = add_op_with(&mut s, &setup, "P", probe);
    let rest = add_op(&mut s, &setup, boss_rough(true));
    let g = run(&mut s, "cam.operation.generate", json!({"operation": probe}));
    let made = g["generated"].as_array().unwrap().iter().any(|t| t["stats"]["moves"].as_u64() != Some(0));
    assert!(!made, "the probe could be made after all: {g}");
    assert_eq!(rest_skipped(&mut s, &rest), []);
    let (si, oi) = s.doc.manufacture.find_operation(&probe).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[si].operations[oi].tool = "T9".into();
    assert_eq!(rest_skipped(&mut s, &rest), []);
}

/// A size in why the one before cuts nothing is written out here too, for the setup sheet's line.
#[test]
fn a_rest_toolpath_names_the_size_in_why_the_one_before_it_is_empty() {
    let (mut s, setup) = plate();
    let mut big = end_mill("T2");
    big["number"] = json!(2);
    big["diameter"] = json!(24.0);
    run(&mut s, "cam.tools.add", json!({"tools": [big]}));
    let floor = floor_face(&s);
    add_op_with(&mut s, &setup, "T2", json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let mut rough = boss_rough(true);
    rough["passes"] = passes(21.0, 15.0);
    let rest = add_op(&mut s, &setup, rough);
    let skipped = rest_skipped(&mut s, &rest);
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(skipped[0].1.contains("tool 2 (24.000 mm across) fits nowhere"), "{skipped:?}");
}

#[test]
fn an_operation_before_a_rest_whose_tool_is_gone_counts_as_cutting_nothing() {
    let (mut s, setup) = boss();
    let first = add_op(&mut s, &setup, boss_rough(false));
    let rest = add_op(&mut s, &setup, boss_rough(true));
    let (si, oi) = s.doc.manufacture.find_operation(&first).unwrap();
    let name = s.doc.manufacture.setups[si].operations[oi].name.clone();
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[si].operations[oi].tool = "T9".into();
    let skipped = rest_skipped(&mut s, &rest);
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert_eq!(skipped[0].0, name);
    assert!(skipped[0].1.contains("T9"), "{skipped:?}");
}

#[test]
fn the_rest_roughing_after_an_operation_depends_on_it_and_is_made_with_it() {
    let (mut s, setup) = boss();
    let first = add_op(&mut s, &setup, boss_rough(false));
    let rest = add_op(&mut s, &setup, boss_rough(true));
    // A second setup that starts from what this one leaves, resting too.
    let second = run(&mut s, "cam.setup.create", json!({"op_number": 20, "part_bodies": ["Part"], "stock": {"kind": "from_setup", "setup": setup}}));
    let later = second["setup"].as_str().map(|id| add_op(&mut s, id, boss_rough(true)));
    let mut expected = vec![rest.clone()];
    expected.extend(later.clone());
    assert_eq!(dependent_operations(&s, &first), expected);
    // Nothing rests on the last one; a suppressed one is left out.
    if let Some(later) = &later {
        assert!(dependent_operations(&s, later).is_empty());
    }
    run(&mut s, "cam.operation.update", json!({"operation": rest, "suppressed": true}));
    assert_eq!(dependent_operations(&s, &first), later.clone().into_iter().collect::<Vec<_>>());
    run(&mut s, "cam.operation.update", json!({"operation": rest, "suppressed": false}));
    // Generate with its dependents makes them all, the edited one first.
    let made = run(&mut s, "cam.operation.generate", json!({"operation": first, "dependents": true}));
    let ops: Vec<&str> = made["generated"].as_array().unwrap().iter().map(|g| g["operation"].as_str().unwrap()).collect();
    assert_eq!(ops.first().copied(), Some(first.as_str()));
    assert!(ops.contains(&rest.as_str()), "{made}");
    run(&mut s, "cam.toolpath", json!({"operation": rest}));
    // Several asked for together are made in the program's order, each once, whatever order they
    // were picked in; a failure among them is listed, and a wrong id makes nothing.
    let made = run(&mut s, "cam.operation.generate", json!({"operation": rest, "also": [first, rest], "dependents": true}));
    let ops: Vec<&str> = made["generated"].as_array().unwrap().iter().map(|g| g["operation"].as_str().unwrap()).collect();
    let expected: Vec<&str> = [first.as_str(), rest.as_str()].into_iter().chain(later.as_deref()).collect();
    assert_eq!(ops, expected);
    let e = s.execute("cam.operation.generate", &json!({"operation": first, "also": ["nope"]})).unwrap_err().to_string();
    assert!(e.contains("nope"), "{e}");
    let e = s.execute("cam.operation.generate", &json!({"setup": setup, "also": [first]})).unwrap_err().to_string();
    assert!(e.contains("not `setup`"), "{e}");
}

#[test]
fn operations_that_read_none_of_one_another_are_made_side_by_side_and_a_rest_after_its_sources() {
    use crate::cmd::manufacture_generate_order::{Standing, waits_for};
    let (mut s, setup) = boss();
    let first = add_op(&mut s, &setup, boss_rough(false));
    let other = add_op(&mut s, &setup, boss_rough(false));
    let rest = add_op(&mut s, &setup, boss_rough(true));
    // A second setup that starts from what the first leaves, resting on it, and a third that
    // starts from its own stock.
    let second = run(&mut s, "cam.setup.create", json!({"op_number": 20, "part_bodies": ["Part"], "stock": {"kind": "from_setup", "setup": setup}}));
    let later = add_op(&mut s, second["setup"].as_str().unwrap(), boss_rough(true));
    let third =
        run(&mut s, "cam.setup.create", json!({"op_number": 30, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}));
    let alone = add_op(&mut s, third["setup"].as_str().unwrap(), boss_rough(false));
    let ops = [first.clone(), other.clone(), rest.clone(), later.clone(), alone.clone()];
    let mfg = &s.doc.manufacture;
    // Each starts once those it reads are made: the third setup's never waits, and the rest starts
    // while it still runs (George, 2026-12-24: a Drill waited for a toolpath it doesn't read).
    let ready = |order: &Order, done: &[usize], running: &[usize]| {
        let mut now = Standing::new(5);
        for &i in done.iter().chain(running) {
            now.started[i] = true;
        }
        for &i in done {
            now.done[i] = true;
        }
        order.ready(&now)
    };
    let order = Order::of(mfg, &ops, None);
    assert_eq!(ready(&order, &[], &[]), [0, 1, 4]);
    assert!(ready(&order, &[0], &[1, 4]).is_empty(), "the rest reads both before it");
    assert_eq!(ready(&order, &[0, 1], &[4]), [2]);
    assert_eq!(ready(&order, &[0, 1, 2], &[4]), [3]);
    // What a row says it waits for: what it reads and is not made yet, else nothing.
    assert_eq!(waits_for(&s, &rest, &ops[1..]), Some(other.clone()));
    assert_eq!(waits_for(&s, &later, &ops[4..]), None);
    assert_eq!(waits_for(&s, &alone, &ops), None);
    // Asked in another order, still after what each reads; and alone, nothing to wait for.
    let backwards: Vec<String> = ops.iter().rev().cloned().collect();
    assert_eq!(ready(&Order::of(mfg, &backwards, None), &[], &[]), [0, 3, 4]);
    // One asked for first is made before the others start, after what it reads; one that isn't
    // asked for changes nothing.
    let first = Order::of(mfg, &ops, Some(&ops[4]));
    assert_eq!((ready(&first, &[], &[]), ready(&first, &[], &[4])), (vec![4], vec![]));
    assert_eq!(ready(&first, &[4], &[]), [0, 1]);
    assert_eq!(ready(&Order::of(mfg, &ops, Some(&ops[3])), &[], &[]), [0, 1]);
    assert_eq!(ready(&Order::of(mfg, &ops, Some("gone")), &[], &[]), [0, 1, 4]);
    // Run on any number of cores: each made once, after what it reads, never more cores in use than
    // there are, and one that panics keeps none of the others waiting.
    for (cores, panics) in [(1, None), (2, None), (7, None), (1, Some(1)), (4, Some(0))] {
        let made = std::sync::Mutex::new(Vec::new());
        let used = std::sync::atomic::AtomicUsize::new(0);
        order.run(cores, &|i, share| {
            assert!(used.fetch_add(share, Ordering::SeqCst) + share <= cores, "{cores} cores");
            std::thread::sleep(std::time::Duration::from_millis(if i == 4 { 20 } else { 2 }));
            made.lock().unwrap().push(i);
            used.fetch_sub(share, Ordering::SeqCst);
            assert!(panics != Some(i), "one that fails badly");
        });
        let made = made.into_inner().unwrap();
        let at = |i: usize| made.iter().position(|m| *m == i).unwrap();
        assert_eq!(made.len(), 5, "{made:?}");
        assert!(at(2) > at(0).max(at(1)) && at(3) > at(2), "{cores} cores: {made:?}");
        if cores == 7 {
            assert!(at(3) < at(4), "the long one kept nobody waiting: {made:?}");
        }
    }
    Order::of(mfg, &[], None).run(4, &|_, _| panic!("nothing to make"));
    // A bore waits for the operations before it in its setup, inside or round a boss: it comes down
    // from the stock they leave over it.
    let (mut s, setup) = plate();
    run(&mut s, "cam.tools.add", json!({"tools": [tool_of("T2", 2, "flat_end_mill", 3.0), tool_of("T3", 3, "drill", 2.0)]}));
    let hole = hole_face(&s);
    let drill = add_op_with(
        &mut s,
        &setup,
        "T3",
        json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}}),
    );
    let bore = |s: &mut Session, internal: bool| {
        add_op_with(
            s,
            &setup,
            "T2",
            json!({"kind": "three_axis", "strategy": "bore", "holes": [hole], "internal": internal, "passes": passes(20.0, 10.0)}),
        )
    };
    let inside = bore(&mut s, true);
    let outside = bore(&mut s, false);
    let order = Order::of(&s.doc.manufacture, &[drill, inside, outside], None);
    let mut now = Standing::new(3);
    for i in 0..3 {
        assert_eq!(order.ready(&now), [i]);
        (now.started[i], now.done[i]) = (true, true);
    }
}

#[test]
fn a_setup_made_side_by_side_is_the_same_as_its_operations_made_one_at_a_time() {
    let ops_of = |s: &mut Session, setup: &str| -> Vec<String> {
        let first = add_op(s, setup, boss_rough(false));
        let mut other = boss_rough(false);
        other["passes"]["bottom"] = json!(14.0);
        let other = add_op(s, setup, other);
        let rest = add_op(s, setup, boss_rough(true));
        vec![first, other, rest]
    };
    let (mut s, setup) = boss();
    let ops = ops_of(&mut s, &setup);
    let made = run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    assert_eq!(made["generated"].as_array().unwrap().len(), 3, "{made}");
    let order: Vec<&str> = made["generated"].as_array().unwrap().iter().map(|g| g["operation"].as_str().unwrap()).collect();
    assert_eq!(order, ops.iter().map(String::as_str).collect::<Vec<_>>(), "listed in program order");
    let together: Vec<Vec<Move>> = ops.iter().map(|o| moves_of(&mut s, o)).collect();
    // The same design again, each operation made alone, in program order.
    let (mut s, setup) = boss();
    let ops = ops_of(&mut s, &setup);
    let alone: Vec<Vec<Move>> = ops
        .iter()
        .map(|o| {
            run(&mut s, "cam.operation.generate", json!({"operation": o, "dependents": false}));
            moves_of(&mut s, o)
        })
        .collect();
    assert_eq!(together, alone);
}

#[test]
fn a_generate_job_off_the_window_thread_makes_what_the_command_makes_and_says_how_far_it_got() {
    let (mut s, setup) = boss();
    let first = add_op(&mut s, &setup, boss_rough(false));
    let rest = add_op(&mut s, &setup, boss_rough(true));
    let job = begin_generate(&s, &json!({"setup": setup})).unwrap();
    assert_eq!(job.operations(), [first.clone(), rest.clone()]);
    let seen = std::sync::Mutex::new(Vec::new());
    let stop = AtomicBool::new(false);
    let done = std::thread::scope(|scope| scope.spawn(|| job.run(&stop, &|i, f| seen.lock().unwrap().push((i, f)))).join().unwrap());
    assert!(done.stopped.is_empty());
    let answer = done.answer.unwrap();
    assert_eq!(answer["generated"].as_array().unwrap().len(), 2, "{answer}");
    // Each operation reached the end of its bar, never going back within one.
    let seen = seen.into_inner().unwrap();
    for i in 0..2 {
        let mine: Vec<f64> = seen.iter().filter(|(j, _)| *j == i).map(|(_, f)| *f).collect();
        assert_eq!(mine.last().copied(), Some(1.0), "{i}: {mine:?}");
        assert!(mine.windows(2).all(|w| w[0] <= w[1] + 1e-12), "{i}: {mine:?}");
    }
    // What the worker made is the session's own: the command now takes it unchanged.
    let again = run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    assert!(again["generated"].as_array().unwrap().iter().all(|g| g["reused"] == true), "{again}");
}

#[test]
fn a_stopped_generate_makes_nothing_more_and_keeps_no_failure() {
    let (mut s, setup) = boss();
    let first = add_op(&mut s, &setup, boss_rough(false));
    let rest = add_op(&mut s, &setup, boss_rough(true));
    let job = begin_generate(&s, &json!({"setup": setup})).unwrap();
    let stop = AtomicBool::new(true);
    let done = job.run(&stop, &|_, _| {});
    assert_eq!(done.stopped, [first.clone(), rest]);
    let answer = done.answer.unwrap();
    assert!(answer["generated"].as_array().unwrap().is_empty() && answer["failed"].as_array().unwrap().is_empty(), "{answer}");
    // Nothing was kept, so the next generate makes it.
    let made = run(&mut s, "cam.operation.generate", json!({"operation": first}));
    assert_eq!(made["generated"][0]["reused"], false);
    // A refused ask is refused before any thread starts.
    assert!(begin_generate(&s, &json!({"operation": "nope"})).is_err());
}

#[test]
fn a_stop_part_way_through_an_operation_keeps_nothing_of_it() {
    let (mut s, setup) = boss();
    let first = add_op(&mut s, &setup, boss_rough(false));
    let rest = add_op(&mut s, &setup, boss_rough(true));
    let job = begin_generate(&s, &json!({"setup": setup})).unwrap();
    let stop = AtomicBool::new(false);
    // Stopped once the rest operation has made its starting stock, before its own levels.
    let done = job.run(&stop, &|i, f| {
        if i == 1 && f > 0.0 {
            stop.store(true, Ordering::Relaxed);
        }
    });
    assert_eq!(done.stopped, std::slice::from_ref(&rest));
    let answer = done.answer.unwrap();
    assert_eq!(answer["generated"][0]["operation"], first.as_str(), "{answer}");
    assert!(answer["failed"].as_array().unwrap().is_empty(), "{answer}");
    // Nothing of the stopped one was kept: no toolpath to read, and the next generate makes it.
    assert!(refused(&mut s, "cam.toolpath", json!({"operation": rest})).contains("generate it first"));
    let made = run(&mut s, "cam.operation.generate", json!({"operation": rest}));
    assert_eq!(made["generated"][0]["reused"], false);
}

/// The 2.5D strategies hear Stop themselves, with a fixture to keep clear of and without: asked
/// with Stop already pressed they plan nothing. (On the Preview they were given a stop that never
/// comes, so a long 2D adaptive ran to its end after Stop, 2026-12-22.)
#[test]
fn a_2d_strategy_hears_stop_with_a_fixture_and_without() {
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 5, "width": 5, "height": 10, "corner": [-10, 0, 0], "operation": "new", "body_name": "Clamp"}));
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    for fixtures in [json!([]), json!(["Clamp"])] {
        if fixtures != json!([]) {
            run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": fixtures}));
        }
        let st = s.world_state().unwrap();
        let mfg = &s.doc.manufacture;
        let (si, oi) = mfg.find_operation(&op).unwrap();
        let o = &mfg.setups[si].operations[oi];
        let frame = Frame::of_operation(&mfg.setups[si].wcs, o).unwrap();
        let moves = |pressed: bool| {
            let flag = AtomicBool::new(pressed);
            strategy_toolpath(&s, &st, (si, oi), o, mfg.tool(&o.tool), &frame, Stop::on(&flag)).map_or(0, |(t, ..)| t.moves.len())
        };
        assert!(moves(false) > 0, "{fixtures}");
        assert_eq!(moves(true), 0, "{fixtures}");
    }
}

#[test]
fn a_change_made_while_a_generate_runs_is_never_shown_the_old_toolpath() {
    let (mut s, setup) = boss();
    let first = add_op(&mut s, &setup, boss_rough(false));
    let job = begin_generate(&s, &json!({"operation": first})).unwrap();
    // The operation changes in the window's session while the worker still has the old one.
    let mut changed = boss_rough(false);
    changed["passes"]["stepdown"] = json!(2.0);
    run(&mut s, "cam.operation.update", json!({"operation": first, "kind": changed}));
    let done = job.run(&AtomicBool::new(false), &|_, _| {});
    assert_eq!(done.answer.unwrap()["generated"][0]["operation"], first.as_str());
    // The worker's toolpath is of the old operation: the session does not take it.
    assert!(refused(&mut s, "cam.toolpath", json!({"operation": first})).contains("generate it first"));
    let made = run(&mut s, "cam.operation.generate", json!({"operation": first}));
    assert_eq!(made["generated"][0]["reused"], false);
}

#[test]
fn a_chamfer_on_a_picked_hole_edge_runs_inside_the_hole() {
    let (mut s, setup) = plate();
    let mut mill = end_mill("T2");
    mill["kind"] = json!("chamfer_mill");
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    // The Ø6 hole's top edge, round (45, 20) at the plate's top.
    let edge = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let edges = b.body.edge_faces_and_points();
        let on_rim = |p: &Vec3| (p.z - 20.0).abs() < 1e-9 && (((p.x - 45.0).powi(2) + (p.y - 20.0).powi(2)).sqrt() - 3.0).abs() < 1e-6;
        let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(on_rim)).expect("the hole's top edge");
        format_geometry_ref("Part", &names[i])
    };
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T2", "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0,
               "kind": {"kind": "three_axis", "strategy": "chamfer2d", "edges": [edge], "width": 0.5, "tip_offset": 0.5}}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(made["generated"][0]["findings"].as_array().unwrap().is_empty(), "{made}");
    // Every cutting move below the top is inside the hole (the chamfer is its rim, cut from
    // inside), not round it on the top face.
    let cuts: Vec<Move> =
        moves_of(&mut s, &op).into_iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < 20.0 - 1e-6).collect();
    assert!(!cuts.is_empty());
    for m in &cuts {
        let r = ((m.to[0] - 45.0).powi(2) + (m.to[1] - 20.0).powi(2)).sqrt();
        assert!(r < 3.0, "{m:?} at {r} from the hole's centre");
    }
}

#[test]
fn a_chamfer_picked_at_two_heights_cuts_each_loop_at_its_own() {
    // George (2026-12-07): picks at several heights were all cut at the first pick's. The front
    // edges of two steps at .25 and .75, with a floor at .1 between them, in one chamfer: each
    // step's outline is cut at its own height (only the heights are checked here).
    const IN: f64 = 25.4;
    let (mut s, setup) = plate();
    stepped(&mut s, &setup, &[(0.0, 1.0, 0.25), (1.0, 2.0, 0.1), (2.0, 4.0, 0.75)]);
    let mut mill = end_mill("T3");
    mill["number"] = json!(3);
    mill["kind"] = json!("chamfer_mill");
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let edges = [step_edge(&s, None, 0.75, 3.0), step_edge(&s, None, 0.25, 0.5)];
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T3", "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0,
               "kind": {"kind": "three_axis", "strategy": "chamfer2d", "edges": edges, "width": 0.5, "tip_offset": 0.5}}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let cuts: Vec<Move> = moves_of(&mut s, &op).into_iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).collect();
    let low =
        |from: f64, to: f64| cuts.iter().filter(|m| m.to[0] > from * IN && m.to[0] < to * IN).map(|m| m.to[2] / IN).fold(f64::INFINITY, f64::min);
    let (high, lower) = (low(2.5, 5.0), low(-1.0, 0.9));
    assert!(high > 0.65 && high < 0.75, "the higher step cut at {high}");
    assert!((lower - (high - 0.5)).abs() < 1e-6, "the lower step cut at {lower}, the higher at {high}");
}

#[test]
fn a_chamfer_picked_at_two_heights_leaves_the_pockets_foot() {
    // George (2026-12-07): picks at several heights were all cut at the first pick's. The hole's
    // top edge (Z 20) and the top edge of a wider base under the plate (Z 0) in one chamfer: the
    // hole's rim is cut 20 - d down and the base's outline 0 - d. The pocket floor's edge (Z 15)
    // is at the foot of a wall, where a chamfer would cut the wall: it is left, and said in red.
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 80, "width": 60, "height": 5, "corner": [-10, -10, -5], "operation": "join", "targets": ["Part"]}));
    let mut mill = end_mill("T2");
    mill["kind"] = json!("chamfer_mill");
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let edge = |s: &Session, on: &dyn Fn(&Vec3) -> bool| {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let edges = b.body.edge_faces_and_points();
        let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(on)).expect("edge");
        format_geometry_ref("Part", &names[i])
    };
    let rim = edge(&s, &|p| (p.z - 20.0).abs() < 1e-9 && (((p.x - 45.0).powi(2) + (p.y - 20.0).powi(2)).sqrt() - 3.0).abs() < 1e-6);
    let base = edge(&s, &|p| p.z.abs() < 1e-9 && (p.y + 10.0).abs() < 1e-9);
    let floor = edge(&s, &|p| (p.z - 15.0).abs() < 1e-9 && (p.y - 10.0).abs() < 1e-9);
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T2", "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0,
               "kind": {"kind": "three_axis", "strategy": "chamfer2d", "edges": [rim, base, floor], "width": 0.5, "tip_offset": 0.5}}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let cuts: Vec<Move> = moves_of(&mut s, &op).into_iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).collect();
    let hole_z: Vec<f64> = cuts.iter().filter(|m| ((m.to[0] - 45.0).powi(2) + (m.to[1] - 20.0).powi(2)).sqrt() < 3.0).map(|m| m.to[2]).collect();
    let base_z: Vec<f64> = cuts.iter().filter(|m| m.to[1] < -9.0).map(|m| m.to[2]).collect();
    let low = |zs: &[f64]| zs.iter().copied().fold(f64::INFINITY, f64::min);
    let (h, f) = (low(&hole_z), low(&base_z));
    assert!(h > 18.0 && h < 20.0, "hole rim cut at {h}");
    assert!((f - (h - 20.0)).abs() < 1e-6, "base outline cut at {f}, the rim at {h}");
    // Nothing is cut in the pocket (X 10 to 30, Y 10 to 30), and its edge is named.
    let inside = |v: f64| v > 10.0 && v < 30.0;
    assert!(!cuts.iter().any(|m| inside(m.to[0]) && inside(m.to[1])), "{cuts:?}");
    let findings = made["generated"][0]["findings"].as_array().unwrap();
    let left: Vec<_> = findings.iter().filter(|f| f["kind"] == "part_blocked").collect();
    assert_eq!(left.len(), 1, "{made}");
    assert!((left[0]["at"][2].as_f64().unwrap() - 14.0).abs() < 1e-6, "{made}");
}

/// Every edge of the plate's front face (y = 0).
fn front_face_edges(s: &Session) -> Vec<String> {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::edge_names(b);
    let edges = b.body.edge_faces_and_points();
    let found: Vec<String> = (0..edges.len())
        .filter(|&i| edges[i].1.len() >= 2 && edges[i].1.iter().all(|p| p.y.abs() < 1e-9))
        .map(|i| format_geometry_ref("Part", &names[i]))
        .collect();
    assert_eq!(found.len(), 4, "{found:?}");
    found
}

#[test]
fn every_edge_of_a_side_face_finds_its_loop_even_through_a_turned_work_plane() {
    let (mut s, setup) = plate();
    let edges = front_face_edges(&s);
    // The front face seen square on, and through a work plane turned 37° about its normal.
    let a = 37f64.to_radians();
    for x_axis in [[1.0, 0.0, 0.0], [a.cos(), 0.0, a.sin()]] {
        for edge in &edges {
            let strategy = json!({"strategy": "contour2d", "edges": [edge], "passes": passes(0.0, -1.0), "side": "outside"});
            let kind = json!({"kind": "positional", "origin": [0.0, 0.0, 0.0], "x_axis": x_axis, "z_axis": [0.0, -1.0, 0.0], "strategy": strategy});
            let op = add_op(&mut s, &setup, kind);
            let made = s.execute("cam.operation.generate", &json!({"operation": op}));
            assert!(made.is_ok(), "{edge} with X {x_axis:?}: {made:?}");
        }
    }
}

#[test]
fn edge_points_a_hair_off_their_loop_still_lie_on_it() {
    // A 60 x 20 side face's outline; the edge along its bottom read back with 1e-13 mm of noise
    // either way, as on George's plate.
    let v = |x: f64, y: f64| Vec2::new(x, y);
    let line = |a: Vec2, b: Vec2| Seg2::Line { a, b };
    let outer = Loop2 {
        segs: vec![
            line(v(0.0, 0.0), v(60.0, 0.0)),
            line(v(60.0, 0.0), v(60.0, 20.0)),
            line(v(60.0, 20.0), v(0.0, 20.0)),
            line(v(0.0, 20.0), v(0.0, 0.0)),
        ],
    };
    let alone = Region2 { outer, holes: Vec::new() };
    for noise in [1e-13, -1e-13] {
        assert!(edge_on_loop(&alone, &[v(0.0, noise), v(60.0, -noise)], resolve::ON_PLANE), "{noise}");
        assert!(edge_on_loop(&alone, &[v(60.0 + noise, 0.0), v(60.0 - noise, 20.0)], resolve::ON_PLANE), "{noise}");
    }
    // An edge off the outline (a line across the face, or a step 0.01 away) is not on it.
    assert!(!edge_on_loop(&alone, &[v(10.0, 10.0), v(50.0, 10.0)], resolve::ON_PLANE));
    assert!(!edge_on_loop(&alone, &[v(10.0, 0.01), v(50.0, 0.01)], resolve::ON_PLANE));
}

/// The edge of `Part` whose read points all pass `on`.
pub(crate) fn part_edge(s: &Session, on: impl Fn(&Vec3) -> bool) -> String {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::edge_names(b);
    let edges = b.body.edge_faces_and_points();
    let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(&on)).expect("the edge");
    format_geometry_ref("Part", &names[i])
}

#[test]
fn a_chamfer_picked_by_the_bottom_edge_of_a_modelled_chamfer_follows_the_sharp_edge_it_replaced() {
    let (mut s, setup) = plate();
    // 1 mm chamfers round the plate's top and 0.5 mm round the Ø6 hole's rim, as on an imported
    // part.
    run(&mut s, "solid.chamfer", json!({"edges": [[30, 0, 20], [60, 20, 20], [30, 40, 20], [0, 20, 20]], "distance": 1, "body": "Part"}));
    run(&mut s, "solid.chamfer", json!({"edges": [[48, 20, 20]], "distance": 0.5, "body": "Part"}));
    let mut mill = end_mill("T2");
    mill["kind"] = json!("chamfer_mill");
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    let mut sixty = end_mill("T3");
    sixty["number"] = json!(3);
    sixty["kind"] = json!("chamfer_mill");
    sixty["tip_angle"] = json!(60f64.to_radians());
    run(&mut s, "cam.tools.add", json!({"tools": [mill, sixty]}));
    // The chamfers' bottom edges: along the front wall at z 19, round the hole at z 19.5.
    let front = part_edge(&s, |p| p.y.abs() < 1e-9 && (p.z - 19.0).abs() < 1e-9);
    let rim = part_edge(&s, |p| (p.z - 19.5).abs() < 1e-9 && (((p.x - 45.0).powi(2) + (p.y - 20.0).powi(2)).sqrt() - 3.0).abs() < 1e-6);
    let chamfer = |s: &mut Session, tool: &str, edges: Value| {
        run(
            s,
            "cam.operation.create",
            json!({"setup": setup, "tool": tool, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0,
                   "kind": {"kind": "three_axis", "strategy": "chamfer2d", "edges": edges, "width": 1.0, "tip_offset": 0.5}}),
        )["operation"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let op = chamfer(&mut s, "T2", json!([front, rim]));
    {
        let st = s.world_state().unwrap();
        let mfg = &s.doc.manufacture;
        let (si, oi) = mfg.find_operation(&op).unwrap();
        let su = &mfg.setups[si];
        let o = &su.operations[oi];
        let frame = Frame::of_operation(&su.wcs, o).unwrap();
        let OperationKind::ThreeAxis(strategy) = &o.kind else { panic!("a three-axis operation") };
        let (g, _, findings) = geometry(&st, su, &frame, strategy, mfg.tool("T2").unwrap()).unwrap();
        // One wall's edge of four, cut all round: said, and nothing else is.
        assert!(
            matches!(&findings[..], [Finding { kind: FindingKind::Note { text, .. }, .. }] if text.contains("the whole outline is cut")),
            "{findings:?}"
        );
        // Cut at the chamfer's top (the plate's top), round the walls' outline: the plate's
        // 60 x 40 outline and, from inside, the Ø6 hole.
        assert_eq!(g.top, Some(20.0));
        assert_eq!((g.regions.len(), g.openings.len()), (1, 1), "{g:?}");
        let bounds = |r: &Region2| {
            let pts: Vec<Vec2> = r.outer.segs.iter().filter_map(|sg| if let Seg2::Line { a, .. } = sg { Some(*a) } else { None }).collect();
            let xs = pts.iter().map(|p| p.x);
            let ys = pts.iter().map(|p| p.y);
            (xs.clone().fold(f64::MAX, f64::min), xs.fold(f64::MIN, f64::max), ys.clone().fold(f64::MAX, f64::min), ys.fold(f64::MIN, f64::max))
        };
        let (x0, x1, y0, y1) = bounds(&g.regions[0]);
        assert!(x0.abs() < 1e-9 && (x1 - 60.0).abs() < 1e-9 && y0.abs() < 1e-9 && (y1 - 40.0).abs() < 1e-9, "{:?}", g.regions[0]);
        let hole = &g.openings[0].outer.segs;
        assert!(
            hole.iter().all(|sg| matches!(sg, Seg2::Arc { center, radius, .. } if (center.x - 45.0).abs() < 1e-9 && (center.y - 20.0).abs() < 1e-9 && (radius - 3.0).abs() < 1e-9)),
            "{hole:?}"
        );
        // The modelled chamfers' widths across the top, which the operation's width is cut past
        // (George, 2026-12-22, like Fusion): 1 round the plate, 0.5 round the hole.
        assert!(g.region_chamfers.len() == 1 && (g.region_chamfers[0] - 1.0).abs() < 1e-9, "{:?}", g.region_chamfers);
        assert!(g.opening_chamfers.len() == 1 && (g.opening_chamfers[0] - 0.5).abs() < 1e-9, "{:?}", g.opening_chamfers);
    }
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let findings = made["generated"][0]["findings"].as_array().unwrap();
    assert!(findings.len() == 1 && findings[0]["text"].as_str().is_some_and(|t| t.contains("the whole outline is cut")), "{made}");
    // A 60° mill on a 45° chamfer is said, not refused.
    let other = chamfer(&mut s, "T3", json!([front]));
    let made = run(&mut s, "cam.operation.generate", json!({"operation": other}));
    let said = made["generated"][0]["findings"].to_string();
    assert!(said.contains("45.0° from vertical") && said.contains("this 60° chamfer mill cuts 30.0°") && said.contains("Simulate"), "{said}");
}

#[test]
fn a_holes_round_top_edge_reads_as_its_centre_height_and_diameter() {
    let (s, _) = plate();
    let rim = part_edge(&s, |p| (p.z - 20.0).abs() < 1e-9 && (((p.x - 45.0).powi(2) + (p.y - 20.0).powi(2)).sqrt() - 3.0).abs() < 1e-6);
    let front = part_edge(&s, |p| p.y.abs() < 1e-9 && (p.z - 20.0).abs() < 1e-9);
    let st = s.world_state().unwrap();
    let su = &s.doc.manufacture.setups[0];
    let frame = Frame::of_wcs(&su.wcs).unwrap();
    let (b, i) = locate(&st, &su.part_bodies, &rim, RefKind::Edge).unwrap();
    let (at, top, d) = hole_rim(&frame, b, i, &rim).unwrap();
    assert!((at.x - 45.0).abs() < 1e-9 && (at.y - 20.0).abs() < 1e-9 && (top - 20.0).abs() < 1e-9 && (d - 6.0).abs() < 1e-9, "{at:?} {top} {d}");
    let (b, i) = locate(&st, &su.part_bodies, &front, RefKind::Edge).unwrap();
    assert!(hole_rim(&frame, b, i, &front).unwrap_err().contains("not round"));
}

/// A toolpath made in one setup is not shown once its operation is dragged to a setup with
/// another zero (Verify Vera, on #220): the setup is part of what the toolpath was made from.
#[test]
fn a_toolpath_goes_stale_when_its_operation_moves_to_another_setup() {
    let (mut s, setup) = plate();
    let engrave = json!({"kind": "three_axis", "strategy": "engrave", "content": {"content": "text", "text": "I"}, "start": [5.0, 5.0], "top": 20.0,
        "face": null, "height": 4.0, "depth": 0.2, "angle": 0.0, "clearance": 2.0, "sharp_corners": false});
    let op = add_op(&mut s, &setup, engrave);
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(shown_toolpaths(&s).iter().any(|t| t.operation == op));
    let lower = run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 20, "part_bodies": ["Part"], "wcs": {"origin_at": {"at": "stock", "x": "min", "y": "min", "z": "min"}}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    run(&mut s, "cam.operation.move", json!({"operation": op, "setup": lower}));
    assert!(!shown_toolpaths(&s).iter().any(|t| t.operation == op), "the old toolpath is not shown for the moved operation");
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(shown_toolpaths(&s).iter().any(|t| t.operation == op && t.setup == lower), "made again, it is shown in its new setup");
}

/// A STEP file's part is checked beside the window and may be repaired after it is shown: other
/// bodies in a document that did not change. A toolpath made on the part as read, looked at
/// before, is not current afterwards (2026-12-24: the first opening of a die block checked its
/// toolpaths on another part than every later one).
#[test]
fn a_toolpath_goes_stale_when_an_imported_part_is_repaired_after_it() {
    let dir = std::env::temp_dir().join(format!("solidcraft-repaired-after-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let step = dir.join("block.step");
    let mut made = Session::default();
    run(&mut made, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new"}));
    run(&mut made, "file.export", json!({"path": step}));
    let mut s = Session::default();
    let import = run(&mut s, "file.insert_step", json!({"path": step, "link": false}))["feature"].as_u64().unwrap();
    let part = s.world_state().unwrap().bodies.first().unwrap().name.clone();
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let around = json!({"side": 2.0, "top": 1.0, "bottom": 0.0});
    let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": [part], "stock_around": around}))["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let shown = |s: &Session| shown_toolpaths(s).iter().any(|t| t.operation == op);
    assert!(shown(&s));
    let (revision, doc, key) = (s.doc_revision(), s.doc.clone(), setup_toolpaths_key(&s, &setup));
    assert!(key.is_some());

    // The check ends with the part repaired: here half as wide, to tell the two apart.
    let repaired = solidcraft_kernel::box_solid(Vec3::ZERO, Vec3::new(60.0, 20.0, 20.0)).unwrap();
    let faces = repaired.face_count();
    let body = solidcraft_kernel::HealedBody { index: 0, body: repaired, face_origin: vec![0; faces], face_source: (0..faces).collect() };
    let checks = solidcraft_kernel::ImportChecks::ended_for_tests(Vec::new(), vec![body]);
    let r = s.model.results.iter_mut().find(|r| r.id == import).unwrap();
    r.import_report =
        Some(Arc::new(solidcraft_kernel::ImportReport { parts: 1, solids: 1, issues: Vec::new(), single_root: true, split_edges: 0, checks }));
    assert!(s.settle_import_checks(), "the repair is taken");
    assert!(Arc::ptr_eq(&doc, &s.doc), "the document stood still");
    assert!(!shown(&s), "made on the part as read");
    assert_eq!(setup_toolpaths_key(&s, &setup), None);
    assert_ne!(s.doc_revision(), revision, "what the window keeps for the design is worked out again");

    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(shown(&s), "made again on the repaired part");
    let settled = s.doc_revision();
    assert!(!s.settle_import_checks());
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert_eq!(s.doc_revision(), settled, "taken once");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Looking at another component, or a part moved and put back without capturing it, places the
/// bodies anew from the same model: a toolpath on a part in a component stays current.
#[test]
fn a_toolpath_stays_current_through_view_only_changes_of_a_component() {
    let mut s = Session::default();
    run(&mut s, "component.create", json!({"name": "Plate", "grounded": false}));
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new"}));
    run(&mut s, "component.activate", json!({"component": 0}));
    let part = s.world_state().unwrap().bodies.first().unwrap().name.clone();
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let around = json!({"side": 2.0, "top": 1.0, "bottom": 0.0});
    let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": [part], "stock_around": around}))["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let shown = |s: &Session| shown_toolpaths(s).iter().any(|t| t.operation == op);
    assert!(shown(&s));
    let revision = s.doc_revision();

    let plate = s.doc.occurrences.first().unwrap().component;
    s.active_component = plate;
    assert!(shown(&s), "the plate's component active");
    s.active_component = 0;
    assert!(shown(&s), "and the design again");

    let (occurrence, placed) = s.doc.occurrences.first().map(|o| (o.id, o.transform)).unwrap();
    let mut moved = placed;
    moved[3][0] += 25.0;
    s.pending_moves.insert(occurrence, moved);
    let _ = shown(&s);
    s.pending_moves.remove(&occurrence);
    assert!(shown(&s), "moved and put back");
    assert_eq!(s.doc_revision(), revision, "none of it changed the design");
}

/// Operation `op`'s geometry as generate reads it, bore starts filled.
fn geometry_of(s: &Session, op: &str) -> std::result::Result<Geometry, String> {
    let st = s.world_state().unwrap();
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(op).unwrap();
    let setup = &mfg.setups[si];
    let o = &setup.operations[oi];
    let frame = Frame::of_operation(&setup.wcs, o).unwrap();
    let (mut g, _, left) = geometry(&st, setup, &frame, strategy_of(o).unwrap(), mfg.tool(&o.tool).unwrap())?;
    // A pick left out (go-through) is read here as the reason it was left out.
    let whys: Vec<String> =
        left.iter().filter_map(|f| if let FindingKind::PickLeftOut { why, .. } = &f.kind { Some(why.clone()) } else { None }).collect();
    if !whys.is_empty() {
        return Err(whys.join("; "));
    }
    bore_starts(s, &st, setup, oi, &frame, strategy_of(o).unwrap(), true, &mut g, Stop::NEVER);
    Ok(g)
}

fn tool_of(id: &str, number: u32, kind: &str, diameter: f64) -> Value {
    let mut t = end_mill(id);
    t["number"] = json!(number);
    t["kind"] = json!(kind);
    t["diameter"] = json!(diameter);
    t["shaft_diameter"] = json!(diameter);
    t
}

pub(crate) fn add_op_with(s: &mut Session, setup: &str, tool: &str, kind: Value) -> String {
    run(
        s,
        "cam.operation.create",
        json!({"setup": setup, "tool": tool, "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 600.0, "plunge_feed": 200.0}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn a_bore_reads_its_hole_and_what_an_earlier_drill_left_there() {
    let (mut s, setup) = plate();
    run(&mut s, "cam.tools.add", json!({"tools": [tool_of("T2", 2, "flat_end_mill", 3.0), tool_of("T3", 3, "drill", 2.0)]}));
    let hole = hole_face(&s);
    let bore = |s: &mut Session, internal: bool| {
        add_op_with(
            s,
            &setup,
            "T2",
            json!({"kind": "three_axis", "strategy": "bore", "holes": [hole], "internal": internal, "passes": passes(20.0, 10.0)}),
        )
    };
    let op = bore(&mut s, true);
    let g = geometry_of(&s, &op).unwrap();
    assert_eq!(g.bores.len(), 1);
    let b = g.bores[0];
    assert!((b.at.x - 45.0).abs() < 1e-9 && (b.at.y - 20.0).abs() < 1e-9 && (b.diameter - 6.0).abs() < 1e-9, "{b:?}");
    assert!(b.full, "a whole drilled hole");
    assert_eq!((b.start_diameter, b.start_bottom), (None, None), "nothing before it: from solid");
    assert!(b.floor, "the hole stops 10 mm down: part metal under it");
    // What the form says All takes: read before the bore is saved, from what is there before it.
    let told = |s: &Session, editing: Option<&str>, internal: bool| {
        let kind = json!({"kind": "three_axis", "strategy": "bore", "holes": [hole], "internal": internal, "passes": passes(20.0, 12.0),
            "radial_passes": 1, "finishing_passes": 2});
        bore_passes(s, &setup, editing, "T2", &serde_json::from_value(kind).unwrap()).unwrap()
    };
    let solid = told(&s, None, true);
    assert!(solid.applies && solid.all.is_some_and(|(few, many)| few == many && few >= 2), "{solid:?}");
    assert_eq!(told(&s, Some(&op), true), solid);
    assert_eq!(told(&s, None, false), BorePasses { applies: false, all: None }, "a boss has no such number");
    // Generated: a toolpath that stays inside the 6 mm hole (the 3 mm tool's centre within 1.5).
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(made["generated"][0]["stats"]["cutting_length"].as_f64().unwrap() > 0.0, "{made}");
    for m in moves_of(&mut s, &op) {
        if m.to[2] < 20.0 - 1e-6 && !matches!(m.kind, MoveKind::Section { .. }) {
            assert!(((m.to[0] - 45.0).powi(2) + (m.to[1] - 20.0).powi(2)).sqrt() <= 1.5 + 1e-6, "{m:?}");
        }
    }
    // A spot drill before it is no pilot: still from solid.
    let mut spot = tool_of("T4", 4, "spot_drill", 2.0);
    spot["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    let mut drill_tool = tool_of("T3", 3, "drill", 2.0);
    drill_tool["tip_angle"] = json!(118.0_f64.to_radians());
    run(&mut s, "cam.tools.add", json!({"tools": [spot, drill_tool]}));
    let drill_op = |s: &mut Session, tool: &str| {
        let d = add_op_with(
            s,
            &setup,
            tool,
            json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}}),
        );
        run(s, "cam.operation.move", json!({"operation": d, "before": op}));
        d
    };
    let key = key_of(&s, &op).unwrap();
    let spotted = drill_op(&mut s, "T4");
    assert_ne!(key_of(&s, &op).unwrap(), key, "what it reads of earlier operations is in its key");
    let b = geometry_of(&s, &op).unwrap().bores[0];
    assert_eq!((b.start_diameter, b.start_bottom), (None, None), "a spot drill's hole is no pilot");
    // A 2 mm drill before it: the bore starts from that hole, down to where the drill's point
    // begins (its whole diameter), read off the drill's own cycle.
    let drill = drill_op(&mut s, "T3");
    // Not generated yet: the form's count makes nothing and tells no number (Verify Vera).
    let made = |s: &Session| current_toolpath(s, &drill).is_some();
    assert_eq!(told(&s, Some(&op), true), BorePasses { applies: true, all: None });
    assert!(!made(&s), "the count made no toolpath");
    let before = toolpaths_made();
    run(&mut s, "cam.operation.generate", json!({"operation": drill}));
    assert!(made(&s) && toolpaths_made() > before, "what the form asks again on");
    assert!(told(&s, Some(&op), true).all.is_some());
    let cycle = moves_of(&mut s, &drill)
        .into_iter()
        .find_map(|m| match m.kind {
            MoveKind::Cycle { depth, .. } => Some((m.to, depth)),
            _ => None,
        })
        .unwrap();
    assert!((cycle.0[0] - 45.0).abs() < 1e-9 && (cycle.0[1] - 20.0).abs() < 1e-9);
    let full = cycle.0[2] - cycle.1 + 1.0 / 59.0_f64.to_radians().tan();
    let b = geometry_of(&s, &op).unwrap().bores[0];
    assert_eq!(b.start_diameter, Some(2.0));
    assert!(b.start_bottom.is_some_and(|z| (z - full).abs() < 1e-9), "{b:?} vs {full}");
    // Suppressed, the drill made nothing: from solid again.
    run(&mut s, "cam.operation.update", json!({"operation": drill, "suppressed": true}));
    assert_eq!(geometry_of(&s, &op).unwrap().bores[0].start_diameter, None);
    let _ = spotted;
    // A drill the bore's own size is a pilot too: only the finishing ring is left (Bench Ben).
    let mut same = tool_of("T5", 5, "drill", 6.0);
    same["tip_angle"] = json!(118.0_f64.to_radians());
    run(&mut s, "cam.tools.add", json!({"tools": [same]}));
    let same_drill = drill_op(&mut s, "T5");
    run(&mut s, "cam.operation.generate", json!({"operation": same_drill}));
    assert_eq!(geometry_of(&s, &op).unwrap().bores[0].start_diameter, Some(6.0));
    assert_eq!(told(&s, Some(&op), true).all, Some((1, 1)), "drilled to size before it");
    // Bored only as deep as the drill is full width (its point ends 1.8 mm lower), the bore is one
    // ring that takes no stock, so it is never over the engagement limit (Verify Vera).
    let to_size = add_op_with(
        &mut s,
        &setup,
        "T2",
        json!({"kind": "three_axis", "strategy": "bore", "holes": [hole], "internal": true, "passes": passes(20.0, 12.0)}),
    );
    let made = run(&mut s, "cam.operation.generate", json!({"operation": to_size}));
    assert!(made["generated"][0]["stats"]["cutting_length"].as_f64().unwrap() > 0.0, "{made}");
    assert!(!made["generated"][0]["findings"].to_string().contains("engagement_over_limit"), "{made}");
    // Picked as a boss, the hole is refused by name.
    let wrong = bore(&mut s, false);
    assert!(geometry_of(&s, &wrong).unwrap_err().contains("is a hole"));
}

#[test]
fn a_bore_starts_from_a_hole_an_earlier_setup_drilled_from_the_other_side() {
    // An 8 mm hole through the 20 mm plate, drilled 6 mm from the top in setup 1; setup 2 is the
    // plate turned over (its Z is the design's -Z, zero on the plate's bottom), its stock what
    // setup 1 left, and bores the hole from there.
    let (mut s, first) = plate();
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 4, "height": 20, "base": [53, 33, 0], "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}),
    );
    let mut point = tool_of("T4", 4, "drill", 6.0);
    point["tip_angle"] = json!(118.0_f64.to_radians());
    run(&mut s, "cam.tools.add", json!({"tools": [tool_of("T2", 2, "flat_end_mill", 3.0), tool_of("T3", 3, "flat_end_mill", 6.0), point]}));
    let hole = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 4.0).abs() < 1e-9));
    let drill = |s: &mut Session, tool: &str| {
        add_op_with(s, &first, tool, json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}}))
    };
    let setup = |s: &mut Session, stock: Value| {
        run(
            s,
            "cam.setup.create",
            json!({"part_bodies": ["Part"], "stock": stock, "wcs": {"origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, -1.0]}}),
        )["setup"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let second = setup(&mut s, json!({"kind": "from_setup", "setup": first}));
    let mut kind = json!({"kind": "three_axis", "strategy": "bore", "holes": [hole], "passes": passes(0.0, -10.0), "radial_passes": 1});
    let op = add_op_with(&mut s, &second, "T2", kind.clone());
    let b = geometry_of(&s, &op).unwrap().bores[0];
    assert_eq!((b.start_diameter, b.start_top, b.start_bottom), (None, None, None), "nothing drilled yet: solid");
    assert!(b.floor, "bored 10 of the 20 mm through: what is under it holds a core");
    let mut through = kind.clone();
    through["passes"] = passes(0.0, -20.0);
    let through = add_op_with(&mut s, &second, "T2", through);
    assert!(!geometry_of(&s, &through).unwrap().bores[0].floor, "right through, nothing does");
    // Drilled with an end mill, full size to the plate's bottom: used, .010 in smaller all round,
    // open below and up to the bore's top.
    let key = key_of(&s, &op).unwrap();
    let flat = drill(&mut s, "T3");
    assert_ne!(key_of(&s, &op).unwrap(), key, "the earlier setup is in its key");
    // Either setup called something else moves nothing.
    let key = key_of(&s, &op).unwrap();
    for (setup, name) in [(&first, "OP50-1"), (&second, "OP60 other side")] {
        run(&mut s, "cam.setup.update", json!({"setup": setup, "name": name}));
        assert_eq!(key_of(&s, &op).unwrap(), key, "{name}");
    }
    let b = geometry_of(&s, &op).unwrap().bores[0];
    assert!(b.start_diameter.is_some_and(|d| (d - (6.0 - 0.508)).abs() < 1e-9), "{b:?}");
    assert!(b.start_bottom.is_none() && b.start_top.is_some_and(|z| z.abs() < 1e-9), "{b:?}");
    let found = findings_of(&mut s, &op);
    assert!(!found.iter().any(|(k, _)| k == "core_left"), "open in the middle: {found:?}");
    // Left out of the program, it made nothing: from solid, and one pass leaves a core standing.
    run(&mut s, "cam.operation.update", json!({"operation": flat, "suppressed": true}));
    assert_eq!(geometry_of(&s, &op).unwrap().bores[0].start_diameter, None);
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(made["generated"][0]["findings"].to_string().contains("core_left"), "{made}");
    // A drill whose point ends at the plate's bottom is full size only to 1.8 mm short of it.
    drill(&mut s, "T4");
    let b = geometry_of(&s, &op).unwrap().bores[0];
    let short = 3.0 / 59.0_f64.to_radians().tan();
    assert!(b.start_top.is_some_and(|z| (z + short).abs() < 1e-9), "{b:?} vs {short}");
    // A narrower hole right through is used before that wider one that stops short.
    run(&mut s, "cam.tools.add", json!({"tools": [tool_of("T5", 5, "flat_end_mill", 5.0)]}));
    drill(&mut s, "T5");
    let b = geometry_of(&s, &op).unwrap().bores[0];
    assert!(b.start_diameter.is_some_and(|d| (d - (5.0 - 0.508)).abs() < 1e-9) && b.start_top.is_some_and(|z| z.abs() < 1e-9), "{b:?}");
    // Stock that is not what the first setup left: its holes are not read.
    run(&mut s, "cam.operation.update", json!({"operation": flat, "suppressed": false}));
    let own = setup(&mut s, json!({"kind": "box", "min": [-1.0, -41.0, -21.0], "max": [61.0, 1.0, 0.0]}));
    kind["radial_passes"] = Value::Null;
    let alone = add_op_with(&mut s, &own, "T2", kind);
    assert_eq!(geometry_of(&s, &alone).unwrap().bores[0].start_diameter, None);
}

#[test]
fn a_hole_s_cone_is_bored_from_the_bore_before_it_and_stops_over_a_floor() {
    // An 8 mm hole through the plate, its edge chamfered 2 mm at 45 degrees (12 mm across at the
    // top face, 8 mm at 18), bored first, then the chamfer bored with a 4 mm ball.
    let (mut s, setup) = plate();
    let cut = |s: &mut Session, base: [f64; 3]| {
        run(
            s,
            "solid.cylinder",
            json!({"radius": 4, "height": 20.0 - base[2], "base": base, "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}),
        );
        run(s, "solid.chamfer", json!({"edges": [[base[0] + 4.0, base[1], 20]], "distance": 2, "body": "Part"}));
    };
    cut(&mut s, [53.0, 33.0, 0.0]);
    let mut ball = tool_of("T4", 4, "ball_end_mill", 4.0);
    ball["corner_radius"] = json!(2.0);
    run(&mut s, "cam.tools.add", json!({"tools": [tool_of("T2", 2, "flat_end_mill", 5.0), ball]}));
    let wall = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 4.0).abs() < 1e-9));
    let cone = face_named(&s, |f| matches!(f, FaceSurface::Cone { .. }));
    let bore = |s: &mut Session, tool: &str, face: &str, bottom: f64| {
        add_op_with(s, &setup, tool, json!({"kind": "three_axis", "strategy": "bore", "holes": [face], "passes": passes(20.0, bottom)}))
    };
    bore(&mut s, "T2", &wall, 0.0);
    let op = bore(&mut s, "T4", &cone, 18.0);
    let b = geometry_of(&s, &op).unwrap().bores[0];
    let c = b.cone.unwrap();
    for (got, want) in [(c.top_diameter, 12.0), (c.bottom_diameter, 8.0), (c.top, 20.0), (c.bottom, 18.0), (b.at.x, 53.0), (b.at.y, 33.0)] {
        assert!((got - want).abs() < 1e-6, "{got} not {want}: {b:?}");
    }
    assert!(b.full && b.start_diameter.is_some_and(|d| (d - 8.0).abs() < 1e-6), "from the hole bored before it: {b:?}");
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let found: Vec<Finding> = serde_json::from_value(made["generated"][0]["findings"].clone()).unwrap();
    // The ball starts over the 1 mm of raw stock no facing took off the plate, with nothing to say.
    assert!(found.is_empty(), "{found:?}");
    let deepest = |s: &mut Session, op: &str| moves_of(s, op).iter().filter(|m| m.to[2] > 1.0).map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
    // The ball touches the bottom edge with its tip 2 (1 - sin 45) under it.
    let under = 2.0 * (1.0 - std::f64::consts::FRAC_1_SQRT_2);
    assert!((deepest(&mut s, &op) - (18.0 - under)).abs() < 1e-3);
    // A flat end mill has no corner to touch a cone with: said, and nothing cut.
    let flat = bore(&mut s, "T2", &cone, 18.0);
    let made = run(&mut s, "cam.operation.generate", json!({"operation": flat}));
    assert!(made["generated"][0]["findings"].to_string().contains("ball or bull"), "{made}");

    // The same chamfer over a floor .2 mm under it: the ball stops with its tip on the floor.
    let (mut s, setup) = plate();
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 4, "height": 2.2, "base": [53, 33, 17.8], "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}),
    );
    run(&mut s, "solid.chamfer", json!({"edges": [[57, 33, 20]], "distance": 2, "body": "Part"}));
    let mut ball = tool_of("T4", 4, "ball_end_mill", 4.0);
    ball["corner_radius"] = json!(2.0);
    run(&mut s, "cam.tools.add", json!({"tools": [ball]}));
    let cone = face_named(&s, |f| matches!(f, FaceSurface::Cone { .. }));
    let op = add_op_with(&mut s, &setup, "T4", json!({"kind": "three_axis", "strategy": "bore", "holes": [cone], "passes": passes(20.0, 18.0)}));
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(made["generated"][0]["findings"].to_string().contains("under this cone"), "{made}");
    let low = moves_of(&mut s, &op).iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
    // On it or a hair over, never into it. The measure may read .0051 over (twice the facets' slack,
    // 2 x (.00125 + the body's tolerance), and 1e-4 of arithmetic): the search stops within that of
    // the floor, then backs off by it.
    assert!((17.8 - 1e-6..17.8 + 0.011).contains(&low), "{low}");

    // A corner of the plate far from the hole .15 mm loose, as a STEP file's can be: the ball
    // still stops where it did. Its allowance (.3 mm) is more than the way to the floor.
    let g = geometry_of(&s, &op).unwrap();
    let st = s.world_state().unwrap();
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(&op).unwrap();
    let frame = Frame::of_operation(&mfg.setups[si].wcs, &mfg.setups[si].operations[oi]).unwrap();
    let heights: solidcraft_doc::manufacture::model::Passes = serde_json::from_value(passes(20.0, 18.0)).unwrap();
    let reach = |st: &ModelState| {
        let mut g = g.clone();
        g.bores[0].cone.as_mut().unwrap().reach = None;
        cone_reaches(st, &["Part".to_string()], &frame, mfg.tool("T4").unwrap(), &heights, Stop::NEVER, &mut g);
        g.bores[0].cone.unwrap().reach.unwrap()
    };
    let mut loose = ModelState::clone(&st);
    let body = &mut loose.bodies.iter_mut().find(|b| b.name == "Part").unwrap().body;
    let mut record = body.record().clone();
    let corner = record.vertices.iter_mut().find(|v| v.point == [0.0; 3]).unwrap();
    (corner.point, corner.tolerance) = ([0.05; 3], 0.15);
    *body = solidcraft_kernel::Body::from_record(record).unwrap();
    let exact = solidcraft_cam_part::PartSolid::new(vec![body.clone()]).unwrap();
    assert!(solidcraft_cam_part::FacetSolid::from_part(exact, CONE_FACETS, CLEAR_WITHIN).unwrap().loose_facets() > 0);
    let (tight, far) = (reach(&st), reach(&loose));
    assert!(tight.0 > 18.0 + 0.1, "the floor does not stop it: {tight:?}");
    assert_eq!(tight, far);
}

#[test]
fn a_core_bored_from_both_sides_is_loose_once_the_two_bores_meet() {
    // An 8 mm hole through the 20 mm plate, one pass from each side: setup 1 from the top, setup 2
    // (the plate turned over, its stock what setup 1 left) 10 mm deep from the bottom.
    let (mut s, first) = plate();
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 4, "height": 20, "base": [53, 33, 0], "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}),
    );
    run(&mut s, "cam.tools.add", json!({"tools": [tool_of("T2", 2, "flat_end_mill", 3.0)]}));
    let hole = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 4.0).abs() < 1e-9));
    let other = hole_face(&s);
    let second = run(
        &mut s,
        "cam.setup.create",
        json!({"part_bodies": ["Part"], "stock": {"kind": "from_setup", "setup": first},
               "wcs": {"origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, -1.0]}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let bore = |face: &str, top: f64, bottom: f64| json!({"kind": "three_axis", "strategy": "bore", "holes": [face], "passes": passes(top, bottom), "radial_passes": 1});
    let op = add_op_with(&mut s, &second, "T2", bore(&hole, 0.0, -10.0));
    let loose = |s: &mut Session| {
        let made = run(s, "cam.operation.generate", json!({"operation": op}));
        let found = made["generated"][0]["findings"].as_array().unwrap().iter().find(|f| f["kind"] == "core_left").cloned();
        found.expect("a core is left")["loose"].as_bool().unwrap()
    };
    assert!(!loose(&mut s), "nothing before it: 10 mm of stock under the core");
    // Another hole cut deeper before it is not this one's bottom.
    add_op_with(&mut s, &first, "T2", bore(&other, 20.0, 10.0));
    assert!(!loose(&mut s), "a hole beside it");
    // 9 deep and 10 deep of 20: 1 mm is left between them. 11 and 10: they meet.
    let from_top = add_op_with(&mut s, &first, "T2", bore(&hole, 20.0, 11.0));
    assert!(!loose(&mut s), "9 and 10 of 20 leave 1 mm between them");
    run(&mut s, "cam.operation.update", json!({"operation": from_top, "kind": bore(&hole, 20.0, 9.0)}));
    assert!(loose(&mut s), "11 and 10 of 20 meet");
    run(&mut s, "cam.operation.update", json!({"operation": from_top, "suppressed": true}));
    assert!(!loose(&mut s), "left out of the program, it cut nothing");
}

#[test]
fn a_bore_is_made_again_when_a_body_only_an_earlier_setup_uses_changes() {
    // Setup 1 also cuts a block setup 2 doesn't name; setup 2's stock is what setup 1 left.
    let (mut s, first) = plate();
    for (name, x) in [("Beside", 100.0), ("Apart", 200.0)] {
        run(&mut s, "solid.box", json!({"length": 20, "width": 20, "height": 20, "corner": [x, 0, 0], "operation": "new", "body_name": name}));
    }
    run(&mut s, "cam.setup.update", json!({"setup": first, "part_bodies": ["Part", "Beside"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [tool_of("T2", 2, "flat_end_mill", 3.0)]}));
    let second = run(
        &mut s,
        "cam.setup.create",
        json!({"part_bodies": ["Part"], "stock": {"kind": "from_setup", "setup": first},
               "wcs": {"origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, 1.0]}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let hole = hole_face(&s);
    let op = add_op_with(
        &mut s,
        &second,
        "T2",
        json!({"kind": "three_axis", "strategy": "bore", "holes": [hole], "passes": passes(20.0, 12.0), "radial_passes": 1}),
    );
    let reused = |s: &mut Session| run(s, "cam.operation.generate", json!({"operation": op}))["generated"][0]["reused"].as_bool().unwrap();
    assert!(!reused(&mut s) && reused(&mut s));
    let cut = |s: &mut Session, body: &str, x: f64| {
        run(s, "solid.box", json!({"length": 5, "width": 5, "height": 5, "corner": [x, 0, 15], "operation": "cut", "targets": [body]}));
    };
    cut(&mut s, "Apart", 200.0);
    assert!(reused(&mut s), "a body no setup names");
    cut(&mut s, "Beside", 100.0);
    assert!(!reused(&mut s), "what setup 1's toolpaths were made from changed");
}

#[test]
fn a_boss_is_bored_outside_from_the_stock_round_it() {
    let (mut s, setup) = plate();
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 5, "height": 5, "base": [20, 20, 20], "axis": [0, 0, 1], "operation": "join", "targets": ["Part"]}),
    );
    run(&mut s, "cam.tools.add", json!({"tools": [tool_of("T2", 2, "flat_end_mill", 6.0)]}));
    let wall = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 5.0).abs() < 1e-9));
    let op = add_op_with(
        &mut s,
        &setup,
        "T2",
        json!({"kind": "three_axis", "strategy": "bore", "holes": [wall], "internal": false, "passes": passes(25.0, 20.0)}),
    );
    let b = geometry_of(&s, &op).unwrap().bores[0];
    assert!((b.diameter - 10.0).abs() < 1e-9 && b.full && b.start_bottom.is_none(), "{b:?}");
    // The stock runs 2 mm round the 60 x 40 plate: from (20, 20) its far corner is (62, 42).
    let far = 2.0 * (42.0_f64 * 42.0 + 22.0 * 22.0).sqrt();
    assert!(b.start_diameter.is_some_and(|d| (d - far).abs() < 1e-9), "{b:?}");
    let inside = add_op_with(&mut s, &setup, "T2", json!({"kind": "three_axis", "strategy": "bore", "holes": [wall], "passes": passes(25.0, 20.0)}));
    assert!(geometry_of(&s, &inside).unwrap_err().contains("is a boss"));
}

#[test]
fn a_trace_follows_picked_straight_and_round_edges() {
    let (mut s, setup) = plate();
    let top_circle = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let edges = b.body.edge_faces_and_points();
        let i = edges
            .iter()
            .position(|(_, pts)| {
                pts.len() > 2
                    && pts.iter().all(|p| (p.z - 20.0).abs() < 1e-9 && (((p.x - 45.0).powi(2) + (p.y - 20.0).powi(2)).sqrt() - 3.0).abs() < 1e-6)
            })
            .expect("the hole's top edge");
        format_geometry_ref("Part", &names[i])
    };
    let front = front_bottom_edge(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "trace", "curves": [top_circle, front], "passes": passes(20.0, 19.0)}));
    let g = geometry_of(&s, &op).unwrap();
    assert_eq!(g.paths.len(), 2);
    match g.paths[0][0] {
        Seg2::Arc { center, radius, sweep, .. } => {
            assert!((center.x - 45.0).abs() < 1e-9 && (center.y - 20.0).abs() < 1e-9 && (radius - 3.0).abs() < 1e-9);
            assert!((sweep.abs() - std::f64::consts::TAU).abs() < 1e-9, "the whole circle: {sweep}");
        }
        other => panic!("{other:?}"),
    }
    match g.paths[1][0] {
        Seg2::Line { a, b } => assert!(a.y.abs() < 1e-9 && b.y.abs() < 1e-9 && ((a.x - b.x).abs() - 60.0).abs() < 1e-9, "{a:?} {b:?}"),
        other => panic!("{other:?}"),
    }
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(made["generated"][0]["stats"]["cutting_length"].as_f64().unwrap() > 60.0, "{made}");
    // A side edge running up the part is not level: refused by name.
    let up = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let edges = b.body.edge_faces_and_points();
        let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(|p| p.x.abs() < 1e-9 && p.y.abs() < 1e-9)).expect("edge");
        format_geometry_ref("Part", &names[i])
    };
    let sloped = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "trace", "curves": [up], "passes": passes(20.0, 19.0)}));
    assert!(geometry_of(&s, &sloped).is_err());
}

/// A trace of a sketch's lines and text, from the front and from the back of its plane: every
/// path lies on the curve it was picked as, a text is one pick, and a changed word makes the
/// toolpath out of date.
#[test]
fn a_trace_follows_sketch_lines_and_text() {
    use super::super::manufacture_trace::{trace_sketch_pick, trace_sketch_words};
    use solidcraft_math::prelude::*;
    let (mut s, setup) = plate();
    // On the plate's top, and seen from below.
    for (y_dir, z) in [([0, 1, 0], 20.0), ([0, -1, 0], 0.0)] {
        run(&mut s, "sketch.create", json!({"plane": {"origin": [5, 5, z], "x_dir": [1, 0, 0], "y_dir": y_dir}, "name": "Marks"}));
        run(&mut s, "sketch.line", json!({"points": [[0, 0], [20, 0], [20, 5]]}));
        run(&mut s, "sketch.circle.center", json!({"center": [30, 10], "radius": 4}));
        run(&mut s, "sketch.text", json!({"text": "OP 50", "at": [2, 12], "height": 6}));
        run(&mut s, "sketch.finish", json!({}));
        let sketch = s.world_state().unwrap().sketches.last().unwrap().feature;
        let solved = |s: &Session| s.world_state().unwrap().sketch(sketch).unwrap().clone();
        let marks = solved(&s);
        let letter = marks.sketch.curves.iter().find(|c| c.link.is_some()).unwrap();
        let line = marks.sketch.curves.iter().find(|c| c.link.is_none()).unwrap();
        let pick = |id: &str| trace_sketch_pick(&s, &crate::Sel::ExternalSketchCurve { sketch, id: id.to_string() }).unwrap();
        let (text, one) = (pick(&letter.id), pick(&line.id));
        assert_eq!((text.0, Some(&text.1)), (sketch, letter.link.as_ref()), "a letter picks the whole text");
        assert_eq!(one, (sketch, line.id.clone()));
        assert_eq!(trace_sketch_words(&s, sketch, Some(&text.1)), Some((marks.name.clone(), Some("OP 50".to_string()))));
        assert_eq!(trace_sketch_words(&s, sketch, Some(&one.1)), Some((marks.name.clone(), Some("line".to_string()))));
        let trace = |curves: Value| json!({"kind": "three_axis", "strategy": "trace", "sketch_curves": [{"sketch": sketch, "curves": curves}], "passes": passes(20.0, 19.8)});
        let whole = add_op(&mut s, &setup, trace(json!([])));
        let words = add_op(&mut s, &setup, trace(json!([text.1])));
        let both = add_op(&mut s, &setup, trace(json!([one.1, text.1, letter.id])));
        let (all, of_text) = (geometry_of(&s, &whole).unwrap().paths, geometry_of(&s, &words).unwrap().paths);
        assert_eq!(all.len(), marks.sketch.curves.iter().filter(|c| !c.construction).count());
        assert_eq!(of_text.len(), marks.sketch.link_curves(&text.1).len());
        assert_eq!(geometry_of(&s, &both).unwrap().paths.len(), of_text.len() + 1, "a letter picked with its text is followed once");
        // Where the sketch's own points lie on the setup, less than .0003 in off a path.
        let wcs = &s.doc.manufacture.setups[0].wcs;
        let frame = Frame::of_wcs(wcs).unwrap();
        for i in 0..marks.sketch.curves.len() {
            for piece in marks.sketch.exact_pieces(i) {
                for t in [0.0, 0.3, 0.7, 1.0] {
                    let q = piece.point_at(t);
                    let q = marks.plane.origin + marks.plane.x * q.x + marks.plane.y * q.y;
                    let q = frame.point_in([q.x, q.y, q.z]);
                    let off = all.iter().flatten().map(|p| p.distance_to(Vec2::new(q[0], q[1]))).fold(f64::INFINITY, f64::min);
                    assert!(off < 0.0076, "{off} at {q:?}");
                }
            }
        }
        let found = findings_of(&mut s, &words);
        assert!(!cuts_at(&mut s, &words, 19.8).is_empty(), "{found:?}");
        // Another text on the sketch leaves the toolpaths of this one and of the line as they are.
        let alone = add_op(&mut s, &setup, trace(json!([one.1])));
        run(&mut s, "cam.operation.generate", json!({"operation": alone}));
        let old = |s: &Session| out_of_date(s);
        assert!(!old(&s).contains(&words) && !old(&s).contains(&alone));
        run(&mut s, "sketch.edit", json!({"sketch": marks.name}));
        run(&mut s, "sketch.text", json!({"text": "7", "at": [2, 30], "height": 4}));
        run(&mut s, "sketch.finish", json!({}));
        assert!(!old(&s).contains(&words) && !old(&s).contains(&alone), "another text is not this one");
        for op in [whole, words, both, alone] {
            run(&mut s, "cam.operation.delete", json!({"operation": op}));
        }
        run(&mut s, "timeline.delete", json!({"feature": marks.name}));
    }
    // A sketch standing up, and one that is gone, are left out with why.
    run(&mut s, "sketch.create", json!({"plane": "XZ", "name": "Up"}));
    run(&mut s, "sketch.line", json!({"points": [[0, 0], [20, 0]]}));
    run(&mut s, "sketch.finish", json!({}));
    let up = s.world_state().unwrap().sketches.last().unwrap().feature;
    let kind = json!({"kind": "three_axis", "strategy": "trace", "passes": passes(20.0, 19.8),
        "sketch_curves": [{"sketch": up, "curves": []}, {"sketch": 9999, "curves": ["l1"]}]});
    let op = add_op(&mut s, &setup, kind);
    let why = geometry_of(&s, &op).unwrap_err();
    assert!(why.contains("not at right angles to the tool") && why.contains("no longer in the design"), "{why}");
}

/// George's go-through rule (Iggy, 2026-12-10: Bore and Trace as #331 made the others): a pick
/// that can't be read is left out with a red finding and the rest is still cut.
#[test]
fn bore_and_trace_leave_out_a_pick_they_cannot_read_and_cut_the_rest() {
    let (s, _) = plate();
    let (hole, floor, front) = (hole_face(&s), floor_face(&s), front_bottom_edge(&s));
    let up = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let edges = b.body.edge_faces_and_points();
        let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(|p| p.x.abs() < 1e-9 && p.y.abs() < 1e-9)).expect("edge");
        format_geometry_ref("Part", &names[i])
    };
    let st = s.world_state().unwrap();
    let su = &s.doc.manufacture.setups[0];
    let frame = Frame::of_wcs(&su.wcs).unwrap();
    let read = |strategy: Value| {
        let strategy: Strategy = serde_json::from_value(strategy).unwrap();
        geometry(&st, su, &frame, &strategy, &serde_json::from_value::<Tool>(end_mill("T1")).unwrap()).unwrap()
    };
    let picks_left = |left: &[Finding]| -> Vec<String> {
        left.iter().filter_map(|f| if let FindingKind::PickLeftOut { pick, .. } = &f.kind { Some(pick.clone()) } else { None }).collect()
    };
    let (g, used, left) = read(json!({"strategy": "bore", "holes": [hole, floor], "passes": passes(20.0, 10.0)}));
    assert_eq!(g.bores.len(), 1);
    assert_eq!(used, ["Part"]);
    assert_eq!(picks_left(&left), std::slice::from_ref(&floor));
    let (g, _, left) = read(json!({"strategy": "trace", "curves": [front, up], "passes": passes(0.0, -1.0)}));
    assert_eq!(g.paths.len(), 1);
    assert_eq!(picks_left(&left), [up]);
    // Nothing readable: no geometry, and the strategy names that.
    let (g, _, left) = read(json!({"strategy": "bore", "holes": [floor], "passes": passes(20.0, 10.0)}));
    assert!(g.bores.is_empty() && left.len() == 1);
}

#[test]
fn a_pilot_hole_counts_only_as_deep_as_its_tool_cuts_its_whole_diameter() {
    let tool = |kind: &str, corner: f64, tip: Option<f64>| -> Tool {
        let mut t = tool_of("T", 1, kind, 4.0);
        t["corner_radius"] = json!(corner);
        t["tip_angle"] = json!(tip);
        serde_json::from_value(t).unwrap()
    };
    let at = |t: &Tool| full_diameter_depth(t, 10.0);
    // A ball saved with no corner radius is still round to its whole radius.
    assert_eq!(at(&tool("ball_end_mill", 0.0, None)), Some(8.0));
    assert_eq!(at(&tool("ball_end_mill", 2.0, None)), Some(8.0));
    assert_eq!(at(&tool("flat_end_mill", 0.0, None)), Some(10.0));
    assert_eq!(at(&tool("bull_nose_end_mill", 0.5, None)), Some(9.5));
    // A drill's point: 118 degrees given, 90 assumed when none is.
    assert!(at(&tool("drill", 0.0, Some(118.0_f64.to_radians()))).is_some_and(|d| (d - (10.0 - 2.0 / 59.0_f64.to_radians().tan())).abs() < 1e-12));
    assert!(at(&tool("drill", 0.0, None)).is_some_and(|d| (d - 8.0).abs() < 1e-12));
    assert_eq!(at(&tool("spot_drill", 0.0, Some(std::f64::consts::FRAC_PI_2))), None);
    assert_eq!(at(&tool("counter_sink", 0.0, None)), None);
}

#[test]
fn a_bottom_that_is_not_below_the_top_is_refused_in_the_forms_words() {
    use solidcraft_cam_toolpath::ToolpathError;
    for name in ["bottom (below the top)", "bottom (not below the top)", "bottom height (above the top)"] {
        let said = height_words(ToolpathError::Parameter { name, value: 0.0 }.to_string());
        assert!(said.starts_with("Bottom height must be below Top height"), "{said}");
        assert!(!said.contains("not usable"), "{said}");
    }
    let other = ToolpathError::Parameter { name: "stepdown", value: 0.0 }.to_string();
    assert_eq!(height_words(other.clone()), other, "other refusals are left as they are");
}

/// The edge of Part all of whose points `on` takes.
fn edge_where(s: &Session, on: impl Fn(&Vec3) -> bool) -> String {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::edge_names(b);
    let edges = b.body.edge_faces_and_points();
    let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(&on)).expect("the edge");
    format_geometry_ref("Part", &names[i])
}

/// "Drill to the bottom of the stock" on a C shape (Verify Vera on #700): the hole in the upper
/// flange, 40 over the lower one, keeps its own depth, and the lower flange isn't drilled. Beside
/// it a hole with nothing of the part under it goes to the bottom of the stock, and a second part
/// body under a hole counts as the lower flange does.
#[test]
fn a_hole_over_another_flange_is_not_drilled_on_to_the_stocks_bottom() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 60, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    // A slot 40 high open to +X leaves flanges 10 thick at the bottom and the top; past X 40 the
    // lower one is cut away.
    run(&mut s, "solid.box", json!({"length": 50, "width": 40, "height": 40, "corner": [10, 0, 10], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "solid.box", json!({"length": 20, "width": 40, "height": 10, "corner": [40, 0, 0], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "solid.box", json!({"length": 20, "width": 20, "height": 5, "corner": [40, 20, 0], "operation": "new", "body_name": "Foot"}));
    // A sheet 0.1 thick, 29.77 under the fourth hole's floor.
    run(&mut s, "solid.box", json!({"length": 6.3, "width": 7, "height": 0.1, "corner": [40.5, 1.5, 20.13], "operation": "new", "body_name": "Sheet"}));
    // A block flush under the fifth hole's floor, down to the stock's bottom.
    run(&mut s, "solid.box", json!({"length": 7, "width": 7, "height": 50, "corner": [52.5, 1.5, 0], "operation": "new", "body_name": "Flush"}));
    for (x, y) in [(20, 10), (50, 10), (50, 30), (44, 5), (56, 5)] {
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": 3, "height": 10, "base": [x, y, 60], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
        );
    }
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 10, "part_bodies": ["Part", "Foot", "Sheet", "Flush"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}),
    );
    let st = s.world_state().unwrap();
    let wall_at = |x: f64, y: f64| {
        face_named(&s, move |f| matches!(f, FaceSurface::Cylinder { origin, .. } if (origin.x - x).abs() < 1e-6 && (origin.y - y).abs() < 1e-6))
    };
    let holes = vec![wall_at(20.0, 10.0), wall_at(50.0, 10.0), wall_at(50.0, 30.0), wall_at(44.0, 5.0), wall_at(56.0, 5.0)];
    let su = &s.doc.manufacture.setups[0];
    let frame = Frame::of_wcs(&su.wcs).unwrap();
    let strategy = Strategy::Drill {
        holes,
        cycle: solidcraft_doc::manufacture::model::DrillCycle::Drill { dwell_s: 0.0 },
        chamfer: None,
        tip_through: false,
        break_through: 0.0,
        through_only: false,
        to_stock_bottom: true,
        bottom_face: None,
        feed_height: None,
        top: None,
    };
    let (g, used, left) = geometry(&st, su, &frame, &strategy, &serde_json::from_value::<Tool>(end_mill("T1")).unwrap()).unwrap();
    assert!(left.is_empty(), "{left:?}");
    assert!(used.iter().any(|b| b == "Foot"), "a change of the other body makes the toolpath again: {used:?}");
    let floor = g.holes[0].top - g.holes[0].depth;
    let depths: Vec<f64> =
        g.holes.iter().map(|h| (solidcraft_cam_toolpath::drill::to_stock_bottom(h, floor - 50.0).depth * 1e6).round() / 1e6).collect();
    assert_eq!(depths, [10.0, 60.0, 10.0, 10.0, 10.0], "{:?}", g.holes);
}

/// Holes in the upper flange of the same C shape, drilled down to a picked face: the lower
/// flange's underside or its top, through the air between, and said where the lower one has no hole.
#[test]
fn holes_are_drilled_down_to_the_face_picked_for_their_bottom() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 60, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 50, "width": 40, "height": 40, "corner": [10, 0, 10], "operation": "cut", "targets": ["Part"]}));
    for (x, height) in [(20, 10), (40, 60)] {
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": 3, "height": height, "base": [x, 10, 60], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
        );
    }
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}),
    );
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::face_names(b);
    let faces = |pick: &dyn Fn(&FaceSurface) -> bool| -> Vec<String> {
        (0..names.len())
            .filter(|i| solidcraft_kernel::face_surface(&b.body, *i).is_some_and(|f| pick(&f)))
            .map(|i| format_geometry_ref("Part", &names[i]))
            .collect()
    };
    let level =
        |z: f64| faces(&|f| matches!(f, FaceSurface::Plane { normal, point } if normal.z.abs() > 0.99 && (point.z - z).abs() < 1e-9)).remove(0);
    // The wall in the upper flange: the one that starts highest.
    let wall_at = |x: f64| {
        let walls = faces(&|f| matches!(f, FaceSurface::Cylinder { origin, .. } if (origin.x - x).abs() < 1e-6));
        let top = |w: &String| drilled(&s, std::slice::from_ref(w), false).unwrap()[0].0;
        walls.into_iter().max_by(|a, b| top(a).total_cmp(&top(b))).unwrap()
    };
    let holes = vec![wall_at(20.0), wall_at(40.0)];
    let round = holes[0].clone();
    let su = &s.doc.manufacture.setups[0];
    let frame = Frame::of_wcs(&su.wcs).unwrap();
    let to = |face: String| {
        let strategy = Strategy::Drill {
            holes: holes.clone(),
            cycle: solidcraft_doc::manufacture::model::DrillCycle::Drill { dwell_s: 0.0 },
            chamfer: None,
            tip_through: false,
            break_through: 0.0,
            through_only: false,
            to_stock_bottom: false,
            bottom_face: Some(face),
            feed_height: None,
            top: None,
        };
        let (g, _, left) = geometry(&st, su, &frame, &strategy, &serde_json::from_value::<Tool>(end_mill("T1")).unwrap()).unwrap();
        let depths: Vec<f64> = g.holes.iter().map(|h| (h.depth * 1e6).round() / 1e6).collect();
        let open: Vec<bool> = g.holes.iter().map(|h| h.open_depth > 0.0).collect();
        (depths, open, serde_json::to_string(&left).unwrap())
    };
    let (depths, open, said) = to(level(0.0));
    assert_eq!((depths, open), (vec![60.0, 60.0], vec![false, true]));
    assert_eq!(said.matches("Drills on through the part under this hole").count(), 1, "{said}");
    let (depths, open, said) = to(level(10.0));
    assert_eq!((depths, open, said.as_str()), (vec![50.0, 50.0], vec![false, true], "[]"));
    // The face over the holes, and one that isn't flat: each hole's own depth, and said.
    let (depths, _, said) = to(level(60.0));
    assert!(depths == [10.0, 10.0] && said.matches("is not under this hole").count() == 2, "{depths:?} {said}");
    let (depths, _, said) = to(round);
    assert!(depths == [10.0, 10.0] && said.contains("is not a flat face square to the tool"), "{depths:?} {said}");
}

/// Each hole a drill operation on `holes` reads: (top, depth).
fn drilled(s: &Session, holes: &[String], chamfer: bool) -> std::result::Result<Vec<(f64, f64)>, String> {
    use solidcraft_doc::manufacture::model::{DrillCycle, HoleChamfer};
    let st = s.world_state().unwrap();
    let su = &s.doc.manufacture.setups[0];
    let frame = Frame::of_wcs(&su.wcs).unwrap();
    let strategy = Strategy::Drill {
        holes: holes.to_vec(),
        cycle: DrillCycle::Drill { dwell_s: 0.0 },
        chamfer: chamfer.then_some(HoleChamfer::Width { width: 0.5 }),
        tip_through: false,
        break_through: 0.0,
        through_only: false,
        to_stock_bottom: false,
        bottom_face: None,
        feed_height: None,
        top: None,
    };
    let tool: Tool = serde_json::from_value(end_mill("T1")).unwrap();
    let (g, used, left) = geometry(&st, su, &frame, &strategy, &tool)?;
    assert!(used.iter().all(|b| b == "Part"));
    // A pick left out is told by its finding's words.
    let whys: Vec<String> =
        left.iter().filter_map(|f| if let FindingKind::PickLeftOut { why, .. } = &f.kind { Some(why.clone()) } else { None }).collect();
    if !whys.is_empty() {
        return Err(whys.join("; "));
    }
    Ok(g.holes.iter().map(|h| ((h.top * 1e9).round() / 1e9, (h.depth * 1e9).round() / 1e9)).collect())
}

/// A drill deeper than a hole whose wall stops above
/// the stock's bottom said "past the floor of a blind hole" though the hole runs on into a
/// countersink from below. Each hole now carries how deep the air runs on under its floor
/// (Verify Vera): the note is dropped only while the extra depth stays in that air. A hole with a
/// drill point over a narrow cross bore stays blind, so its note stays.
#[test]
fn a_hole_into_a_countersink_below_reads_its_opening_and_a_cross_bore_under_a_point_does_not() {
    use solidcraft_cam_toolpath::drill;
    use solidcraft_doc::manufacture::model::DrillCycle;
    let (mut s, _) = plate();
    // Ø4 from the top down to 3, then a 90° countersink from the bottom face (Ø10 at 0, Ø4 at 3).
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 2, "height": 17, "base": [5, 35, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    run(
        &mut s,
        "solid.cone",
        json!({"radius": 5, "top_radius": 2, "height": 3, "base": [5, 35, 0], "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}),
    );
    // Ø6.8 with a 118° drill point, floor at 12, over a Ø2 cross bore along X at z 10.5.
    let point = 3.4 / 59f64.to_radians().tan();
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 3.4, "height": 8, "base": [20, 12, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    run(
        &mut s,
        "solid.cone",
        json!({"radius": 3.4, "top_radius": 0, "height": point, "base": [20, 12, 12], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 1, "height": 60, "base": [0, 12, 10.5], "axis": [1, 0, 0], "operation": "cut", "targets": ["Part"]}),
    );
    let wall_at = |x: f64, y: f64, r: f64| {
        face_named(&s, move |f| {
            matches!(f, FaceSurface::Cylinder { origin, radius, axis, .. }
                if (radius - r).abs() < 1e-9 && axis.z.abs() > 0.99 && (origin.x - x).abs() < 1e-6 && (origin.y - y).abs() < 1e-6)
        })
    };
    let holes = vec![hole_face(&s), wall_at(5.0, 35.0, 2.0), wall_at(20.0, 12.0, 3.4)];
    let st = s.world_state().unwrap();
    let su = &s.doc.manufacture.setups[0];
    let frame = Frame::of_wcs(&su.wcs).unwrap();
    let strategy = Strategy::Drill {
        holes,
        cycle: DrillCycle::Drill { dwell_s: 0.0 },
        chamfer: None,
        tip_through: false,
        break_through: 1.0,
        through_only: false,
        to_stock_bottom: false,
        bottom_face: None,
        feed_height: None,
        top: None,
    };
    let tool: Tool = serde_json::from_value(end_mill("T1")).unwrap();
    let (g, _, left) = geometry(&st, su, &frame, &strategy, &tool).unwrap();
    assert!(left.is_empty(), "{left:?}");
    let floors: Vec<f64> = g.holes.iter().map(|h| ((h.top - h.depth) * 1e9).round() / 1e9).collect();
    assert_eq!(floors, vec![10.0, 3.0, 12.0]);
    // The flat-floored Ø6 and the pointed Ø6.8 are blind; the countersink is air all the way out.
    assert_eq!(g.holes[0].open_depth, 0.0, "{:?}", g.holes[0]);
    // Its air runs on past the part's underside, as far down as is looked.
    assert_eq!(g.holes[1].open_depth, 25.0, "{:?}", g.holes[1]);
    assert_eq!(g.holes[2].open_depth, 0.0, "{:?}", g.holes[2]);
    // A 118° Ø6.8 drill's point (2.04) past each floor: only the countersunk hole goes unnamed.
    let found = drill::through_findings(&g.holes, point, 0.0);
    let at: Vec<[f64; 2]> = found.iter().map(|f| [f.at[0], f.at[1]]).collect();
    assert_eq!(at, vec![[45.0, 20.0], [20.0, 12.0]], "{found:?}");
    assert!(found.iter().all(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("deeper than the hole is modeled"))), "{found:?}");
}

/// Sam (2026-12-10): a thread mill on a picked hole said there was no geometry to cut. The hole
/// (by its wall or its top edge) reaches the strategy as a thread hole with its diameter, and
/// Generate threads it.
#[test]
fn a_thread_mill_reads_the_picked_hole_by_its_wall_or_top_edge() {
    let (mut s, setup) = plate();
    let wall = hole_face(&s);
    let rim = edge_where(&s, |p: &Vec3| (((p.x - 45.0).powi(2) + (p.y - 20.0).powi(2)).sqrt() - 3.0).abs() < 1e-6 && (p.z - 20.0).abs() < 1e-6);
    for pick in [&wall, &rim] {
        let st = s.world_state().unwrap();
        let su = &s.doc.manufacture.setups[0];
        let frame = Frame::of_wcs(&su.wcs).unwrap();
        let strategy: Strategy = serde_json::from_value(json!({"strategy": "thread_mill", "holes": [pick], "internal": true, "pitch": 1.0})).unwrap();
        let (g, used, left) = geometry(&st, su, &frame, &strategy, &serde_json::from_value::<Tool>(end_mill("T1")).unwrap()).unwrap();
        assert!(g.holes.is_empty() && used == ["Part"] && left.is_empty(), "{left:?}");
        let [t] = g.threads.as_slice() else { panic!("{:?}", g.threads) };
        assert!(
            (t.at.x - 45.0).hypot(t.at.y - 20.0) < 1e-9
                && (t.top - 20.0).abs() < 1e-9
                && (t.depth - 10.0).abs() < 1e-9
                && (t.diameter - 6.0).abs() < 1e-9,
            "{t:?}"
        );
    }
    // Through Generate with a 4 mm single-tooth thread mill: helical moves inside the hole.
    let mut mill = end_mill("T2");
    mill["number"] = json!(2);
    mill["kind"] = json!("thread_mill");
    mill["diameter"] = json!(4.0);
    mill["shaft_diameter"] = json!(4.0);
    mill["thread_pitch"] = json!(1.0);
    mill["profile_angle"] = json!(std::f64::consts::PI / 3.0);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    // With the major given: no note on the thread's size, only that the tool doesn't say its teeth,
    // what its cutting edge feeds at and that the hole isn't open. Without it, the major is the hole plus twice the 60° depth,
    // and the hole says so (Verify Vera on #437: a hole modelled at the thread size would be cut
    // oversize).
    let threaded = |s: &mut Session, major: Option<f64>| {
        let mut kind = json!({"kind": "three_axis", "strategy": "thread_mill", "holes": [wall], "internal": true, "pitch": 1.0});
        if let Some(m) = major {
            kind["major_diameter"] = json!(m);
        }
        let op = run(
            s,
            "cam.operation.create",
            json!({"setup": setup, "tool": "T2", "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 300.0, "plunge_feed": 100.0}),
        )["operation"]
            .as_str()
            .unwrap()
            .to_string();
        let g = run(s, "cam.operation.generate", json!({"operation": op}));
        let findings: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        (moves_of(s, &op), findings)
    };
    let (moves, findings) = threaded(&mut s, Some(7.0));
    // Both notes, that the retract went over the raw stock 1 mm over the hole, and in red that
    // nothing drills the hole here.
    let said = |f: &&Finding| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("how many teeth it has") || text.contains("cutting edge feeds"));
    let closed = |f: &&Finding| matches!(f.kind, FindingKind::HoleNotOpen { .. });
    // And the retract lifted .2 in over the stock left, whose top is at 21.
    let lifted = |f: &&Finding| matches!(&f.kind, FindingKind::Note { text, lengths } if text.starts_with("Retract raised to") && (lengths[0] - 26.08).abs() < 1e-9);
    assert_eq!(
        [findings.iter().filter(said).count(), findings.iter().filter(closed).count(), findings.iter().filter(lifted).count()],
        [2, 1, 1],
        "{findings:?}"
    );
    assert_eq!(findings.len(), 4, "{findings:?}");
    assert!(moves.iter().any(|m| matches!(m.kind, MoveKind::Arc { .. }) && (m.to[0] - 45.0).hypot(m.to[1] - 20.0) < 3.0), "{moves:?}");
    let (_, findings) = threaded(&mut s, None);
    let assumed: Vec<f64> = findings
        .iter()
        .filter_map(|f| match &f.kind {
            FindingKind::Note { text, lengths } if text.contains("tap drill") => {
                assert!((f.at[0] - 45.0).abs() < 1e-9 && (f.at[1] - 20.0).abs() < 1e-9, "{f:?}");
                lengths.first().copied()
            }
            _ => None,
        })
        .collect();
    let depth = solidcraft_cam_toolpath::thread::INTERNAL_DEPTH_PER_PITCH;
    assert!(matches!(assumed.as_slice(), [m] if (m - (6.0 + 2.0 * depth)).abs() < 1e-9), "{findings:?}");
}

/// George (2026-12-07): a drill that chamfers holes takes a hole's round top edge as well as its
/// wall, and over a modelled countersink sizes the chamfer at the top face.
#[test]
fn a_drill_takes_a_holes_round_top_edge_and_a_chamfering_drill_reads_a_modelled_countersinks_top() {
    let (mut s, _) = plate();
    let wall = hole_face(&s);
    let ring = |r: f64, z: f64| move |p: &Vec3| (((p.x - 45.0).powi(2) + (p.y - 20.0).powi(2)).sqrt() - r).abs() < 1e-6 && (p.z - z).abs() < 1e-6;
    let rim = edge_where(&s, ring(3.0, 20.0));
    // The Ø6 hole, 10 deep from the top at 20, whether its wall or its top edge is picked.
    assert_eq!(drilled(&s, std::slice::from_ref(&wall), false), Ok(vec![(20.0, 10.0)]));
    assert_eq!(drilled(&s, std::slice::from_ref(&rim), false), Ok(vec![(20.0, 10.0)]));
    assert_eq!(drilled(&s, std::slice::from_ref(&rim), true), Ok(vec![(20.0, 10.0)]));
    // A straight edge is not a hole.
    let front = edge_where(&s, |p| p.y.abs() < 1e-9 && (p.z - 20.0).abs() < 1e-9);
    assert!(drilled(&s, &[front], true).unwrap_err().contains("not round"));
    // A 0.5 mm countersink modelled on the rim: the wall now starts 0.5 lower.
    run(&mut s, "solid.chamfer", json!({"edges": [[48, 20, 20]], "distance": 0.5, "body": "Part"}));
    let wall = hole_face(&s);
    let top_rim = edge_where(&s, ring(3.5, 20.0));
    let low_rim = edge_where(&s, ring(3.0, 19.5));
    // Plain drilling starts at the wall; a chamfering drill at the top face the countersink
    // meets, picked by the wall or by either rim.
    assert_eq!(drilled(&s, std::slice::from_ref(&wall), false), Ok(vec![(19.5, 9.5)]));
    assert_eq!(drilled(&s, std::slice::from_ref(&wall), true), Ok(vec![(20.0, 10.0)]));
    assert_eq!(drilled(&s, std::slice::from_ref(&top_rim), true), Ok(vec![(20.0, 10.0)]));
    assert_eq!(drilled(&s, std::slice::from_ref(&low_rim), false), Ok(vec![(19.5, 9.5)]));
    assert_eq!(drilled(&s, std::slice::from_ref(&low_rim), true), Ok(vec![(20.0, 10.0)]));
    // The blind hole's bottom rim is not its top (Vera, on #270).
    let bottom_rim = edge_where(&s, ring(3.0, 10.0));
    assert!(drilled(&s, &[bottom_rim], false).unwrap_err().contains("not the hole's top edge"));
    // A through hole, chamfered at its exit: neither its exit rim nor the exit chamfer's outer
    // edge is its top.
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 2, "height": 20, "base": [5, 35, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    run(&mut s, "solid.chamfer", json!({"edges": [[7, 35, 0]], "distance": 0.5, "body": "Part"}));
    let through = |r: f64, z: f64| move |p: &Vec3| (((p.x - 5.0).powi(2) + (p.y - 35.0).powi(2)).sqrt() - r).abs() < 1e-6 && (p.z - z).abs() < 1e-6;
    let exit = edge_where(&s, through(2.0, 0.5));
    let exit_outer = edge_where(&s, through(2.5, 0.0));
    let entry = edge_where(&s, through(2.0, 20.0));
    assert!(drilled(&s, &[exit], false).unwrap_err().contains("not the hole's top edge"));
    assert!(drilled(&s, &[exit_outer], true).unwrap_err().contains("not the hole's top edge"));
    assert_eq!(drilled(&s, &[entry], true), Ok(vec![(20.0, 19.5)]));
    // A stepped hole whose step is a taper: Ø8 down to 15, a cone to Ø4 at 13, Ø4 down to 5. The
    // cone meets two walls round one axis. The rim where it meets the small bore is that bore's
    // top (carried up the taper for a chamfering drill); the rim where it meets the big bore is
    // not the big bore's top.
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 4, "height": 5, "base": [52, 8, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    run(
        &mut s,
        "solid.cone",
        json!({"radius": 4, "top_radius": 2, "height": 2, "base": [52, 8, 15], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 2, "height": 8, "base": [52, 8, 13], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    let step = |r: f64, z: f64| move |p: &Vec3| (((p.x - 52.0).powi(2) + (p.y - 8.0).powi(2)).sqrt() - r).abs() < 1e-6 && (p.z - z).abs() < 1e-6;
    let small_top = edge_where(&s, step(2.0, 13.0));
    let taper_top = edge_where(&s, step(4.0, 15.0));
    assert_eq!(drilled(&s, std::slice::from_ref(&small_top), false), Ok(vec![(13.0, 8.0)]));
    assert_eq!(drilled(&s, std::slice::from_ref(&small_top), true), Ok(vec![(15.0, 10.0)]));
    assert!(drilled(&s, &[taper_top], true).unwrap_err().contains("not the hole's top edge"));
}

/// George (2026-12-07): a hole chamfered by a Drill op picked by its top edge. The wall's
/// diameter reaches the strategy, so a chamfer width is measured from it: a 0.5 chamfer on the
/// Ø6 hole is 7 across, 3.5 deep for a sharp 90° chamfer mill, from the top at 20.
#[test]
fn a_drill_chamfer_picked_by_the_rim_plunges_as_deep_as_the_width_needs() {
    let (mut s, setup) = plate();
    let mut mill = end_mill("T2");
    mill["kind"] = json!("chamfer_mill");
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let rim = edge_where(&s, |p| (((p.x - 45.0).powi(2) + (p.y - 20.0).powi(2)).sqrt() - 3.0).abs() < 1e-6 && (p.z - 20.0).abs() < 1e-6);
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T2", "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0,
               "kind": {"kind": "three_axis", "strategy": "drill", "holes": [rim], "cycle": {"cycle": "drill", "dwell_s": 0.0},
                        "chamfer": {"by": "width", "width": 0.5}}}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    // It starts over the 1 mm of stock still standing on the hole, which is nothing to say.
    assert_eq!(made["generated"][0]["findings"], json!([]));
    let cycles: Vec<(f64, f64)> = moves_of(&mut s, &op)
        .into_iter()
        .filter_map(|m| match m.kind {
            MoveKind::Cycle { depth, .. } => Some((m.to[2], depth)),
            _ => None,
        })
        .collect();
    assert_eq!(cycles.len(), 1, "{cycles:?}");
    assert!((cycles[0].0 - 20.0).abs() < 1e-9 && (cycles[0].1 - 3.5).abs() < 1e-9, "{cycles:?}");
}

/// The shop's 6 mm probe, in the CAM model's JSON.
pub(crate) fn probe_tool(id: &str) -> Value {
    json!({
        "id": id, "number": 24, "length_offset": 24, "diameter_offset": 24,
        "kind": "probe", "description": "6 mm probe", "vendor": null, "product_id": null,
        "diameter": 6.0, "corner_radius": 3.0, "tip_angle": null, "flute_length": 30.0,
        "shoulder_length": 50.0, "body_length": 50.0, "overall_length": 100.0, "shaft_diameter": 6.0,
        "flutes": 0, "thread_pitch": null, "material": null, "coolant": "off", "holder": null,
        "presets": []
    })
}

#[test]
fn a_picked_face_becomes_a_probe_target_and_the_part_a_stack_of_prisms() {
    use solidcraft_cam_toolpath::probe::{ObstacleKind, ProbeFeature};
    use solidcraft_doc::manufacture::model::ProbeAxis;
    let (s, _) = plate();
    let st = s.world_state().unwrap();
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let b = st.body("Part").unwrap();
    let feature = |name: String| {
        let (b, i) = locate(&st, &["Part".to_string()], &name, RefKind::Face).unwrap();
        probe_target(&frame, b, i, &name).unwrap()
    };
    // The +X side: X60, outward +X, Y 0..40, Z 0..20.
    let east = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 60.0).abs() < 1e-9));
    assert_eq!(feature(east), ProbeFeature::Side { axis: ProbeAxis::X, outward: 1.0, at: 60.0, along: (0.0, 40.0), bottom: 0.0, top: 20.0 });
    // The pocket's -X wall: X10, facing +X into the pocket, Y 10..30, Z 15..20.
    let wall = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 10.0).abs() < 1e-9));
    assert_eq!(feature(wall), ProbeFeature::Side { axis: ProbeAxis::X, outward: 1.0, at: 10.0, along: (10.0, 30.0), bottom: 15.0, top: 20.0 });
    // The 6 mm hole: a bore at (45, 20), Z 10..20.
    let ProbeFeature::Cylinder { center, diameter, internal, bottom, top } = feature(hole_face(&s)) else { panic!("not a cylinder") };
    assert!((center.x - 45.0).abs() < 1e-9 && (center.y - 20.0).abs() < 1e-9);
    assert!((diameter - 6.0).abs() < 1e-9 && internal && (bottom - 10.0).abs() < 1e-9 && (top - 20.0).abs() < 1e-9);
    // The part: flat faces at Z 0, 10 (the hole's floor), 15 (the pocket's floor) and 20 make three
    // slabs; the top one has the pocket and the hole cut out of it.
    let p = prisms(&frame, b, ObstacleKind::Part).unwrap();
    let heights: Vec<(f64, f64)> = p.iter().map(|o| (o.bottom, o.top)).collect();
    // The heights come from the kernel's face planes, so they are near, not exactly, the numbers.
    let want = [(0.0, 10.0), (10.0, 15.0), (15.0, 20.0)];
    assert_eq!(heights.len(), want.len(), "{heights:?}");
    assert!(heights.iter().zip(&want).all(|(h, w)| (h.0 - w.0).abs() < 1e-9 && (h.1 - w.1).abs() < 1e-9), "{heights:?}");
    assert_eq!(p[2].regions[0].holes.len(), 2);
}

#[test]
fn a_slab_a_hair_thick_is_still_read_clear_of_its_flat_faces() {
    use solidcraft_cam_toolpath::probe::ObstacleKind;
    // A 60 x 40 x 10 block with a pad 0.0005 mm high on top: a slab 10..10.0005. Its end sections
    // used to sit 0.0005 / 1000 inside it, within `ON_PLANE` of the top face, and the kernel
    // refused them as a section that does not close (a shop plate's probes and inside
    // contours, 2026-12-22). Now they sit a quarter of the slab in, and the pad is read.
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 20, "width": 10, "height": 0.0005, "corner": [20, 15, 10], "operation": "join", "targets": ["Part"]}));
    let st = s.world_state().unwrap();
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let p = prisms(&frame, st.body("Part").unwrap(), ObstacleKind::Part).unwrap();
    let heights: Vec<(f64, f64)> = p.iter().map(|o| (o.bottom, o.top)).collect();
    assert_eq!(heights.len(), 2, "{heights:?}");
    let pad = &p[1];
    assert!((pad.bottom - 10.0).abs() < 1e-9 && (pad.top - 10.0005).abs() < 1e-9, "{heights:?}");
    // The pad's section, not the block's: nothing of the thin slab reaches X 5.
    let off = Region2 { outer: Loop2::polygon(&[Vec2::new(4.0, 1.0), Vec2::new(5.0, 1.0), Vec2::new(5.0, 2.0), Vec2::new(4.0, 2.0)]), holes: vec![] };
    let on = Region2 {
        outer: Loop2::polygon(&[Vec2::new(25.0, 18.0), Vec2::new(26.0, 18.0), Vec2::new(26.0, 19.0), Vec2::new(25.0, 19.0)]),
        holes: vec![],
    };
    assert!(pad.regions.iter().any(|r| Solidcore.regions_overlap(&on, r, 1e-9) == Some(true)));
    assert!(pad.regions.iter().all(|r| Solidcore.regions_overlap(&off, r, 1e-9) == Some(false)));
}

/// `b` as a STEP file whose stated uncertainty is `uncertainty` mm.
fn step_stating(b: &Body, uncertainty: f64) -> String {
    let text = solidcraft_kernel::step_export(&[b], "look-alike").unwrap();
    let line = text.lines().find(|l| l.contains("UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(")).unwrap().to_string();
    let start = line.find("LENGTH_MEASURE(").unwrap() + "LENGTH_MEASURE(".len();
    let end = start + line[start..].find(')').unwrap();
    text.replace(&line, &format!("{}{uncertainty:E}{}", &line[..start], &line[end..]))
}

/// A slice nearer a flat face than a STEP's stated uncertainty is read clear of it: the kernel gives
/// that face's edges with the slice's, and a floor inside a ledge .005 up came back solid with the
/// ledge open (Fusion comparison part 9's counterbore, 2026-12-24).
#[test]
fn a_slice_just_under_a_ledge_reads_the_floor_inside_it_open() {
    use solidcraft_kernel_api::{BoolOp, Vec3};
    let mut b = solidcraft_kernel::box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(40.0, 40.0, 20.0)).unwrap();
    // The floor, the ledge round it, and a shelf at each side of the part.
    let cuts = [
        ([10.0, 10.0, 10.0], [30.0, 30.0]),
        ([9.0, 9.0, 10.05], [31.0, 31.0]),
        ([-1.0, -1.0, 10.1], [3.0, 41.0]),
        ([37.0, -1.0, 10.112], [41.0, 41.0]),
    ];
    for (lo, hi) in cuts {
        let hole = solidcraft_kernel::box_solid(Vec3::new(lo[0], lo[1], lo[2]), Vec3::new(hi[0], hi[1], 25.0)).unwrap();
        b = solidcraft_kernel::boolean(&b, &hole, BoolOp::Cut).unwrap().unwrap();
    }
    let part = through_step(&b, 0.01);
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let solid = |z: f64, x: f64| {
        let dot = [(x, 20.0), (x + 0.1, 20.0), (x + 0.1, 20.1), (x, 20.1)].map(|(x, y)| Vec2::new(x, y));
        let dot = Region2 { outer: Loop2::polygon(&dot), holes: vec![] };
        section_clear(&frame, &part, &[z]).unwrap().iter().any(|r| Solidcore.regions_overlap(&dot, r, 1e-9) == Some(true))
    };
    // Just over the floor and just under and over the first ledge: the floor open, the wall solid.
    for (z, ledge) in [(10.004, true), (10.045, true), (10.054, false)] {
        assert_eq!((solid(z, 20.0), solid(z, 9.5), solid(z, 5.0)), (false, ledge, true), "at {z}");
    }
    // Between the two shelves, .012 apart, no height is clear of both.
    assert!(section_clear(&frame, &part, &[10.103, 10.106, 10.109]).unwrap_err().contains("could not be read"));
}

/// A contour whose open sides can't be read is still made, and says so (Fusion comparison parts 7
/// and 9, 2026-12-23: the whole operation was lost). A 20 x 20 floor at Z10.
/// Two shelves .012 apart about each of the three heights the read is tried at, in a part whose STEP
/// states .01: no height there is clear of both (`clear_of_flats`).
#[test]
fn a_contour_whose_open_sides_cannot_be_read_is_made_and_said() {
    use solidcraft_kernel_api::{BoolOp, Vec3};
    let mut b = solidcraft_kernel::box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(40.0, 40.0, 20.0)).unwrap();
    let shelf = |x: f64, y: f64, z: f64| ([x, y, z], [x + 4.0, y + 6.0]);
    let cuts = [
        ([10.0, 10.0, 10.0], [30.0, 30.0]),
        shelf(-1.0, 2.0, 10.014),
        shelf(37.0, 2.0, 10.026),
        shelf(-1.0, 17.0, 10.054),
        shelf(37.0, 17.0, 10.066),
        shelf(-1.0, 32.0, 10.194),
        shelf(37.0, 32.0, 10.206),
    ];
    for (lo, hi) in cuts {
        let hole = solidcraft_kernel::box_solid(Vec3::new(lo[0], lo[1], lo[2]), Vec3::new(hi[0], hi[1], 25.0)).unwrap();
        b = solidcraft_kernel::boolean(&b, &hole, BoolOp::Cut).unwrap().unwrap();
    }
    let path = std::env::temp_dir().join(format!("solidcraft-open-sides-{}.step", std::process::id()));
    std::fs::write(&path, step_stating(&b, 0.01)).unwrap();
    let mut s = Session::default();
    run(&mut s, "file.insert_step", json!({"path": path.to_string_lossy()}));
    let _ = std::fs::remove_file(&path);
    let st = s.world_state().unwrap();
    let part = &st.bodies[0];
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    assert!(section_clear(&frame, part, &[10.02, 10.06, 10.2]).unwrap_err().contains("could not be read"));
    let names = solidcraft_doc::naming::edge_names(part);
    let on = |p: &solidcraft_kernel_api::Vec3| (p.y - 10.0).abs() < 1e-6 && (p.z - 10.0).abs() < 1e-6;
    let edge = part.body.edge_faces_and_points().iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(on)).expect("the floor's front edge");
    let edge = format_geometry_ref(&part.name, &names[edge]);
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let setup = run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 10, "part_bodies": [part.name], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(20.0, 10.0), "side": "inside"});
    let op = add_op(&mut s, &setup, kind);
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
    assert_eq!(notes(&found, "an open side is cut as a wall"), 1, "{found:?}");
    assert!(moves_of(&mut s, &op).iter().any(|m| m.to[2] < 10.0 + 1e-6 && matches!(m.kind, MoveKind::Linear)), "{found:?}");
}

/// A look-alike of a shop plate (2026-12-22): 94 x 51 x 16, centered on X, R20 corners at
/// the -X end, a Ø19 hole through at (-27, 0), every edge sharp, read back from a STEP whose
/// stated uncertainty is `uncertainty` mm (the real one's is 0.01 mm: .0003937 in).
fn plate_from_step(uncertainty: f64) -> solidcraft_doc::ModelBody {
    use solidcraft_kernel_api::{BoolOp, Vec3};
    let b = solidcraft_kernel::box_solid(Vec3::new(-47.0, -25.5, 0.0), Vec3::new(47.0, 25.5, 16.0)).unwrap();
    let b = solidcraft_kernel::fillet(&b, &[Vec3::new(-47.0, 25.5, 8.0), Vec3::new(-47.0, -25.5, 8.0)], 20.0).unwrap();
    let hole = solidcraft_kernel::cylinder(Vec3::new(-27.0, 0.0, -1.0), Vec3::new(0.0, 0.0, 1.0), 9.5, 18.0).unwrap();
    let b = solidcraft_kernel::boolean(&b, &hole, BoolOp::Cut).unwrap().unwrap();
    through_step(&b, uncertainty)
}

/// `b` read back from a STEP whose stated uncertainty is `uncertainty` mm.
fn through_step(b: &solidcraft_kernel::Body, uncertainty: f64) -> solidcraft_doc::ModelBody {
    let read = solidcraft_kernel::step_import(&step_stating(b, uncertainty)).unwrap();
    solidcraft_doc::ModelBody::new("Part".into(), read.bodies[0].body.clone(), 0)
}

/// Which way is out of the metal, asked of one face alone, is what the whole body answers: a hole's
/// wall, an outside corner's round, a countersink, a boss and the flats, made here or read from a
/// STEP with a loose tolerance.
#[test]
fn a_faces_own_way_out_of_the_metal_is_the_bodys() {
    let part = |s: &Session| s.world_state().unwrap().body("Part").unwrap().clone();
    let (sunk, _) = holed_plate(&[("solid.cone", json!({"radius": 10, "top_radius": 13, "height": 3, "base": [30, 30, 17], "axis": [0, 0, 1]}))]);
    let (mut bossed, _) = holed_plate(&[]);
    run(&mut bossed, "solid.cylinder", json!({"radius": 4, "height": 6, "base": [10, 10, 20], "axis": [0, 0, 1], "operation": "join", "targets": ["Part"]}));
    for b in [plate_from_step(1e-6), plate_from_step(0.01), part(&sunk), part(&bossed)] {
        let (mut asked, q) = (0, solidcraft_kernel::query::Query::of(&b.body));
        for (faces, points) in b.edge_points().iter() {
            let p = points[points.len() / 2];
            for face in faces.iter().map(|f| *f as usize) {
                let Ok(Some(whole)) = b.body.face_normal_at(face, p) else { continue };
                let own = out_of_metal(&b, &q, face, p).unwrap();
                assert!(dot(arr(own), arr(whole)) > 1.0 - 1e-6, "face {face}: {own:?}, not {whole:?}");
                asked += 1;
            }
        }
        assert!(asked >= 2 * b.body.face_count(), "{asked}");
    }
}

#[test]
fn a_part_from_a_step_with_a_loose_tolerance_is_read_clear_of_its_faces() {
    use solidcraft_cam_toolpath::probe::ObstacleKind;
    // The kernel refuses a section within the body's tolerance of a face as one that does not
    // close: a shop plate's STEP states 0.01 mm, and every probe (its part read as
    // prisms, 0.001 in from each end) and its inside contour (open sides read 0.001 up) were
    // refused (2026-12-22). Now they are read twice the tolerance in.
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let part = plate_from_step(0.01);
    assert!((part.body.tolerance() - 0.01).abs() < 1e-12, "{}", part.body.tolerance());
    // The cause, as the kernel stands: refused 0.001 up, read 0.02 up. `section_clear` reads the
    // lower one too, clear of the face.
    let refused = resolve::section_regions(&Solidcore, &part.body, &frame.plane_at(0.001).unwrap());
    assert!(refused.unwrap_err().to_string().contains("does not close"));
    assert!(section_clear(&frame, &part, &[0.001]).is_ok());
    assert!(section_clear(&frame, &part, &[0.02]).is_ok());
    let p = prisms(&frame, &part, ObstacleKind::Part).unwrap();
    assert_eq!(p.len(), 1, "{:?}", p.iter().map(|o| (o.bottom, o.top)).collect::<Vec<_>>());
    assert!(p[0].bottom.abs() < 1e-9 && (p[0].top - 16.0).abs() < 1e-9);
    // The plate's outline, the R20 corner's middle inside it, the hole out of it.
    let dot = |x: f64, y: f64| Region2 {
        outer: Loop2::polygon(&[Vec2::new(x, y), Vec2::new(x + 0.1, y), Vec2::new(x + 0.1, y + 0.1), Vec2::new(x, y + 0.1)]),
        holes: vec![],
    };
    assert!(p[0].regions.iter().any(|r| Solidcore.regions_overlap(&dot(-40.9, 19.2), r, 1e-9) == Some(true)));
    assert!(p[0].regions.iter().all(|r| Solidcore.regions_overlap(&dot(-27.0, 0.0), r, 1e-9) == Some(false)));
    // The open-side read over its bottom face is taken where the kernel reads it.
    let up = OPEN_PROBE.max(section_clearance(&part));
    assert!((up - 0.02).abs() < 1e-12);
    assert!(section_clear(&frame, &part, &[up]).is_ok());
}

#[test]
fn a_slab_no_height_of_which_can_be_read_is_taken_as_what_stands_over_it() {
    use solidcraft_cam_toolpath::probe::ObstacleKind;
    use solidcraft_kernel_api::{BoolOp, Vec3};
    // George's bar, 2026-12-23: one slab of a part refused at every height left the whole part
    // out of what a contour keeps off. A 40 x 30 x 10 block, a step 20 wide and 0.015 mm high on
    // it and a boss 10 wide and 5 high on that; every height of the step is refused here, as one of
    // George's was (a part this simple reads: its STEP comes in no looser than a quarter of its
    // shortest edge).
    let block = |x: f64, lo: f64, hi: f64| solidcraft_kernel::box_solid(Vec3::new(0.0, 0.0, lo), Vec3::new(x, 30.0, hi)).unwrap();
    let join = |a: &solidcraft_kernel::Body, b: &solidcraft_kernel::Body| solidcraft_kernel::boolean(a, b, BoolOp::Union).unwrap().unwrap();
    let stepped = join(&block(40.0, 0.0, 10.0), &block(20.0, 5.0, 10.015));
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let dot = |x: f64| Region2 {
        outer: Loop2::polygon(&[Vec2::new(x, 15.0), Vec2::new(x + 0.1, 15.0), Vec2::new(x + 0.1, 15.1), Vec2::new(x, 15.1)]),
        holes: vec![],
    };
    for (body, boss) in [(join(&stepped, &block(10.0, 5.0, 15.0)), true), (stepped, false)] {
        let part = through_step(&body, 0.01);
        let section = |heights: &[f64]| match heights.iter().any(|z| *z > 10.0 && *z < 10.015) {
            true => Err("refused".to_string()),
            false => section_clear(&frame, &part, heights),
        };
        let p = prisms_read(&frame, &part, ObstacleKind::Part, f64::NEG_INFINITY, None, section).unwrap();
        let ends: Vec<(f64, f64)> = p.iter().map(|o| (o.bottom, o.top)).collect();
        assert_eq!(p.len(), if boss { 3 } else { 2 }, "{ends:?}");
        let step = &p[1];
        assert!((step.bottom - 10.0).abs() < 1e-9 && (step.top - 10.015).abs() < 1e-9, "{ends:?}");
        let holds = |x: f64| step.regions.iter().any(|r| Solidcore.regions_overlap(&dot(x), r, 1e-9) != Some(false));
        // All of the step, under the boss and beside it, and none of the block's lower top.
        assert!(holds(5.0) && holds(15.0) && holds(19.5), "{:?}", step.regions);
        assert!(!holds(21.0) && !holds(30.0), "{:?}", step.regions);
    }
}

/// A 200 x 100 x 60 block with blind pockets 6 x 6 sunk from its top on a 10 grid, each to its own
/// depth, as a vise with its many screws and steps has a face at hundreds of heights: `of` counts
/// the pockets, the first of them at X 5, Y 5.
fn block_of_many_depths(of: usize) -> ModelBody {
    use solidcraft_kernel_api::{BoolOp, Vec3};
    let mut body = solidcraft_kernel::box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(200.0, 100.0, 60.0)).unwrap();
    for i in 0..of {
        let (x, y) = (2.0 + 10.0 * (i / 10) as f64, 2.0 + 10.0 * (i % 10) as f64);
        let floor = 55.0 - 0.37 * i as f64 % 50.0;
        let hole = solidcraft_kernel::box_solid(Vec3::new(x, y, floor), Vec3::new(x + 6.0, y + 6.0, 70.0)).unwrap();
        body = solidcraft_kernel::boolean(&body, &hole, BoolOp::Cut).unwrap().unwrap();
    }
    through_step(&body, 1e-6)
}

#[test]
fn a_body_seen_through_a_window_costs_few_sections_and_is_the_same_in_it() {
    use solidcraft_cam_toolpath::probe::ObstacleKind;
    use std::sync::atomic::{AtomicUsize, Ordering};
    // The first bore probe on a part in a vise stood at 0% for 127.6 s (2026-12-24). A probe comes
    // near a few of a vise's faces and was made to wait for sections at the heights of all of them.
    let part = block_of_many_depths(30);
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let read = |floor, seen| {
        let cuts = AtomicUsize::new(0);
        let p = prisms_read(&frame, &part, ObstacleKind::Fixture, floor, seen, |heights| {
            cuts.fetch_add(1, Ordering::Relaxed);
            section_clear(&frame, &part, heights)
        });
        (p.unwrap(), cuts.into_inner())
    };
    // Over the pockets at X 5, Y 5 and Y 15 alone: their two floors, the bottom and the top.
    let window = ([1.0, 1.0], [9.0, 19.0]);
    let (whole, slow) = read(f64::NEG_INFINITY, None);
    let (seen, quick) = read(f64::NEG_INFINITY, Some(window));
    assert!(slow >= 60, "{slow}");
    assert_eq!(quick, 6);
    assert_eq!(seen.len(), 3);
    assert!((seen[0].bottom - whole[0].bottom).abs() < 1e-9);
    assert!((seen[2].top - whole.last().unwrap().top).abs() < 1e-9);
    // Every place in the window is metal at just the same heights either way.
    let dot = |x: f64, y: f64| Region2 {
        outer: Loop2::polygon(&[Vec2::new(x, y), Vec2::new(x + 0.1, y), Vec2::new(x + 0.1, y + 0.1), Vec2::new(x, y + 0.1)]),
        holes: vec![],
    };
    let holds = |p: &[solidcraft_cam_toolpath::probe::Obstacle], x: f64, y: f64, z: f64| {
        p.iter()
            .filter(|o| o.bottom < z && z < o.top)
            .any(|o| o.regions.iter().any(|r| Solidcore.regions_overlap(&dot(x, y), r, 1e-9) != Some(false)))
    };
    let mut air = 0;
    for (x, y) in [(1.2, 1.2), (5.0, 5.0), (5.0, 10.0), (5.0, 15.0), (8.6, 18.6)] {
        for z in (1..60).map(|z| f64::from(z) + 0.013) {
            let metal = holds(&seen, x, y, z);
            assert_eq!(metal, holds(&whole, x, y, z), "at {x} {y} {z}");
            air += usize::from(!metal);
        }
    }
    assert!(air > 5, "{air}");
    // A floor still leaves out what is all below it.
    let (above, fewer) = read(55.1, Some(window));
    assert_eq!((above.len(), fewer), (1, 2));
    // Told to stop, it reads no slab more and says so, never a body half read.
    let stop = std::sync::atomic::AtomicBool::new(true);
    assert_eq!(prisms_above(&frame, &part, ObstacleKind::Fixture, f64::NEG_INFINITY, None, Some(&stop)).unwrap_err(), STOPPED);
}

#[test]
fn a_window_holds_all_of_a_body_whose_outline_changes_with_height() {
    use solidcraft_cam_toolpath::probe::{Obstacle, ObstacleKind};
    use solidcraft_kernel_api::{BoolOp, Vec3};
    // Between two flat faces a drafted wall, a fillet and a face running through the whole window
    // move with height, so one height doesn't tell what stands there: their boxes do. Each on a
    // block with steps outside the window, whose heights end no slab.
    let block = |a: [f64; 3], b: [f64; 3]| solidcraft_kernel::box_solid(Vec3::new(a[0], a[1], a[2]), Vec3::new(b[0], b[1], b[2])).unwrap();
    let with = |a: &solidcraft_kernel::Body, b: &solidcraft_kernel::Body, how| solidcraft_kernel::boolean(a, b, how).unwrap().unwrap();
    let mut base = block([0.0, 0.0, 0.0], [100.0, 60.0, 20.0]);
    for i in 0..6 {
        let at = 3.0 + 9.0 * f64::from(i);
        base = with(&base, &block([85.0, at, 7.3 + 1.9 * f64::from(i)], [95.0, at + 5.0, 60.0]), BoolOp::Cut);
    }
    let turned = |b: &solidcraft_kernel::Body, about: [f64; 3], degrees: f64| {
        let at = Vec3::new(about[0], about[1], about[2]);
        solidcraft_kernel::transform(b, Vec3::new(0.0, 0.0, 0.0), at, Vec3::new(0.0, 1.0, 0.0), f64::to_radians(degrees)).unwrap()
    };
    let drafted = with(&base, &turned(&block([20.0, 15.0, 10.0], [40.0, 45.0, 40.0]), [30.0, 30.0, 20.0], 8.0), BoolOp::Union);
    let pad = with(&base, &block([20.0, 15.0, 10.0], [40.0, 45.0, 40.0]), BoolOp::Union);
    let filleted = solidcraft_kernel::fillet(&pad, &[Vec3::new(40.0, 30.0, 40.0)], 6.0).unwrap();
    // A slope from end to end: its face's box is far bigger than the window on every side.
    let sloped = with(&base, &turned(&block([-50.0, -50.0, 14.0], [150.0, 150.0, 80.0]), [50.0, 30.0, 14.0], 4.0), BoolOp::Cut);
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let dot = |x: f64, y: f64| Region2 {
        outer: Loop2::polygon(&[Vec2::new(x, y), Vec2::new(x + 0.02, y), Vec2::new(x + 0.02, y + 0.02), Vec2::new(x, y + 0.02)]),
        holes: vec![],
    };
    let meets = |r: &[Region2], x: f64, y: f64| r.iter().any(|r| Solidcore.regions_overlap(&dot(x, y), r, 1e-9) != Some(false));
    let holds = |p: &[Obstacle], x: f64, y: f64, z: f64| p.iter().any(|o| o.bottom < z && z < o.top && meets(&o.regions, x, y));
    // The last is a vise's jaw step: its edge at X 40 is only just inside the window.
    for (what, body, window) in [
        ("a drafted wall", drafted, ([36.0, 25.0], [46.0, 35.0])),
        ("a fillet", filleted, ([32.0, 25.0], [42.0, 35.0])),
        ("a slope through the window", sloped, ([45.0, 25.0], [55.0, 35.0])),
        ("a step just inside", pad, ([39.95, 25.0], [50.0, 35.0])),
    ] {
        let part = through_step(&body, 1e-6);
        let whole = prisms(&frame, &part, ObstacleKind::Fixture).unwrap();
        let seen = prisms_above(&frame, &part, ObstacleKind::Fixture, f64::NEG_INFINITY, Some(window), None).unwrap();
        assert!(seen.len() < whole.len(), "{what}: {} of {}", seen.len(), whole.len());
        let (low, high) = window;
        let (mut metal, mut air) = (0, 0);
        for z in (0..40).map(|z| f64::from(z) + 0.413) {
            let real = section_clear(&frame, &part, &[z]).unwrap_or_default();
            for i in 0..=10 {
                let x = low[0] + 0.001 + (high[0] - low[0] - 0.03) * f64::from(i) / 10.0;
                let held = holds(&seen, x, 30.0, z);
                assert!(held || !meets(&real, x, 30.0), "{what}: metal left out at {x} {z}");
                assert_eq!(held, holds(&whole, x, 30.0, z), "{what}: at {x} {z}");
                metal += usize::from(held);
                air += usize::from(!held);
            }
        }
        assert!(metal > 20 && air > 20, "{what}: {metal} {air}");
    }
}

#[test]
#[ignore = "timing"]
fn timing_of_a_body_seen_through_a_window() {
    use solidcraft_cam_toolpath::probe::ObstacleKind;
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    for of in [50, 200] {
        let part = block_of_many_depths(of);
        for seen in [None, Some(([1.0, 1.0], [9.0, 19.0]))] {
            let t = std::time::Instant::now();
            let p = prisms_above(&frame, &part, ObstacleKind::Fixture, f64::NEG_INFINITY, seen, None).unwrap();
            println!("{of} pockets, {} faces, window {}: {:.2} s, {} slabs", part.body.face_count(), seen.is_some(), t.elapsed().as_secs_f64(), p.len());
        }
    }
}

#[test]
fn a_slab_hard_to_read_beside_flat_faces_is_the_part_in_it() {
    use solidcraft_cam_toolpath::probe::ObstacleKind;
    use solidcraft_kernel_api::{BoolOp, Vec3};
    // George's bar, 2026-12-23: one slab of a part refused at every height left the whole part
    // out of what a contour keeps off. A 40 x 30 x 10 block, a step 20 wide and 0.015 mm high on
    // it and a boss 10 wide and 5 high on that, from a STEP 0.01 mm loose: every height of the
    // step lies within 0.01 mm of a flat face, where the kernel reads a section or refuses it.
    // Either way the slab is the step, and the block's top under it is not taken for part.
    let block = |x: f64, lo: f64, hi: f64| solidcraft_kernel::box_solid(Vec3::new(0.0, 0.0, lo), Vec3::new(x, 30.0, hi)).unwrap();
    let join = |a: &solidcraft_kernel::Body, b: &solidcraft_kernel::Body| solidcraft_kernel::boolean(a, b, BoolOp::Union).unwrap().unwrap();
    let stepped = join(&block(40.0, 0.0, 10.0), &block(20.0, 5.0, 10.015));
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let dot = |x: f64| Region2 {
        outer: Loop2::polygon(&[Vec2::new(x, 15.0), Vec2::new(x + 0.1, 15.0), Vec2::new(x + 0.1, 15.1), Vec2::new(x, 15.1)]),
        holes: vec![],
    };
    for (body, boss) in [(join(&stepped, &block(10.0, 5.0, 15.0)), true), (stepped, false)] {
        let part = through_step(&body, 0.01);
        let p = prisms(&frame, &part, ObstacleKind::Part).unwrap();
        let ends: Vec<(f64, f64)> = p.iter().map(|o| (o.bottom, o.top)).collect();
        assert_eq!(p.len(), if boss { 3 } else { 2 }, "{ends:?}");
        let step = &p[1];
        assert!((step.bottom - 10.0).abs() < 1e-9 && (step.top - 10.015).abs() < 1e-9, "{ends:?}");
        let holds = |x: f64| step.regions.iter().any(|r| Solidcore.regions_overlap(&dot(x), r, 1e-9) != Some(false));
        // All of the step, under the boss and beside it, and none of the block's lower top.
        assert!(holds(5.0) && holds(15.0) && holds(19.5), "{:?}", step.regions);
        assert!(!holds(21.0) && !holds(30.0), "{:?}", step.regions);
    }
}

/// George's Bottom Step (2026-12-23): one height that couldn't be read lost the whole open contour.
/// A step 20 wide at Z 10 beside a wall to Z 30, with another body standing on its far end.
#[test]
fn an_open_contour_takes_its_side_from_what_can_be_read() {
    let mut s = Session::default();
    for (name, at, size, how) in [
        ("Part", [0.0, 0.0, 0.0], [40.0, 60.0, 10.0], "new"),
        ("Part", [20.0, 0.0, 10.0], [20.0, 60.0, 20.0], "join"),
        ("Clip", [0.0, 50.0, 10.0], [20.0, 10.0, 5.0], "new"),
    ] {
        let mut p = json!({"length": size[0], "width": size[1], "height": size[2], "corner": at, "operation": how, "body_name": name});
        if how == "join" {
            p["targets"] = json!([name]);
        }
        run(&mut s, "solid.box", p);
    }
    let st = s.world_state().unwrap();
    let part = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::edge_names(part);
    let edge = |x: f64| {
        let on = |pts: &[solidcraft_kernel_api::Vec3]| pts.len() >= 2 && pts.iter().all(|p| (p.z - 10.0).abs() < 1e-6 && (p.x - x).abs() < 1e-6);
        let at = part.body.edge_faces_and_points().iter().position(|(_, pts)| on(pts)).unwrap();
        format_geometry_ref("Part", &names[at])
    };
    let frame = Frame { origin: [0.0; 3], x: [1.0, 0.0, 0.0], y: [0.0, 1.0, 0.0], z: [0.0, 0.0, 1.0] };
    let bodies = ["Part".to_string(), "Clip".to_string()];
    // The heights of one body that aren't read: over the step, under it, both or none.
    let chains = |x: f64, body: &str, over: bool, under: bool| {
        let read = |b: &ModelBody, heights: &[f64]| match b.name == body && ((over && heights[0] > 10.0) || (under && heights[0] < 10.0)) {
            true => Err("refused".to_string()),
            false => section_clear(&frame, b, heights),
        };
        edge_chains_read(&st, &bodies, &frame, &[edge(x)], Side::Outside, None, &read).unwrap()
    };
    let side = |c: &EdgeChains| c.chains.first().map(|o| o.outside_area);
    // A section the kernel refuses to read with the pick's own strip (its corner a tenth open)
    // leaves that pick out, and never the whole toolpath.
    let open = |b: &ModelBody, heights: &[f64]| {
        let mut read = section_clear(&frame, b, heights)?;
        for s in read.iter_mut().filter_map(|r| r.outer.segs.first_mut()) {
            if let Seg2::Line { a, .. } = s {
                a.x += 0.1;
                a.y += 0.1;
            }
        }
        Ok(read)
    };
    let refused = edge_chains_read(&st, &bodies, &frame, &[edge(0.0)], Side::Outside, None, &open).unwrap();
    assert_eq!((refused.chains.len(), refused.left_out.len()), (0, 1), "{:?}", refused.left_out);
    // The step's outer edge: the metal is under it, so only the section under it tells.
    let whole = side(&chains(0.0, "", false, false));
    assert!(whole.is_some());
    let one = chains(0.0, "Part", true, false);
    assert_eq!((side(&one), one.left_out.len(), one.notes.len()), (whole, 0, 1));
    let none = chains(0.0, "Part", false, true);
    assert_eq!((side(&none), none.left_out.len()), (None, 1), "{:?}", none.left_out);
    // The wall's foot: the section over it tells, the floor under it doesn't.
    let whole = side(&chains(20.0, "", false, false));
    assert!(whole.is_some());
    let one = chains(20.0, "Part", false, true);
    assert_eq!((side(&one), one.left_out.len(), one.notes.len()), (whole, 0, 1));
    assert_eq!(chains(20.0, "Part", true, false).left_out.len(), 1);
    // Neither read, the edge is left out in red; another body not read loses nothing.
    assert_eq!(chains(20.0, "Part", true, true).left_out.len(), 1);
    for x in [0.0, 20.0] {
        let other = chains(x, "Clip", true, true);
        assert_eq!((side(&other), other.left_out.len()), (side(&chains(x, "", false, false)), 0), "{:?}", other.left_out);
    }
}

/// A weldment of six bodies in one setup, a hair into or short of one another as a STEP's welded
/// parts are: a base, two walls, a cross bar over them, a round pin through the bar and an arm.
fn weldment() -> (Session, String) {
    let mut s = Session::default();
    let block = |s: &mut Session, name: &str, at: [f64; 3], size: [f64; 3]| {
        run(s, "solid.box", json!({"length": size[0], "width": size[1], "height": size[2], "corner": at, "operation": "new", "body_name": name}));
    };
    block(&mut s, "Base", [0.0, 0.0, 0.0], [120.0, 60.0, 12.0]);
    block(&mut s, "Left", [0.0, 0.0, 12.0], [12.0, 60.0, 30.0]);
    block(&mut s, "Right", [108.000004, -0.000003, 11.998], [12.0, 60.000006, 30.002]);
    block(&mut s, "Bar", [11.996, 20.0, 30.0], [96.007, 20.0, 12.000002]);
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 6, "height": 40, "base": [60, 10, 36], "axis": [0, 1, 0], "operation": "new", "body_name": "Pin"}),
    );
    block(&mut s, "Arm", [120.000002, 20.000004, 12.0], [50.0, 19.99999, 29.999]);
    let all = ["Base", "Left", "Right", "Bar", "Pin", "Arm"];
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let around = json!({"side": 2.0, "top": 1.0, "bottom": 0.0});
    let made = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": all, "stock_around": around}));
    let setup = made["setup"].as_str().unwrap().to_string();
    (s, setup)
}

#[test]
fn every_level_edge_of_a_weldment_of_touching_bodies_gives_a_contour() {
    // George's weldment (2026-12-23): six touching bodies in one setup, where one refused join lost
    // the whole contour: 8 of 62 edges made a path as a whole outline. Every edge gives a path
    // round its whole outline, and as the picked edge alone where any of it is free of the others.
    let (mut s, setup) = weldment();
    let mut lost: Vec<String> = Vec::new();
    let mut made = 0;
    for (name, top) in [("Base", 12.0), ("Left", 42.0), ("Right", 42.0), ("Bar", 42.0), ("Arm", 42.0)] {
        // The bar's two ends stand in the walls and the arm's end against one: another body along
        // all of those three edges.
        let covered = |pts: &[solidcraft_kernel_api::Vec3]| {
            let end = |x: f64| pts.iter().all(|p| (p.x - x).abs() < 0.01);
            (name == "Bar" && (end(12.0) || end(108.0))) || (name == "Arm" && end(120.0))
        };
        let edges: Vec<(String, bool)> = {
            let st = s.world_state().unwrap();
            let b = st.body(name).unwrap();
            let names = solidcraft_doc::naming::edge_names(b);
            let level = |pts: &[solidcraft_kernel_api::Vec3]| pts.len() >= 2 && pts.iter().all(|p| (p.z - top).abs() < 0.01);
            let all = b.body.edge_faces_and_points();
            all.iter().zip(&names).filter(|((_, pts), _)| level(pts)).map(|((_, pts), n)| (format_geometry_ref(name, n), covered(pts))).collect()
        };
        assert_eq!(edges.len(), 4, "{name}: {edges:?}");
        for (edge, covered) in edges {
            for open in [false, true] {
                let p = passes(top, top - 4.0);
                let kind =
                    json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": p, "side": "outside", "open_chain": open});
                let op = add_op(&mut s, &setup, kind);
                run(&mut s, "cam.operation.generate", json!({"operation": op}));
                let t = run(&mut s, "cam.toolpath", json!({"operation": op}));
                let t: Toolpath = serde_json::from_value(t["toolpath"].clone()).unwrap();
                let cut = cut_length(&t.moves) > 0.0;
                // Nothing is there to cut on a covered edge alone, and that is said in red.
                let said = |f: &Finding| matches!(&f.kind, FindingKind::PickLeftOut { why, .. } if why.contains("metal on both sides"));
                let right = if covered && open { !cut && t.findings.iter().any(said) } else { cut };
                made += usize::from(cut);
                if !right {
                    lost.push(format!("{edge} open {open}, cut {cut}: {:?}", t.findings));
                }
                run(&mut s, "cam.operation.delete", json!({"operation": op}));
            }
        }
    }
    assert!(lost.is_empty(), "{} made, {} wrong:\n{}", made, lost.len(), lost.join("\n"));
    assert_eq!(made, 37);

    // The wall's inner edge, with the bar standing against its middle third (Y 20 to 40): cut on
    // both sides of the bar and not through it.
    let edge = {
        let st = s.world_state().unwrap();
        let b = st.body("Left").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let inner =
            |pts: &[solidcraft_kernel_api::Vec3]| pts.len() >= 2 && pts.iter().all(|p| (p.z - 42.0).abs() < 0.01 && (p.x - 12.0).abs() < 0.01);
        let all = b.body.edge_faces_and_points();
        let at = all.iter().position(|(_, pts)| inner(pts)).unwrap();
        format_geometry_ref("Left", &names[at])
    };
    let kind =
        json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(42.0, 38.0), "side": "outside", "open_chain": true});
    let op = add_op(&mut s, &setup, kind);
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    // Its own radius (5) off the bar's sides, and lifted over it between the two.
    let moves = moves_of(&mut s, &op);
    let low: Vec<[f64; 3]> = moves.iter().map(|m| m.to).filter(|p| p[2] < 41.9).collect();
    let (before, after) = (|p: &[f64; 3]| p[1] < 15.02, |p: &[f64; 3]| p[1] > 44.98);
    assert!(low.iter().any(before) && low.iter().any(after), "{low:?}");
    assert!(low.iter().all(|p| before(p) || after(p)), "in the bar: {low:?}");
    let through = |w: &[Move]| w.iter().all(|m| m.to[2] < 41.9) && before(&w[0].to) != before(&w[1].to);
    assert!(!moves.windows(2).any(through), "across the bar without a lift: {low:?}");
}

#[test]
fn a_walls_foot_on_its_base_with_a_rib_against_part_of_it_is_cut_beside_the_rib() {
    // The base lies under all of the foot's free side (Verify Vera, 2026-12-23): that is the floor
    // the tool runs on, not metal in its way.
    let (mut s, setup) = weldment();
    run(&mut s, "solid.box", json!({"length": 20, "width": 20, "height": 10, "corner": [12, 20, 12], "operation": "new", "body_name": "Rib"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "part_bodies": ["Base", "Left", "Right", "Bar", "Pin", "Arm", "Rib"]}));
    // The right wall's foot stands .002 mm under the base's top beside it (at Z 11.998).
    let edge_of = |s: &Session, wall: &str, x: f64| {
        let st = s.world_state().unwrap();
        let b = st.body(wall).unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let foot = |pts: &[solidcraft_kernel_api::Vec3]| pts.len() >= 2 && pts.iter().all(|p| (p.z - 12.0).abs() < 0.01 && (p.x - x).abs() < 0.01);
        let at = b.body.edge_faces_and_points().iter().position(|(_, pts)| foot(pts)).unwrap();
        format_geometry_ref(wall, &names[at])
    };
    let contour = |edge: String| json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(16.0, 12.0), "side": "outside", "open_chain": true});
    let kind = contour(edge_of(&s, "Left", 12.0));
    let op = add_op(&mut s, &setup, kind);
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let low = cuts_at(&mut s, &op, 12.0);
    assert!(low.iter().any(|p| p[1] < 15.02) && low.iter().any(|p| p[1] > 44.98), "{low:?}");
    assert!(low.iter().all(|p| (p[0] - 17.0).abs() < 0.02 && (p[1] < 15.02 || p[1] > 44.98)), "{low:?}");

    let kind = contour(edge_of(&s, "Right", 108.0));
    let op = add_op(&mut s, &setup, kind);
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let low = cuts_at(&mut s, &op, 12.0);
    assert!(low.iter().any(|p| p[1] < 1.0) && low.iter().any(|p| p[1] > 59.0), "{low:?}");
    assert!(low.iter().all(|p| (p[0] - 103.0).abs() < 0.02), "{low:?}");
}

/// An open slot 14 wide to Z 5 across a 60 x 40 x 15 block, a hole 4 across 2 off its side and a
/// countersink under it that comes up to `depth`: 41 degrees, as wide at the bottom as that makes it.
fn slot_beside_a_countersink(depth: f64) -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 15, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 60, "width": 14, "height": 10, "corner": [0, 12, 5], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "solid.cylinder", json!({"diameter": 4, "height": 15, "base": [30, 8, 0], "operation": "cut", "targets": ["Part"]}));
    let wide = 2.0 + depth * 41f64.to_radians().det_tan();
    let sink = json!({"radius": wide, "top_radius": 2.0, "height": depth, "base": [30, 8, 0], "operation": "cut", "targets": ["Part"]});
    run(&mut s, "solid.cone", sink);
    let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))
        ["setup"]
        .as_str()
        .unwrap()
        .to_string();
    (s, setup)
}

/// George's trial part, a look-alike (2026-12-25): the countersink's box over the slot's floor stood
/// in the slot, so its pocket and its open contour stopped short of the ends, with nothing said.
#[test]
fn a_countersink_from_below_beside_an_open_slot_does_not_close_it() {
    use solidcraft_cam_toolpath::probe::ObstacleKind;
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let dot = |x: f64, y: f64| Region2 {
        outer: Loop2::polygon(&[Vec2::new(x, y), Vec2::new(x + 0.1, y), Vec2::new(x + 0.1, y + 0.1), Vec2::new(x, y + 0.1)]),
        holes: vec![],
    };
    // The deeper one comes up past the slot's floor.
    for depth in [3.0, 5.8] {
        let (s, _) = slot_beside_a_countersink(depth);
        let st = s.world_state().unwrap();
        let p = prisms(&frame, st.body("Part").unwrap(), ObstacleKind::Part).unwrap();
        for o in p.iter().filter(|o| o.top > 5.0 + 1e-6) {
            let holds = |x: f64, y: f64| o.regions.iter().any(|r| Solidcore.regions_overlap(&dot(x, y), r, 1e-9) != Some(false));
            assert!(!holds(30.0, 12.2) && !holds(28.0, 14.0), "{depth} deep, in the slot from Z {}", o.bottom);
            assert!(holds(30.0, 11.8) && holds(30.0, 26.1) && holds(33.0, 8.0), "{depth} deep, the part from Z {}", o.bottom);
        }
        // Under the floor the countersink's wall is part wherever it is at some height.
        let low = p.iter().find(|o| o.bottom.abs() < 1e-6).unwrap();
        assert!(low.regions.iter().any(|r| Solidcore.regions_overlap(&dot(33.5, 8.0), r, 1e-9) != Some(false)));
    }
}

/// The toolpaths on it: both walls and the floor out past both ends of the part, and no word that
/// something stands there.
#[test]
fn a_slot_beside_a_countersink_from_below_is_cut_out_both_ends() {
    for depth in [3.0, 5.8] {
        let (mut s, setup) = slot_beside_a_countersink(depth);
        run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
        let floor = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 5.0).abs() < 1e-9));
        let foot = |y: f64| move |p: &Vec3| (p.y - y).abs() < 1e-6 && (p.z - 5.0).abs() < 1e-6;
        let feet = [edge_where(&s, foot(12.0)), edge_where(&s, foot(26.0))];
        let pocket = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(15.0, 5.0)}));
        let contour = add_op(
            &mut s,
            &setup,
            json!({"kind": "three_axis", "strategy": "contour2d", "edges": feet, "passes": passes(15.0, 5.0), "side": "outside", "open_chain": true}),
        );
        for op in [pocket, contour] {
            let g = run(&mut s, "cam.operation.generate", json!({"operation": op})).to_string();
            assert!(!g.contains("stands past this end"), "{depth}: {g}");
            let frame = Frame::of_wcs(&s.doc.manufacture.setups[0].wcs).unwrap();
            let xs: Vec<f64> = moves_of(&mut s, &op)
                .iter()
                .filter(|m| matches!(m.kind, MoveKind::Linear))
                .map(|m| frame.point_out(m.to))
                .filter(|p| (p[2] - 5.0).abs() < 1e-6)
                .map(|p| p[0])
                .collect();
            let (lo, hi) = (xs.iter().copied().fold(f64::INFINITY, f64::min), xs.iter().copied().fold(f64::NEG_INFINITY, f64::max));
            assert!(lo < 0.0 && hi > 60.0, "{depth} deep, {op}: cut from x {lo} to {hi}");
        }
    }
}

#[test]
fn a_dome_bulging_inside_one_slab_stays_inside_its_prism() {
    use solidcraft_cam_toolpath::probe::ObstacleKind;
    // A 60 x 40 x 10 block with a ball of radius 6 joined at (30, 20, 14): the dome stands from the
    // top at Z10 to Z20, 4.47 across at Z10 (sqrt(36 - 16)) and 6 at its equator, Z14, inside
    // the one slab 10..20. The sections at the slab's ends (4.47 and nearly 0) miss the equator,
    // and so would one at its middle (Z15, 5.92); the sphere face's box (X 24..36) holds it.
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.sphere", json!({"radius": 6, "center": [30, 20, 14], "operation": "join", "targets": ["Part"]}));
    let st = s.world_state().unwrap();
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let p = prisms(&frame, st.body("Part").unwrap(), ObstacleKind::Part).unwrap();
    let dome = p.iter().find(|o| (o.bottom - 10.0).abs() < 1e-6).expect("a slab from Z10");
    assert!((dome.top - 20.0).abs() < 1e-3, "{:?}", p.iter().map(|o| (o.bottom, o.top)).collect::<Vec<_>>());
    // A point just inside the equator, at X 35.9: inside the slab's regions.
    let dot = Region2 {
        outer: Loop2::polygon(&[Vec2::new(35.89, 19.99), Vec2::new(35.9, 19.99), Vec2::new(35.9, 20.0), Vec2::new(35.89, 20.0)]),
        holes: vec![],
    };
    assert!(dome.regions.iter().any(|r| Solidcore.regions_overlap(&dot, r, 1e-9) == Some(true)));
    // The block below is its exact section: nothing reaches past X60.
    let base = p.iter().find(|o| o.bottom.abs() < 1e-6).unwrap();
    let past = Region2 {
        outer: Loop2::polygon(&[Vec2::new(60.01, 0.0), Vec2::new(61.0, 0.0), Vec2::new(61.0, 40.0), Vec2::new(60.01, 40.0)]),
        holes: vec![],
    };
    assert!(base.regions.iter().all(|r| Solidcore.regions_overlap(&past, r, 1e-9) == Some(false)));
}

/// A 60 x 60 x 20 plate with a 20 mm hole through its middle, its top at Z20, `cuts` made in it.
fn holed_plate(cuts: &[(&str, Value)]) -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 60, "height": 20, "corner": [0, 0, 0], "body_name": "Part"}));
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 10, "height": 40, "base": [30, 30, -10], "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}),
    );
    for (command, cut) in cuts {
        let mut cut = cut.clone();
        cut["operation"] = json!("cut");
        cut["targets"] = json!(["Part"]);
        run(&mut s, command, cut);
    }
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let setup = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    (s, setup)
}

fn wall_of_radius(s: &Session, r: f64) -> String {
    face_named(s, move |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - r).abs() < 1e-9))
}

/// The wall a bore's probe goes by is what stands at all four of its touches: an edge's highest
/// and lowest say nothing of a side cut away (Verify Vera, 2026-12-25).
#[test]
fn a_bores_wall_is_measured_where_the_probe_touches_it() {
    use solidcraft_cam_toolpath::probe::ProbeFeature;
    let heights = |cuts: &[(&str, Value)]| {
        let (s, _) = holed_plate(cuts);
        let st = s.world_state().unwrap();
        let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
        let name = wall_of_radius(&s, 10.0);
        let (b, i) = locate(&st, &["Part".to_string()], &name, RefKind::Face).unwrap();
        let ProbeFeature::Cylinder { bottom, top, internal: true, .. } = probe_target(&frame, b, i, &name).unwrap() else { panic!("not a bore") };
        (bottom, top)
    };
    let is = |got: (f64, f64), want: (f64, f64)| assert!((got.0 - want.0).abs() < 1e-4 && (got.1 - want.1).abs() < 1e-4, "{got:?}, not {want:?}");
    let boxed = |l: f64, w: f64, h: f64, corner: [f64; 3]| ("solid.box", json!({"length": l, "width": w, "height": h, "corner": corner}));
    is(heights(&[]), (0.0, 20.0));
    // A step across the +X side of the top, 6 deep: the wall there ends at 14.
    is(heights(&[boxed(30.0, 60.0, 6.0, [35.0, 0.0, 14.0])]), (0.0, 14.0));
    // The same step beside the touch, past 45 degrees: nothing changes.
    is(heights(&[boxed(5.0, 5.0, 6.0, [36.0, 36.0, 14.0])]), (0.0, 20.0));
    // Steps under it too, at -Y.
    is(heights(&[boxed(30.0, 60.0, 6.0, [35.0, 0.0, 14.0]), boxed(60.0, 25.0, 5.0, [0.0, 0.0, 0.0])]), (5.0, 14.0));
    // A 4 mm cross hole along X at Z15: the wall over it (17 to 20) is where it is touched; at
    // Z19 less than a millimetre is left over it, so it is under it.
    let cross = |z: f64| ("solid.cylinder", json!({"radius": 2, "height": 80, "base": [-10, 30, z], "axis": [1, 0, 0]}));
    is(heights(&[cross(15.0)]), (17.0, 20.0));
    is(heights(&[cross(17.5)]), (0.0, 15.5));
    // One whole side open: no wall to touch there.
    let (bottom, top) = heights(&[boxed(30.0, 10.0, 30.0, [35.0, 25.0, -5.0])]);
    assert!(top - bottom < 1e-9, "{bottom} to {top}");
}

/// A bore drawn free-form is a little out of round: its wall is still found where the probe
/// touches it (2026-12-25, it read as no wall at all).
#[test]
fn a_free_form_bores_wall_is_found_too() {
    use solidcraft_cam_toolpath::probe::ProbeFeature;
    let (s, _) = plate_with_free_form_holes();
    let st = s.world_state().unwrap();
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let b = st.body("Part").unwrap();
    // The through hole in two halves, the counterbore in four quarters that meet where it is
    // touched, and the hole under it.
    for (radius, low, high) in [(0.125, -1.0, 0.0), (0.3125, -0.375, 0.0), (0.203125, -1.0, -0.375)] {
        let faces: Vec<usize> = (0..b.body.face_count())
            .filter(|i| matches!(super::true_shape::face_surface(&b.body, *i), Some(FaceSurface::Cylinder { radius: r, .. }) if (r - radius * 25.4).abs() < 0.003))
            .collect();
        assert!(faces.len() >= 2, "{radius}: {faces:?}");
        for f in faces {
            let ProbeFeature::Cylinder { bottom, top, internal: true, .. } = probe_target(&frame, b, f, "hole").unwrap() else {
                panic!("not a bore")
            };
            assert!((bottom - low * 25.4).abs() < 0.001 && (top - high * 25.4).abs() < 0.001, "{radius}: {bottom} to {top}");
        }
    }
}

/// A short bore's ball goes past its wall into the opening under it. While the stock before the
/// toolpath still stands there it says so; once that is cut it says nothing, and a bore whose wall
/// reaches the tip never does (Verify Vera, 2026-12-25).
#[test]
fn a_short_bores_probe_says_when_stock_still_stands_under_its_wall() {
    let said = |g: &Value| -> Vec<String> {
        let findings: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        findings
            .iter()
            .filter_map(|f| if let FindingKind::ProbeWarning { why, .. } = &f.kind { Some(why.clone()) } else { None })
            .filter(|t| t.contains("under this hole's wall"))
            .collect()
    };
    // Turned over: the 30 wide slot is under the top 2 mm, its floor at Z8, open at both ends.
    let slot = ("solid.box", json!({"length": 80, "width": 30, "height": 10, "corner": [-10, 15, 8]}));
    let (mut s, setup) = holed_plate(&[slot]);
    let mut mill = end_mill("M");
    mill["number"] = json!(3);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let bore = wall_of_radius(&s, 10.0);
    let probe = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "P", "kind": {"kind": "three_axis", "strategy": "probe", "probe": "bore", "target": [bore]},
               "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"}),
    )["operation"]
        .clone();
    let g = run(&mut s, "cam.operation.generate", json!({"operation": probe}));
    let moves = moves_of(&mut s, probe.as_str().unwrap());
    let cycle = moves.iter().find(|m| matches!(m.kind, MoveKind::Probe { .. })).unwrap_or_else(|| panic!("no cycle: {g}"));
    // Halfway down the 2 mm of wall, the tip 3 lower.
    assert!((cycle.to[2] - 16.0).abs() < 1e-6, "{cycle:?}");
    assert!(said(&g).len() == 1 && said(&g)[0].starts_with("Stock may still stand"), "{g}");
    // A smaller hole drilled first: what is left round it still meets the ball.
    let mut drill = end_mill("D");
    drill["number"] = json!(4);
    drill["kind"] = json!("drill");
    drill["tip_angle"] = json!(118.0_f64.to_radians());
    run(&mut s, "cam.tools.add", json!({"tools": [drill]}));
    run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "D", "kind": {"kind": "three_axis", "strategy": "drill", "holes": [bore], "cycle": {"cycle": "drill", "dwell_s": 0.0}},
               "spindle_rpm": 3000.0, "cutting_feed": 500.0, "plunge_feed": 250.0, "before": probe}),
    );
    let g = run(&mut s, "cam.operation.generate", json!({"operation": probe}));
    assert_eq!(said(&g).len(), 1, "{g}");
    // The hole bored right through first: nothing under the wall, nothing said. The probe is made
    // again for it, since what it reads changed.
    let heights = json!({"top": 20.0, "bottom": 5.0, "stepdown": 2.5, "stepover": 2.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 40.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
    run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "M", "kind": {"kind": "three_axis", "strategy": "bore", "holes": [bore], "passes": heights},
               "spindle_rpm": 3000.0, "cutting_feed": 500.0, "plunge_feed": 250.0, "before": probe}),
    );
    let g = run(&mut s, "cam.operation.generate", json!({"operation": probe}));
    assert!(said(&g).is_empty(), "{g}");
    // A deep hole in raw stock: the ball stays on the wall, and no stock is read.
    let (mut s, setup) = holed_plate(&[]);
    let bore = wall_of_radius(&s, 10.0);
    let probe = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "P", "kind": {"kind": "three_axis", "strategy": "probe", "probe": "bore", "target": [bore]},
               "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"}),
    )["operation"]
        .clone();
    let g = run(&mut s, "cam.operation.generate", json!({"operation": probe}));
    let moves = moves_of(&mut s, probe.as_str().unwrap());
    assert!(moves.iter().any(|m| matches!(m.kind, MoveKind::Probe { .. }) && (m.to[2] - 13.0).abs() < 1e-9), "{moves:?}");
    assert!(said(&g).is_empty(), "{g}");
}

/// The bar's bottom is on top after the flip, over a hole the first side cut only to the part's
/// own bottom: a bore probed there goes into metal, and says so until the skin is faced off.
#[test]
fn a_bore_probed_after_the_flip_says_the_skin_still_covers_it() {
    let (mut s, first) = holed_plate(&[]);
    let bar = json!({"kind": "box", "min": [-2, -2, -3], "max": [62, 62, 20]});
    run(&mut s, "cam.setup.update", json!({"setup": first, "stock": bar}));
    let mut mill = end_mill("M");
    mill["number"] = json!(3);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let bore = wall_of_radius(&s, 10.0);
    let heights = |top: f64, bottom: f64| {
        json!({"top": top, "bottom": bottom, "stepdown": 5.0, "stepover": 2.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 40.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0})
    };
    add_op_with(&mut s, &first, "M", json!({"kind": "three_axis", "strategy": "bore", "holes": [bore], "passes": heights(20.0, 0.0)}));
    let wcs = json!({"origin": [0.0, 60.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, -1.0]});
    let second = json!({"part_bodies": ["Part"], "wcs": wcs, "stock": {"kind": "from_setup", "setup": first}});
    let second = run(&mut s, "cam.setup.create", second)["setup"].as_str().unwrap().to_string();
    let kind = json!({"kind": "three_axis", "strategy": "probe", "probe": "bore", "target": [bore]});
    let probed = |s: &mut Session| {
        let op = add_op_with(s, &second, "P", kind.clone());
        let g = run(s, "cam.operation.generate", json!({"operation": op}));
        assert!(moves_of(s, &op).iter().any(|m| matches!(m.kind, MoveKind::Probe { .. })), "{g}");
        g.to_string().matches("Stock may still stand over this one").count()
    };
    assert_eq!(probed(&mut s), 1);
    add_op_with(&mut s, &second, "M", json!({"kind": "three_axis", "strategy": "face", "passes": heights(3.0, 0.0)}));
    assert_eq!(probed(&mut s), 0);
}

/// A bore opened from the second side only part of the way: its floor between the ball's tip and
/// its middle is under the ball's widest, and the ball comes down on it all the same.
#[test]
fn a_bore_probed_after_the_flip_says_a_floor_left_under_the_ball() {
    let (mut s, first) = holed_plate(&[]);
    run(&mut s, "cam.setup.update", json!({"setup": first, "stock": {"kind": "box", "min": [-2, -2, 0], "max": [62, 62, 20]}}));
    let mut mill = end_mill("M");
    mill["number"] = json!(3);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let bore = wall_of_radius(&s, 10.0);
    let wcs = json!({"origin": [0.0, 60.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, -1.0]});
    let second = json!({"part_bodies": ["Part"], "wcs": wcs, "stock": {"kind": "from_setup", "setup": first}});
    let second = run(&mut s, "cam.setup.create", second)["setup"].as_str().unwrap().to_string();
    let probed = |s: &mut Session, bottom: f64| -> (f64, usize) {
        let passes = json!({"top": 0.0, "bottom": bottom, "stepdown": 1.0, "stepover": 2.0, "radial_stock_to_leave": 0.0,
            "axial_stock_to_leave": 0.0, "clearance_height": 40.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
        add_op_with(s, &second, "M", json!({"kind": "three_axis", "strategy": "bore", "holes": [bore], "passes": passes}));
        let op = add_op_with(s, &second, "P", json!({"kind": "three_axis", "strategy": "probe", "probe": "bore", "target": [bore]}));
        let g = run(s, "cam.operation.generate", json!({"operation": op}));
        let tip = moves_of(s, &op).iter().find(|m| matches!(m.kind, MoveKind::Probe { .. })).unwrap().to[2];
        (tip, g.to_string().matches("Stock may still stand over this one").count())
    };
    let (tip, said) = probed(&mut s, -1.0);
    assert_eq!(said, 1);
    // The ball is 6 mm: its middle is 3 above its tip.
    assert_eq!(probed(&mut s, tip + 1.0), (tip, 1));
    assert_eq!(probed(&mut s, tip - 1.0), (tip, 0));
}

#[test]
fn a_probe_operation_measures_a_picked_wall_and_leaves_out_a_pocket_too_shallow() {
    let (mut s, setup) = plate();
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let east = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 60.0).abs() < 1e-9));
    let probe_op = |s: &mut Session, probe: &str, target: Vec<String>| -> String {
        run(
            s,
            "cam.operation.create",
            json!({"setup": setup, "tool": "P", "kind": {"kind": "three_axis", "strategy": "probe", "probe": probe, "target": target},
                   "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"}),
        )["operation"]
            .as_str()
            .unwrap()
            .to_string()
    };
    // The +X wall at X60 (top Z20): tip 3 + 1 + 3 = 7 under the top, the ball's centre 3 + 5.08
    // off the wall: start (68.08, 20, 13), measuring X60.
    let op = probe_op(&mut s, "surface_x", vec![east]);
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let moves = moves_of(&mut s, &op);
    assert_eq!(moves[0].kind, MoveKind::Rapid);
    let cycle = moves.iter().find(|m| matches!(m.kind, MoveKind::Probe { .. })).expect("a cycle");
    assert!((cycle.to[0] - 68.08).abs() < 1e-9 && (cycle.to[1] - 20.0).abs() < 1e-9 && (cycle.to[2] - 13.0).abs() < 1e-9, "{cycle:?}");
    // The 20 mm pocket in X has room across for the 6 mm ball, but it is 5 mm deep and the tip goes
    // 3 + 1 + 3 = 7 down: left out, named on the toolpath.
    let walls = vec![
        face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 10.0).abs() < 1e-9)),
        face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x < -0.99 && (point.x - 30.0).abs() < 1e-9)),
    ];
    let op = probe_op(&mut s, "pocket_x", walls.clone());
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let findings: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
    assert!(
        matches!(
            &findings[..],
            [
                Finding { kind: FindingKind::NotMade { why: said, .. }, .. },
                Finding { kind: FindingKind::ProbeCycleLeftOut { why: solidcraft_doc::manufacture::model::ProbeLeftOut::WallTooShort, .. }, .. },
            ] if said.starts_with("Nothing probed: the wall is too short")
        ),
        "{findings:?}"
    );
    // A 2 mm ball's tip goes 1 + 1 + 1 = 3 down. Probe Geometry with no update given only checks
    // the size (George, 2026-12-22), to 0.127 mm (.005 in).
    let mut small = probe_tool("P2");
    small["diameter"] = json!(2.0);
    small["corner_radius"] = json!(1.0);
    small["number"] = json!(25);
    small["length_offset"] = json!(25);
    small["diameter_offset"] = json!(25);
    run(&mut s, "cam.tools.add", json!({"tools": [small]}));
    let made = run(
        &mut s,
        "cam.operation.probe_geometry",
        json!({"setup": setup, "tool": "P2", "kind": {"probe": "pocket_x", "target": walls},
               "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"}),
    );
    let op = made["operation"].as_str().unwrap().to_string();
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert_eq!(g["generated"][0]["findings"], json!([]));
    let moves = moves_of(&mut s, &op);
    let update = moves.iter().find_map(|m| match &m.kind {
        MoveKind::Probe { update, .. } => Some(update.clone()),
        _ => None,
    });
    assert_eq!(update, Some(solidcraft_doc::manufacture::model::ProbeUpdate::CheckSize { tolerance: 0.127 }));
}

#[test]
fn a_zero_whose_picks_have_moved_rides_every_toolpath_as_a_finding_that_holds_post() {
    let (mut s, setup) = plate();
    // Zero on the stock's top corner: 2 mm outside the part in X and Y, 1 mm above it.
    let corner = json!([{"on": "stock", "geometry": {"kind": "point", "name": "-x-y+z"}}]);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "wcs": {"origin_at": {"at": "picks", "picks": corner}}}));
    assert_eq!(s.doc.manufacture.setups[0].wcs.origin, [-2.0, -2.0, 21.0]);
    let floor = floor_face(&s);
    // Ramped in from the stock's top, so nothing else is said.
    let mut p = passes(0.0, -6.0);
    p["ramp_angle"] = json!(0.05);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": p}));
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert_eq!(kinds_said(&g), [""; 0], "the picks still give the zero");

    // The stock grows to 5 mm a side. Zero stays where it was stored; the corner it was picked
    // on is now 3 mm away in X and in Y, and every toolpath of the setup says so.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "stock_around": {"side": 5.0, "top": 1.0, "bottom": 0.0}}));
    assert_eq!(s.doc.manufacture.setups[0].wcs.origin, [-2.0, -2.0, 21.0]);
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let found = &g["generated"][0]["findings"];
    assert_eq!(found.as_array().map(Vec::len), Some(1), "{found}");
    assert_eq!(found[0]["kind"], json!("zero_picks_moved"));
    assert!((found[0]["by"].as_f64().unwrap() - 18.0_f64.sqrt()).abs() < 1e-9, "{found}");
    // A kept toolpath handed out again carries it too, and the kind holds Post.
    let again = run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    assert_eq!(again["generated"][0]["reused"], json!(true));
    let kept: Vec<Finding> = serde_json::from_value(again["generated"][0]["findings"].clone()).unwrap();
    assert!(matches!(&kept[..], [Finding { kind: k @ FindingKind::ZeroPicksMoved { why, .. }, .. }] if why.is_empty() && k.holds_post()), "{kept:?}");

    // Zero set again from the same picks: it moves to the corner, and the finding is gone.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "wcs": {"origin_at": {"at": "picks", "picks": corner}}}));
    assert_eq!(s.doc.manufacture.setups[0].wcs.origin, [-5.0, -5.0, 21.0]);
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert_eq!(g["generated"][0]["findings"], json!([]));
    // Picks dropped by typing a zero: nothing left to compare, nothing held.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}));
    assert_eq!(run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0]["findings"][0]["kind"], json!("zero_picks_moved"));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "wcs": {"origin": [-5.0, -5.0, 21.0]}}));
    assert_eq!(run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0]["findings"], json!([]));
}

/// Verify Vera on #283: one hole picked by an edge that is not its top (a through hole's exit
/// rim) is left out, red, and every other hole is still drilled (George's go-through rule).
#[test]
fn a_drill_op_leaves_out_only_a_hole_it_cannot_read_and_drills_the_rest() {
    let (mut s, setup) = plate();
    let wall = hole_face(&s);
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 2, "height": 20, "base": [5, 35, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    let exit = edge_where(&s, |p| (((p.x - 5.0).powi(2) + (p.y - 35.0).powi(2)).sqrt() - 2.0).abs() < 1e-6 && p.z.abs() < 1e-6);
    let op = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "drill", "holes": [wall, exit], "cycle": {"cycle": "drill", "dwell_s": 0.0}}),
    );
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
    assert!(
        found.iter().any(|f| matches!(&f.kind, FindingKind::PickLeftOut { pick, why } if *pick == exit && why.contains("not the hole's top edge"))
            && f.kind.holds_post()),
        "{found:?}"
    );
    let cycles: Vec<Move> = moves_of(&mut s, &op).into_iter().filter(|m| matches!(m.kind, MoveKind::Cycle { .. })).collect();
    assert_eq!(cycles.len(), 1, "the Ø6 hole is still drilled: {cycles:?}");
}

/// A toolpath's import findings: gap lines, "not compared", and whether the original is also on.
/// `cam.toolpath` reads only a current toolpath, so it is generated first.
fn import_kinds(s: &mut Session, op: &str) -> Vec<FindingKind> {
    run(s, "cam.operation.generate", json!({"operation": op}));
    let t: Toolpath = serde_json::from_value(run(s, "cam.toolpath", json!({"operation": op}))["toolpath"].clone()).unwrap();
    t.findings
        .into_iter()
        .map(|f| f.kind)
        .filter(|k| matches!(k, FindingKind::ImportGap { .. } | FindingKind::ImportNotCompared | FindingKind::ImportOriginalActive { .. }))
        .collect()
}

#[test]
fn a_rebuilt_operation_is_red_until_compared_and_while_its_original_is_also_on() {
    let (mut s, setup) = plate();
    let rebuilt = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    let original = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    let original_name = {
        let (si, oi) = s.doc.manufacture.find_operation(&original).unwrap();
        s.doc.manufacture.setups[si].operations[oi].name.clone()
    };
    let (si, oi) = s.doc.manufacture.find_operation(&rebuilt).unwrap();
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[si].operations[oi].imported = Some(solidcraft_doc::manufacture::model::ImportedFrom {
        source: "test exporter: Face".into(),
        original: Some(original.clone()),
        gaps: vec!["the source's cusp height has no Millmold setting".into()],
        compared: None,
        waits: false,
    });
    let gap = FindingKind::ImportGap { text: "the source's cusp height has no Millmold setting".into() };
    let both_on = FindingKind::ImportOriginalActive { original: original_name };
    assert_eq!(import_kinds(&mut s, &rebuilt), vec![gap.clone(), FindingKind::ImportNotCompared, both_on]);
    // Every one shows red and still posts.
    let all = setup_toolpaths(&mut s, &setup).unwrap();
    assert!(all[0].1.findings.iter().filter(|f| matches!(f.kind, FindingKind::ImportNotCompared)).all(|f| f.kind.holds_post()));
    assert!(!all[0].1.moves.is_empty());
    // The original suppressed: only the rebuilt op cuts, so that finding goes; the rest stay.
    let (si, oi) = s.doc.manufacture.find_operation(&original).unwrap();
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[si].operations[oi].suppressed = true;
    assert_eq!(import_kinds(&mut s, &rebuilt), vec![gap.clone(), FindingKind::ImportNotCompared]);
    // The original deleted: nothing to compare with any more is not an error.
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[si].operations.retain(|o| o.id != original);
    assert_eq!(import_kinds(&mut s, &rebuilt), vec![gap, FindingKind::ImportNotCompared]);
    // An operation made here has none.
    let made_here = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    assert!(import_kinds(&mut s, &made_here).is_empty());
}

#[test]
fn a_gap_the_programmer_has_dealt_with_is_cleared_and_its_red_finding_goes() {
    let (mut s, setup) = plate();
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[si].operations[oi].imported = Some(solidcraft_doc::manufacture::model::ImportedFrom {
        source: "test exporter: Face".into(),
        original: None,
        gaps: vec!["first gap".into(), "second gap".into()],
        compared: None,
        waits: false,
    });
    let gap = |text: &str| FindingKind::ImportGap { text: text.into() };
    assert_eq!(import_kinds(&mut s, &op), vec![gap("first gap"), gap("second gap"), FindingKind::ImportNotCompared]);
    run(&mut s, "cam.operation.update", json!({"operation": op, "clear_import_gaps": ["second gap"]}));
    assert_eq!(import_kinds(&mut s, &op), vec![gap("first gap"), FindingKind::ImportNotCompared]);
    // Only a line it holds; never on an operation made here.
    assert!(refused(&mut s, "cam.operation.update", json!({"operation": op, "clear_import_gaps": ["no such gap"]})).contains("no import gap"));
    let other = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    assert!(refused(&mut s, "cam.operation.update", json!({"operation": other, "clear_import_gaps": ["first gap"]})).contains("not rebuilt"));
}

#[test]
fn each_drawn_move_says_what_it_does_for_its_colour() {
    use solidcraft_doc::manufacture::model::MoveRole;
    let m = |kind: MoveKind, to: [f64; 3]| Move { kind, to, axis: [0.0, 0.0, 1.0], feed: 500.0, role: MoveRole::Auto };
    let line = |to: [f64; 3]| m(MoveKind::Linear, to);
    // Untagged: straight down the tool axis a plunge, straight up a retract, any other feed line a cut.
    assert_eq!(piece_role(&line([1.0, 2.0, 0.0]), false, [1.0, 2.0, 5.0]), ShownRole::Plunge);
    assert_eq!(piece_role(&line([1.0, 2.0, 5.0]), false, [1.0, 2.0, 0.0]), ShownRole::Retract);
    assert_eq!(piece_role(&line([3.0, 0.0, 0.0]), false, [0.0, 0.0, 5.0]), ShownRole::Cut);
    assert_eq!(piece_role(&line([3.0, 0.0, 0.0]), false, [0.0, 0.0, 0.0]), ShownRole::Cut);
    // A tilted tool's axis is its own: down it is a plunge.
    let tilted = Move { axis: [0.0, 1.0, 0.0], ..line([0.0, 1.0, 0.0]) };
    assert_eq!(piece_role(&tilted, false, [0.0, 4.0, 0.0]), ShownRole::Plunge);
    // What the strategy tagged wins (George: links, leads, ramps each their own colour).
    let tagged = |role| piece_role(&line([3.0, 0.0, 0.0]).with_role(role), false, [0.0; 3]);
    assert_eq!(tagged(MoveRole::Link), ShownRole::Link);
    assert_eq!(tagged(MoveRole::LeadIn), ShownRole::LeadIn);
    assert_eq!(tagged(MoveRole::LeadOut), ShownRole::LeadOut);
    assert_eq!(tagged(MoveRole::Ramp), ShownRole::Ramp);
    assert_eq!(tagged(MoveRole::Cut), ShownRole::Cut);
    assert_eq!(piece_role(&m(MoveKind::Rapid, [0.0, 0.0, 9.0]), true, [0.0; 3]), ShownRole::Rapid);
    // A piece the drawing makes a rapid is one, whatever its tag.
    assert_eq!(piece_role(&line([3.0, 0.0, 0.0]).with_role(MoveRole::Link), true, [0.0; 3]), ShownRole::Rapid);
    assert_eq!(piece_role(&m(MoveKind::ProbeMove, [1.0, 0.0, 0.0]), false, [0.0; 3]), ShownRole::Probe);
    // Every role has its place in the key, once.
    for (i, r) in ShownRole::ALL.iter().enumerate() {
        assert_eq!(r.index(), i);
    }
}

#[test]
fn a_bore_round_an_open_slots_walls_comes_in_from_beside_the_stock() {
    // George 2026-12-16 (the trial part's slot runs off the part's side): a 14 wide slot 5 deep
    // cut through the plate's front (x 44..58, y 0..12) bores round its three walls and out
    // through its mouth, entered from beside the stock (2 mm round the plate): the 10 mm end
    // mill's centre stays 5 in from the side walls and comes down past y = -2 - 5.
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 14, "width": 13, "height": 6, "corner": [44, -1, 15], "operation": "cut", "targets": ["Part"]}));
    let wall = |s: &Session, nx: f64, ny: f64, at: f64| {
        face_named(
            s,
            move |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x * nx + normal.y * ny > 0.99 && ((nx.abs() > 0.5 && (point.x - at).abs() < 1e-9) || (ny.abs() > 0.5 && (point.y - at).abs() < 1e-9))),
        )
    };
    let picks = [wall(&s, 1.0, 0.0, 44.0), wall(&s, -1.0, 0.0, 58.0), wall(&s, 0.0, -1.0, 12.0)];
    let op = add_op_with(
        &mut s,
        &setup,
        "T1",
        json!({"kind": "three_axis", "strategy": "bore", "holes": picks, "internal": true, "passes": passes(20.0, 15.0)}),
    );
    let g = geometry_of(&s, &op).unwrap();
    assert!(g.bores.is_empty() && g.wall_loops.is_empty(), "{:?} {:?}", g.bores, g.wall_loops);
    assert_eq!(g.open_slots.len(), 1, "{:?}", g.open_slots);
    use solidcraft_math::prelude::*;
    let slot = &g.open_slots[0];
    assert_eq!(slot.walls.len(), 3);
    assert!(slot.out.dist(Vec2::new(0.0, -1.0)) < 1e-9, "{:?}", slot.out);
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(made["generated"][0]["stats"]["cutting_length"].as_f64().unwrap() > 0.0, "{made}");
    let moves = moves_of(&mut s, &op);
    assert!(moves.iter().any(|m| (m.to[2] - 15.0).abs() < 1e-9), "reaches the floor");
    // Where the tool first goes below the top: the start of that move (a ramp may run on into
    // the slot in one move, so its end can be inside).
    let shown: Vec<&Move> = moves.iter().filter(|m| !matches!(m.kind, MoveKind::Section { .. })).collect();
    let k = shown.iter().position(|m| m.to[2] < 20.0 - 1e-6).unwrap();
    let start = shown[k.checked_sub(1).unwrap()].to;
    assert!(start[1] <= -2.0 - 5.0 + 1e-6, "comes down beside the stock: from {start:?} by {:?}", shown[k]);
    for m in moves {
        if m.to[2] < 20.0 - 1e-6 && !matches!(m.kind, MoveKind::Section { .. }) {
            assert!((49.0 - 1e-6..=53.0 + 1e-6).contains(&m.to[0]) && m.to[1] <= 7.0 + 1e-6, "{m:?}");
        }
    }
}

#[test]
fn a_square_bosss_walls_picked_inside_are_a_boss_not_an_open_slot() {
    // Iggy 2026-12-16: walls on the part's outline are an open slot only when they and the mouth
    // close round air (a notch into the metal). A 10 x 10 boss on the plate's top: one side, or
    // two sides round its corner, picked in an inside bore are its outside, refused as a boss.
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 5, "corner": [40, 25, 20], "operation": "join", "targets": ["Part"]}));
    let wall = |s: &Session, nx: f64, ny: f64, at: f64| {
        face_named(
            s,
            move |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x * nx + normal.y * ny > 0.99 && ((nx.abs() > 0.5 && (point.x - at).abs() < 1e-9) || (ny.abs() > 0.5 && (point.y - at).abs() < 1e-9))),
        )
    };
    let side = wall(&s, 1.0, 0.0, 50.0);
    let corner = [side.clone(), wall(&s, 0.0, 1.0, 35.0)];
    for picks in [vec![side.clone()], corner.to_vec()] {
        let op = add_op_with(
            &mut s,
            &setup,
            "T1",
            json!({"kind": "three_axis", "strategy": "bore", "holes": picks, "internal": true, "passes": passes(25.0, 20.0)}),
        );
        let why = geometry_of(&s, &op).unwrap_err();
        assert!(why.contains("is a boss"), "{why}");
    }
}

#[test]
fn a_bore_round_a_pockets_picked_wall_ramps_round_the_whole_loop_of_its_walls() {
    // George 2026-12-16 ("ramp around it like Bore's helix"): one wall of the plate's 20 x 20
    // pocket picked in a Bore reads the whole loop of walls; the 10 mm end mill's centre stays
    // 5 in from each wall, rings stepped in by 4 from 5 (the wall less the tool's radius) to 9
    // (one more would leave no ring), the floor at 15.
    let (mut s, setup) = plate();
    let wall = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 10.0).abs() < 1e-9));
    let op = add_op_with(
        &mut s,
        &setup,
        "T1",
        json!({"kind": "three_axis", "strategy": "bore", "holes": [wall], "internal": true, "passes": passes(20.0, 15.0)}),
    );
    let g = geometry_of(&s, &op).unwrap();
    assert!(g.bores.is_empty(), "{:?}", g.bores);
    assert_eq!(g.wall_loops.len(), 1);
    let kind = json!({"kind": "three_axis", "strategy": "bore", "holes": [wall], "internal": true, "passes": passes(20.0, 15.0)});
    let told = bore_passes(&s, &setup, Some(&op), "T1", &serde_json::from_value(kind).unwrap());
    assert_eq!(told, Some(BorePasses { applies: false, all: None }), "a pocket's walls have no number of passes");
    use solidcraft_math::prelude::*;
    let area: f64 = g.wall_loops[0].outer.signed_area();
    assert!((area - 400.0).abs() < 1e-6, "{area}");
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(made["generated"][0]["stats"]["cutting_length"].as_f64().unwrap() > 0.0, "{made}");
    let moves = moves_of(&mut s, &op);
    assert!(moves.iter().any(|m| (m.to[2] - 15.0).abs() < 1e-9), "reaches the floor");
    for m in moves {
        if m.to[2] < 20.0 - 1e-6 && !matches!(m.kind, MoveKind::Section { .. }) {
            assert!((15.0 - 1e-6..=25.0 + 1e-6).contains(&m.to[0]) && (15.0 - 1e-6..=25.0 + 1e-6).contains(&m.to[1]), "{m:?}");
        }
    }
}

/// A clamp over a corner of a roughed floor leaves that corner for a later toolpath: worth knowing,
/// no warning. Over most of the floor it is one, and a pocket cut to size keeps its warning for a corner.
#[test]
fn a_roughing_that_leaves_a_corner_by_a_clamp_is_quiet_and_one_that_leaves_its_floor_is_not() {
    use solidcraft_doc::manufacture::model::Level;
    let loudest = |corner: [f64; 3], size: [f64; 2], kind: &dyn Fn(String) -> Value| {
        let (mut s, setup) = plate();
        run(
            &mut s,
            "solid.box",
            json!({"length": size[0], "width": size[1], "height": 12, "corner": corner, "operation": "new", "body_name": "Clamp"}),
        );
        run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
        let floor = floor_face(&s);
        let op = add_op(&mut s, &setup, kind(floor));
        run(&mut s, "cam.operation.update", json!({"operation": op, "fixture_avoid": {"set": {"radial": 1.0, "axial": 1.0}}}));
        let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
        let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        let clamp = |f: &&Finding| match &f.kind {
            FindingKind::FixtureBlocked { fixture, .. } => fixture == "Clamp",
            FindingKind::Note { text, .. } => text.starts_with("Clamp keeps the tool off"),
            _ => false,
        };
        assert!(found.iter().any(|f| clamp(&f)), "the clamp is named: {found:?}");
        let loud = |level| found.iter().filter(clamp).any(|f| f.kind.level() == level);
        (loud(Level::Yellow) || loud(Level::Red), found)
    };
    let adaptive = |floor: String| json!({"kind": "three_axis", "strategy": "adaptive2d", "faces": [floor], "optimal_load": 1.0, "passes": passes(20.0, 15.0)});
    let pocket = |floor: String| json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)});
    let (corner, found) = loudest([28.0, 28.0, 15.0], [2.0, 2.0], &adaptive);
    assert!(!corner, "{found:?}");
    let (whole, found) = loudest([12.0, 10.0, 15.0], [18.0, 20.0], &adaptive);
    assert!(whole, "{found:?}");
    let (finish, found) = loudest([28.0, 28.0, 15.0], [2.0, 2.0], &pocket);
    assert!(finish, "{found:?}");
}

#[test]
fn a_contour_keeps_the_avoid_distance_off_a_clamp_body_unless_the_operation_ignores_it() {
    // The plate's front side contoured outside: the tool centre runs on y = -5. A clamp body
    // stands in front of the middle (x 20..40, y -20..-12, top 25), 7 mm off the path.
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 20, "width": 8, "height": 25, "corner": [20, -20, 0], "operation": "new", "body_name": "Clamp"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    let edge = front_bottom_edge(&s);
    let op = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(20.0, 0.0), "side": "outside"}),
    );
    let blocked = |s: &mut Session| {
        let g = run(s, "cam.operation.generate", json!({"operation": op}));
        let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        found
    };
    // The .100" default (5 + 2.54 > 7): the stretch by the clamp is left out and named, and no
    // cut below the clamp's top comes within it.
    let found = blocked(&mut s);
    assert!(found.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { fixture, .. } if fixture == "Clamp")), "{found:?}");
    for m in moves_of(&mut s, &op) {
        if matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < 25.0 && m.to[0] > 20.0 && m.to[0] < 40.0 {
            assert!(m.to[1] > -12.0 + 7.5 || m.to[1] < -20.0 - 7.5, "a cut at {:?}", m.to);
        }
    }
    // The operation's own 1 mm sideways (5 + 1 < 7): nothing is in the way.
    run(&mut s, "cam.operation.update", json!({"operation": op, "fixture_avoid": {"set": {"radial": 1.0, "axial": 1.0}}}));
    let found = blocked(&mut s);
    assert!(!found.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { .. })), "{found:?}");
    // Ignored: cut as if it were not there, and a note says so.
    run(&mut s, "cam.operation.update", json!({"operation": op, "fixture_avoid": {"set": null}, "fixtures_ignored": ["Clamp"]}));
    let found = blocked(&mut s);
    assert!(!found.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { .. })), "{found:?}");
    assert!(found.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("Clamp is ignored"))), "{found:?}");
    // Renamed, it is still ignored.
    run(&mut s, "body.rename", json!({"body": "Clamp", "name": "Strap"}));
    assert_eq!(s.doc.manufacture.setups[0].operations[0].fixtures_ignored, ["Strap"]);
    let found = blocked(&mut s);
    assert!(found.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("Strap is ignored"))), "{found:?}");
    // Gone from the design, it is a red line, but not where it is ignored anyway.
    let gone = |found: &[Finding]| {
        let of = |f: &&Finding| matches!(&f.kind, FindingKind::FixtureUnchecked { fixture, reason } if fixture == "Strap" && reason.contains("no body of that name"));
        found.iter().filter(of).count()
    };
    run(&mut s, "solid.remove", json!({"bodies": ["Strap"]}));
    assert_eq!(gone(&blocked(&mut s)), 0);
    run(&mut s, "cam.operation.update", json!({"operation": op, "fixtures_ignored": []}));
    assert_eq!(gone(&blocked(&mut s)), 1);
}

/// A renamed body stays the setup's part, with the same toolpath and the same pick, and undo brings
/// the old name back there too.
#[test]
fn a_setup_follows_its_part_body_when_it_is_renamed() {
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 60, "width": 4, "height": 4, "corner": [0, -30, 0], "operation": "new", "body_name": "Bar"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "part_bodies": ["Part", "Bar"]}));
    let edge = format!("Part::{}", front_bottom_edge(&s).rsplit("::").next().unwrap());
    let contour = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(20.0, 0.0), "side": "outside"});
    let op = add_op(&mut s, &setup, contour);
    let made = |s: &mut Session| {
        run(s, "cam.operation.generate", json!({"operation": op}));
        moves_of(s, &op)
    };
    let before = made(&mut s);
    let named = |s: &Session| s.doc.manufacture.setups[0].part_bodies.join(", ");
    let not_kept = |s: &mut Session| {
        let g = run(s, "cam.operation.generate", json!({"operation": op}));
        let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        found.iter().filter(|f| matches!(&f.kind, FindingKind::PartNotKept { body, .. } if body == "Bar")).count()
    };

    run(&mut s, "body.rename", json!({"body": "Part", "name": "Plate"}));
    assert_eq!(named(&s), "Plate, Bar");
    assert_eq!(made(&mut s), before);
    assert_eq!(not_kept(&mut s), 0);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(named(&s), "Part, Bar");
    assert_eq!(made(&mut s), before);
}

/// A part body the setup names that is not in the design is a red line on every toolpath, whatever it
/// cuts, in Simulate and in Post; and with the body back the toolpath is out of date.
#[test]
fn a_part_body_gone_from_the_design_is_said_on_every_toolpath_and_in_simulate_and_post() {
    let (mut s, setup) = plate();
    super::super::manufacture_output::tests::with_machine(&mut s, &setup);
    run(&mut s, "solid.box", json!({"length": 60, "width": 4, "height": 4, "corner": [0, -30, 0], "operation": "new", "body_name": "Bar"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "part_bodies": ["Part", "Bar"]}));
    let edge = format!("Part::{}", front_bottom_edge(&s).rsplit("::").next().unwrap());
    let contour = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(20.0, 0.0), "side": "outside"});
    let ops =
        [add_op(&mut s, &setup, contour), add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}))];
    let said = |s: &mut Session, op: &str| {
        let g = run(s, "cam.operation.generate", json!({"operation": op}));
        let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        let whys =
            found.into_iter().filter_map(|f| if let FindingKind::PartNotKept { body, why } = f.kind { (body == "Bar").then_some(why) } else { None });
        whys.collect::<Vec<_>>()
    };
    for op in &ops {
        assert_eq!(said(&mut s, op), Vec::<String>::new());
    }

    run(&mut s, "solid.remove", json!({"bodies": ["Bar"]}));
    assert_eq!(s.doc.manufacture.setups[0].part_bodies.join(", "), "Part, Bar");
    for op in &ops {
        let whys = said(&mut s, op);
        assert!(whys.len() == 1 && whys[0].contains("no longer in the design"), "{whys:?}");
    }
    let dir = std::env::temp_dir().join(format!("part-gone-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let simulated = run(&mut s, "cam.simulate", json!({"setup": setup}));
    let posted = run(&mut s, "cam.post", json!({"setup": setup, "path": dir.join("a.nc").to_string_lossy()}));
    let _ = std::fs::remove_dir_all(&dir);
    for shown in [simulated, posted] {
        let lines = shown["alerts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|a| a.as_str().unwrap().contains("Bar, a part body of this setup, is no longer in the design"));
        assert_eq!(lines.count(), ops.len(), "{shown}");
    }

    // Back, it is kept out of again: none of them is as it would be made now.
    assert_eq!(shown_toolpaths(&s).len(), ops.len());
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(shown_toolpaths(&s).len(), 0);
    for op in &ops {
        assert_eq!(said(&mut s, op), Vec::<String>::new());
    }
}

#[test]
fn a_toolpath_s_own_model_is_saved_and_a_body_of_it_that_is_gone_is_a_red_line() {
    // A 4 mm foot along the plate's front, a body of its own, added to the part for one contour.
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 60, "width": 4, "height": 4, "corner": [0, -4, 0], "operation": "new", "body_name": "Foot"}));
    let edge = front_bottom_edge(&s);
    let contour = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(20.0, 0.0), "side": "outside"});
    let op = add_op(&mut s, &setup, contour);
    let said = |s: &mut Session| {
        let g = run(s, "cam.operation.generate", json!({"operation": op}));
        let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        found.into_iter().filter_map(|f| if let FindingKind::ModelBodyLeftOut { body, why } = f.kind { Some((body, why)) } else { None }).collect::<Vec<_>>()
    };
    assert!(said(&mut s).is_empty(), "none named, nothing said");
    // Whether the 10 mm tool cuts under the foot's top closer to it than its radius.
    let into_foot = |s: &mut Session| {
        let m = moves_of(s, &op);
        m.iter()
            .any(|m| m.kind != MoveKind::Rapid && m.to[2] < 4.0 - 1e-6 && (0.0..=60.0).contains(&m.to[0]) && m.to[1] < 0.0 && m.to[1] > -9.0 + 1e-3)
    };
    assert!(into_foot(&mut s), "the part alone is machined");

    // Named, it is kept with the operation and machined with the part: the contour goes round it.
    run(&mut s, "cam.operation.update", json!({"operation": op, "model": {"set": {"bodies": ["Foot"]}}}));
    let kept = |s: &Session| s.doc.manufacture.setups[0].operations[0].model.clone();
    assert_eq!(kept(&s).map(|m| (m.bodies, m.in_place)), Some((vec!["Foot".to_string()], false)));
    assert_eq!(said(&mut s), []);
    assert!(!into_foot(&mut s));
    // Any other edit keeps it.
    run(&mut s, "cam.operation.update", json!({"operation": op, "name": "Front"}));
    assert!(kept(&s).is_some());

    // Renamed, it is still the one.
    run(&mut s, "body.rename", json!({"body": "Foot", "name": "Toe"}));
    assert_eq!(kept(&s).map(|m| m.bodies), Some(vec!["Toe".to_string()]));
    run(&mut s, "edit.undo", json!({}));

    // Its body gone: named in red. Back again: the toolpath kept meanwhile is not taken for current.
    let foot = s.doc.features.last().unwrap().id;
    run(&mut s, "timeline.suppress", json!({"feature": foot, "suppressed": true}));
    let lost = said(&mut s);
    assert!(lost.iter().any(|(b, why)| b == "Foot" && why.contains("made without it")), "{lost:?}");
    run(&mut s, "edit.undo", json!({}));
    assert!(!said(&mut s).iter().any(|(b, _)| b == "Foot"));

    // What can't be one is refused where it is set: no such body, a fixture, none, and a probe's.
    for bodies in [json!(["Nothing"]), json!([]), json!(["Foot", "Foot"])] {
        refused(&mut s, "cam.operation.update", json!({"operation": op, "model": {"set": {"bodies": bodies}}}));
    }
    run(&mut s, "cam.operation.update", json!({"operation": op, "model": {"set": null}}));
    assert_eq!(kept(&s), None);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Foot"]}));
    let why = refused(&mut s, "cam.operation.update", json!({"operation": op, "model": {"set": {"bodies": ["Foot"]}}}));
    assert!(why.contains("fixtures"), "{why}");
}

#[test]
fn a_pocket_wall_is_read_where_a_step_elsewhere_lies_at_its_middle_height() {
    // George's comparison part 3 (2026-12-22): the pocket's walls run from 15 to 20, and a step
    // in the plate's far corner has its flat at 17.5, their middle, where the kernel refuses a
    // section. The loop of walls is read at another height.
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 8, "width": 8, "height": 2.5, "corner": [52, 32, 17.5], "operation": "cut", "targets": ["Part"]}));
    let wall = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 10.0).abs() < 1e-9));
    let op = add_op_with(
        &mut s,
        &setup,
        "T1",
        json!({"kind": "three_axis", "strategy": "bore", "holes": [wall], "internal": true, "passes": passes(20.0, 15.0)}),
    );
    let g = geometry_of(&s, &op).unwrap();
    assert_eq!(g.wall_loops.len(), 1);
    use solidcraft_math::prelude::*;
    let area: f64 = g.wall_loops[0].outer.signed_area();
    assert!((area - 400.0).abs() < 1e-6, "{area}");
}

#[test]
fn a_contour_round_one_part_body_keeps_out_of_another_in_the_setup() {
    // George's comparison part 3 (2026-12-22): two part bodies in one setup, only the plate
    // picked. The plate's outside contour runs its front on y = -5, through a corner body
    // standing against the front's right end (x 50..70, y -12..0, as tall as the plate).
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 20, "width": 12, "height": 20, "corner": [50, -12, 0], "operation": "new", "body_name": "Corner"}));
    let edge = front_bottom_edge(&s);
    let op = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(20.0, 0.0), "side": "outside"}),
    );
    let found = |s: &mut Session| -> Vec<Finding> {
        let g = run(s, "cam.operation.generate", json!({"operation": op}));
        serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap()
    };
    let front_ends = |s: &mut Session| {
        let on = |m: &&Move| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < 1.0 && (m.to[1] + 5.0).abs() < 1e-6;
        moves_of(s, &op).iter().filter(on).map(|m| m.to[0]).fold(f64::NEG_INFINITY, f64::max)
    };
    // The corner body not in the setup: the front is cut to its end, through where it stands.
    assert!(!found(&mut s).iter().any(|f| matches!(f.kind, FindingKind::PartBlocked { .. })));
    assert!(front_ends(&mut s) > 59.0);
    // In it: the front stops the tool's radius short of it (a touch, .01, allowed) and the body
    // is named in red; it is never taken for a fixture.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "part_bodies": ["Part", "Corner"]}));
    let with = found(&mut s);
    assert!(with.iter().any(|f| matches!(&f.kind, FindingKind::PartBlocked { body, .. } if body == "Corner") && f.kind.holds_post()), "{with:?}");
    assert!(!with.iter().any(|f| matches!(f.kind, FindingKind::FixtureBlocked { .. } | FindingKind::PartNotKept { .. })), "{with:?}");
    let end = front_ends(&mut s);
    assert!((40.0..=45.0 + 0.02).contains(&end), "the front ends at x {end}");
    for m in moves_of(&mut s, &op) {
        if matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < 19.9 {
            let (dx, dy) = ((50.0 - m.to[0]).max(m.to[0] - 70.0).max(0.0), (-12.0 - m.to[1]).max(m.to[1]).max(0.0));
            assert!(dx.hypot(dy) >= 5.0 - 0.02, "a cut at {:?}", m.to);
        }
    }
}

/// A block X 0..4, Y 0..2, Z 0..1 in, cut down to `floors` (each X from, X to and its height), as
/// the setup's only part, with a 3/8 end mill `T2`: the setup.
fn stepped(s: &mut Session, setup: &str, floors: &[(f64, f64, f64)]) {
    const IN: f64 = 25.4;
    run(s, "solid.box", json!({"length": 4.0 * IN, "width": 2.0 * IN, "height": IN, "corner": [0, 0, 0], "operation": "new", "body_name": "Steps"}));
    for (from, to, z) in floors {
        let (length, height) = ((to - from) * IN, (1.0 - z) * IN);
        run(
            s,
            "solid.box",
            json!({"length": length, "width": 2.0 * IN, "height": height, "corner": [from * IN, 0, z * IN], "operation": "cut", "targets": ["Steps"]}),
        );
    }
    let mut mill = end_mill("T2");
    mill["number"] = json!(2);
    mill["diameter"] = json!(0.375 * IN);
    run(s, "cam.tools.add", json!({"tools": [mill]}));
    run(s, "cam.setup.update", json!({"setup": setup, "part_bodies": ["Steps"]}));
}

/// The edge of Steps along Y (X `x`) or, with `x` None, along the front (Y 0), at height `z`, in
/// inches: the one holding `at` on its own axis.
fn step_edge(s: &Session, x: Option<f64>, z: f64, at: f64) -> String {
    const IN: f64 = 25.4;
    let st = s.world_state().unwrap();
    let b = st.body("Steps").unwrap();
    let names = solidcraft_doc::naming::edge_names(b);
    let near = |a: f64, b: f64| (a - b * IN).abs() < 1e-6;
    let edges = b.body.edge_faces_and_points();
    let i = edges.iter().position(|(_, pts)| {
        let along = |p: &solidcraft_kernel_api::Vec3| if x.is_some() { p.y } else { p.x };
        let (lo, hi) = pts.iter().map(along).fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
        pts.len() >= 2 && pts.iter().all(|p| near(p.z, z) && x.map_or(near(p.y, 0.0), |x| near(p.x, x))) && lo < at * IN && hi > at * IN
    });
    format_geometry_ref("Steps", &names[i.expect("an edge there")])
}

/// A 2D contour of `edges` down to `bottom`, leaving `stock` (inches): its findings and its cutting moves.
fn contour_steps(s: &mut Session, setup: &str, edges: &[String], side: &str, bottom: f64, stock: f64, open_chain: bool) -> (Vec<Finding>, Vec<Move>) {
    const IN: f64 = 25.4;
    let mut passes = passes(IN, bottom * IN);
    passes["radial_stock_to_leave"] = json!(stock * IN);
    let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "passes": passes, "side": side, "open_chain": open_chain});
    let made = run(
        s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T2", "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
    );
    let op = made["operation"].as_str().unwrap().to_string();
    let g = run(s, "cam.operation.generate", json!({"operation": op}));
    let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
    let cuts = moves_of(s, &op).into_iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).collect();
    (found, cuts)
}

/// Whether `found` says in red that Steps kept cutting out.
fn steps_blocked(found: &[Finding]) -> bool {
    found.iter().any(|f| matches!(&f.kind, FindingKind::PartBlocked { body, .. } if body == "Steps") && f.kind.holds_post())
}

/// How deep `cuts` run into the steps `solids` (X from, X to, top; all of Y 0..2), inches: 0 clear.
fn into_steps(cuts: &[Move], solids: &[(f64, f64, f64)]) -> f64 {
    const IN: f64 = 25.4;
    let mut deepest = 0.0_f64;
    for m in cuts {
        let [x, y, z] = m.to.map(|v| v / IN);
        for (from, to, top) in solids {
            if z < top - 1e-3 {
                let (dx, dy) = ((from - x).max(x - to).max(0.0), (-y).max(y - 2.0).max(0.0));
                deepest = deepest.max(0.1875 - dx.hypot(dy));
            }
        }
    }
    deepest
}

#[test]
fn a_contour_of_edges_at_two_heights_keeps_out_of_the_step_beside_the_lower_one() {
    // Iggy, 2026-12-23: steps at .25, .5 and .75 in, the front edges of the lowest and the highest
    // picked. The lowest step's outline runs along the foot of the middle one, which stands over
    // it but not over the highest pick, so the contour ran its right side through the middle step.
    let (mut s, setup) = plate();
    stepped(&mut s, &setup, &[(0.0, 1.5, 0.25), (1.5, 2.25, 0.5), (2.25, 4.0, 0.75)]);
    let edges = [step_edge(&s, None, 0.25, 0.5), step_edge(&s, None, 0.75, 3.0)];
    let (found, cuts) = contour_steps(&mut s, &setup, &edges, "outside", 0.25, 0.0, false);
    let into = into_steps(&cuts, &[(1.5, 2.25, 0.5), (2.25, 4.0, 0.75)]);
    assert!(into < 1e-3, "{into} in into a step");
    assert!(steps_blocked(&found), "{found:?}");
    let reaches = |cuts: &[Move], x: f64, z: f64| cuts.iter().any(|m| (m.to[0] / 25.4 - x).abs() < 1e-3 && (m.to[2] / 25.4 - z).abs() < 1e-6);
    assert!(reaches(&cuts, -0.1875, 0.25), "the lowest step's open side is still cut");
    assert!(reaches(&cuts, 4.1875, 0.25), "the highest step's open side is still cut");
    // Down to the highest pick only, nothing stands in the way of either.
    let (found, cuts) = contour_steps(&mut s, &setup, &edges, "outside", 0.75, 0.0, false);
    assert!(!steps_blocked(&found), "{found:?}");
    assert!(reaches(&cuts, 1.6875, 0.75) && reaches(&cuts, 2.0625, 0.75), "both are cut all round");
}

#[test]
fn an_open_contour_at_two_heights_keeps_out_of_the_far_wall_of_a_slot() {
    // A slot .3 wide down to .25, one side .5 tall and the other .6: a 3/8 end mill along the
    // lower side's top edge cuts .075 into the other. Picked alone it was kept out; with an edge
    // at .75 picked too it was not, as the .6 side does not stand over that one.
    let (mut s, setup) = plate();
    stepped(&mut s, &setup, &[(0.0, 1.0, 0.5), (1.0, 1.3, 0.25), (1.3, 2.25, 0.6), (2.25, 4.0, 0.75)]);
    let low = step_edge(&s, Some(1.0), 0.5, 1.0);
    let high = step_edge(&s, None, 0.75, 3.0);
    for edges in [vec![low.clone()], vec![low, high]] {
        let (found, cuts) = contour_steps(&mut s, &setup, &edges, "outside", 0.25, 0.0, true);
        let into = into_steps(&cuts, &[(0.0, 1.0, 0.5), (1.3, 2.25, 0.6), (2.25, 4.0, 0.75)]);
        assert!(into < 1e-3, "{into} in into the part, {} picked", edges.len());
        assert!(steps_blocked(&found), "{found:?}");
        assert_eq!(cuts.iter().any(|m| m.to[0] > 2.0 * 25.4), edges.len() == 2, "the higher edge is still cut");
    }
}

#[test]
fn a_contour_at_two_heights_cuts_the_higher_picks_wall_whole() {
    // Verify Vera, 2026-12-23: steps at .25 and .75 with a floor at .1 between them, both front
    // edges picked. All the way round the higher one, down its wall to the lower one's top, is
    // cut: with no stock left, and with .01 cut past the wall on purpose.
    let (mut s, setup) = plate();
    stepped(&mut s, &setup, &[(0.0, 1.0, 0.25), (1.0, 2.0, 0.1), (2.0, 4.0, 0.75)]);
    let edges = [step_edge(&s, None, 0.25, 0.5), step_edge(&s, None, 0.75, 3.0)];
    for stock in [0.0, -0.01] {
        let (found, cuts) = contour_steps(&mut s, &setup, &edges, "outside", 0.25, stock, false);
        let off = 0.1875 + stock;
        let runs = |axis: usize, v: f64, from: f64, to: f64| {
            let on = |m: &Move| (m.to[axis] / 25.4 - v).abs() < 1e-3 && (m.to[2] / 25.4 - 0.25).abs() < 1e-6;
            let along: Vec<f64> = cuts.iter().filter(|m| on(m)).map(|m| m.to[1 - axis] / 25.4).collect();
            along.iter().any(|a| *a <= from + 1e-3) && along.iter().any(|a| *a >= to - 1e-3)
        };
        assert!(runs(0, 2.0 - off, 0.0, 2.0) && runs(0, 4.0 + off, 0.0, 2.0), "both ends, {stock} left: {found:?}");
        assert!(runs(1, -off, 2.0, 4.0) && runs(1, 2.0 + off, 2.0, 4.0), "both sides, {stock} left: {found:?}");
    }
}

#[test]
fn a_contour_of_touching_outlines_says_the_wall_between_them_is_not_cut() {
    // Verify Vera, 2026-12-23: steps at .25 and .75. Side by side, the wall between them is
    // picked but the two are cut round as one; with a floor between them wider than the tool each
    // is cut; with one narrower they are one again.
    let said = |floors: &[(f64, f64, f64)], x: f64, picks: &[(Option<f64>, f64, f64)]| {
        let (mut s, setup) = plate();
        stepped(&mut s, &setup, floors);
        let edges: Vec<String> = picks.iter().map(|(x, z, at)| step_edge(&s, *x, *z, *at)).collect();
        let (found, _) = contour_steps(&mut s, &setup, &edges, "outside", 0.25, 0.0, false);
        let notes: Vec<(String, bool)> = found
            .iter()
            .filter_map(|f| match &f.kind {
                FindingKind::Note { text, .. } if text.contains("cut round as one") => Some((text.clone(), (f.at[0] / 25.4 - x).abs() < 1e-3)),
                _ => None,
            })
            .collect();
        notes
    };
    let (front, high, wall) = ((None, 0.25, 0.5), (None, 0.75, 3.5), (Some(2.0), 0.75, 1.0));
    let side_by_side = [(0.0, 2.0, 0.25), (2.0, 4.0, 0.75)];
    let touch = said(&side_by_side, 2.0, &[front, wall]);
    assert!(touch.len() == 1 && touch[0].1 && touch[0].0.contains("touch"), "{touch:?}");
    assert!(said(&side_by_side, 2.0, &[front, high]).is_empty(), "the wall itself is not picked");
    assert!(said(&[(0.0, 1.0, 0.25), (1.0, 2.0, 0.1), (2.0, 4.0, 0.75)], 2.0, &[front, wall]).is_empty());
    let near = said(&[(0.0, 1.7, 0.25), (1.7, 2.0, 0.1), (2.0, 4.0, 0.75)], 2.0, &[front, wall]);
    assert!(near.len() == 1 && near[0].1 && near[0].0.contains("closer together than the tool"), "{near:?}");
}

#[test]
fn a_contour_cut_below_both_picks_into_a_shelf_is_a_gouge_simulate_names() {
    // Verify Vera, 2026-12-23: a shelf at .2 beside the higher pick stands over neither, so the
    // pass round that pick still cuts it down to .1. The part check has to say it.
    let (mut s, setup) = plate();
    stepped(&mut s, &setup, &[(0.0, 1.0, 0.25), (1.0, 2.0, 0.2), (2.0, 4.0, 0.75)]);
    let edges = [step_edge(&s, None, 0.25, 0.5), step_edge(&s, None, 0.75, 3.0)];
    let (_, cuts) = contour_steps(&mut s, &setup, &edges, "outside", 0.1, 0.0, false);
    assert!(into_steps(&cuts, &[(1.0, 2.0, 0.2)]) > 0.1, "the shelf is cut into");
    let r = run(&mut s, "cam.simulate", json!({"setup": setup}));
    assert!(r["issues"].as_array().unwrap().iter().any(|i| i["kind"] == "gouge"), "{r}");
}

#[test]
fn a_contour_round_the_top_of_a_drafted_boss_and_a_lower_edge_leaves_the_boss_whole() {
    // A cone .5 round at its foot, .4 at its top, on a block's top. A pass round the cone's top
    // edge, down at its foot, cuts .1 into it: left out in red, with the block's edge still cut.
    const IN: f64 = 25.4;
    let (mut s, setup) = plate();
    stepped(&mut s, &setup, &[(0.0, 4.0, 0.25)]);
    run(
        &mut s,
        "solid.cone",
        json!({"radius": 0.5 * IN, "top_radius": 0.4 * IN, "height": 0.5 * IN, "base": [2.0 * IN, IN, 0.25 * IN], "axis": [0, 0, 1], "operation": "join", "targets": ["Steps"]}),
    );
    let top = {
        let st = s.world_state().unwrap();
        let b = st.body("Steps").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let edges = b.body.edge_faces_and_points();
        let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(|p| (p.z - 0.75 * IN).abs() < 1e-6)).expect("the cone's top");
        format_geometry_ref("Steps", &names[i])
    };
    let edges = [step_edge(&s, None, 0.25, 2.0), top];
    let (found, cuts) = contour_steps(&mut s, &setup, &edges, "outside", 0.25, 0.0, false);
    assert!(steps_blocked(&found), "{found:?}");
    let near = cuts.iter().filter(|m| m.to[2] < 0.26 * IN).map(|m| (m.to[0] / IN - 2.0).hypot(m.to[1] / IN - 1.0)).fold(f64::INFINITY, f64::min);
    assert!(near >= 0.5 + 0.1875 - 0.02, "a cut {near} from the cone's axis");
    assert!(cuts.iter().any(|m| (m.to[1] / IN + 0.1875).abs() < 1e-3 && m.to[2] < 0.26 * IN), "the block's front is cut");
}

#[test]
fn a_contour_round_an_island_in_a_moat_keeps_out_of_the_moats_far_wall() {
    // Verify Vera, 2026-12-23: an island as high as the block round it, a moat between them, the
    // block's front edge and the island's edge both picked, down to the moat's floor. Nothing
    // stands over the picks, so the pass round the island cut the moat's far wall where the moat
    // is narrower than the 3/8 tool. Wider than the tool, the island is cut whole.
    const IN: f64 = 25.4;
    for (moat, blocked) in [(0.25, true), (0.45, false)] {
        let (mut s, setup) = plate();
        stepped(&mut s, &setup, &[(0.0, 4.0, 0.5)]);
        let mut slab = |x: f64, y: f64, operation: &str| {
            let (length, width) = ((4.0 - 2.0 * x) * IN, (2.0 - 2.0 * y) * IN);
            run(
                &mut s,
                "solid.box",
                json!({"length": length, "width": width, "height": 0.25 * IN, "corner": [x * IN, y * IN, 0.25 * IN], "operation": operation, "targets": ["Steps"]}),
            );
        };
        slab(1.0, 0.4, "cut");
        slab(1.0 + moat, 0.4 + moat, "join");
        let edges = [step_edge(&s, None, 0.5, 2.0), step_edge(&s, Some(1.0 + moat), 0.5, 1.0)];
        let (found, cuts) = contour_steps(&mut s, &setup, &edges, "outside", 0.25, 0.0, false);
        assert_eq!(steps_blocked(&found), blocked, "a {moat} moat: {found:?}");
        let into = into_steps(&cuts, &[(0.0, 1.0, 0.5), (3.0, 4.0, 0.5)]);
        assert!(into < 1e-3, "{into} in into the far wall of a {moat} moat");
        assert!(cuts.iter().any(|m| (m.to[1] / IN + 0.1875).abs() < 1e-3 && m.to[2] < 0.26 * IN), "the block's front is cut");
        let beside = cuts.iter().any(|m| (m.to[0] / IN - (1.0 + moat - 0.1875)).abs() < 1e-3 && m.to[2] < 0.26 * IN);
        assert_eq!(beside, !blocked, "the island's side in a {moat} moat");
    }
}

#[test]
fn a_contour_round_a_floor_keeps_out_of_the_part_standing_beside_it() {
    // George's comparison part 8 (2026-12-22): a floor with the part standing up beside it. The
    // floor's outline runs along the foot of the standing part, so a contour outside it ran its
    // right side through that part (x 5 past the floor's end). The floor is x 0..60, y 0..40 at
    // z 10, the part standing at x 60..80, up to z 20.
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 80, "width": 40, "height": 20, "corner": [0, 100, 0], "operation": "new", "body_name": "Step"}));
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 10, "corner": [0, 100, 10], "operation": "cut", "targets": ["Step"]}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "part_bodies": ["Step"]}));
    let edge = {
        let st = s.world_state().unwrap();
        let b = st.body("Step").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let edges = b.body.edge_faces_and_points();
        let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(|p| (p.y - 100.0).abs() < 1e-9 && (p.z - 10.0).abs() < 1e-9));
        let i = i.expect("the floor's front edge");
        format_geometry_ref("Step", &names[i])
    };
    let op = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(20.0, 10.0), "side": "outside"}),
    );
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
    assert!(found.iter().any(|f| matches!(&f.kind, FindingKind::PartBlocked { body, .. } if body == "Step")), "{found:?}");
    let cuts: Vec<Move> =
        moves_of(&mut s, &op).into_iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < 19.9).collect();
    for m in &cuts {
        let (dx, dy) = ((60.0 - m.to[0]).max(m.to[0] - 80.0).max(0.0), (100.0 - m.to[1]).max(m.to[1] - 140.0).max(0.0));
        assert!(dx.hypot(dy) >= 5.0 - 0.02, "a cut into the part at {:?}", m.to);
    }
    // The other three sides are still cut.
    assert!(cuts.iter().any(|m| (m.to[0] + 5.0).abs() < 1e-6), "the far side is cut");
    assert!(cuts.iter().any(|m| (m.to[1] - 95.0).abs() < 1e-6 && m.to[0] > 50.0), "the front is cut up to the part");

    // Comparison part 10: the same edge chamfered. The chamfer mill's full diameter is beside
    // the standing part, so its axis stays that radius off it, and the picked edge is cut.
    let mut mill = end_mill("CH");
    mill["kind"] = json!("chamfer_mill");
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    let r = mill["diameter"].as_f64().unwrap() / 2.0;
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let kind = json!({"kind": "three_axis", "strategy": "chamfer2d", "edges": [edge], "width": 0.5, "tip_offset": 0.5});
    let made = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "CH", "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
    );
    let chamfer = made["operation"].as_str().unwrap().to_string();
    run(&mut s, "cam.operation.generate", json!({"operation": chamfer}));
    let low: Vec<Move> = moves_of(&mut s, &chamfer).into_iter().filter(|m| !matches!(m.kind, MoveKind::Rapid) && m.to[2] < 10.0).collect();
    assert!(low.iter().any(|m| m.to[1] < 100.0 && m.to[0] > 30.0), "the picked edge is chamfered");
    for m in &low {
        let (dx, dy) = ((60.0 - m.to[0]).max(0.0), (100.0 - m.to[1]).max(m.to[1] - 140.0).max(0.0));
        assert!(dx.hypot(dy) >= r - 0.02, "a chamfer cut into the part at {:?}", m.to);
    }
}

/// Plan "Manual NC finish": a tool break check with no tool of its own checks the tool of the
/// operation before it; moved to the top of the setup it has none and says so (red), and moved
/// back it checks that tool again.
#[test]
fn a_tool_break_check_checks_the_tool_before_it_and_follows_a_move() {
    let (mut s, setup) = plate();
    let face = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    let check = json!({"kind": "three_axis", "strategy": "manual_nc", "action": "break_check", "tolerance": 0.254});
    let entry = run(&mut s, "cam.operation.create", json!({"setup": setup, "kind": check}))["operation"].as_str().unwrap().to_string();
    // `cam.toolpath` hands out only a current toolpath, so the entry is generated first.
    let checked = |s: &mut Session| {
        run(s, "cam.operation.generate", json!({"operation": entry}));
        match moves_of(s, &entry).first().map(|m| m.kind.clone()) {
            Some(MoveKind::Manual { action: solidcraft_doc::manufacture::model::ManualAction::BreakCheck { tool, .. } }) => tool,
            k => panic!("{k:?}"),
        }
    };
    assert_eq!(checked(&mut s).as_deref(), Some("T1"));
    assert!(findings_of(&mut s, &entry).is_empty());
    // The saved entry keeps no tool: the toolpath carries the one it found.
    let saved = &run(&mut s, "cam.program", json!({}))["program"]["setups"][0]["operations"][1]["kind"];
    assert!(saved.get("tool").is_none_or(Value::is_null), "{saved}");

    run(&mut s, "cam.operation.move", json!({"operation": entry, "before": face}));
    assert_eq!(checked(&mut s), None);
    let found = findings_of(&mut s, &entry);
    assert!(found.iter().any(|(k, why)| k == "not_made" && why.contains("no tool before it")), "{found:?}");

    run(&mut s, "cam.operation.move", json!({"operation": entry}));
    assert_eq!(checked(&mut s).as_deref(), Some("T1"));

    // A probe between them is passed over: the probe never goes to the tool setter (Vera on
    // #604); the check still checks the face's tool.
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let east = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 60.0).abs() < 1e-9));
    run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "P", "before": entry, "kind": {"kind": "three_axis", "strategy": "probe", "probe": "surface_x", "target": [east]},
               "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"}),
    );
    assert_eq!(checked(&mut s).as_deref(), Some("T1"));
}

/// An inch plate 3 x 2 x 1 with a 0.266 hole through under a 0.5 counterbore 0.296 deep, its top
/// face 0.04 under the stock's top. The setup and the two walls.
fn counterbored_inch_plate() -> (Session, String, String, String) {
    counterbored_plate([3.0, 2.0], 0.5)
}

/// As [`counterbored_inch_plate`], `size` inches long and wide with a counterbore of `diameter`;
/// besides the mill and the drill there is a tap and a small thread mill.
fn counterbored_plate(size: [f64; 2], diameter: f64) -> (Session, String, String, String) {
    const IN: f64 = 25.4;
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    // Sizes are in the document's inches; places are millimetres.
    run(&mut s, "solid.box", json!({"length": size[0], "width": size[1], "height": 1, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    for (radius, height) in [(0.133, 1.0), (0.5 * diameter, 0.296)] {
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": radius, "height": height, "base": [IN, IN, IN], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
        );
    }
    let mut mill = end_mill("mill");
    let mut drill = end_mill("drill");
    let (mut tap, mut threader) = (end_mill("tap"), end_mill("threader"));
    for (tool, d) in [(&mut mill, 0.1875 * IN), (&mut drill, 0.266 * IN), (&mut tap, 0.3125 * IN), (&mut threader, 0.18 * IN)] {
        tool["diameter"] = json!(d);
        tool["shaft_diameter"] = json!(d);
        tool["flute_length"] = json!(1.5 * IN);
        tool["shoulder_length"] = json!(1.6 * IN);
        tool["body_length"] = json!(2.0 * IN);
        tool["overall_length"] = json!(4.0 * IN);
    }
    drill["number"] = json!(2);
    drill["kind"] = json!("drill");
    drill["tip_angle"] = json!(118.0_f64.to_radians());
    tap["number"] = json!(3);
    tap["kind"] = json!("tap");
    threader["number"] = json!(4);
    threader["kind"] = json!("thread_mill");
    threader["profile_angle"] = json!(60.0_f64.to_radians());
    for tool in [&mut tap, &mut threader] {
        tool["thread_pitch"] = json!(IN / 18.0);
    }
    run(&mut s, "cam.tools.add", json!({"tools": [mill, drill, tap, threader]}));
    let setup = run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 50, "part_bodies": ["Part"], "stock_around": {"side": 0.1 * IN, "top": 0.04 * IN, "bottom": 0.0}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let wall = |r: f64| face_named(&s, move |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - r * IN).abs() < 1e-6));
    let (hole, bore) = (wall(0.133), wall(0.5 * diameter));
    (s, setup, hole, bore)
}

/// A drill through the hole under a counterbore not cut yet never rapids into the counterbore's
/// metal: its R plane is over the stock (Iggy, 2026-12-23, from the SurfCAM comparison). With the
/// counterbore cut before it, it starts down at the small hole, so no time is lost.
#[test]
fn a_drill_starts_over_a_counterbore_not_cut_yet_and_down_in_one_already_cut() {
    const IN: f64 = 25.4;
    let (mut s, setup, hole, bore) = counterbored_inch_plate();
    let make = |s: &mut Session, tool: &str, kind: Value, before: Option<&str>| -> String {
        let mut p = json!({"setup": setup, "tool": tool, "kind": kind, "spindle_rpm": 3000.0, "cutting_feed": 500.0, "plunge_feed": 250.0});
        if let Some(b) = before {
            p["before"] = json!(b);
        }
        run(s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string()
    };
    // The cycle's top, its R plane, and whether it says that the rapid ends in stock.
    let start = |s: &mut Session, op: &str| -> (f64, f64, bool) {
        let g = run(s, "cam.operation.generate", json!({"operation": op}));
        let said = g["generated"][0]["findings"].to_string().contains("rapids_into_stock");
        let at = moves_of(s, op).iter().find_map(|m| if let MoveKind::Cycle { retract, .. } = &m.kind { Some((m.to[2], *retract)) } else { None });
        let (top, r) = at.expect("a drilling cycle");
        (top / IN, r / IN, said)
    };
    for (tool, cycle) in [
        ("drill", json!({"cycle": "drill", "dwell_s": 0.0})),
        ("drill", json!({"cycle": "peck", "peck": 2.0})),
        ("drill", json!({"cycle": "bore", "dwell_s": 0.0})),
        ("tap", json!({"cycle": "tap", "rigid": true})),
    ] {
        let kind = |top: Value| json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": cycle, "top": top});
        let drill = make(&mut s, tool, kind(Value::Null), None);
        // Not cut: 0.704 is the small hole's top, 1.04 the stock's.
        let (top, r, said) = start(&mut s, &drill);
        assert!((top - 0.704).abs() < 1e-6, "the depth stays measured from the hole's own top: {top}");
        assert!((1.04..1.04 + 0.13).contains(&r), "R {r} is just over the stock's top");
        assert!(!said, "it starts clear of the stock: nothing to say");
        // A start somebody set stands: in the stock it says so, over it there is nothing to say, and
        // under the hole's own top it is that.
        let on_part = json!({"kind": "model_top"});
        for (set, r_over, into) in [
            (json!({"z": 0.8 * IN}), 0.8, true),
            (json!({"z": 1.1 * IN}), 1.1, false),
            (json!({"z": 0.5 * IN}), 0.704, true),
            (json!({"z": 0.0, "from": {"from": on_part, "offset": 0.1 * IN}}), 1.1, false),
        ] {
            run(&mut s, "cam.operation.update", json!({"operation": drill, "kind": kind(set.clone())}));
            let (top, r, said) = start(&mut s, &drill);
            assert!((top - 0.704).abs() < 1e-6 && (r - r_over - 2.5 / IN).abs() < 1e-6, "{set}: top {top}, R {r}");
            assert_eq!(said, into, "{set}");
        }
        run(&mut s, "cam.operation.update", json!({"operation": drill, "kind": kind(Value::Null)}));
        // Cut before it: down at the small hole, 0.0984 over it as it always was.
        let heights = json!({"top": 1.04 * IN, "bottom": 0.704 * IN, "stepdown": 2.5, "stepover": 2.0, "radial_stock_to_leave": 0.0,
            "axial_stock_to_leave": 0.0, "clearance_height": 1.6 * IN, "retract_height": 1.2 * IN, "ramp_angle": null, "lead_radius": 0.0});
        let counterbore = make(&mut s, "mill", json!({"kind": "three_axis", "strategy": "bore", "holes": [bore], "passes": heights}), Some(&drill));
        let (top, r, said) = start(&mut s, &drill);
        assert!((top - 0.704).abs() < 1e-6 && (r - 0.704 - 2.5 / IN).abs() < 1e-6, "top {top}, R {r}");
        assert!(!said);
        run(&mut s, "cam.operation.delete", json!({"operation": counterbore}));
        run(&mut s, "cam.operation.delete", json!({"operation": drill}));
    }
}

/// `passes` as the form saves them when nobody typed a bottom.
fn each_to_its_own(mut passes: Value) -> Value {
    let one = |key: &str, follows: bool| json!({"from": {"kind": "absolute"}, "offset": passes[key], "follows": follows});
    let refs = json!({"top": one("top", false), "bottom": one("bottom", true), "clearance": one("clearance_height", false), "retract": one("retract_height", false)});
    passes["height_refs"] = refs;
    passes
}

/// A round counterbore and the hole under it in one Bore (Iggy, 2026-12-24): each stops at its own
/// bottom. With one typed, both go to it.
#[test]
fn a_counterbore_bored_with_its_through_hole_keeps_its_floor_until_a_bottom_is_typed() {
    const IN: f64 = 25.4;
    let (mut s, setup, hole, bore) = counterbored_inch_plate();
    let heights = json!({"top": IN, "bottom": 0.0, "stepdown": 2.5, "stepover": 2.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 1.6 * IN, "retract_height": 1.2 * IN, "ramp_angle": null, "lead_radius": 0.0});
    for (passes, counterbore) in [(each_to_its_own(heights.clone()), 0.704), (heights, 0.0)] {
        let kind = json!({"kind": "three_axis", "strategy": "bore", "holes": [bore, hole], "passes": passes});
        let p = json!({"setup": setup, "tool": "mill", "kind": kind, "spindle_rpm": 3000.0, "cutting_feed": 500.0, "plunge_feed": 250.0});
        let op = run(&mut s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string();
        run(&mut s, "cam.operation.generate", json!({"operation": op}));
        let moves = moves_of(&mut s, &op);
        // The lowest the 3/16 mill goes wider than the .266 hole lets it: out at the counterbore's wall.
        let wide = moves.iter().filter(|m| len([m.to[0] - IN, m.to[1] - IN, 0.0]) > 0.05 * IN && !matches!(m.kind, MoveKind::Section { .. }));
        let low = wide.map(|m| m.to[2] / IN).fold(f64::INFINITY, f64::min);
        assert!((low - counterbore).abs() < 1e-6, "{low} not {counterbore}");
        let through = moves.iter().map(|m| m.to[2] / IN).fold(f64::INFINITY, f64::min);
        // Left to its own bottom the through hole is gone past, .020 in with a flat mill.
        let past = if counterbore > 0.0 { 0.02 } else { 0.0 };
        assert!((through + past).abs() < 1e-6, "the hole goes through: {through}");
        run(&mut s, "cam.operation.delete", json!({"operation": op}));
    }
}

/// The lowest a bore of `holes` with `tool` goes (mm), and what it says of ends left tight or blocked:
/// each hole left to its own bottom, `past` its `break_through`.
fn bored_past(s: &mut Session, setup: &str, tool: &str, holes: &Value, past: Option<f64>) -> (f64, Vec<(String, Vec<f64>)>) {
    let mut kind = json!({"kind": "three_axis", "strategy": "bore", "holes": holes, "passes": each_to_its_own(passes(25.4, 0.0))});
    if let Some(past) = past {
        kind["break_through"] = json!(past);
    }
    let op = add_op_with(s, setup, tool, kind);
    let made = run(s, "cam.operation.generate", json!({"operation": op}));
    assert!(made.is_object());
    let low = moves_of(s, &op).iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
    let said = findings_of_bore(s, &op);
    run(s, "cam.operation.delete", json!({"operation": op}));
    (low, said)
}

fn findings_of_bore(s: &Session, op: &str) -> Vec<(String, Vec<f64>)> {
    let st = s.world_state().unwrap();
    let (toolpath, _, _) = toolpath_with(s, &st, op, Stop::NEVER).unwrap();
    let notes = toolpath.findings.iter().filter_map(|f| match &f.kind {
        FindingKind::Note { text, lengths } if text.contains("stays tight") || text.contains("closer than") => Some((text.clone(), lengths.clone())),
        _ => None,
    });
    notes.collect()
}

/// The plate of [`counterbored_inch_plate`] with mills of .02 corner and ball ends beside its tools.
fn plate_with_round_mills() -> (Session, String, String, String) {
    let (mut s, setup, hole, bore) = counterbored_inch_plate();
    let mut round: Vec<Value> = vec![end_mill("bull"), end_mill("ball")];
    for (k, t) in round.iter_mut().enumerate() {
        t["number"] = json!(20 + k);
        for size in ["diameter", "shaft_diameter"] {
            t[size] = json!(4.7625);
        }
        for length in ["flute_length", "shoulder_length", "body_length"] {
            t[length] = json!(50.0);
        }
    }
    round[0]["kind"] = json!("bull_nose_end_mill");
    round[0]["corner_radius"] = json!(0.508);
    round[1]["kind"] = json!("ball_end_mill");
    run(&mut s, "cam.tools.add", json!({"tools": round}));
    (s, setup, hole, bore)
}

/// A through hole bored to its very end kept the tool's corner radius: .004 a side tight over the
/// last .012, and nothing said so (George's trial part, 2026-12-25). It goes past the end now, and a
/// typed number too small for the corner is said. The counterbore over it keeps its floor.
#[test]
fn a_bore_goes_past_a_through_holes_end_by_the_tools_corner() {
    let (mut s, setup, hole, bore) = plate_with_round_mills();
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-6, "{a} not {b}");
    for (tool, past) in [("mill", 0.508), ("bull", 1.016), ("ball", 2.88925)] {
        let (low, said) = bored_past(&mut s, &setup, tool, &json!([hole]), None);
        near(low, -past);
        assert!(said.is_empty(), "{tool}: {said:?}");
        let floor = 0.704 * 25.4;
        for typed in [None, Some(9.525)] {
            let (low, said) = bored_past(&mut s, &setup, tool, &json!([bore]), typed);
            near(low, floor);
            assert!(said.is_empty(), "{tool}: a counterbore's floor is no through hole's end: {said:?}");
        }
    }
    near(bored_past(&mut s, &setup, "bull", &json!([hole]), Some(9.525)).0, -9.525);
    for (typed, tight) in [(0.0, 0.508), (0.1, 0.408), (0.4, 0.108)] {
        let (low, said) = bored_past(&mut s, &setup, "bull", &json!([hole]), Some(typed));
        near(low, -typed);
        let [(text, lengths)] = &said[..] else { panic!("{said:?}") };
        assert!(text.contains("a through hole stays tight") && text.contains("Break through"), "{text}");
        near(lengths[0], tight);
        near(lengths[1], 0.508);
    }
    for typed in [0.508, 0.6] {
        assert!(bored_past(&mut s, &setup, "bull", &json!([hole]), Some(typed)).1.is_empty());
    }
    assert!(bored_past(&mut s, &setup, "mill", &json!([hole]), Some(0.0)).1.is_empty(), "a flat mill leaves nothing");
    // A bottom typed for all is kept to, and said where it leaves the corner in the hole.
    for (bottom, tight) in [(0.0, Some(0.508)), (-0.3, Some(0.208)), (-0.508, None), (-3.0, None), (5.0, None)] {
        let kind = json!({"kind": "three_axis", "strategy": "bore", "holes": [hole], "passes": passes(25.4, bottom)});
        let op = add_op_with(&mut s, &setup, "bull", kind);
        run(&mut s, "cam.operation.generate", json!({"operation": op}));
        near(moves_of(&mut s, &op).iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min), bottom);
        let said = findings_of_bore(&s, &op);
        assert_eq!(said.len(), usize::from(tight.is_some()), "{bottom}: {said:?}");
        if let (Some(tight), Some((text, lengths))) = (tight, said.first()) {
            assert!(text.contains("Clear the Bottom box"), "{text}");
            near(lengths[0], tight);
        }
        run(&mut s, "cam.operation.delete", json!({"operation": op}));
    }
}

/// Beside a corner a file states loosely the kernel tells metal as
/// air, all along the line through it. All that is looked at under a slot's wall can lie on that line:
/// the bore still stops at the slot's floor, and a slot that goes through is still bored past its end.
#[test]
fn a_bore_stops_at_its_floor_beside_a_loosely_stated_corner() {
    let step = |through: bool| {
        let mut s = Session::default();
        let cut = |s: &mut Session, l: f64, w: f64, h: f64, corner: [f64; 3]| {
            run(s, "solid.box", json!({"length": l, "width": w, "height": h, "corner": corner, "operation": "cut", "targets": ["Part"]}));
        };
        run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
        cut(&mut s, 42.0, 16.0, 11.0, [-1.0, -1.0, 10.0]);
        let floor = if through { -1.0 } else { 9.7 };
        cut(&mut s, 30.0, 5.0, 21.0 - floor, [5.0, 15.4, floor]);
        let mut b = s.world_state().unwrap().body("Part").unwrap().clone();
        // The corner at the step's foot, off its three faces, which stay where they are.
        let mut record = b.body.record().clone();
        let corner = record.vertices.iter_mut().find(|v| v.point == [40.0, 15.0, 10.0]).unwrap();
        (corner.point, corner.tolerance) = ([39.6, 15.4, 9.6], 0.87);
        b.body = solidcraft_kernel::Body::from_record(record).unwrap();
        let on = |f: &usize| match solidcraft_kernel::face_surface(&b.body, *f) {
            Some(FaceSurface::Plane { point, normal }) => (point.y - 15.4).abs() < 1e-9 && normal.vec().y > 0.5,
            _ => false,
        };
        let wall = (0..b.body.face_count()).find(on).unwrap();
        (s, b, wall)
    };
    let frame = Frame { origin: [0.0; 3], x: [1.0, 0.0, 0.0], y: [0.0, 1.0, 0.0], z: [0.0, 0.0, 1.0] };
    let tool: Tool = serde_json::from_value(end_mill("T1")).unwrap();
    let past = |through: bool| {
        let (s, b, wall) = step(through);
        let st = s.world_state().unwrap();
        past_open_ends(&st, &[], &frame, &[Some((&b, wall))], None, None, &tool)
    };
    // What the kernel says there: air, in the metal under the floor, at all four places asked.
    let (_, b, _) = step(false);
    let under = Vec3::new(20.0, 15.45, 9.65);
    for x in [8.75, 16.25, 23.75, 31.25] {
        let told = b.body.classify_point(Vec3 { x, ..under }).unwrap();
        assert_eq!(told, solidcraft_kernel::PointClass::Outside, "the kernel is no longer led astray at X{x}");
    }
    assert_eq!(seen_in_metal(&b, &frame, &[under, Vec3::new(20.0, 18.0, 15.0), Vec3::new(20.0, 18.0, 25.0)]), [Some(true), Some(false), Some(false)]);
    let (ends, said) = past(false);
    assert_eq!(ends, [0.0], "{said:?}");
    let text = |f: &Finding| if let FindingKind::Note { text, .. } = &f.kind { text.clone() } else { String::new() };
    assert!(said.iter().any(|f| text(f).contains("can't be told if there is metal")), "{said:?}");
    let (ends, said) = past(true);
    assert_eq!(ends, [tool.bore_break_through()], "{said:?}");
    assert!(said.is_empty(), "{said:?}");
    // The other way round: a slot right through the thick of a part cut away below, where a loose
    // corner beside its end makes the kernel tell the air under it as metal. It stops too, and says so.
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    for (l, w, h, corner) in [(42, 16, 11, [-1.0, -1.0, -1.0]), (30, 5, 22, [5.0, 0.2, -1.0])] {
        run(&mut s, "solid.box", json!({"length": l, "width": w, "height": h, "corner": corner, "operation": "cut", "targets": ["Part"]}));
    }
    let st = s.world_state().unwrap();
    let mut b = st.body("Part").unwrap().clone();
    let wall = |b: &ModelBody| {
        let on = |f: &usize| match solidcraft_kernel::face_surface(&b.body, *f) {
            Some(FaceSurface::Plane { point, normal }) => (point.y - 0.2).abs() < 1e-9 && normal.vec().y > 0.5,
            _ => false,
        };
        (0..b.body.face_count()).find(on).unwrap()
    };
    let past = |b: &ModelBody, typed: Option<f64>| past_open_ends(&st, &[], &frame, &[Some((b, wall(b)))], None, typed, &tool);
    let (ends, said) = past(&b, None);
    assert_eq!(ends, [tool.bore_break_through()], "as it is stated: {said:?}");
    let mut record = b.body.record().clone();
    record.vertices.iter_mut().find(|v| v.point == [40.0, 0.0, 10.0]).unwrap().tolerance = 0.87;
    b.body = solidcraft_kernel::Body::from_record(record).unwrap();
    let under = Vec3::new(8.75, 0.25, 9.95);
    assert_eq!(b.body.classify_point(under).unwrap(), solidcraft_kernel::PointClass::Inside, "the kernel is no longer led astray");
    assert_eq!(seen_in_metal(&b, &frame, &[under]), [Some(false)]);
    // One line a hole, also with a Break through typed.
    for typed in [None, Some(3.0)] {
        let (ends, said) = past(&b, typed);
        assert_eq!(ends, [0.0], "{said:?}");
        assert!(said.len() == 1 && text(&said[0]).contains("can't be told if there is metal"), "{said:?}");
    }
}

/// A hole that comes out on a slanted face, and one that opens into a cross hole wider than itself:
/// the bore goes past the lowest place of its end, with nothing said.
#[test]
fn a_bore_goes_past_an_end_that_is_not_level() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 80, "width": 60, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.chamfer", json!({"edges": [[80, 30, 0]], "distance": 15, "body": "Part"}));
    let mut cut = |radius: f64, height: f64, base: [f64; 3], axis: [f64; 3]| {
        let p = json!({"radius": radius, "height": height, "base": base, "axis": axis, "operation": "cut", "targets": ["Part"]});
        run(&mut s, "solid.cylinder", p);
    };
    cut(5.0, 60.0, [25.0, 0.0, 10.0], [0.0, 1.0, 0.0]);
    cut(3.0, 10.0, [25.0, 30.0, 20.0], [0.0, 0.0, -1.0]);
    cut(4.0, 20.0, [72.0, 30.0, 20.0], [0.0, 0.0, -1.0]);
    let mut bull = end_mill("bull");
    for size in ["diameter", "shaft_diameter"] {
        bull[size] = json!(4.7625);
    }
    bull["kind"] = json!("bull_nose_end_mill");
    bull["corner_radius"] = json!(0.508);
    run(&mut s, "cam.tools.add", json!({"tools": [bull]}));
    let setup = run(&mut s, "cam.setup.create", json!({"op_number": 50, "part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    let wall = |s: &Session, r: f64| face_named(s, move |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - r).abs() < 1e-6));
    // The cross hole's roof is lowest over the hole's two sides: 10 + 4. The slant's is at X 68.
    for (radius, end) in [(3.0, 14.0), (4.0, 3.0)] {
        let hole = wall(&s, radius);
        let (low, said) = bored_past(&mut s, &setup, "bull", &json!([hole]), None);
        assert!((low - (end - 1.016)).abs() < 0.01, "radius {radius}: {low}");
        assert!(said.is_empty(), "radius {radius}: {said:?}");
    }
}

/// Another body of the part right under a hole is its floor; one a little lower is said where the
/// typed number would go into it.
#[test]
fn a_bore_does_not_go_past_its_end_into_another_body_of_the_part() {
    for (gap, open) in [(0.0, false), (2.0, true)] {
        let (mut s, _, hole, _) = plate_with_round_mills();
        let base = json!({"length": 3, "width": 2, "height": 0.5, "corner": [0, 0, -12.7 - gap], "operation": "new", "body_name": "Base"});
        run(&mut s, "solid.box", base);
        let around = json!({"side": 2.54, "top": 1.0, "bottom": 0.0});
        let setup = run(&mut s, "cam.setup.create", json!({"op_number": 60, "part_bodies": ["Part", "Base"], "stock_around": around}));
        let setup = setup["setup"].as_str().unwrap().to_string();
        let (low, said) = bored_past(&mut s, &setup, "bull", &json!([hole]), None);
        assert!((low + if open { 1.016 } else { 0.0 }).abs() < 1e-6, "{gap}: {low}");
        assert!(said.is_empty(), "{said:?}");
        let (low, said) = bored_past(&mut s, &setup, "bull", &json!([hole]), Some(9.525));
        assert!(low.abs() < 1e-6, "{gap}: {low}");
        assert_eq!(said.len(), usize::from(open), "{gap}: {said:?}");
    }
}

/// A parallel under the hole: the bore past the hole's end goes into it, and that is said in red with
/// how far, as for a drill. One lower than the bore goes says nothing.
#[test]
fn a_bore_past_its_end_into_a_parallel_is_said() {
    for (gap, hit) in [(0.0, true), (3.0, false)] {
        let (mut s, _, hole, _) = plate_with_round_mills();
        let parallel = json!({"length": 3, "width": 2, "height": 0.5, "corner": [0, 0, -12.7 - gap], "operation": "new", "body_name": "Parallel"});
        run(&mut s, "solid.box", parallel);
        let around = json!({"side": 2.54, "top": 1.0, "bottom": 0.0});
        let p = json!({"op_number": 60, "part_bodies": ["Part"], "fixture_bodies": ["Parallel"], "stock_around": around});
        let setup = run(&mut s, "cam.setup.create", p)["setup"].as_str().unwrap().to_string();
        let kind = json!({"kind": "three_axis", "strategy": "bore", "holes": [hole], "passes": each_to_its_own(passes(25.4, 0.0))});
        let op = add_op_with(&mut s, &setup, "bull", kind);
        run(&mut s, "cam.operation.generate", json!({"operation": op}));
        assert!(!moves_of(&mut s, &op).is_empty(), "it is cut all the same");
        let st = s.world_state().unwrap();
        let (toolpath, _, _) = toolpath_with(&s, &st, &op, Stop::NEVER).unwrap();
        let depth = |f: &Finding| if let FindingKind::DrillsIntoFixture { depth, .. } = &f.kind { Some(*depth) } else { None };
        let into: Vec<f64> = toolpath.findings.iter().filter_map(depth).collect();
        assert_eq!(into.len(), usize::from(hit), "{gap}: {:?}", toolpath.findings);
        assert!(into.iter().all(|d| (d - 1.016).abs() < 0.05), "{into:?}");
    }
}

/// A hole drilled to the part's own end is still what a bore going past that end starts from: under
/// it is air, or only a skin of the stock.
#[test]
fn a_bore_past_its_end_starts_from_the_hole_drilled_to_that_end() {
    for (under, tip, open) in [(0.0, 0.0, true), (6.0, 0.0, true), (6.0, -3.0, false)] {
        let (mut s, _, hole, _) = plate_with_round_mills();
        let mut small = end_mill("small");
        for size in ["diameter", "shaft_diameter"] {
            small[size] = json!(6.0);
        }
        small["number"] = json!(30);
        small["kind"] = json!("drill");
        small["tip_angle"] = json!(118.0_f64.to_radians());
        for length in ["flute_length", "shoulder_length", "body_length"] {
            small[length] = json!(60.0);
        }
        run(&mut s, "cam.tools.add", json!({"tools": [small]}));
        let around = json!({"side": 2.54, "top": 1.0, "bottom": under});
        let setup = run(&mut s, "cam.setup.create", json!({"op_number": 60, "part_bodies": ["Part"], "stock_around": around}));
        let setup = setup["setup"].as_str().unwrap().to_string();
        let drill = json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}, "tip_through": tip == 0.0});
        let drill = add_op_with(&mut s, &setup, "small", drill);
        run(&mut s, "cam.operation.generate", json!({"operation": drill}));
        let kind = json!({"kind": "three_axis", "strategy": "bore", "holes": [hole], "passes": each_to_its_own(passes(25.4, 0.0))});
        let op = add_op_with(&mut s, &setup, "bull", kind);
        let st = s.world_state().unwrap();
        let program = s.doc.manufacture.clone();
        let setup = program.setups.iter().find(|x| x.id == setup).unwrap();
        let oi = setup.operations.iter().position(|o| o.id == op).unwrap();
        let frame = Frame::of_wcs(&setup.wcs).unwrap();
        let strategy = strategy_of(&setup.operations[oi]).unwrap();
        let (mut g, _, _) = geometry(&st, setup, &frame, strategy, program.tool("bull").unwrap()).unwrap();
        assert!(bore_starts(&s, &st, setup, oi, &frame, strategy, true, &mut g, Stop::NEVER));
        let b = &g.bores[0];
        assert!((b.past_end - 1.016).abs() < 1e-9);
        assert_eq!(b.start_diameter, Some(6.0));
        assert_eq!(b.start_bottom.is_none(), open, "{under} {tip}: {:?}", b.start_bottom);
    }
}

/// The lines a bore says of a typed bottom that takes a pick into the part, with how deep.
fn goes_deeper(s: &Session, op: &str) -> Vec<f64> {
    let setup = s.doc.manufacture.setups.iter().find(|x| x.operations.iter().any(|o| o.id == op)).unwrap().clone();
    let o = setup.operations.iter().find(|o| o.id == op).unwrap();
    let tool = s.doc.manufacture.tool(&o.tool).unwrap().clone();
    let st = s.world_state().unwrap();
    let frame = Frame::of_wcs(&setup.wcs).unwrap();
    let (_, _, findings) = geometry(&st, &setup, &frame, strategy_of(o).unwrap(), &tool).unwrap();
    let deep = findings.into_iter().filter_map(|f| match f.kind {
        FindingKind::Note { text, lengths } if text.contains("deeper than this pick's own bottom") => lengths.first().copied(),
        _ => None,
    });
    deep.map(|mm| (mm * 1e6).round() / 1e6).collect()
}

/// A bottom typed for the deep holes takes a counterbore picked with them through its floor (.75
/// too deep on the shop PC, 2026-12-24): the toolpath says so when it is made, in the open form
/// too. Through holes run past their foot in air, and picks left to their own bottoms, say nothing.
#[test]
fn a_typed_bottom_past_a_counterbores_floor_is_said_when_the_toolpath_is_made() {
    const IN: f64 = 25.4;
    let (mut s, setup, hole, bore) = counterbored_inch_plate();
    let mut says = |holes: Value, bottom: f64, left: f64, own: bool| {
        let mut p = passes(IN, bottom * IN);
        p["axial_stock_to_leave"] = json!(left * IN);
        let p = if own { each_to_its_own(p) } else { p };
        let op = add_op_with(&mut s, &setup, "mill", json!({"kind": "three_axis", "strategy": "bore", "holes": holes, "passes": p}));
        let deep = goes_deeper(&s, &op);
        run(&mut s, "cam.operation.delete", json!({"operation": op}));
        deep.into_iter().map(|mm| (mm / IN * 1e4).round() / 1e4).collect::<Vec<_>>()
    };
    let both = json!([bore, hole]);
    assert_eq!(says(both.clone(), 0.0, 0.0, false), [0.704]);
    assert_eq!(says(both.clone(), -0.05, 0.01, false), [0.744], "the stock left on the floor counts, the hole runs out in air");
    assert_eq!(says(both, 0.0, 0.0, true), [0.0; 0]);
    assert_eq!(says(json!([hole]), -0.05, 0.0, false), [0.0; 0]);
    assert_eq!(says(json!([bore]), 0.704, 0.0, false), [0.0; 0]);
    assert_eq!(says(json!([bore]), 0.7037, 0.0, false), [0.0; 0], "rounded");
}

/// The same for the walls of an open slot, a pocket and round a boss.
#[test]
fn a_typed_bottom_past_a_slots_pockets_or_bosses_floor_is_said_too() {
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 14, "width": 13, "height": 6, "corner": [44, -1, 15], "operation": "cut", "targets": ["Part"]}));
    let side = |s: &Session, nx: f64, at: f64| {
        face_named(s, move |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x * nx > 0.99 && (point.x - at).abs() < 1e-9))
    };
    let end = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.y < -0.99 && (point.y - 12.0).abs() < 1e-9));
    let (slot, pocket) = ([side(&s, 1.0, 44.0), end, side(&s, -1.0, 58.0)], side(&s, 1.0, 10.0));
    let says = |s: &mut Session, holes: Value, internal: bool, [top, bottom]: [f64; 2]| {
        let kind = json!({"kind": "three_axis", "strategy": "bore", "holes": holes, "internal": internal, "passes": passes(top, bottom)});
        let op = add_op_with(s, &setup, "T1", kind);
        goes_deeper(s, &op)
    };
    assert_eq!(says(&mut s, json!(slot), true, [20.0, 12.0]), [3.0], "one slot, one line");
    assert_eq!(says(&mut s, json!([pocket]), true, [20.0, 12.0]), [3.0]);
    assert_eq!(says(&mut s, json!([slot[0], slot[1], slot[2], pocket]), true, [20.0, 15.0]), [0.0; 0]);
    // A boss 6 high standing on the plate's top at 20.
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 5, "height": 6, "base": [50, 30, 20], "axis": [0, 0, 1], "operation": "join", "targets": ["Part"]}),
    );
    let boss = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 5.0).abs() < 1e-6));
    assert_eq!(says(&mut s, json!([boss]), false, [26.0, 18.0]), [2.0]);
    assert_eq!(says(&mut s, json!([boss]), false, [26.0, 20.0]), [0.0; 0]);
}

/// Two slots of different depths are on one outline of the part: the shallower is said whichever
/// is picked first, and each slot past its own floor has its own line (Verify Vera, 2026-12-24).
#[test]
fn a_typed_bottom_past_one_of_two_slots_is_said_whichever_is_picked_first() {
    let (mut s, setup) = plate();
    for (x, y, floor) in [(44, -1, 14), (32, 28, 17)] {
        run(
            &mut s,
            "solid.box",
            json!({"length": 14, "width": 13, "height": 21 - floor, "corner": [x, y, floor], "operation": "cut", "targets": ["Part"]}),
        );
    }
    // The slot from `x` on, 14 wide, ending at `y`: its two sides and its end.
    let walls = |x: f64, y: f64| {
        [[x, y, 1.0], [x + 14.0, y, -1.0], [x, y, 0.0]].map(|[x, y, side]| {
            face_named(&s, move |f| match f {
                FaceSurface::Plane { normal, point } if side == 0.0 => normal.y.abs() > 0.99 && (point.y - y).abs() < 1e-9,
                FaceSurface::Plane { normal, point } => normal.x * side > 0.99 && (point.x - x).abs() < 1e-9,
                _ => false,
            })
        })
    };
    let (deep, shallow) = (walls(44.0, 12.0), walls(32.0, 28.0));
    let mut says = |holes: [&[String; 3]; 2], bottom: f64| {
        let holes: Vec<&String> = holes.into_iter().flatten().collect();
        let kind = json!({"kind": "three_axis", "strategy": "bore", "holes": holes, "internal": true, "passes": passes(20.0, bottom)});
        let op = add_op_with(&mut s, &setup, "T1", kind);
        let mut deep = goes_deeper(&s, &op);
        deep.sort_by(f64::total_cmp);
        deep
    };
    for holes in [[&deep, &shallow], [&shallow, &deep]] {
        assert_eq!(says(holes, 14.0), [3.0], "{holes:?}");
        assert_eq!(says(holes, 13.0), [1.0, 4.0], "{holes:?}");
        assert_eq!(says(holes, 17.0), [0.0; 0], "{holes:?}");
    }
}

/// What the line of a typed bottom costs the open form on a plate of 200 blind holes, and with a
/// hollow under them, where nothing is met: the longest to read.
#[test]
#[ignore = "timing"]
fn time_a_typed_bottom_on_200_holes() {
    for hollow in [false, true] {
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 420, "width": 220, "height": 40, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}));
        if hollow {
            run(
                &mut s,
                "solid.box",
                json!({"length": 400, "width": 200, "height": 20, "corner": [10, 10, 5], "operation": "cut", "targets": ["Part"]}),
            );
        }
        let at: Vec<Value> = (0..200).map(|k| json!([20 + 20 * (k % 20), 20 + 20 * (k / 20), 25])).collect();
        for p in at {
            run(&mut s, "solid.cylinder", json!({"radius": 5, "height": 20, "base": p, "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}));
        }
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let frame = Frame::of_wcs(&s.doc.manufacture.setups[0].wcs).unwrap();
        let tool: Tool = serde_json::from_value(end_mill("T1")).unwrap();
        let walls: Vec<usize> =
            (0..b.body.face_count()).filter(|f| matches!(solidcraft_kernel::face_surface(&b.body, *f), Some(FaceSurface::Cylinder { .. }))).collect();
        let t = std::time::Instant::now();
        let picks: Vec<_> = walls.iter().map(|f| Some((b, *f))).collect();
        let said = bored_into_the_part(&frame, &picks, 6.0, &tool).into_iter().flatten().count();
        println!("hollow {hollow}: {} walls, {said} said, {:.1} ms", walls.len(), t.elapsed().as_secs_f64() * 1e3);
    }
}

/// An open slot 5 deep picked with a hole 10 deep: the slot keeps its floor.
#[test]
fn a_slot_bored_with_a_deeper_hole_keeps_its_floor() {
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 14, "width": 13, "height": 6, "corner": [44, -1, 15], "operation": "cut", "targets": ["Part"]}));
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 8, "height": 10, "base": [50, 30, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    let side = |nx: f64, at: f64| {
        face_named(&s, move |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x * nx > 0.99 && (point.x - at).abs() < 1e-9))
    };
    let round = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 8.0).abs() < 1e-6));
    let end = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.y < -0.99 && (point.y - 12.0).abs() < 1e-9));
    // The pocket's walls (a closed loop, 5 deep) too.
    let picks = [side(1.0, 44.0), side(-1.0, 58.0), end, round, side(1.0, 10.0)];
    let kind = json!({"kind": "three_axis", "strategy": "bore", "holes": picks, "internal": true, "passes": each_to_its_own(passes(20.0, 10.0))});
    let op = add_op_with(&mut s, &setup, "T1", kind);
    let g = geometry_of(&s, &op).unwrap();
    let near = |got: &[f64], want: &[f64]| got.len() == want.len() && got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-9);
    let bottoms: Vec<f64> = [g.bores[0].bottom, g.open_slots[0].bottom].into_iter().chain(g.wall_bottoms.iter().copied()).flatten().collect();
    assert!(near(&bottoms, &[10.0, 15.0, 15.0]), "{bottoms:?}");
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let moves = moves_of(&mut s, &op);
    let low = |x: [f64; 2], y: [f64; 2]| {
        moves.iter().filter(|m| (x[0]..x[1]).contains(&m.to[0]) && (y[0]..y[1]).contains(&m.to[1])).map(|m| m.to[2]).fold(f64::INFINITY, f64::min)
    };
    let lows = [low([44.0, 58.0], [-30.0, 12.0]), low([42.0, 58.0], [22.0, 38.0]), low([10.0, 30.0], [10.0, 30.0])];
    assert!(near(&lows, &[15.0, 10.0, 15.0]), "{lows:?}");
}

/// The same for boring the small hole with a mill: over solid it starts at the stock's top.
#[test]
fn a_bore_starts_over_a_counterbore_not_cut_yet() {
    const IN: f64 = 25.4;
    let (mut s, setup, hole, _) = counterbored_inch_plate();
    let heights = json!({"top": 0.704 * IN, "bottom": 0.0, "stepdown": 2.5, "stepover": 2.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 1.6 * IN, "retract_height": 0.8 * IN, "ramp_angle": null, "lead_radius": 0.0});
    let kind = json!({"kind": "three_axis", "strategy": "bore", "holes": [hole], "passes": heights});
    let p = json!({"setup": setup, "tool": "mill", "kind": kind, "spindle_rpm": 3000.0, "cutting_feed": 500.0, "plunge_feed": 250.0});
    let op = run(&mut s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string();
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let moves = moves_of(&mut s, &op);
    assert!(!moves.is_empty());
    let lowest_rapid = moves.iter().filter(|m| matches!(m.kind, MoveKind::Rapid)).map(|m| m.to[2] / IN).fold(f64::INFINITY, f64::min);
    assert!(lowest_rapid >= 1.04, "a rapid goes down to {lowest_rapid}, the stock's top is 1.04");
}

/// A countersink bored under a counterbore with .015 in left on its wall (Verify Vera): the ball
/// sticks out past the countersink's edge into that stock, so no rapid ends beside it.
#[test]
fn a_countersink_s_rapid_ends_over_the_stock_left_on_the_counterbore_s_wall() {
    const IN: f64 = 25.4;
    let (mut s, setup, hole, bore) = counterbored_inch_plate();
    run(&mut s, "solid.chamfer", json!({"edges": [[1.133 * IN, IN, 0.704 * IN]], "distance": 0.05, "body": "Part"}));
    let cone = face_named(&s, |f| matches!(f, FaceSurface::Cone { .. }));
    let mut ball = end_mill("ball");
    ball["number"] = json!(3);
    ball["kind"] = json!("ball_end_mill");
    for (key, inches) in [
        ("diameter", 0.25),
        ("shaft_diameter", 0.25),
        ("corner_radius", 0.125),
        ("flute_length", 1.5),
        ("shoulder_length", 1.6),
        ("body_length", 2.0),
        ("overall_length", 4.0),
    ] {
        ball[key] = json!(inches * IN);
    }
    run(&mut s, "cam.tools.add", json!({"tools": [ball]}));
    let mut make = |tool: &str, face: &str, top: f64, bottom: f64, left: f64| {
        let heights = json!({"top": top * IN, "bottom": bottom * IN, "stepdown": 2.5, "stepover": 2.0, "radial_stock_to_leave": left * IN,
            "axial_stock_to_leave": 0.0, "clearance_height": 1.6 * IN, "retract_height": 1.2 * IN, "ramp_angle": null, "lead_radius": 0.0});
        add_op_with(&mut s, &setup, tool, json!({"kind": "three_axis", "strategy": "bore", "holes": [face], "passes": heights}))
    };
    make("mill", &bore, 1.04, 0.704, 0.015);
    make("mill", &hole, 0.704, 0.0, 0.0);
    let op = make("ball", &cone, 0.704, 0.654, 0.0);
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let moves = moves_of(&mut s, &op);
    assert!(moves.iter().any(|m| m.to[2] < 0.68 * IN), "the countersink is cut");
    let lowest_rapid = moves.iter().filter(|m| matches!(m.kind, MoveKind::Rapid)).map(|m| m.to[2] / IN).fold(f64::INFINITY, f64::min);
    assert!(lowest_rapid >= 1.04, "a rapid goes down to {lowest_rapid}, beside stock standing to 1.04");
}

/// A cone's bore starts from the hole an earlier bore left, so that bore .001 in smaller makes it
/// again, though the stock's cells can't show so little (Verify Vera).
#[test]
fn a_hole_bored_a_hair_smaller_makes_the_cones_bore_again() {
    const IN: f64 = 25.4;
    let (mut s, setup, hole, _) = counterbored_inch_plate();
    run(&mut s, "solid.chamfer", json!({"edges": [[1.133 * IN, IN, 0.704 * IN]], "distance": 0.075, "body": "Part"}));
    let cone = face_named(&s, |f| matches!(f, FaceSurface::Cone { .. }));
    let mut ball = end_mill("ball");
    ball["number"] = json!(3);
    ball["kind"] = json!("ball_end_mill");
    ball["diameter"] = json!(0.25 * IN);
    ball["shaft_diameter"] = json!(0.25 * IN);
    ball["corner_radius"] = json!(0.125 * IN);
    run(&mut s, "cam.tools.add", json!({"tools": [ball]}));
    let bore = |face: &str, bottom: f64, left: f64| {
        json!({"kind": "three_axis", "strategy": "bore", "holes": [face], "passes": {"top": 0.704 * IN, "bottom": bottom * IN, "stepdown": 2.5,
            "stepover": 2.0, "radial_stock_to_leave": left * IN, "axial_stock_to_leave": 0.0, "clearance_height": 1.6 * IN,
            "retract_height": 1.2 * IN, "ramp_angle": null, "lead_radius": 0.0}})
    };
    let first = add_op_with(&mut s, &setup, "mill", bore(&hole, 0.0, 0.0));
    let op = add_op_with(&mut s, &setup, "ball", bore(&cone, 0.629, 0.0));
    let made = |s: &mut Session| {
        run(s, "cam.operation.generate", json!({"setup": setup}));
        store().iter().rev().find(|e| e.session == s.uid && e.operation == op).map(|e| e.raw.clone()).unwrap()
    };
    let before = made(&mut s);
    assert!(Arc::ptr_eq(&before, &made(&mut s)), "nothing changed");
    run(&mut s, "cam.operation.update", json!({"operation": first, "cutting_feed": 321.0}));
    assert!(Arc::ptr_eq(&before, &made(&mut s)), "a feed moves no hole");
    run(&mut s, "cam.operation.update", json!({"operation": first, "kind": bore(&hole, 0.0, 0.0005)}));
    assert!(!Arc::ptr_eq(&before, &made(&mut s)));
}

/// A counterbore only a little wider than the drill, in a plate long enough that the stock is
/// read in coarse cells: the start stays inside the counterbore, or at worst goes back over the
/// stock's top. It is never between the two, and never under the hole's own top.
#[test]
fn a_drill_in_a_tight_counterbore_on_a_long_plate_starts_clear() {
    const IN: f64 = 25.4;
    let (mut s, setup, hole, bore) = counterbored_plate([24.0, 12.0], 0.4375);
    let heights = json!({"top": 1.04 * IN, "bottom": 0.704 * IN, "stepdown": 2.5, "stepover": 2.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 1.6 * IN, "retract_height": 1.2 * IN, "ramp_angle": null, "lead_radius": 0.0});
    let mut drilled = String::new();
    for (tool, kind) in [
        ("mill", json!({"kind": "three_axis", "strategy": "bore", "holes": [bore], "passes": heights})),
        ("drill", json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}})),
    ] {
        let p = json!({"setup": setup, "tool": tool, "kind": kind, "spindle_rpm": 3000.0, "cutting_feed": 500.0, "plunge_feed": 250.0});
        drilled = run(&mut s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string();
    }
    run(&mut s, "cam.operation.generate", json!({"operation": drilled}));
    let r = moves_of(&mut s, &drilled).iter().find_map(|m| if let MoveKind::Cycle { retract, .. } = &m.kind { Some(*retract / IN) } else { None }).unwrap();
    println!("R {r:.4} in");
    let (inside, over) = (0.704 + 2.5 / IN, 1.04 + 2.5 / IN);
    assert!((r - inside).abs() < 0.02 || (r >= 1.04 && r < over + 0.03), "R {r}: in the counterbore {inside}, over the stock {over}");
}

/// The drill after a counterbore follows what the counterbore leaves, not its feed: another feed
/// or speed leaves the same stock and the same drilling; a shallower counterbore raises the start.
#[test]
fn a_drill_follows_the_counterbores_depth_and_not_its_feed() {
    const IN: f64 = 25.4;
    let (mut s, setup, hole, bore) = counterbored_inch_plate();
    let to = |bottom: f64| {
        json!({"kind": "three_axis", "strategy": "bore", "holes": [bore], "passes": {"top": 1.04 * IN, "bottom": bottom * IN, "stepdown": 2.5,
            "stepover": 2.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0, "clearance_height": 1.6 * IN,
            "retract_height": 1.2 * IN, "ramp_angle": null, "lead_radius": 0.0}})
    };
    let mut ids = Vec::new();
    for (tool, kind) in
        [("mill", to(0.704)), ("drill", json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}}))]
    {
        let p = json!({"setup": setup, "tool": tool, "kind": kind, "spindle_rpm": 3000.0, "cutting_feed": 500.0, "plunge_feed": 250.0});
        ids.push(run(&mut s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string());
    }
    let drilled = |s: &mut Session| {
        run(s, "cam.operation.generate", json!({"setup": setup}));
        let moves = moves_of(s, &ids[1]);
        let r = moves.iter().find_map(|m| if let MoveKind::Cycle { retract, .. } = &m.kind { Some(*retract / IN) } else { None }).unwrap();
        (moves, r)
    };
    let (first, down) = drilled(&mut s);
    assert!((down - 0.704 - 2.5 / IN).abs() < 1e-6, "R {down}");
    run(&mut s, "cam.operation.update", json!({"operation": ids[0], "cutting_feed": 610.0, "spindle_rpm": 3500.0}));
    let (again, _) = drilled(&mut s);
    assert_eq!(first, again);
    run(&mut s, "cam.operation.update", json!({"operation": ids[0], "kind": to(0.9)}));
    let (_, up) = drilled(&mut s);
    assert!((0.9..1.04 + 0.13).contains(&up), "R {up} is over the 0.9 the counterbore stops at");
    run(&mut s, "cam.operation.update", json!({"operation": ids[0], "kind": to(0.704)}));
    assert_eq!(drilled(&mut s).0, first);
}

/// A thread mill sent to a hole nothing has drilled can't cut its way down: red at that hole, and
/// no rapid into the metal (Verify Vera). Once the hole is drilled through, neither.
#[test]
fn a_thread_mill_over_a_hole_not_open_yet_is_red_at_it() {
    const IN: f64 = 25.4;
    let (mut s, setup, hole, _) = counterbored_inch_plate();
    let make = |s: &mut Session, tool: &str, kind: Value, before: Option<&str>| -> String {
        let mut p = json!({"setup": setup, "tool": tool, "kind": kind, "spindle_rpm": 3000.0, "cutting_feed": 500.0, "plunge_feed": 250.0});
        if let Some(b) = before {
            p["before"] = json!(b);
        }
        run(s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string()
    };
    let thread = json!({"kind": "three_axis", "strategy": "thread_mill", "holes": [hole], "internal": true, "pitch": IN / 18.0, "major_diameter": 0.3125 * IN});
    let op = make(&mut s, "threader", thread, None);
    let made = |s: &mut Session| -> (Vec<Finding>, f64) {
        let g = run(s, "cam.operation.generate", json!({"operation": op}));
        let findings: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        // The lowest a rapid goes down to: the one back up out of the hole is in metal already cut.
        let (mut from, mut lowest) = (f64::INFINITY, f64::INFINITY);
        for m in moves_of(s, &op).iter().filter(|m| !m.kind.is_marker()) {
            let z = m.to[2] / IN;
            if matches!(m.kind, MoveKind::Rapid) && z < from {
                lowest = lowest.min(z);
            }
            from = z;
        }
        (findings.into_iter().filter(|f| matches!(f.kind, FindingKind::HoleNotOpen { .. })).collect(), lowest)
    };
    let (red, lowest) = made(&mut s);
    let [Finding { at, kind: FindingKind::HoleNotOpen { stands } }] = red.as_slice() else { panic!("{red:?}") };
    assert!((at[0] - IN).hypot(at[1] - IN) < 1.0 && *stands > 0.2 * IN, "at {at:?}, {stands}");
    assert!(red[0].kind.holds_post() && lowest >= 1.04, "a rapid goes down to {lowest}, the stock's top is 1.04");
    let drill = json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}, "tip_through": true, "break_through": 0.02 * IN});
    make(&mut s, "drill", drill, Some(&op));
    let (red, lowest) = made(&mut s);
    assert!(red.is_empty(), "{red:?}");
    assert!(lowest < 0.81, "down in the open hole at a rapid: {lowest}");
}

/// A hole too narrow for the stock's cells on a big plate (.159 in on 20 x 20 in) reads as closed
/// whether it is drilled or not: what the drill's own toolpath cut tells. The thread mill feeds
/// all the way down here, which a hole nothing opened is red for as much as a rapid.
#[test]
fn a_thread_mills_small_hole_on_a_big_plate_is_red_only_until_it_is_drilled() {
    const IN: f64 = 25.4;
    // A .12 thread mill in a .159 hole, and one that fits closely: .37 in .42, .025 of room.
    for (hole_dia, tool_dia, major) in [(0.159, 0.12, 0.19), (0.42, 0.37, 0.5)] {
        let mut s = Session::default();
        run(&mut s, "document.units", json!({"units": "in"}));
        run(&mut s, "solid.box", json!({"length": 20, "width": 20, "height": 0.5, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": hole_dia / 2.0, "height": 0.5, "base": [10.013 * IN, 10.021 * IN, 0], "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}),
        );
        let mut threader = tool_of("threader", 2, "thread_mill", tool_dia * IN);
        threader["thread_pitch"] = json!(IN / 32.0);
        threader["profile_angle"] = json!(60.0_f64.to_radians());
        // The pilot on a shank as thick as the hole: only what cuts opens it.
        let drill = |id: &str, number: u32, dia: f64| {
            let mut d = tool_of(id, number, "drill", dia * IN);
            d["tip_angle"] = json!(118.0_f64.to_radians());
            d["shaft_diameter"] = json!(hole_dia * IN);
            d
        };
        run(&mut s, "cam.tools.add", json!({"tools": [drill("pilot", 1, 0.8 * tool_dia), drill("drill", 3, hole_dia), threader]}));
        let around = json!({"side": 0.0, "top": 0.0, "bottom": 0.0});
        let setup = run(&mut s, "cam.setup.create", json!({"op_number": 50, "part_bodies": ["Part"], "stock_around": around}))["setup"]
            .as_str()
            .unwrap()
            .to_string();
        let hole = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { .. }));
        let thread = json!({"kind": "three_axis", "strategy": "thread_mill", "holes": [hole], "internal": true, "pitch": IN / 32.0, "major_diameter": major * IN});
        let op = add_op_with(&mut s, &setup, "threader", thread);
        let red = |s: &mut Session| -> Vec<f64> {
            let g = run(s, "cam.operation.generate", json!({"operation": op}));
            let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
            found.iter().filter_map(|f| if let FindingKind::HoleNotOpen { stands } = f.kind { Some(stands / IN) } else { None }).collect()
        };
        let not_open = |found: &[f64]| matches!(found, [stands] if (0.3..0.51).contains(stands));
        let found = red(&mut s);
        assert!(not_open(&found), "{hole_dia} not drilled: {found:?}");
        let drilled = |s: &mut Session, with: &str| {
            run(
                s,
                "cam.operation.create",
                json!({"setup": setup, "tool": with, "before": op, "spindle_rpm": 3000.0, "cutting_feed": 250.0, "plunge_feed": 250.0,
                   "kind": {"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}, "tip_through": true}}),
            );
        };
        drilled(&mut s, "pilot");
        let found = red(&mut s);
        assert!(not_open(&found), "{hole_dia}: the thread mill won't go in a pilot: {found:?}");
        drilled(&mut s, "drill");
        assert_eq!(red(&mut s), Vec::<f64>::new(), "{hole_dia} drilled right through");
    }
}

/// A 118 degree drill leaves a cone .126 in deep at the foot of a blind .42 hole. A .37 thread mill
/// sent down to .03 above the drill's tip runs into it, which is red; stopped above the cone it is
/// clear (Verify Vera).
#[test]
fn a_thread_mill_sent_into_the_cone_a_drill_leaves_is_red() {
    const IN: f64 = 25.4;
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "solid.box", json!({"length": 3, "width": 2, "height": 1, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 0.21, "height": 0.6, "base": [1.013 * IN, 1.021 * IN, 0.4 * IN], "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}),
    );
    let mut threader = tool_of("threader", 2, "thread_mill", 0.37 * IN);
    threader["thread_pitch"] = json!(IN / 32.0);
    threader["profile_angle"] = json!(60.0_f64.to_radians());
    let mut drill = tool_of("drill", 1, "drill", 0.42 * IN);
    drill["tip_angle"] = json!(118.0_f64.to_radians());
    run(&mut s, "cam.tools.add", json!({"tools": [drill, threader]}));
    let around = json!({"side": 0.0, "top": 0.0, "bottom": 0.0});
    let setup = run(&mut s, "cam.setup.create", json!({"op_number": 50, "part_bodies": ["Part"], "stock_around": around}))["setup"].as_str().unwrap().to_string();
    let hole = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { .. }));
    // Its tip stops at the hole's flat floor, .4 up.
    add_op_with(&mut s, &setup, "drill", json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}}));
    for (bottom, into) in [(0.56, false), (0.43, true)] {
        let thread = json!({"kind": "three_axis", "strategy": "thread_mill", "holes": [hole], "internal": true, "pitch": IN / 32.0, "major_diameter": 0.5 * IN,
            "bottom": bottom * IN});
        let op = add_op_with(&mut s, &setup, "threader", thread);
        let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
        let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        let red = found.iter().any(|f| matches!(f.kind, FindingKind::HoleNotOpen { .. }));
        assert_eq!(red, into, "threaded down to {bottom}: {found:?}");
    }
}

/// "Hole depth" drills down to full size where the model shows a drill's point under the wall, never
/// past the model's own, and no deeper where the hole is modelled flat; the tap after it stops one
/// pitch above full size, and says how much thread that costs. A typed depth stays (Verify Vera).
#[test]
fn a_blind_hole_is_drilled_to_full_size_and_tapped_a_pitch_above_it() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    // Two holes 5 across and 10 deep, the second a hair wider so its wall can be told: one with a
    // 118 degree point under it, one flat.
    for (x, radius) in [(20, 2.5), (40, 2.51)] {
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": radius, "height": 10, "base": [x, 20, 10], "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}),
        );
    }
    let point = 2.5 / 59f64.to_radians().tan();
    run(
        &mut s,
        "solid.cone",
        json!({"base": [20, 20, 10], "axis": [0, 0, -1], "radius": 2.5, "height": point, "operation": "cut", "targets": ["Part"]}),
    );
    let (mut drill, mut sharp, mut tap) = (tool_of("drill", 1, "drill", 5.0), tool_of("sharp", 2, "drill", 5.0), tool_of("tap", 3, "tap", 6.0));
    (drill["tip_angle"], sharp["tip_angle"], tap["thread_pitch"]) = (json!(118f64.to_radians()), json!(90f64.to_radians()), json!(1.0));
    run(&mut s, "cam.tools.add", json!({"tools": [drill, sharp, tool_of("bare", 4, "drill", 5.0), tap]}));
    let around = json!({"side": 2.0, "top": 0.0, "bottom": 0.0});
    let made = run(&mut s, "cam.setup.create", json!({"op_number": 50, "part_bodies": ["Part"], "stock_around": around}));
    let setup = made["setup"].as_str().unwrap().to_string();
    let wall = |s: &Session, r: f64| face_named(s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - r).abs() < 1e-9));
    let holes = [wall(&s, 2.5), wall(&s, 2.51)];
    let plain = json!({"cycle": "drill", "dwell_s": 0.0});
    let tapping = json!({"cycle": "tap", "rigid": true});
    let kind = |cycle: &Value, more: Value| {
        let mut k = json!({"kind": "three_axis", "strategy": "drill", "holes": holes, "cycle": cycle});
        for (name, v) in more.as_object().unwrap() {
            k[name.as_str()] = v.clone();
        }
        k
    };
    // How deep the pointed and the flat hole go, and the notes about it.
    let made = |s: &mut Session, op: &str| {
        let g = run(s, "cam.operation.generate", json!({"operation": op}));
        let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        let deep = |s: &mut Session, x: f64| {
            let depth_at = |m: &Move| match m.kind {
                MoveKind::Cycle { depth, .. } if (m.to[0] - x).abs() < 1e-6 => Some(depth),
                _ => None,
            };
            moves_of(s, op).iter().find_map(depth_at).unwrap()
        };
        let depths = [deep(s, 20.0), deep(s, 40.0)];
        (depths, found.iter().filter(|f| format!("{:?}", f.kind).contains("less thread")).count())
    };
    let near = |got: [f64; 2], want: [f64; 2]| got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6);
    let through = json!({"tip_through": true});
    for (tool, more, want) in [
        ("drill", json!({}), [10.0 + point, 10.0]),
        ("sharp", json!({}), [10.0 + point, 10.0]),
        ("bare", json!({}), [10.0 + point, 10.0]),
        ("drill", through.clone(), [10.0 + point, 10.0 + point]),
        ("drill", json!({"break_through": 0.5}), [10.5, 10.5]),
        ("tap", json!({"cycle": tapping}), [9.0, 9.0]),
    ] {
        let k = kind(&plain, more.clone());
        let told = drill_depths(&s, &setup, None, tool, &serde_json::from_value(k.clone()).unwrap()).unwrap();
        let op = add_op_with(&mut s, &setup, tool, k);
        let (got, notes) = made(&mut s, &op);
        assert!(near(got, want) && notes == 0, "{tool} {more}: {got:?}, not {want:?}");
        assert!(near([told.1, told.0], [want[0].max(want[1]), want[0].min(want[1])]), "the form says {told:?} for {want:?}");
        run(&mut s, "cam.operation.delete", json!({"operation": op}));
    }
    // Tapped after the drill: full size to the pointed hole's foot, a point above the flat one's.
    let first = add_op_with(&mut s, &setup, "drill", kind(&plain, json!({})));
    let k = kind(&tapping, json!({}));
    let tapped = add_op_with(&mut s, &setup, "tap", k.clone());
    let told = |s: &Session| drill_depths(s, &setup, Some(&tapped), "tap", &serde_json::from_value(k.clone()).unwrap());
    assert_eq!(told(&s), None, "the drill's toolpath isn't made yet");
    let (got, notes) = made(&mut s, &tapped);
    assert!(near(got, [9.0, 9.0 - point]) && notes == 1, "{got:?} {notes}");
    let form = told(&s).unwrap();
    assert!(near([form.0, form.1], [9.0 - point, 9.0]), "{form:?}");
    let lines = run(&mut s, "cam.simulate", json!({"setup": setup}))["alerts"].to_string();
    assert!(!lines.contains("drills full size"), "{lines}");
    // The drill let through: the tap is out of date with it, and made again it goes as deep.
    run(&mut s, "cam.operation.update", json!({"operation": first, "kind": kind(&plain, through)}));
    let (got, notes) = made(&mut s, &tapped);
    assert!(near(got, [9.0, 9.0]) && notes == 0, "{got:?} {notes}");
    // A depth typed past the bottom stays as typed.
    run(&mut s, "cam.operation.update", json!({"operation": tapped, "kind": kind(&tapping, json!({"break_through": 0.5}))}));
    assert!(near(made(&mut s, &tapped).0, [10.5, 10.5]));
    // Drilled here and tapped in the next setup: the same depths, whichever setup the drill was in.
    run(&mut s, "cam.operation.update", json!({"operation": first, "kind": kind(&plain, json!({}))}));
    run(&mut s, "cam.operation.delete", json!({"operation": tapped}));
    let next = json!({"op_number": 60, "part_bodies": ["Part"], "stock": {"kind": "from_setup", "setup": setup}});
    let next = run(&mut s, "cam.setup.create", next)["setup"].as_str().unwrap().to_string();
    let tapped = add_op_with(&mut s, &next, "tap", kind(&tapping, json!({})));
    let (got, notes) = made(&mut s, &tapped);
    assert!(near(got, [9.0, 9.0 - point]) && notes == 1, "{got:?} {notes}");
}

/// Material an earlier operation left standing (Bill, 2026-12-22, rows 18 and 215: R under posts
/// a pocket pass had left): a 1 in deep plate with a 2 x 1.4 in pocket 0.354 deep, its wall cut
/// by one pass round. The hole in the middle still has the whole post over it, the one beside
/// the wall is open to the floor; each drill starts over what is really there.
#[test]
fn a_drill_starts_over_a_post_an_earlier_operation_left() {
    const IN: f64 = 25.4;
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "solid.box", json!({"length": 3, "width": 2, "height": 1, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(
        &mut s,
        "solid.box",
        json!({"length": 2, "width": 1.4, "height": 0.354, "corner": [0.5 * IN, 0.3 * IN, 0.646 * IN], "operation": "cut", "targets": ["Part"]}),
    );
    // Drilled 0.1299 radius, as row 215's; the one by the wall is on the middle of the pass.
    for (x, radius) in [(1.5, 0.1299), (0.75, 0.1)] {
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": radius, "height": 0.646, "base": [x * IN, IN, 0.646 * IN], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
        );
    }
    let mut mill = end_mill("mill");
    let mut drills = [end_mill("post"), end_mill("open")];
    for (tool, d) in [(&mut mill, 0.5)].into_iter().chain(drills.iter_mut().zip([0.2598, 0.2])) {
        for (k, v) in [("diameter", d), ("shaft_diameter", d), ("flute_length", 1.5), ("shoulder_length", 1.6), ("body_length", 2.0), ("overall_length", 4.0)] {
            tool[k] = json!(v * IN);
        }
    }
    for (i, d) in drills.iter_mut().enumerate() {
        d["number"] = json!(i + 2);
        d["kind"] = json!("drill");
        d["tip_angle"] = json!(118.0_f64.to_radians());
    }
    let [post, open] = drills;
    run(&mut s, "cam.tools.add", json!({"tools": [mill, post, open]}));
    let setup = run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 50, "part_bodies": ["Part"], "stock_around": {"side": 0.1 * IN, "top": 0.0, "bottom": 0.0}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    // The foot of the pocket's four walls.
    let foot: Vec<String> = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let at = |v: f64, inch: f64| (v - inch * IN).abs() < 1e-6;
        let edges = b.body.edge_faces_and_points();
        let foot = edges.iter().enumerate().filter(|(_, (_, pts))| {
            let all = |f: &dyn Fn(&Vec3) -> bool| pts.len() >= 2 && pts.iter().all(f);
            all(&|p| at(p.z, 0.646)) && (all(&|p| at(p.x, 0.5)) || all(&|p| at(p.x, 2.5)) || all(&|p| at(p.y, 0.3)) || all(&|p| at(p.y, 1.7)))
        });
        foot.map(|(i, _)| format_geometry_ref("Part", &names[i])).collect()
    };
    assert_eq!(foot.len(), 4, "{foot:?}");
    let wall = |r: f64| face_named(&s, move |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - r * IN).abs() < 1e-6));
    let (middle, beside) = (wall(0.1299), wall(0.1));
    let heights = json!({"top": IN, "bottom": 0.646 * IN, "stepdown": 0.354 * IN, "stepover": 0.2 * IN, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 1.6 * IN, "retract_height": 1.2 * IN, "ramp_angle": null, "lead_radius": 0.0});
    let drill = |hole: &str| json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}});
    let ops: Vec<String> = [
        ("mill", json!({"kind": "three_axis", "strategy": "contour2d", "edges": foot, "passes": heights, "side": "inside"})),
        ("post", drill(&middle)),
        ("open", drill(&beside)),
    ]
    .into_iter()
    .map(|(tool, kind)| {
        let p = json!({"setup": setup, "tool": tool, "kind": kind, "spindle_rpm": 3000.0, "cutting_feed": 500.0, "plunge_feed": 250.0});
        run(&mut s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string()
    })
    .collect();
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let mut r = |op: &str| {
        let moves = moves_of(&mut s, op);
        moves.iter().find_map(|m| if let MoveKind::Cycle { retract, .. } = &m.kind { Some(*retract / IN) } else { None }).unwrap()
    };
    let (over_post, in_pocket) = (r(&ops[1]), r(&ops[2]));
    println!("R {over_post:.4} over the post, {in_pocket:.4} in the open pocket");
    assert!((1.0..1.13).contains(&over_post), "R {over_post}: the post stands to 1.0");
    assert!(in_pocket < 0.8, "R {in_pocket}: open to the floor at 0.646");
}

/// A feed changed on the counterbore before it leaves the drill's toolpath standing, the very same
/// one: nothing is worked out again but the stock (a job of hole operations took five times as
/// long to follow one feed). A counterbore of another depth makes it again.
#[test]
fn a_feed_changed_before_it_keeps_a_drills_toolpath() {
    let (mut s, setup, hole, bore) = counterbored_inch_plate();
    let to = |bottom: f64| {
        json!({"kind": "three_axis", "strategy": "bore", "holes": [bore], "passes": {"top": 26.416, "bottom": bottom, "stepdown": 2.5, "stepover": 2.0,
            "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0, "clearance_height": 40.0, "retract_height": 30.0, "ramp_angle": null, "lead_radius": 0.0}})
    };
    let mut ids = Vec::new();
    for (tool, kind) in
        [("mill", to(17.8816)), ("drill", json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}}))]
    {
        let p = json!({"setup": setup, "tool": tool, "kind": kind, "spindle_rpm": 3000.0, "cutting_feed": 500.0, "plunge_feed": 250.0});
        ids.push(run(&mut s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string());
    }
    let made = |s: &mut Session| {
        run(s, "cam.operation.generate", json!({"setup": setup}));
        store().iter().rev().find(|e| e.session == s.uid && e.operation == ids[1]).map(|e| e.raw.clone()).unwrap()
    };
    let first = made(&mut s);
    run(&mut s, "cam.operation.update", json!({"operation": ids[0], "cutting_feed": 610.0}));
    let fed = made(&mut s);
    assert!(Arc::ptr_eq(&first, &fed));
    run(&mut s, "cam.operation.update", json!({"operation": ids[0], "kind": to(22.0)}));
    assert!(!Arc::ptr_eq(&first, &made(&mut s)));
}

/// One offset over a whole plate can run for many seconds and looks only at the kernel's own
/// stop: Generate's Stop reaches that, on the threads the kernel spreads work over too, and work
/// with no stop has none.
#[test]
fn a_stop_reaches_kernel_work_already_running() {
    use std::time::{Duration, Instant};
    let kernel_stopped = || solidcraft_kernel::stop_token().is_some_and(|t| t.is_cancelled());
    let flag = AtomicBool::new(false);
    let waited = std::thread::scope(|scope| {
        let set = scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(200));
            flag.store(true, Ordering::Relaxed);
            Instant::now()
        });
        let ended = kernel_hears(Stop::on(&flag), || {
            let begun = Instant::now();
            let each = solidcraft_kernel::map_on_threads(&[0, 1, 2], 3, |_| {
                while !kernel_stopped() && begun.elapsed() < Duration::from_secs(20) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Instant::now()
            });
            each.into_iter().flatten().max().unwrap()
        });
        ended.saturating_duration_since(set.join().unwrap())
    });
    assert!(waited < Duration::from_secs(1), "went on {waited:?} after the stop");
    assert!(!kernel_hears(Stop::NEVER, kernel_stopped));
}

/// One top edge of a 3 x 2 x .5 in block chamfered alone (Open chain ticked on a 2D Chamfer): only
/// that side is cut, one pass from end to end beside it; unticked, the edge means its whole loop.
#[test]
fn a_chamfer_of_one_picked_edge_cuts_only_that_edge() {
    let mut s = Session::default();
    let (l, w, h) = (3.0 * INCH, 2.0 * INCH, 0.5 * INCH);
    run(&mut s, "solid.box", json!({"length": l, "width": w, "height": h, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    let setup = inch_setup(&mut s);
    let mut mill = end_mill("CM1");
    mill["kind"] = json!("chamfer_mill");
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let front = edge_where(&s, |p| (p.z - h).abs() < 1e-9 && p.y.abs() < 1e-9);
    let mut cut = |open: bool| {
        let kind = json!({"kind": "three_axis", "strategy": "chamfer2d", "edges": [front], "width": 0.03 * INCH, "tip_offset": 0.05 * INCH, "open_chain": open});
        let op = add_op_with(&mut s, &setup, "CM1", kind);
        let notes = findings_of(&mut s, &op);
        assert!(!notes.iter().any(|(k, _)| k == "pick_left_out"), "{notes:?}");
        cuts_at(&mut s, &op, h - 0.08 * INCH)
    };
    // The tip runs .05 in off the wall (the tip offset at 45 degrees), .08 in down.
    let one = cut(true);
    assert!(!one.is_empty() && one.iter().all(|p| (p[1] + 0.05 * INCH).abs() < 1e-6), "{one:?}");
    let (lo, hi) = one.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p[0]), hi.max(p[0])));
    assert!(lo.abs() < 1e-6 && (hi - l).abs() < 1e-6, "from end to end of the edge: {lo} {hi}");
    let round = cut(false);
    assert!(round.iter().any(|p| p[1] > w), "the whole loop: {round:?}");
}

/// A 3.25 x 1.00 x .50 in block with two .400 holes through it, each under a .600 countersink
/// opening in the top face, and with `pad` a pad standing that far from the front edge and that high (in).
/// Read back from a STEP that states `uncertainty` mm.
fn countersunk_block(uncertainty: f64, pad: Option<(f64, f64)>) -> (Session, String) {
    countersunk_block_with(uncertainty, pad, &[])
}

/// [`countersunk_block`] with holes of (radius, depth) (in) down its middle too.
fn countersunk_block_with(uncertainty: f64, pad: Option<(f64, f64)>, middle: &[(f64, f64)]) -> (Session, String) {
    let mut s = Session::default();
    let new = |l: f64, w: f64, h: f64, at: [f64; 3]| json!({"length": l * INCH, "width": w * INCH, "height": h * INCH, "corner": at.map(|v| v * INCH)});
    let mut block = new(3.25, 1.0, 0.5, [0.0; 3]);
    block["operation"] = json!("new");
    block["body_name"] = json!("Part");
    run(&mut s, "solid.box", block);
    if let Some((from_edge, height)) = pad {
        let mut pad = new(1.0, 0.2, height, [1.125, from_edge, 0.5]);
        pad["operation"] = json!("join");
        pad["targets"] = json!(["Part"]);
        run(&mut s, "solid.box", pad);
    }
    for x in [0.5, 2.75] {
        let hole = json!({"radius": 0.2 * INCH, "height": 0.6 * INCH, "base": [x * INCH, 0.5 * INCH, -0.05 * INCH], "axis": [0, 0, 1],
            "operation": "cut", "targets": ["Part"]});
        run(&mut s, "solid.cylinder", hole);
        let mouth = json!({"radius": 0.3 * INCH, "top_radius": 0.2 * INCH, "height": 0.1 * INCH, "base": [x * INCH, 0.5 * INCH, 0.5 * INCH],
            "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]});
        run(&mut s, "solid.cone", mouth);
    }
    for (radius, deep) in middle {
        let hole = json!({"radius": radius * INCH, "height": deep * INCH, "base": [1.625 * INCH, 0.5 * INCH, 0.5 * INCH], "axis": [0, 0, -1],
            "operation": "cut", "targets": ["Part"]});
        run(&mut s, "solid.cylinder", hole);
    }
    let text = {
        let st = s.world_state().unwrap();
        solidcraft_kernel::step_export(&[&st.body("Part").unwrap().body], "look-alike").unwrap()
    };
    let key = "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(";
    let from = text.find(key).unwrap() + key.len();
    let to = from + text[from..].find(')').unwrap();
    let dir = tempfile::Builder::new().prefix("solidcraft-countersunk-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap();
    let path = dir.path().join("Part.step");
    std::fs::write(&path, format!("{}{uncertainty:E}{}", &text[..from], &text[to..])).unwrap();
    let mut s = Session::default();
    run(&mut s, "file.insert_step", json!({"path": path.to_string_lossy()}));
    let name = s.world_state().unwrap().bodies[0].name.clone();
    if name != "Part" {
        run(&mut s, "body.rename", json!({"body": name, "name": "Part"}));
    }
    let setup = inch_setup(&mut s);
    let mut mill = end_mill("CM1");
    mill["number"] = json!(2);
    mill["kind"] = json!("chamfer_mill");
    mill["diameter"] = json!(0.25 * INCH);
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    (s, setup)
}

/// George's comparison part 4 (2026-12-23): a .010 chamfer, its tip .040 past, all round the top
/// edge of a part with countersunk holes in that face made no moves at all. The countersinks'
/// boxes reach over the top by the STEP's tolerance, and the section read there is the whole face.
#[test]
fn a_chamfer_round_a_top_face_with_countersunk_holes_is_cut() {
    for uncertainty in [0.001, 0.01, 0.02, 0.05] {
        let (mut s, setup) = countersunk_block(uncertainty, None);
        let top = 0.5 * INCH;
        let front = edge_where(&s, |p| (p.z - top).abs() < 1e-6 && p.y.abs() < 1e-6);
        let kind = json!({"kind": "three_axis", "strategy": "chamfer2d", "edges": [front], "width": 0.01 * INCH, "tip_offset": 0.04 * INCH});
        let op = add_op_with(&mut s, &setup, "CM1", kind);
        let notes = findings_of(&mut s, &op);
        assert!(!notes.iter().any(|(k, _)| k == "part_blocked"), "stated {uncertainty}: {notes:?}");
        // The tip runs .040 out from the walls, all the way round: past all four corners.
        let cuts = cuts_at(&mut s, &op, top - 0.05 * INCH);
        for (axis, at) in [(0, -0.04), (0, 3.29), (1, -0.04), (1, 1.04)] {
            let side = cuts.iter().filter(|p| (p[axis] - at * INCH).abs() < 1e-6).count();
            assert!(side >= 2, "stated {uncertainty}: the side at {at}: {cuts:?}");
        }
    }
}

/// Fusion comparison part 9 (2026-12-24): a .005 chamfer where a .2165 hole meets the floor of a
/// .3937 counterbore, its tip .050 past, was left out whole, though the .250 mill stands .014 off
/// the counterbore's wall. A sloped face on the part opens in the same top face, and the slice
/// just over that face took the counterbore for solid.
#[test]
fn a_chamfer_at_the_foot_of_a_counterbore_is_cut_beside_a_sloped_face() {
    for uncertainty in [0.001, 0.01, 0.02] {
        let (hole, bore, deep) = (0.2165 / 2.0, 0.3937 / 2.0, 0.1969);
        let more = [(hole, 0.6), (bore, deep)];
        let (mut s, setup) = countersunk_block_with(uncertainty, None, &more);
        let floor = (0.5 - deep) * INCH;
        let rim = edge_where(&s, |p| (p.z - floor).abs() < 1e-6 && (p.x - 1.625 * INCH).det_hypot(p.y - 0.5 * INCH) < (hole + 0.01) * INCH);
        let kind = json!({"kind": "three_axis", "strategy": "chamfer2d", "edges": [rim], "width": 0.005 * INCH, "tip_offset": 0.05 * INCH});
        let op = add_op_with(&mut s, &setup, "CM1", kind);
        let notes = findings_of(&mut s, &op);
        assert!(!notes.iter().any(|(k, _)| k == "part_blocked" || k == "part_not_kept"), "stated {uncertainty}: {notes:?}");
        assert!(!cuts_at(&mut s, &op, floor - 0.055 * INCH).is_empty(), "stated {uncertainty}: the hole's edge is cut");
    }
}

/// A real pad on that face still counts. At the top of a .050 high pad the .250 mill is .060 past
/// the edge (.010 wide, 45 degrees up): it clears a pad .100 in, and is kept off one .040 in.
#[test]
fn a_pad_within_reach_of_a_chamfered_edge_keeps_the_tool_off() {
    for (from_edge, meets) in [(0.1, false), (0.04, true)] {
        let (mut s, setup) = countersunk_block(0.01, Some((from_edge, 0.05)));
        let top = 0.5 * INCH;
        let front = edge_where(&s, |p| (p.z - top).abs() < 1e-6 && p.y.abs() < 1e-6);
        let kind = json!({"kind": "three_axis", "strategy": "chamfer2d", "edges": [front], "width": 0.01 * INCH, "tip_offset": 0.04 * INCH});
        let op = add_op_with(&mut s, &setup, "CM1", kind);
        let notes = findings_of(&mut s, &op);
        assert_eq!(notes.iter().any(|(k, _)| k == "part_blocked"), meets, "a pad {from_edge} in: {notes:?}");
        let beside = cuts_at(&mut s, &op, top - 0.05 * INCH);
        assert!(!beside.is_empty(), "the rest of the edge is cut");
    }
}

/// However loose a tolerance the STEP states (.5 mm here), a .030 high step .020 in from the edge,
/// within the mill's reach, still blocks it (Verify Vera). The import holds the body's own tolerance
/// to about .19 mm here.
#[test]
fn a_very_loose_step_does_not_hide_a_step_beside_a_chamfered_edge() {
    let (mut s, setup) = countersunk_block(0.5, Some((0.02, 0.03)));
    let top = 0.5 * INCH;
    let front = edge_where(&s, |p| (p.z - top).abs() < 1e-6 && p.y.abs() < 1e-6);
    let kind = json!({"kind": "three_axis", "strategy": "chamfer2d", "edges": [front], "width": 0.01 * INCH, "tip_offset": 0.04 * INCH});
    let op = add_op_with(&mut s, &setup, "CM1", kind);
    let notes = findings_of(&mut s, &op);
    assert!(notes.iter().any(|(k, _)| k == "part_blocked"), "{notes:?}");
}

/// With Open chain on (Verify Vera, 2026-12-23): a whole hole rim is chamfered from inside the
/// hole, and an edge along the bottom of a modelled chamfer alone is cut past the model there.
#[test]
fn an_open_chain_chamfer_takes_a_hole_rim_and_one_side_of_a_modelled_chamfer() {
    let (mut s, setup) = plate();
    run(&mut s, "solid.chamfer", json!({"edges": [[30, 0, 20], [60, 20, 20], [30, 40, 20], [0, 20, 20]], "distance": 1, "body": "Part"}));
    let mut mill = end_mill("CM1");
    mill["kind"] = json!("chamfer_mill");
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let rim = edge_where(&s, |p| (p.z - 20.0).abs() < 1e-9 && ((p.x - 45.0).hypot(p.y - 20.0) - 3.0).abs() < 1e-6);
    let front = edge_where(&s, |p| p.y.abs() < 1e-9 && (p.z - 19.0).abs() < 1e-9);
    let wall = edge_where(&s, |p| p.x.abs() < 1e-9 && p.y.abs() < 1e-9);
    let (width, tip) = (0.03 * INCH, 0.02 * INCH);
    let kind =
        json!({"kind": "three_axis", "strategy": "chamfer2d", "edges": [rim, front, wall], "width": width, "tip_offset": tip, "open_chain": true});
    let op = add_op_with(&mut s, &setup, "CM1", kind);
    // The upright corner can't be chamfered: left out alone, by name.
    let notes = findings_of(&mut s, &op);
    assert_eq!(notes.iter().filter(|(k, _)| k == "pick_left_out").count(), 1, "{notes:?}");
    let hole = cuts_at(&mut s, &op, 20.0 - width - tip);
    assert!(!hole.is_empty() && hole.iter().all(|p| (p[0] - 45.0).hypot(p[1] - 20.0) < 3.0), "{hole:?}");
    // The modelled 1 mm chamfer and the operation's width past it.
    let side = cuts_at(&mut s, &op, 20.0 - 1.0 - width - tip);
    assert!(!side.is_empty() && side.iter().all(|p| (p[1] + tip).abs() < 1e-6), "{side:?}");
}

/// One edge picked with Open chain off still cuts the whole outline, and says so; every edge of it
/// picked, or Open chain on, says nothing (Integrator Iggy, 2026-12-23).
#[test]
fn a_whole_outline_cut_from_one_picked_edge_is_said() {
    let mut s = Session::default();
    let (l, w) = (3.0 * INCH, 2.0 * INCH);
    run(&mut s, "solid.box", json!({"length": l, "width": w, "height": 0.5 * INCH, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    let setup = inch_setup(&mut s);
    let low = |p: &Vec3| p.z.abs() < 1e-9;
    let sides = [
        edge_where(&s, |p| low(p) && p.y.abs() < 1e-9),
        edge_where(&s, |p| low(p) && (p.x - l).abs() < 1e-9),
        edge_where(&s, |p| low(p) && (p.y - w).abs() < 1e-9),
        edge_where(&s, |p| low(p) && p.x.abs() < 1e-9),
    ];
    let mut said = |edges: &[String], open: bool| {
        let passes = passes(0.5 * INCH, 0.0);
        let op = add_op(
            &mut s,
            &setup,
            json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "passes": passes, "side": "outside", "open_chain": open}),
        );
        let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
        let found: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        found.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("the whole outline is cut")))
    };
    assert!(said(&sides[..1], false));
    assert!(said(&[sides[0].clone(), sides[0].clone(), sides[0].clone(), sides[0].clone()], false), "one edge four times is one edge");
    assert!(!said(&sides, false));
    assert!(!said(&sides[..1], true));
}

/// A part whose round walls came in as two half faces each, as many STEP writers leave them, in
/// an inch design: a 2 x 2 x 1/2 in block with a Ø1/2 in hole through its middle under a
/// countersink from Ø1 in on top down to the hole at 1/4 in. One setup with an end mill.
pub(crate) fn split_walls() -> (Session, String) {
    use solidcraft_kernel::{SplitTool, split_faces, step_export, step_import};
    // Lengths are inches; points are mm.
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "solid.box", json!({"length": 2, "width": 2, "height": 0.5, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 0.25, "height": 0.5, "base": [25.4, 25.4, 0], "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}),
    );
    run(
        &mut s,
        "solid.cone",
        json!({"radius": 0.5, "top_radius": 0.25, "height": 0.25, "base": [25.4, 25.4, 12.7], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    let st = s.world_state().unwrap();
    let whole = &st.body("Part").unwrap().body;
    let round = round_faces(whole);
    assert_eq!(round.len(), 2, "one wall and one cone");
    let along =
        solidcraft_kernel::api::record::Plane { origin: Vec3::new(25.4, 25.4, 0.0), x: Vec3::new(0.0, 1.0, 0.0), y: Vec3::new(0.0, 0.0, 1.0) };
    let halves = split_faces(whole, &round, &SplitTool::Plane(along)).unwrap();
    // Through a STEP file, so the pieces are the file's and no split anyone asked for.
    let text = step_export(&[&halves], "SolidCraft").unwrap();
    assert!(round_faces(&step_import(&text).unwrap().bodies[0].body).len() >= 4, "the file keeps the halves");
    let dir = tempfile::Builder::new().prefix("solidcraft-halves-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap();
    let path = dir.path().join("Part.step");
    std::fs::write(&path, text).unwrap();
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "file.insert_step", json!({"path": path.to_string_lossy()}));
    let name = s.world_state().unwrap().bodies[0].name.clone();
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let setup = run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 50, "part_bodies": [name], "stock_around": {"side": 0.1, "top": 0.0, "bottom": 0.0}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    (s, setup)
}

fn round_faces(b: &Body) -> Vec<usize> {
    (0..b.face_count())
        .filter(|i| matches!(solidcraft_kernel::face_surface(b, *i), Some(FaceSurface::Cylinder { .. } | FaceSurface::Cone { .. })))
        .collect()
}

/// The pieces of [`split_walls`]' hole wall, or of its cone, by name.
pub(crate) fn split_pieces(s: &Session, cone: bool) -> Vec<String> {
    let st = s.world_state().unwrap();
    let b = &st.bodies[0];
    let names = solidcraft_doc::naming::face_names(b);
    round_faces(&b.body)
        .into_iter()
        .filter(|i| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Cone { .. })) == cone)
        .map(|i| format_geometry_ref(&b.name, &names[i]))
        .collect()
}

/// A hole whose wall is two half faces is one hole, whichever half is named, or both: drilled,
/// thread milled, bored and measured once, all the way round (Iggy, 2026-12-22, from SurfCAM
/// comparison parts).
#[test]
fn a_hole_in_two_half_faces_is_one_whole_hole() {
    let (s, _) = split_walls();
    let halves = split_pieces(&s, false);
    assert!(halves.len() >= 2, "{halves:?}");
    let st = s.world_state().unwrap();
    let su = &s.doc.manufacture.setups[0];
    let frame = Frame::of_wcs(&su.wcs).unwrap();
    let tool: Tool = serde_json::from_value(end_mill("T1")).unwrap();
    let read = |kind: Value| {
        let strategy: Strategy = serde_json::from_value(kind).unwrap();
        let (g, _, left) = geometry(&st, su, &frame, &strategy, &tool).unwrap();
        assert!(left.is_empty(), "{left:?}");
        g
    };
    for named in [&halves[..1], &halves[1..2], &halves[..]] {
        let drill = read(json!({"strategy": "drill", "holes": named, "cycle": {"cycle": "drill", "dwell_s": 0.0}}));
        assert_eq!(drill.holes.len(), 1, "{named:?}: {:?}", drill.holes);
        assert!((drill.holes[0].depth - 6.35).abs() < 1e-6, "{:?}", drill.holes[0]);
        // A chamfering drill is sized at the cone's top: still one hole, 1/2 in deep.
        let chamfer =
            read(json!({"strategy": "drill", "holes": named, "cycle": {"cycle": "drill", "dwell_s": 0.0}, "chamfer": {"by": "width", "width": 0.5}}));
        assert_eq!(chamfer.holes.len(), 1, "{named:?}: {:?}", chamfer.holes);
        assert!((chamfer.holes[0].depth - 12.7).abs() < 1e-6, "{:?}", chamfer.holes[0]);
        let thread = read(json!({"strategy": "thread_mill", "holes": named, "internal": true, "pitch": 1.0}));
        assert_eq!(thread.threads.len(), 1, "{named:?}: {:?}", thread.threads);
        let bore = read(json!({"strategy": "bore", "holes": named, "internal": true, "passes": passes(12.7, 0.0)}));
        assert_eq!((bore.bores.len(), bore.wall_loops.len()), (1, 0), "{named:?}: {:?}", bore.bores);
        let probe = read(json!({"strategy": "probe", "probe": "bore", "target": named}));
        assert_eq!(probe.probe_targets.len(), 1, "{named:?}: {:?}", probe.probe_targets);
        assert!(bore.bores[0].full && (bore.bores[0].diameter - 12.7).abs() < 1e-6, "{:?}", bore.bores[0]);
    }
}

/// A countersink whose cone is two half faces is one bore, whichever half is named, or both. It is
/// its own bore beside a hole of its small end's size, and beside a counterbore of its big end's
/// (Verify Vera).
#[test]
fn a_countersink_in_two_half_faces_is_bored_once_and_apart_from_its_hole() {
    const IN: f64 = 25.4;
    let tool: Tool = serde_json::from_value(end_mill("T1")).unwrap();
    let read = |s: &Session, named: &[String]| {
        let st = s.world_state().unwrap();
        let su = &s.doc.manufacture.setups[0];
        let own = each_to_its_own(passes(IN, 0.0));
        let strategy: Strategy = serde_json::from_value(json!({"strategy": "bore", "holes": named, "internal": true, "passes": own})).unwrap();
        let (g, _, left) = geometry(&st, su, &Frame::of_wcs(&su.wcs).unwrap(), &strategy, &tool).unwrap();
        assert!(left.is_empty() && g.wall_loops.is_empty(), "{named:?}: {left:?}");
        assert!(g.bores.iter().all(|b| b.full), "{named:?}: {:?}", g.bores);
        g.bores
    };
    // Each cone's big end, small end and height, in inches.
    let cones = |bores: &[solidcraft_cam_toolpath::bore::BoreHole]| -> Vec<[f64; 3]> {
        bores.iter().filter_map(|b| b.cone.as_ref()).map(|c| [c.top_diameter / IN, c.bottom_diameter / IN, (c.top - c.bottom) / IN]).collect()
    };
    let near = |got: &[[f64; 3]], want: [f64; 3]| got.len() == 1 && got[0].iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6);

    let (s, _) = split_walls();
    let (hole, cone) = (split_pieces(&s, false), split_pieces(&s, true));
    assert!(hole.len() >= 2 && cone.len() >= 2, "{hole:?} {cone:?}");
    for named in [&cone[..1], &cone[1..2], &cone[..]] {
        let bores = read(&s, named);
        assert!(bores.len() == 1 && near(&cones(&bores), [1.0, 0.5, 0.25]), "{named:?}: {bores:?}");
    }
    let bores = read(&s, &[hole, cone].concat());
    assert!(bores.len() == 2 && near(&cones(&bores), [1.0, 0.5, 0.25]), "{bores:?}");

    // A .5 in counterbore whose floor is a cone from .5 in down to the .266 in hole.
    let (mut s, _, _, _) = counterbored_inch_plate();
    run(
        &mut s,
        "solid.cone",
        json!({"radius": 0.25, "top_radius": 0.133, "height": 0.117, "base": [IN, IN, 0.704 * IN], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    let wall = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 0.25 * IN).abs() < 1e-6));
    let cone = face_named(&s, |f| matches!(f, FaceSurface::Cone { .. }));
    for named in [[wall.clone(), cone.clone()], [cone, wall]] {
        let bores = read(&s, &named);
        assert!(bores.len() == 2 && near(&cones(&bores), [0.5, 0.266, 0.117]), "{named:?}: {bores:?}");
    }
}

/// Only pieces of one surface go together: a fillet running into another fillet, and a wall
/// under a cone, each stand for themselves.
#[test]
fn a_round_face_beside_a_different_round_is_not_taken_with_it() {
    use crate::cmd::manufacture_plane::whole_round_faces;
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "solid.box", json!({"length": 2, "width": 2, "height": 0.5, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    // Two upright corners at 1/4 in, then the top edge between them at 1/8 in: three rounds meet.
    run(&mut s, "solid.fillet", json!({"edges": [[0, 0, 6.35], [50.8, 0, 6.35]], "radius": 0.25, "body": "Part"}));
    run(&mut s, "solid.fillet", json!({"edges": [[25.4, 0, 12.7]], "radius": 0.125, "body": "Part"}));
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let round: Vec<usize> =
        (0..b.body.face_count()).filter(|i| !matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Plane { .. }))).collect();
    assert!(round.len() >= 3, "{round:?}");
    for f in round {
        assert_eq!(whole_round_faces(b, &[f]), vec![f]);
    }
    let (s, _) = split_walls();
    let st = s.world_state().unwrap();
    let b = &st.bodies[0];
    for f in round_faces(&b.body) {
        let kind = |i: usize| matches!(solidcraft_kernel::face_surface(&b.body, i), Some(FaceSurface::Cone { .. }));
        let pieces = whole_round_faces(b, &[f]);
        assert!(pieces.len() >= 2 && pieces.iter().all(|p| kind(*p) == kind(f)), "{f}: {pieces:?}");
    }
    // The table read once for the body says of each face what asking about it alone does.
    let table = b.face_pieces();
    assert_eq!(table.len(), b.body.face_count());
    for (f, pieces) in table.iter().enumerate() {
        let mut alone = solidcraft_kernel::with_same_surface(&b.body, &[f]);
        alone.sort_unstable();
        assert_eq!(*pieces, alone, "face {f}");
    }
}

/// How long reading 208 split holes takes, and how much of it finding the halves is: asked of the
/// body once (as now), and once a hole (as it first was).
#[test]
#[ignore = "a timing, run by hand"]
fn time_drilling_a_plate_of_split_holes() {
    use solidcraft_kernel::api::record::Plane;
    use solidcraft_kernel::{SplitTool, extrude, split_faces, step_export};
    let (nx, ny, pitch) = (16, 13, 12.7);
    let side = |n: i32| f64::from(n + 1) * pitch;
    let at = |n: i32| f64::from(n + 1) * pitch;
    let corners = [Vec2::new(0.0, 0.0), Vec2::new(side(nx), 0.0), Vec2::new(side(nx), side(ny)), Vec2::new(0.0, side(ny))];
    let holes = (0..nx).flat_map(|i| (0..ny).map(move |j| Loop2::circle(Vec2::new(at(i), at(j)), 3.175))).collect();
    let mut plate = extrude(&Plane::XY, &[Region2 { outer: Loop2::polygon(&corners), holes }], 0.0, 12.7).unwrap().pop().unwrap();
    for j in 0..ny {
        let row: Vec<usize> = round_faces(&plate)
            .into_iter()
            .filter(|f| {
                matches!(solidcraft_kernel::face_surface(&plate, *f), Some(FaceSurface::Cylinder { origin, .. }) if (origin.y - at(j)).abs() < 1e-6)
            })
            .collect();
        let along = Plane { origin: Vec3::new(0.0, at(j), 0.0), x: Vec3::new(1.0, 0.0, 0.0), y: Vec3::new(0.0, 0.0, 1.0) };
        plate = split_faces(&plate, &row, &SplitTool::Plane(along)).unwrap();
    }
    let dir = tempfile::Builder::new().prefix("solidcraft-plate-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap();
    let path = dir.path().join("Plate.step");
    std::fs::write(&path, step_export(&[&plate], "SolidCraft").unwrap()).unwrap();
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "file.insert_step", json!({"path": path.to_string_lossy()}));
    let name = s.world_state().unwrap().bodies[0].name.clone();
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    run(&mut s, "cam.setup.create", json!({"part_bodies": [name], "stock_around": {"side": 0.1, "top": 0.0, "bottom": 0.0}}));
    let halves = split_pieces(&s, false);
    let st = s.world_state().unwrap();
    let su = &s.doc.manufacture.setups[0];
    let frame = Frame::of_wcs(&su.wcs).unwrap();
    let tool: Tool = serde_json::from_value(end_mill("T1")).unwrap();
    let b = &st.bodies[0];
    let timed = |what: &str, f: &dyn Fn() -> usize| {
        let t = std::time::Instant::now();
        let n = f();
        eprintln!("{what}: {:.3} s ({n})", t.elapsed().as_secs_f64());
    };
    let faces = round_faces(&b.body);
    timed("the halves, once a body", &|| b.face_pieces().len());
    timed("the halves, once a hole", &|| faces.iter().map(|f| solidcraft_kernel::with_same_surface(&b.body, &[*f]).len()).sum());
    timed("the halves of every face, from the table", &|| {
        faces.iter().map(|f| crate::cmd::manufacture_plane::whole_round_faces(b, &[*f]).len()).sum()
    });
    let mut one = Vec::new();
    for f in &faces {
        if crate::cmd::manufacture_plane::whole_round_faces(b, &[*f]).iter().min() == Some(f) {
            one.push(halves[faces.iter().position(|g| g == f).unwrap()].clone());
        }
    }
    for (what, holes) in [("one half of each", &one), ("both halves of each", &halves)] {
        let strategy: Strategy =
            serde_json::from_value(json!({"strategy": "drill", "holes": holes, "cycle": {"cycle": "drill", "dwell_s": 0.0}})).unwrap();
        timed(&format!("Drill's holes, {what} named"), &|| geometry(&st, su, &frame, &strategy, &tool).unwrap().0.holes.len());
    }
}

/// A height the kernel refuses is closed in on from the ones that read, and a stretch still
/// unread is handed back: George's comparison part 8 (2026-12-23) has a fillet no section reads
/// in the lowest .011 in of, and the cutter went .0036 in into it there.
#[test]
fn a_height_that_does_not_read_is_closed_in_on() {
    const IN: f64 = 25.4;
    let at: Vec<f64> = [0.0, 0.01, 0.02, 0.04].iter().map(|h| h * IN).collect();
    let from = |low: f64, high: f64| move |z: f64| if z > low * IN && z < high * IN { Err("refused".to_string()) } else { Ok(()) };
    // The lowest reads are refused: the first good one comes down to .0002 in over them.
    let (good, gaps) = super::read_close(&at, from(-1.0, 0.0108)).expect("reads");
    assert!((0.0108..=0.0110).contains(&(good[0].0 / IN)), "{good:?}");
    assert!(good.windows(2).all(|w| w[0].0 < w[1].0), "{good:?}");
    assert_eq!(gaps.len(), 1);
    assert!(gaps[0].0.abs() < 1e-12 && gaps[0].1 == good[0].0, "{gaps:?}");
    // One height alone is read right beside, on both sides, with nothing to say.
    let (good, gaps) = super::read_close(&at, from(0.0098, 0.0102)).expect("reads");
    assert!(gaps.is_empty(), "{gaps:?}");
    assert!(good.iter().any(|(z, ())| (0.0096..=0.0098).contains(&(z / IN))), "{good:?}");
    assert!(good.iter().any(|(z, ())| (0.0102..=0.0104).contains(&(z / IN))), "{good:?}");
    // The highest refused.
    let (good, gaps) = super::read_close(&at, from(0.03, 1.0)).expect("reads");
    assert!((0.0298..=0.03).contains(&(good[good.len() - 1].0 / IN)), "{good:?}");
    assert_eq!(gaps.len(), 1);
    // Refused at two heights a little apart: what lies between them is read, not left out.
    let two = |z: f64| if [0.01, 0.0125].iter().any(|h| (z / IN - h).abs() < 1e-4) { Err("refused".to_string()) } else { Ok(()) };
    let (good, gaps) = super::read_close(&at, two).expect("reads");
    assert!(gaps.is_empty(), "{gaps:?}");
    assert!(good.iter().any(|(z, ())| (0.0105..=0.012).contains(&(z / IN))), "{good:?}");
    // None reads: the refusal itself.
    assert_eq!(super::read_close(&at, from(-1.0, 1.0)).map(|_| ()), Err("refused".to_string()));
}

/// Comparison part 8's fillet (George, 2026-12-23), in mm: its floor's height, the fillet's
/// radius, how far it reaches out from the middle at the floor, and the side walls' distance.
const RING: (f64, f64, f64, f64) = (0.236 * 25.4, 0.0787 * 25.4, 0.3937 * 25.4, 0.3538 * 25.4);

/// A boss on a 1 in round base with a ring fillet between them, both cut by two flat side walls.
/// The fillet's edge on each wall climbs from the floor to .0108 in over it.
fn ring_fillet_cut_by_walls() -> Body {
    use solidcraft_kernel_api::{BoolOp, Vec3};
    const IN: f64 = 25.4;
    let (floor, r, major, wall) = RING;
    let up = Vec3::new(0.0, 0.0, 1.0);
    let zero = Vec3::new(0.0, 0.0, 0.0);
    let base = solidcraft_kernel::cylinder(zero, up, 0.5 * IN, floor).unwrap();
    let boss = solidcraft_kernel::cylinder(zero, up, major - r, IN).unwrap();
    let b = solidcraft_kernel::boolean(&base, &boss, BoolOp::Union).unwrap().unwrap();
    let b = solidcraft_kernel::fillet(&b, &[Vec3::new(major - r, 0.0, floor)], r).unwrap();
    let between = solidcraft_kernel::box_solid(Vec3::new(-IN, -wall, -1.0), Vec3::new(IN, wall, 2.0 * IN)).unwrap();
    solidcraft_kernel::boolean(&b, &between, BoolOp::Intersect).unwrap().unwrap()
}

/// How far the ring fillet reaches from the middle, `h` mm up from its floor.
fn ring_reach(h: f64) -> f64 {
    let (_, r, major, _) = RING;
    major - (r * r - (r - h).max(0.0) * (r - h).max(0.0)).sqrt()
}

/// A section crossing the fillet's edge on a side wall did not close, so the cutter was not kept
/// off the lowest of the fillet. Read as modelled, and from STEP files stating .001 and .01 mm.
#[test]
fn a_fillet_cut_by_side_walls_is_read_down_to_its_floor() {
    use solidcraft_math::prelude::*;
    const IN: f64 = 25.4;
    let floor = RING.0;
    let native = ring_fillet_cut_by_walls();
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let modelled = solidcraft_doc::ModelBody::new("Part".into(), native.clone(), 0);
    // The cause, as the kernel stands: refused .004 in up, where the plane crosses that edge.
    let plain = resolve::section_regions(&Solidcore, &native, &frame.plane_at(floor + 0.00402 * IN).unwrap());
    assert!(plain.unwrap_err().to_string().contains("does not close"));
    for (what, part) in [("modelled", modelled), (".001 mm STEP", through_step(&native, 0.001)), (".01 mm STEP", through_step(&native, 0.01))] {
        let (sections, unread) = standing_over(&frame, &part, floor, 0.03 * IN).unwrap();
        let mut low = f64::INFINITY;
        for s in sections.iter().filter(|s| s.bottom < floor + 0.03 * IN) {
            low = low.min(s.bottom - floor);
            let far = s.regions.iter().flat_map(|r| &r.outer.segs).map(|g| g.start().length().max(g.mid().length())).fold(0.0, f64::max);
            assert!((far - ring_reach(s.bottom - floor)).abs() < 0.0002 * IN, "{what}: {far} at {}", s.bottom - floor);
        }
        assert!(low < 0.0009 * IN, "{what}: the lowest read is {} in up", low / IN);
        assert!(unread.is_empty(), "{what}: {unread:?}");
    }
}

/// The same part cut: a .500 end mill with a .030 corner round one side's floor. The pass ends
/// where it meets the boss, and there it went .0036 in into the fillet.
#[test]
fn a_contour_stops_clear_of_a_fillet_cut_by_side_walls() {
    const IN: f64 = 25.4;
    let (floor, _, _, wall) = RING;
    let path = std::env::temp_dir().join(format!("solidcraft-ring-fillet-{}.step", std::process::id()));
    std::fs::write(&path, step_stating(&ring_fillet_cut_by_walls(), 0.01)).unwrap();
    let mut s = Session::default();
    run(&mut s, "file.insert_step", json!({"path": path.to_string_lossy()}));
    let _ = std::fs::remove_file(&path);
    let (name, edge) = {
        let st = s.world_state().unwrap();
        let part = &st.bodies[0];
        let names = solidcraft_doc::naming::edge_names(part);
        let on = |p: &Vec3| p.x > 0.0 && (p.z - floor).abs() < 1e-3 && (p.x.hypot(p.y) - 0.5 * IN).abs() < 1e-3;
        let i = part.body.edge_faces_and_points().iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(on)).expect("the floor's outside edge");
        (part.name.clone(), format_geometry_ref(&part.name, &names[i]))
    };
    let (r, corner) = (0.25 * IN, 0.03 * IN);
    let mut mill = end_mill("T2");
    for (k, v) in [("diameter", 2.0 * r), ("corner_radius", corner), ("shaft_diameter", 2.0 * r), ("flute_length", 1.25 * IN)] {
        mill[k] = json!(v);
    }
    for (k, v) in [("shoulder_length", 1.4), ("body_length", 1.6), ("overall_length", 3.0)] {
        mill[k] = json!(v * IN);
    }
    mill["kind"] = json!("bull_nose_end_mill");
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let setup = run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 10, "part_bodies": [name], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let mut passes = passes(IN, floor);
    passes["stepdown"] = json!(2.0 * IN);
    let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes, "side": "outside"});
    let op = add_op_with(&mut s, &setup, "T2", kind);
    let found = findings_of(&mut s, &op);
    assert!(!found.iter().any(|(k, _)| k == "part_not_kept"), "{found:?}");
    let moves = moves_of(&mut s, &op);
    // How deep the corner is into the boss, tried up its height at points along every cut.
    let mut deepest = f64::NEG_INFINITY;
    let mut at = [0.0; 3];
    for pair in moves.windows(2) {
        let (from, m) = (pair[0].to, &pair[1]);
        let cut = matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. });
        if !cut || (from[2] - floor).abs() > 1e-6 || (m.to[2] - floor).abs() > 1e-6 {
            continue;
        }
        for k in 0..=200 {
            let t = f64::from(k) / 200.0;
            let [x, y] = match &m.kind {
                MoveKind::Arc { center, normal, ccw } => {
                    let (dx, dy) = (from[0] - center[0], from[1] - center[1]);
                    let start = dy.atan2(dx);
                    let end = (m.to[1] - center[1]).atan2(m.to[0] - center[0]);
                    let left = *ccw == (normal[2] > 0.0);
                    let turn = if left { (end - start).rem_euclid(std::f64::consts::TAU) } else { -(start - end).rem_euclid(std::f64::consts::TAU) };
                    let a = start + turn * t;
                    [center[0] + dx.hypot(dy) * a.cos(), center[1] + dx.hypot(dy) * a.sin()]
                }
                _ => [from[0] + (m.to[0] - from[0]) * t, from[1] + (m.to[1] - from[1]) * t],
            };
            for j in 0..=60 {
                let h = corner * f64::from(j) / 60.0;
                let cutter = r - corner + (corner * corner - (corner - h) * (corner - h)).sqrt();
                // The boss there: a disc of the fillet's reach between the walls.
                let reach = ring_reach(h);
                let off = if y.abs() <= wall * x.hypot(y) / reach || reach <= wall {
                    x.hypot(y) - reach
                } else {
                    let half = (reach * reach - wall * wall).sqrt();
                    (x.abs() - half).max(0.0).hypot(y.abs() - wall)
                };
                if cutter - off > deepest {
                    deepest = cutter - off;
                    at = [x, y, h];
                }
            }
        }
    }
    assert!(deepest > -0.01 * IN, "the pass runs up to the boss: {} in at {at:?}", deepest / IN);
    // A touch of .0004 in is let through by design (`PART_TOUCH`).
    assert!(deepest < 0.0006 * IN, "{} in into the fillet at {at:?}", deepest / IN);
}

/// The view asks for the current and the out-of-date toolpaths on every repaint. A toolpath that is
/// out of date, or was made for an open form's older values, has its operation's key worked out once
/// per revision of the design: each key reads the vises' model files (2026-12-23: the window stood
/// still while a form was open).
#[test]
fn toolpaths_out_of_date_have_their_key_worked_out_once_per_revision_not_every_repaint() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let saved = s.doc.manufacture.find_operation(&op).map(|(si, oi)| s.doc.manufacture.setups[si].operations[oi].clone()).unwrap();
    // Two values typed in an open form, each made and kept, and then a saved change.
    for feed in [1100.0, 1150.0] {
        let mut draft = saved.clone();
        draft.cutting_feed = feed;
        assert!(begin_generate_draft(&s, &setup, &draft).unwrap().run(&AtomicBool::new(false), &|_, _| {}).answer.is_ok());
    }
    run(&mut s, "cam.operation.update", json!({"operation": op, "cutting_feed": 1200.0}));
    let worked_out = || KEYS_WORKED_OUT.with(std::cell::Cell::get);
    let before = worked_out();
    for _ in 0..20 {
        assert!(shown_toolpaths(&s).is_empty());
        assert_eq!(out_of_date_toolpaths(&s).len(), 1);
    }
    assert_eq!(worked_out() - before, 1, "one operation, one revision");
    // A new revision is looked at afresh: back to the first value, its toolpath is current again.
    run(&mut s, "cam.operation.update", json!({"operation": op, "cutting_feed": saved.cutting_feed}));
    assert_eq!(shown_toolpaths(&s).len(), 1);
    assert!(out_of_date_toolpaths(&s).is_empty());
    // So is another fixture library folder.
    let before = worked_out();
    s.cam_fixture_folder = Some("a-folder-that-is-not-there".into());
    let _ = (shown_toolpaths(&s), shown_toolpaths(&s));
    assert_eq!(worked_out() - before, 1);
}

/// Low on memory, only what is quick to do without goes: an open form's older tries. The design's
/// toolpaths and the form's newest stay, and are taken again, not made again.
#[test]
fn letting_go_of_what_is_kept_leaves_every_toolpath_in_use() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let saved = s.doc.manufacture.find_operation(&op).map(|(si, oi)| s.doc.manufacture.setups[si].operations[oi].clone()).unwrap();
    let draft = |feed: f64| Operation { id: NEW_OPERATION.into(), cutting_feed: feed, ..saved.clone() };
    for feed in [1100.0, 1150.0] {
        assert!(begin_generate_draft(&s, &setup, &draft(feed)).unwrap().run(&AtomicBool::new(false), &|_, _| {}).answer.is_ok());
    }
    assert!(shown_draft(&s, &setup, &draft(1100.0)).is_some());
    let_go_of_kept(Some(s.uid), true);
    assert_eq!(shown_toolpaths(&s).len(), 1, "the design's own");
    assert!(shown_draft(&s, &setup, &draft(1100.0)).is_none(), "an older try");
    assert!(shown_draft(&s, &setup, &draft(1150.0)).is_some(), "the form's newest");
}

/// Short of memory, a design's newest in-process stock stays: every value typed in a form reads it
/// again, and cutting it again would take more memory than keeping it. Nearly out, it goes too.
#[test]
fn low_on_memory_the_newest_stock_stays_until_there_is_nearly_none_left() {
    let (mut s, setup) = boss();
    let first = add_op(&mut s, &setup, boss_rough(false));
    let rest = add_op(&mut s, &setup, boss_rough(true));
    run(&mut s, "cam.operation.generate", json!({"operation": rest}));
    let mut shallow = boss_rough(false);
    shallow["passes"]["bottom"] = json!(14.0);
    run(&mut s, "cam.operation.update", json!({"operation": first, "kind": shallow}));
    run(&mut s, "cam.operation.generate", json!({"operation": rest}));
    let kept = |s: &Session| stocks().iter().filter(|e| e.session == s.uid).map(|e| Arc::as_ptr(&e.ends) as usize).collect::<Vec<_>>();
    let two = kept(&s);
    assert_eq!(two.len(), 2);
    let_go_of_kept(Some(s.uid), false);
    assert_eq!(kept(&s), two[1..], "the newest stays");
    // The next value tried is made on it: kept, nothing simulated.
    run(&mut s, "cam.operation.update", json!({"operation": rest, "cutting_feed": 900.0}));
    assert_eq!(run(&mut s, "cam.operation.generate", json!({"operation": rest}))["generated"][0]["reused"], json!(false));
    assert_eq!(kept(&s), two[1..]);
    let_go_of_kept(Some(s.uid), true);
    assert!(kept(&s).is_empty(), "nearly out of memory, none");
}

/// A new operation's form cancelled over other operations finds none it was saved as without
/// working out a single key: each reads the vises' model files, on the window's thread.
#[test]
fn a_form_closed_without_saving_works_out_no_key() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let kind = json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)});
    let ops: Vec<String> = (0..3).map(|_| add_op(&mut s, &setup, kind.clone())).collect();
    let saved = s.doc.manufacture.find_operation(&ops[2]).map(|(si, oi)| s.doc.manufacture.setups[si].operations[oi].clone()).unwrap();
    let draft = Operation { id: NEW_OPERATION.into(), name: String::new(), cutting_feed: saved.cutting_feed + 100.0, ..saved.clone() };
    let before = KEYS_WORKED_OUT.with(std::cell::Cell::get);
    assert_eq!(saved_as(&s, &setup, &draft), None);
    assert_eq!(saved_as(&s, &setup, &Operation { cutting_feed: 1.0, ..saved.clone() }), None, "an edited one, cancelled");
    assert_eq!(KEYS_WORKED_OUT.with(std::cell::Cell::get), before);
    // Saved as it stood: the newest that is the same.
    let same = Operation { cutting_feed: saved.cutting_feed, ..draft };
    assert_eq!(saved_as(&s, &setup, &same), Some(ops[2].clone()));
}

/// An early operation edited: the ones after it keep their toolpaths where the stock they read
/// answers as it did (a drill away from the change, a rest roughing above it), a 3D finishing
/// pass has only its feeding down done again, and whatever was kept is, findings and all, the
/// toolpath made from nothing, on one core and on four.
#[test]
fn a_toolpath_kept_through_an_early_change_is_the_one_made_from_nothing() {
    let (mut s, setup) = boss();
    for (at, radius) in [([5.0, 25.0], 4.0), ([25.0, 5.0], 2.0)] {
        let hole = json!({"radius": radius, "height": 10, "base": [at[0], at[1], 0], "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]});
        run(&mut s, "solid.cylinder", hole);
    }
    let wall = |s: &Session, r: f64| face_named(s, move |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - r).abs() < 1e-6));
    let (far, near) = (wall(&s, 4.0), wall(&s, 2.0));
    let top = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 16.0).abs() < 1e-9));
    let mut tools = [tool_of("wide", 7, "drill", 5.0), tool_of("narrow", 8, "drill", 4.0), tool_of("small", 9, "flat_end_mill", 4.0)];
    for t in &mut tools[..2] {
        t["tip_angle"] = json!(118.0_f64.to_radians());
    }
    run(&mut s, "cam.tools.add", json!({"tools": tools}));
    let drill = |hole: &str| json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}});
    let bore = |bottom: f64| {
        json!({"kind": "three_axis", "strategy": "bore", "holes": [far], "internal": true, "passes": {"top": 17.0, "bottom": bottom, "stepdown": 2.0,
            "stepover": 1.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0, "clearance_height": 30.0, "retract_height": 22.0,
            "ramp_angle": null, "lead_radius": 0.0}})
    };
    let finish = |strategy: &str| {
        let mut k = boss_rough(false);
        for key in ["optimal_load", "rest"] {
            k.as_object_mut().unwrap().remove(key);
        }
        k["strategy"] = json!(strategy);
        k["passes"]["stepover"] = json!(2.0);
        k["passes"]["bottom"] = json!(10.0);
        match strategy {
            "parallel3d" => k["angle"] = json!(0.0),
            "steep_shallow3d" => k["slope"] = json!(30f64.to_radians()),
            "flow3d" | "blend3d" => k["faces"] = json!([top]),
            _ => {}
        }
        k
    };
    let mut rough = boss_rough(false);
    rough["passes"]["bottom"] = json!(14.0);
    // Nothing picked, so nothing is made: the ones after it that read the stock name it.
    let nothing = json!({"kind": "three_axis", "strategy": "adaptive2d", "faces": [], "optimal_load": 1.0,
        "passes": boss_rough(false)["passes"].clone()});
    let unmade = add_op(&mut s, &setup, nothing);
    let wide = add_op_with(&mut s, &setup, "wide", drill(&far));
    let deep = add_op_with(&mut s, &setup, "small", bore(6.0));
    let first = add_op(&mut s, &setup, rough);
    let drilled = add_op_with(&mut s, &setup, "narrow", drill(&near));
    let rest = add_op_with(&mut s, &setup, "small", boss_rough(true));
    let parallel = add_op(&mut s, &setup, finish("parallel3d"));
    let contour = add_op(&mut s, &setup, finish("contour3d"));
    let [steep, flow, blend] = ["steep_shallow3d", "flow3d", "blend3d"].map(|k| add_op(&mut s, &setup, finish(k)));
    let all = [&unmade, &wide, &deep, &first, &drilled, &rest, &parallel, &contour, &steep, &flow, &blend].map(Clone::clone);

    // The toolpaths the design has now, and those the finishing ones were fed from.
    let made = |s: &mut Session| {
        // Each is read right after it is made: the store is every test's, and full of others'
        // toolpaths it drops the oldest.
        let mut now = Vec::new();
        for op in &all {
            run(s, "cam.operation.generate", json!({"operation": op}));
            let key = key_of(s, op).unwrap().0;
            let kept = store();
            // Not the one made last: a change put back takes the toolpath made before it again.
            let Some(e) = kept.iter().rev().find(|e| e.session == s.uid && e.operation == *op && e.key == key) else {
                panic!("{op}, just made, is not among the {} toolpaths kept, {} of them this design's", kept.len(), kept.iter().filter(|e| e.session == s.uid).count());
            };
            now.push((e.raw.clone(), e.unfed.clone()));
        }
        now
    };
    let fresh = |s: &mut Session, was: &[(Arc<Toolpath>, Option<Arc<Unfed>>)], what: &str| {
        for cores in [1, 4] {
            let mut again = s.scratch();
            again.uid = u64::MAX - cores as u64;
            store().retain(|e| e.session != again.uid);
            stocks().retain(|e| e.session != again.uid);
            let scratch = solidcraft_cam_par::with_threads(cores, || made(&mut again));
            for ((op, a), b) in all.iter().zip(was).zip(&scratch) {
                assert!(*a.0 == *b.0, "{what}: {op} on {cores} cores is not the toolpath made from nothing");
            }
        }
    };
    let kept = |a: &(Arc<Toolpath>, Option<Arc<Unfed>>), b: &(Arc<Toolpath>, Option<Arc<Unfed>>)| Arc::ptr_eq(&a.0, &b.0);
    let only_fed = |a: &(Arc<Toolpath>, Option<Arc<Unfed>>), b: &(Arc<Toolpath>, Option<Arc<Unfed>>)| {
        a.1.as_ref().zip(b.1.as_ref()).is_some_and(|(a, b)| Arc::ptr_eq(a, b))
    };
    let (d, r, finishers) = (4, 5, 6..11);
    let every = || [d, r].into_iter().chain(finishers.clone());

    let one = made(&mut s);
    assert!(every().all(|i| !one[i].0.moves.is_empty()));
    fresh(&mut s, &one, "as first made");

    // Another feed: the same stock, everything after it kept.
    run(&mut s, "cam.operation.update", json!({"operation": deep, "cutting_feed": 321.0}));
    let fed = made(&mut s);
    assert!(every().all(|i| kept(&one[i], &fed[i])), "a feed leaves the same stock");
    fresh(&mut s, &fed, "another feed");

    // Deeper, away from the drill and under all the rest roughing reads.
    run(&mut s, "cam.operation.update", json!({"operation": deep, "kind": bore(3.0)}));
    let deeper = made(&mut s);
    assert!(kept(&fed[d], &deeper[d]), "the drill's own hole is as it was");
    assert!(kept(&fed[r], &deeper[r]), "the rest roughing's levels are as they were");
    assert!(finishers.clone().all(|i| only_fed(&fed[i], &deeper[i])), "the finishing passes are only fed again");
    fresh(&mut s, &deeper, "bored deeper");

    // A wider drill on the very same path: more is cut, still away from the other hole.
    Arc::make_mut(&mut s.doc_mut().manufacture).tools.iter_mut().filter(|t| t.id == "wide").for_each(|t| {
        t.diameter = 7.5;
        t.shaft_diameter = 7.5;
    });
    let wider = made(&mut s);
    assert!(kept(&deeper[d], &wider[d]));
    fresh(&mut s, &wider, "a wider drill");

    // Over the other hole: its drill has less to go through now, and is made again.
    run(&mut s, "cam.operation.update", json!({"operation": wide, "kind": drill(&near)}));
    let moved = made(&mut s);
    assert!(*moved[d].0 != *wider[d].0, "the drill starts down the hole already there");
    fresh(&mut s, &moved, "the wide drill over the other hole");
    // And run after it: the hole is whole again when it comes.
    run(&mut s, "cam.operation.move", json!({"operation": wide}));
    let after = made(&mut s);
    assert!(*after[d].0 != *moved[d].0, "the order counts");
    fresh(&mut s, &after, "in another order");
    run(&mut s, "cam.operation.move", json!({"operation": wide, "before": deep}));
    run(&mut s, "cam.operation.update", json!({"operation": wide, "kind": drill(&far)}));
    let put_back = made(&mut s);
    assert!(every().all(|i| *put_back[i].0 == *wider[i].0), "put back as it was");

    // The operation nothing could be made for renamed: those that name it name it as it is now.
    run(&mut s, "cam.operation.update", json!({"operation": unmade, "name": "Another name"}));
    let renamed = made(&mut s);
    let names = |t: &Toolpath| t.findings.iter().any(|f| matches!(&f.kind, FindingKind::RestSkipped { operation, .. } if operation == "Another name"));
    assert!(every().all(|i| names(&renamed[i].0)));
    fresh(&mut s, &renamed, "renamed");

    // The roughing switched off: material stands over the drill again.
    let switch = |s: &mut Session, off: bool| run(s, "cam.operation.update", json!({"operation": first, "suppressed": off}));
    let off = |s: &mut Session| {
        switch(s, true);
        run(s, "cam.operation.generate", json!({"setup": setup}));
        store().iter().rev().find(|e| e.session == s.uid && e.operation == drilled).unwrap().raw.clone()
    };
    let over = off(&mut s);
    let start = |t: &Toolpath| t.moves.iter().find_map(|m| if let MoveKind::Cycle { retract, .. } = &m.kind { Some(*retract) } else { None }).unwrap();
    assert!(start(&over) > start(&renamed[d].0) + 1.0, "{} over {}", start(&over), start(&renamed[d].0));
    switch(&mut s, false);
    let back = made(&mut s);
    for i in every() {
        assert!(*back[i].0 == *renamed[i].0, "{} is not back as it was", all[i]);
    }
    fresh(&mut s, &back, "switched off and on");
}

/// The part a STEP file gives whose round holes were drawn free-form (SurfCAM row 184,
/// 2026-12-23), made up in inches: a 4 x 3 x 1 plate, top at Z0. At (1, 1) a .40625 hole through
/// under a .625 x .375 deep counterbore, each wall four cubic quarter arcs, up to .0000852 out of
/// round; at (2, 1) a 1/4 hole in two halves of one cubic spline each, .0000408 out; at (3, 1)
/// the same halves at 3/4, .000122 out, past the .0001 a hole may stray.
pub(crate) fn plate_with_free_form_holes() -> (Session, String) {
    let i = 25.4;
    let mut s = Session::default();
    run(
        &mut s,
        "solid.box",
        json!({"length": 4.0 * i, "width": 3.0 * i, "height": i, "corner": [0, 0, -i], "operation": "new", "body_name": "Part"}),
    );
    let handle = 4.0 / 3.0 * (2.0_f64.sqrt() - 1.0);
    let quarter = vec![[1.0, 0.0], [1.0, handle], [handle, 1.0], [0.0, 1.0]];
    let half = vec![[1.0, 0.0], [1.0, 0.3947588], [0.547168, 1.040009], [-0.547168, 1.040009], [-1.0, 0.3947588], [-1.0, 0.0]];
    for (x, radius, depth, piece, turns) in [
        (1.0, 0.203125, 1.0, &quarter, vec![[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0]]),
        (1.0, 0.3125, 0.375, &quarter, vec![[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0]]),
        (2.0, 0.125, 1.0, &half, vec![[1.0, 0.0], [-1.0, 0.0]]),
        (3.0, 0.375, 1.0, &half, vec![[1.0, 0.0], [-1.0, 0.0]]),
    ] {
        run(&mut s, "sketch.create", json!({"plane": "XY"}));
        for [c, n] in turns {
            let points: Vec<[f64; 2]> =
                piece.iter().map(|[a, b]| [(x + radius * (a * c - b * n)) * i, (1.0 + radius * (a * n + b * c)) * i]).collect();
            run(&mut s, "sketch.spline.control_point", json!({"points": points}));
        }
        run(&mut s, "sketch.finish", json!({}));
        run(&mut s, "solid.extrude", json!({"distance": depth * i, "direction": "negative", "operation": "cut"}));
    }
    opened_from_step(&s)
}

/// The body "Part" of `s` written to a STEP file and opened again in a design of its own, with a
/// tool and a setup whose zero is the design's.
fn opened_from_step(s: &Session) -> (Session, String) {
    let text = solidcraft_kernel::step_export(&[&s.world_state().unwrap().body("Part").unwrap().body], "Part").unwrap();
    let folder = tempfile::tempdir().unwrap();
    let step = folder.path().join("Part.step");
    std::fs::write(&step, text).unwrap();
    let mut s = Session::default();
    run(&mut s, "file.insert_step", json!({"path": step}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let setup = run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 0.0, "top": 0.0, "bottom": 0.0},
               "wcs": {"origin": [0, 0, 0], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    (s, setup)
}

/// Verify Vera's limits on that reading (2026-12-23), on a 4 x 3 x 1 in plate: a wall bowed
/// .00005 in is flat to a cut, but gives no direction, plane or zero (one that far off can lean,
/// and the lean carries on across the part), while a flat wall drawn as a spline does; and 10
/// degrees of a 1/4 radius are no hole: so short a piece says too little of where its center is.
#[test]
fn a_short_or_bowed_free_form_wall_is_no_hole_and_gives_no_direction() {
    use crate::cmd::{manufacture_pick as pick, manufacture_true_shape as true_shape, manufacture_zero as zero};
    use solidcraft_math::prelude::*;
    let i = 25.4;
    let mut s = Session::default();
    let line = |s: &mut Session, a: [f64; 2], b: [f64; 2]| {
        run(s, "sketch.line", json!({"points": [[a[0] * i, a[1] * i], [b[0] * i, b[1] * i]]}));
    };
    let spline = |s: &mut Session, points: [[f64; 2]; 4]| {
        run(s, "sketch.spline.control_point", json!({"points": points.map(|p| [p[0] * i, p[1] * i])}));
    };
    run(&mut s, "sketch.create", json!({"plane": "XY"}));
    line(&mut s, [0.0, 0.0], [4.0, 0.0]);
    let bow = 4.0 + 0.00005 * 4.0 / 3.0;
    spline(&mut s, [[4.0, 0.0], [bow, 1.0], [bow, 2.0], [4.0, 3.0]]);
    line(&mut s, [4.0, 3.0], [0.0, 3.0]);
    spline(&mut s, [[0.0, 3.0], [0.0, 2.0], [0.0, 1.0], [0.0, 0.0]]);
    run(&mut s, "sketch.finish", json!({}));
    run(&mut s, "solid.extrude", json!({"distance": i, "direction": "negative", "operation": "new", "body_name": "Part"}));
    // A slot whose right end is 10 degrees of a 1/4 radius about (2, 1), bowed 4 percent (.00004)
    // more than a true arc.
    let (r, half) = (0.25, 5.0_f64.to_radians());
    let (at, h) = (|a: f64| [2.0 + r * a.det_cos(), 1.0 + r * a.det_sin()], 1.04 * r * 4.0 / 3.0 * (half / 2.0).det_tan());
    let along = |a: f64, d: f64| [at(a)[0] - a.det_sin() * d, at(a)[1] + a.det_cos() * d];
    run(&mut s, "sketch.create", json!({"plane": "XY"}));
    spline(&mut s, [at(-half), along(-half, h), along(half, -h), at(half)]);
    let back = [[1.0, at(half)[1]], [1.0, at(-half)[1]]];
    line(&mut s, at(half), back[0]);
    line(&mut s, back[0], back[1]);
    line(&mut s, back[1], at(-half));
    run(&mut s, "sketch.finish", json!({}));
    run(&mut s, "solid.extrude", json!({"distance": i, "direction": "negative", "operation": "cut"}));
    let (mut s, setup) = opened_from_step(&s);

    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap().clone();
    let all = b.body.edge_faces_and_points();
    // The upright wall and the top edge whose points all lie within .001 in of `x`.
    let held = |f: usize| solidcraft_kernel::face_surface(&b.body, f);
    let upright = |f: &u32| !matches!(held(*f as usize), Some(FaceSurface::Plane { normal, .. }) if normal.z.abs() > 0.99);
    let wall = |x: f64| -> (usize, usize) {
        let e = (0..all.len()).find(|e| all[*e].1.iter().all(|p| (p.x / i - x).abs() < 0.001 && p.z.abs() < 1e-6)).unwrap();
        (*all[e].0.iter().find(|f| upright(f)).unwrap() as usize, e)
    };
    let ((bowed, bowed_edge), (flat, flat_edge), (strip, strip_edge)) = (wall(4.0), wall(0.0), wall(2.25));
    let flat_to_a_cut = |f: usize| matches!(true_shape::face_surface(&b.body, f), Some(FaceSurface::Plane { .. }));
    assert!(!matches!(held(bowed), Some(FaceSurface::Plane { .. })) && held(strip).is_none(), "{:?} {:?}", held(bowed), held(strip));
    assert!(flat_to_a_cut(bowed) && flat_to_a_cut(flat));
    // Looked at along X, both are levels a section keeps clear of.
    let along_x = Frame { origin: [0.0; 3], x: [0.0, 1.0, 0.0], y: [0.0, 0.0, 1.0], z: [1.0, 0.0, 0.0] };
    let levels: Vec<f64> = flat_heights(&along_x, &b).map(|h| h / i).collect();
    for x in [0.0, 4.0] {
        assert!(levels.iter().any(|h| (h - x).abs() <= 0.0001), "{x}: {levels:?}");
    }

    let near = [0.0; 3];
    for (face, edge, ok) in [(bowed, bowed_edge, false), (flat, flat_edge, true)] {
        for clicked in [pick::Clicked::Face { body: "Part", index: face }, pick::Clicked::Edge { body: "Part", index: edge, near }] {
            let (direction, zero) = (pick::direction(&st, clicked), zero::clicked(&st, clicked));
            if ok {
                let d = direction.unwrap();
                assert!(d[2].abs() < 1e-9 && (d[0].abs() - 1.0).abs().min((d[1].abs() - 1.0).abs()) < 1e-9, "{d:?}");
                assert!(zero.is_ok(), "{zero:?}");
            } else {
                for why in [direction.unwrap_err(), zero.unwrap_err()] {
                    assert!(why.contains("not quite"), "{why}");
                }
            }
        }
    }
    assert_eq!(true_shape::face_surface(&b.body, strip), None);
    assert!(true_shape::edge_circle(&b.body, strip_edge).is_none());
    let hole = format_geometry_ref("Part", &solidcraft_doc::naming::face_names(&b)[strip]);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}}));
    let found = findings_of(&mut s, &op);
    assert!(found.iter().any(|(_, w)| w.contains("not a cylindrical hole wall")), "{found:?}");
}

#[test]
fn a_hole_a_step_file_drew_free_form_is_machined_as_the_round_hole_it_is() {
    use solidcraft_math::prelude::*;
    let i = 25.4;
    let (mut s, setup) = plate_with_free_form_holes();
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap().clone();
    // The design's own faces stay free-form.
    let kept = (0..b.body.face_count()).filter(|f| solidcraft_kernel::face_surface(&b.body, *f).is_none()).count();
    assert_eq!(kept, 12);
    // A hole's walls, and its edges at one height, by where their own points lie.
    let (faces, edges, all) = (solidcraft_doc::naming::face_names(&b), solidcraft_doc::naming::edge_names(&b), b.body.edge_faces_and_points());
    let round = |pts: &[solidcraft_kernel::api::Vec3], x: f64, r: f64| pts.iter().all(|p| ((p.x / i - x).det_hypot(p.y / i - 1.0) - r).abs() < 0.001);
    let rim = |x: f64, r: f64, z: f64| -> Vec<usize> {
        (0..all.len()).filter(|e| round(&all[*e].1, x, r) && all[*e].1.iter().all(|p| (p.z / i - z).abs() < 1e-6)).collect()
    };
    let walls = |x: f64, r: f64, top: f64, bottom: f64| -> Vec<String> {
        let faces_on = |z: f64| -> std::collections::BTreeSet<u32> { rim(x, r, z).into_iter().flat_map(|e| all[e].0.iter().copied()).collect() };
        faces_on(top).intersection(&faces_on(bottom)).map(|f| format_geometry_ref("Part", &faces[*f as usize])).collect()
    };
    let named = |es: Vec<usize>| -> Vec<String> { es.into_iter().map(|e| format_geometry_ref("Part", &edges[e])).collect() };
    let heights = |top: f64, bottom: f64| {
        let mut p = passes(top * i, bottom * i);
        p["stepover"] = json!(1.0);
        p
    };
    // .0001 in, the most a hole may stray and still be round.
    let near = |a: f64, b: f64| (a - b).abs() <= 0.00254;
    for (x, r, top, bottom, pieces) in [(1.0, 0.3125, 0.0, -0.375, 4), (1.0, 0.203125, -0.375, -1.0, 4), (2.0, 0.125, 0.0, -1.0, 2)] {
        let wall = walls(x, r, top, bottom);
        assert_eq!(wall.len(), pieces);
        for pick in [&wall[0], &named(rim(x, r, top))[0]] {
            let op = add_op(
                &mut s,
                &setup,
                json!({"kind": "three_axis", "strategy": "drill", "holes": [pick], "cycle": {"cycle": "drill", "dwell_s": 0.0}}),
            );
            let g = geometry_of(&s, &op).unwrap();
            let [h] = g.holes[..] else { panic!("{:?}", g.holes) };
            assert!(near(h.at.x, x * i) && near(h.at.y, i) && near(h.top, top * i) && near(h.depth, (top - bottom) * i), "{h:?}");
        }
        // Any one piece stands for all of the wall, so a pick list counts it once.
        for f in &wall {
            let f = faces.iter().position(|n| format_geometry_ref("Part", n) == *f).unwrap();
            assert_eq!(crate::cmd::manufacture_plane::whole_wall(&b, f).len(), pieces, "{x} {r}");
        }
        // One hole however many of its walls are picked.
        for picks in [vec![wall[0].clone()], wall.clone()] {
            let kind = json!({"kind": "three_axis", "strategy": "bore", "holes": picks, "internal": true, "passes": heights(top, bottom)});
            let op = add_op(&mut s, &setup, kind);
            let g = geometry_of(&s, &op).unwrap();
            assert!(g.wall_loops.is_empty());
            let [h] = g.bores[..] else { panic!("{:?}", g.bores) };
            assert!(h.full && near(h.at.x, x * i) && near(h.at.y, i) && near(h.diameter / 2.0, r * i), "{h:?}");
        }
        for z in [top, bottom] {
            let edges = named(rim(x, r, z));
            let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "passes": heights(top, bottom), "side": "inside"});
            let op = add_op(&mut s, &setup, kind);
            let g = geometry_of(&s, &op).unwrap();
            let segs: Vec<&Seg2> = g.regions.iter().flat_map(|q| q.outer.segs.iter().chain(q.holes.iter().flat_map(|h| h.segs.iter()))).collect();
            assert!(!segs.is_empty());
            for q in segs {
                let Seg2::Arc { center, radius, .. } = q else { panic!("{q:?}") };
                assert!(center.dist(Vec2::new(x * i, i)) <= 0.00254 && near(*radius, r * i), "{q:?}");
            }
        }
        let op = add_op(
            &mut s,
            &setup,
            json!({"kind": "three_axis", "strategy": "trace", "curves": named(rim(x, r, top)), "passes": heights(top, top - 0.01)}),
        );
        let g = geometry_of(&s, &op).unwrap();
        assert!(g.paths.len() == pieces && g.paths.iter().flatten().all(|q| matches!(q, Seg2::Arc { .. })), "{:?}", g.paths);
    }
    // Counterbore and through holes in one Bore, nobody having typed a bottom: each to its own,
    // the through holes .020 in past it for the sharp cutter (Bore's break through, 2026-12-25)
    // (Bill's check, 2026-12-23: all went to Z-1 and the part check showed 50 gouges).
    let picks = [walls(1.0, 0.3125, 0.0, -0.375), walls(1.0, 0.203125, -0.375, -1.0), walls(2.0, 0.125, 0.0, -1.0)].concat();
    let kind = json!({"kind": "three_axis", "strategy": "bore", "holes": picks, "internal": true, "passes": each_to_its_own(heights(0.0, -1.0))});
    let op = add_op(&mut s, &setup, kind);
    let ends: Vec<f64> = geometry_of(&s, &op).unwrap().bores.iter().map(|b| b.bottom.unwrap() / i).collect();
    assert!(ends.len() == 3 && ends.iter().zip([-0.375, -1.02, -1.02]).all(|(a, b)| (a - b).abs() < 1e-4), "{ends:?}");
    // The section read for a loosely written file has the round holes as arcs too.
    let halfway = solidcraft_math::Plane { origin: Vec3::new(0.0, 0.0, -0.7 * i), x: Vec3::X, y: Vec3::Y };
    let joined = resolve::section_regions_joined(&Solidcore, &b.body, &halfway, 1e-4).unwrap();
    let arcs = |h: &&Loop2| h.segs.iter().all(|q| matches!(q, Seg2::Arc { .. }));
    assert_eq!((joined.len(), joined[0].holes.len(), joined[0].holes.iter().filter(arcs).count()), (1, 3, 2), "{joined:?}");
    // The counterbore cut whole: the 3/4 hole that is not round stops nothing beside it, and the
    // 10 mm cutter's center goes out to 5 mm from the wall and no further.
    let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": named(rim(1.0, 0.3125, -0.375)), "passes": heights(0.0, -0.375), "side": "inside"});
    let op = add_op(&mut s, &setup, kind);
    let found = findings_of(&mut s, &op);
    assert!(!found.iter().any(|(kind, _)| kind == "not_made"), "{found:?}");
    let cuts: Vec<Move> = moves_of(&mut s, &op).into_iter().filter(|m| m.to[2] < -1e-6 && !matches!(m.kind, MoveKind::Section { .. })).collect();
    let out = cuts.iter().map(|m| (m.to[0] - i).det_hypot(m.to[1] - i)).fold(0.0, f64::max);
    assert!((out - (7.9375 - 5.0)).abs() <= 2.0 * 0.00254, "{out}");
    // Past .0001 in it is not round, to a drill, a bore or a trace.
    let loose = walls(3.0, 0.375, 0.0, -1.0);
    assert_eq!(loose.len(), 2);
    for (kind, why) in [
        (
            json!({"kind": "three_axis", "strategy": "drill", "holes": [loose[0]], "cycle": {"cycle": "drill", "dwell_s": 0.0}}),
            "not a cylindrical hole wall",
        ),
        (
            json!({"kind": "three_axis", "strategy": "drill", "holes": [named(rim(3.0, 0.375, 0.0))[0]], "cycle": {"cycle": "drill", "dwell_s": 0.0}}),
            "not round",
        ),
        (json!({"kind": "three_axis", "strategy": "trace", "curves": named(rim(3.0, 0.375, 0.0)), "passes": heights(0.0, -0.01)}), "free-form curve"),
    ] {
        let op = add_op(&mut s, &setup, kind);
        let found = findings_of(&mut s, &op);
        assert!(found.iter().any(|(_, w)| w.contains(why)), "{why}: {found:?}");
    }
}

/// The form's number of roughing passes comes from the raw stock beside the picked edges: the whole
/// outline or one edge of it, on the outside only, and only while nothing before it cuts there.
#[test]
fn the_picks_say_how_much_stock_stands_beside_them() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60.0, "width": 40.0, "height": 10.0, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let stock = json!({"kind": "box", "min": [-3.0, -2.0, -10.0], "max": [66.0, 44.0, 1.0]});
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock": stock}))["setup"].as_str().unwrap().to_string();
    let edge = edge_where(&s, |p| p.z.abs() < 1e-6 && p.y.abs() < 1e-6);
    let contour = |side: &str, open: bool| json!({"kind": "three_axis", "strategy": "contour2d", "edges": [&edge], "passes": passes(0.0, -10.0), "side": side, "open_chain": open});
    let beside = |s: &Session, kind: Value| picks_fit(s, &setup, None, "T1", &serde_json::from_value(kind).unwrap()).and_then(|r| r.stock_beside);
    let near = |found: Option<f64>, mm: f64| assert!(found.is_some_and(|f| (f - mm).abs() < 1e-6), "{found:?}, not {mm}");
    near(beside(&s, contour("outside", false)), 6.0);
    near(beside(&s, contour("outside", true)), 2.0);
    assert_eq!(beside(&s, contour("inside", false)), None);
    // A face before it leaves the sides alone, another contour doesn't.
    let face = json!({"kind": "three_axis", "strategy": "face", "passes": passes(1.0, 0.0)});
    add_op(&mut s, &setup, face);
    near(beside(&s, contour("outside", false)), 6.0);
    add_op(&mut s, &setup, contour("outside", false));
    assert_eq!(beside(&s, contour("outside", false)), None);
}

/// The tabs a 2D Contour starts with, before Generate: a 48 x 18 x 1 in plate gets one about every
/// 6 in of its 132 in outline, 10% of its thickness tall, and the small opening in it gets 4.
#[test]
fn a_contours_first_tabs_follow_the_plate_and_the_picks() {
    use solidcraft_doc::manufacture::model::{TabPlacement, Tabs};
    const IN: f64 = 25.4;
    let mut s = Session::default();
    run(
        &mut s,
        "solid.box",
        json!({"length": 48.0 * IN, "width": 18.0 * IN, "height": IN, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}),
    );
    run(
        &mut s,
        "solid.box",
        json!({"length": 2.0 * IN, "width": 2.0 * IN, "height": 3.0 * IN, "corner": [5.0 * IN, 5.0 * IN, -IN], "operation": "cut", "targets": ["Part"]}),
    );
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    let edge_at = |x: f64, y: f64| edge_where(&s, |p| p.z.abs() < 1e-6 && (p.y - y).abs() < 1e-6 && p.x > x - 1e-6);
    let (outside, opening) = (edge_at(0.0, 0.0), edge_at(5.0 * IN, 5.0 * IN));
    let tabs = |edges: &[&String], side: &str| {
        let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "passes": passes(IN, 0.0), "side": side});
        picks_fit(&s, &setup, None, "T1", &serde_json::from_value(kind).unwrap()).and_then(|r| r.tabs)
    };
    let are = |t: Option<Tabs>, many: u32| {
        let t = t.expect("the contour's tabs");
        assert_eq!(t.placement, TabPlacement::Even { count: many }, "{t:?}");
        assert!((t.height - 0.1 * IN).abs() < 1e-9 && (t.width - 0.25 * IN).abs() < 1e-9 && t.ramp, "{t:?}");
    };
    are(tabs(&[&outside], "outside"), 22);
    are(tabs(&[&opening], "inside"), 4);
    // Both picked: by the longest.
    are(tabs(&[&opening, &outside], "outside"), 22);
    // With Open chain on, the whole loop is cut round, with tabs, too; one edge of it is an open run.
    let open = |edges: &[&String]| {
        let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "passes": passes(IN, 0.0), "side": "outside", "open_chain": true});
        picks_fit(&s, &setup, None, "T1", &serde_json::from_value(kind).unwrap()).and_then(|r| r.tabs)
    };
    let side = |x: [f64; 2], y: [f64; 2]| {
        let within = |v: f64, [lo, hi]: [f64; 2]| v > lo * IN - 1e-6 && v < hi * IN + 1e-6;
        edge_where(&s, |p| p.z.abs() < 1e-6 && within(p.x, x) && within(p.y, y))
    };
    let round = [side([5.0, 7.0], [5.0, 5.0]), side([7.0, 7.0], [5.0, 7.0]), side([5.0, 7.0], [7.0, 7.0]), side([5.0, 5.0], [5.0, 7.0])];
    are(open(&round.each_ref()), 4);
    assert_eq!(open(&[&opening]), None);
    assert_eq!(tabs(&[], "outside"), None);
    let pocket = json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [opening], "passes": passes(IN, 0.0)});
    assert!(picks_fit(&s, &setup, None, "T1", &serde_json::from_value(pocket).unwrap()).is_none_or(|r| r.tabs.is_none()));
}

/// George, 2026-12-26: "The side selection should be per loop." A pocket's wall from inside and the
/// boss standing in it from outside, both picked by their top edges, in one contour. The boss
/// stands .35 in off one wall, less than the tool: neither pass goes into the other's outline.
#[test]
fn a_contour_cuts_a_pockets_wall_from_inside_and_its_boss_from_outside() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 100, "width": 80, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 8, "corner": [20, 20, 12], "operation": "cut", "targets": ["Part"]}));
    let round = json!({"radius": 6, "height": 8, "base": [35, 40, 12], "axis": [0, 0, 1], "operation": "join", "targets": ["Part"]});
    run(&mut s, "solid.cylinder", round);
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    let top = |p: &Vec3| (p.z - 20.0).abs() < 1e-6;
    let wall = edge_where(&s, |p| top(p) && (p.x - 80.0).abs() < 1e-6 && p.y > 20.0 - 1e-6 && p.y < 60.0 + 1e-6);
    let boss = edge_where(&s, |p| top(p) && ((p.x - 35.0).hypot(p.y - 40.0) - 6.0).abs() < 1e-3);
    let outline = edge_where(&s, |p| top(p) && p.y.abs() < 1e-6);
    let kind = |edges: &[&String], side: &str, sides: Value| {
        json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "passes": passes(20.0, 12.0), "side": side, "sides": sides})
    };
    let op = add_op(&mut s, &setup, kind(&[&wall, &boss], "inside", json!([{"edge": boss, "side": "outside"}])));
    let g = geometry_of(&s, &op).unwrap();
    assert_eq!(g.by_side.iter().map(|b| (b.side, b.geometry.regions.len())).collect::<Vec<_>>(), [(Side::Inside, 1), (Side::Outside, 1)]);
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let deep: Vec<[f64; 3]> = moves_of(&mut s, &op).iter().filter(|m| m.to[2] < 12.0 + 1e-6).map(|m| m.to).collect();
    let off_boss = deep.iter().map(|p| (p[0] - 35.0).hypot(p[1] - 40.0)).fold(f64::MAX, f64::min);
    let off_wall = deep.iter().map(|p| (p[0] - 20.0).min(80.0 - p[0]).min(p[1] - 20.0).min(60.0 - p[1])).fold(f64::MAX, f64::min);
    // The 10 mm tool: beside both, into neither.
    assert!((10.97..11.1).contains(&off_boss), "{off_boss} from the boss's middle");
    assert!((4.97..5.1).contains(&off_wall), "{off_wall} from the pocket's wall");
    let found = findings_of(&mut s, &op);
    assert!(found.iter().any(|(kind, _)| kind == "part_blocked"), "what is left between the two is said: {found:?}");

    // The same picks in one list with one side are one contour, as they were; a side for an edge no
    // longer picked says nothing.
    for sides in [json!([]), json!([{"edge": boss, "side": "inside"}]), json!([{"edge": outline, "side": "on"}])] {
        let op = add_op(&mut s, &setup, kind(&[&wall, &boss], "inside", sides));
        let g = geometry_of(&s, &op).unwrap();
        assert!(g.by_side.is_empty() && g.regions.len() == 2, "{g:?}");
    }
    // Two sides for one loop: the first listed is cut, and it is said.
    let far = edge_where(&s, |p| top(p) && (p.y - 80.0).abs() < 1e-6);
    let both = json!([{"edge": far, "side": "on"}, {"edge": outline, "side": "inside"}]);
    let op = add_op(&mut s, &setup, kind(&[&outline, &far, &boss], "outside", both));
    let g = geometry_of(&s, &op).unwrap();
    assert_eq!(g.by_side.iter().map(|b| b.side).collect::<Vec<_>>(), [Side::On, Side::Outside]);
    let found = toolpath_with(&s, &s.world_state().unwrap(), &op, Stop::NEVER).unwrap().0.findings.clone();
    assert_eq!(notes(&found, "Two sides are set for one outline"), 1, "{found:?}");
    // Open runs too: one along the front edge on the line, one along the back from its air side.
    let mut open = kind(&[&outline, &far], "outside", json!([{"edge": outline, "side": "on"}]));
    open["open_chain"] = json!(true);
    let op = add_op(&mut s, &setup, open);
    let g = geometry_of(&s, &op).unwrap();
    assert_eq!(g.by_side.iter().map(|b| (b.side, b.geometry.open_chains.len())).collect::<Vec<_>>(), [(Side::On, 1), (Side::Outside, 1)]);
}

/// Bill on small-45, 2026-12-25: a hole bored up to the very height the other side is then faced
/// to kept a layer as thick as a number's last digit, and was said to be covered.
#[test]
fn a_bore_faced_open_to_the_very_height_it_ended_at_is_not_covered() {
    let (mut s, first) = holed_plate(&[]);
    let at = 0.3 * 25.4;
    run(&mut s, "solid.box", json!({"length": 76.2, "width": 50.8, "height": 27.94, "corner": [0, 100, at], "operation": "new", "body_name": "Thick"}));
    run(&mut s, "solid.cylinder", json!({"radius": 8, "height": 32, "base": [40, 125, at + 30.0], "axis": [0, 0, -1], "operation": "cut", "targets": ["Thick"]}));
    let mut mill = end_mill("M");
    mill["number"] = json!(3);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let faces = run(&mut s, "model.faces", json!({"body": "Thick"}))["faces"].clone();
    let wall = faces.as_array().unwrap().iter().find(|f| f.to_string().to_lowercase().contains("cylind")).unwrap()["name"].clone();
    let heights = |top: f64, bottom: f64| {
        json!({"top": top, "bottom": bottom, "stepdown": 2.5, "stepover": 2.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 60.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0})
    };
    let bar = json!({"kind": "box", "min": [-2.54, -2.54, -38.1], "max": [78.74, 53.34, 1.0]});
    let wcs = json!({"origin": [0.0, 100.0, at + 27.94], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, 1.0]});
    run(&mut s, "cam.setup.update", json!({"setup": first, "part_bodies": ["Thick"], "wcs": wcs, "stock": bar}));
    add_op_with(&mut s, &first, "M", json!({"kind": "three_axis", "strategy": "bore", "holes": [wall], "passes": heights(1.0, -27.94)}));
    let wcs = json!({"origin": [0.0, 150.8, at], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, -1.0]});
    let second = json!({"part_bodies": ["Thick"], "wcs": wcs, "stock": {"kind": "from_setup", "setup": first}});
    let second = run(&mut s, "cam.setup.create", second)["setup"].as_str().unwrap().to_string();
    let covered = |s: &mut Session| {
        let op = add_op_with(s, &second, "P", json!({"kind": "three_axis", "strategy": "probe", "probe": "bore", "target": [wall]}));
        let g = run(s, "cam.operation.generate", json!({"operation": op}));
        assert!(moves_of(s, &op).iter().any(|m| matches!(m.kind, MoveKind::Probe { .. })), "{g}");
        let red: Vec<Finding> = serde_json::from_value(g["generated"][0]["findings"].clone()).unwrap();
        red.iter().any(|f| f.kind.holds_post() && format!("{:?}", f.kind).contains("Stock may still stand over this one"))
    };
    assert!(covered(&mut s), "the skin is there");
    // Simulate and Post both say it (Post's program probed there with no word).
    run(&mut s, "cam.machine.add", json!({"machine": "haas-umc-750"}));
    let dir = tempfile::Builder::new().prefix("solidcraft-covered-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap();
    let posted = json!({"setup": second, "machine": "haas-umc-750", "path": dir.path().join("SECOND.nc")});
    for (cmd, asked) in [("cam.simulate", json!({"setup": second})), ("cam.post", posted)] {
        let said = run(&mut s, cmd, asked);
        assert!(said["alerts"].to_string().contains("Stock may still stand over this one"), "{cmd}: {said}");
    }
    // Faced to a skin of .010 in, then .1 mm, then to the hole's own height.
    for (top, left) in [(10.16, 0.254), (0.254, 0.1)] {
        add_op_with(&mut s, &second, "M", json!({"kind": "three_axis", "strategy": "face", "passes": heights(top, left)}));
        assert!(covered(&mut s), "{left} is left");
    }
    add_op_with(&mut s, &second, "M", json!({"kind": "three_axis", "strategy": "face", "passes": heights(0.1, 0.0)}));
    assert!(!covered(&mut s));
    // Faced with a face mill in one go instead: its floor is as exact (Bill on small-47, 2026-12-25).
    let faced: Vec<String> = s.doc.manufacture.setups[1].operations.iter().filter(|o| o.tool == "M").map(|o| o.id.clone()).collect();
    for op in faced {
        run(&mut s, "cam.operation.delete", json!({"operation": op}));
    }
    assert!(covered(&mut s), "nothing is faced");
    let mut face_mill = end_mill("F");
    face_mill["number"] = json!(4);
    face_mill["kind"] = json!("face_mill");
    face_mill["diameter"] = json!(50.8);
    face_mill["corner_radius"] = json!(2.0);
    run(&mut s, "cam.tools.add", json!({"tools": [face_mill]}));
    add_op_with(&mut s, &second, "F", json!({"kind": "three_axis", "strategy": "face", "passes": heights(10.16, 0.0)}));
    assert!(!covered(&mut s));
}

/// One 2D pocket on the floors, all at one height, of `across` by `up` square pockets in a plate,
/// each with a hole through its middle.
fn plate_of_pockets(across: u32, up: u32) -> (Session, String) {
    let mut s = Session::default();
    let (w, h) = (80.0 * f64::from(across), 80.0 * f64::from(up));
    run(&mut s, "solid.box", json!({"length": w, "width": h, "height": 75, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    for (a, b) in (0..across).flat_map(|a| (0..up).map(move |b| (80.0 * f64::from(a), 80.0 * f64::from(b)))) {
        run(
            &mut s,
            "solid.box",
            json!({"length": 56, "width": 56, "height": 25, "corner": [a + 12.0, b + 12.0, 50], "operation": "cut", "targets": ["Part"]}),
        );
        run(&mut s, "solid.cylinder", json!({"diameter": 5, "height": 50, "base": [a + 40.0, b + 40.0, 0], "operation": "cut", "targets": ["Part"]}));
    }
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let stock = json!({"side": 2.0, "top": 1.0, "bottom": 2.0});
    let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": stock}))["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::face_names(b);
    let up = |f: &usize| matches!(true_shape::face_surface(&b.body, *f), Some(FaceSurface::Plane { normal, point }) if normal.z > 0.99 && (point.z - 50.0).abs() < 1e-6);
    let floors: Vec<String> = (0..b.body.face_count()).filter(up).map(|f| format_geometry_ref("Part", &names[f])).collect();
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": floors, "passes": passes(75.0, 50.0)}));
    (s, op)
}

/// Every floor of a plate asked for the same section of it, some six times each: forty pockets took
/// 18 s to generate and .02 s to cut. One read serves them all, once for the picks and once for the
/// look at what was left.
#[test]
fn floors_at_one_height_read_the_part_once() {
    let (mut s, op) = plate_of_pockets(3, 2);
    SECTIONS_READ.with(|n| n.set(0));
    let found = findings_of(&mut s, &op);
    // The holes aren't drilled in this setup.
    assert!(found.iter().map(|(kind, _)| kind.as_str()).eq(["straight_into_stock"]), "{found:?}");
    assert_eq!(SECTIONS_READ.with(std::cell::Cell::get), 2);
    // Each pocket is cut to its floor, straight over its hole.
    let c = cuts_at(&mut s, &op, 50.0);
    for (x, y) in [(40.0, 40.0), (120.0, 40.0), (200.0, 40.0), (40.0, 120.0), (120.0, 120.0), (200.0, 120.0)] {
        let near = |p: &&[f64; 3]| (p[0] - x).abs() <= 23.0 + 1e-6 && (p[1] - y).abs() <= 23.0 + 1e-6;
        assert!(c.iter().filter(near).count() > 20, "the pocket at {x}, {y}");
    }
}

/// A wall 10 high with a step `wide` at its foot over a drop of 12, its foot rounded or sharp: the
/// open contour along the foot runs the whole wall with a tool wider than the step, out past
/// both ends, and says nothing.
#[test]
fn an_open_chain_on_a_step_narrower_than_the_tool_is_cut() {
    for (wide, round) in [(4.0, 0.0), (3.0, 2.0), (0.4, 2.0), (30.0, 2.0)] {
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 80, "width": 60, "height": 30, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
        let deep = 6.0 + round + wide;
        run(&mut s, "solid.box", json!({"length": 80, "width": deep, "height": 10, "corner": [0, 0, 20], "operation": "cut", "targets": ["Part"]}));
        run(&mut s, "solid.box", json!({"length": 80, "width": 6, "height": 12, "corner": [0, 0, 8], "operation": "cut", "targets": ["Part"]}));
        if round > 0.0 {
            run(&mut s, "solid.fillet", json!({"edges": [[40, deep, 20]], "radius": round, "body": "Part"}));
        }
        run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
        let setup = run(
            &mut s,
            "cam.setup.create",
            json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}),
        )["setup"]
            .as_str()
            .unwrap()
            .to_string();
        let foot = edge_where(&s, |p| (p.y - (6.0 + wide)).abs() < 1e-6 && (p.z - 20.0).abs() < 1e-6);
        let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [foot], "passes": passes(30.0, 20.0), "side": "outside", "open_chain": true});
        let op = add_op(&mut s, &setup, kind);
        let found = findings_of(&mut s, &op);
        let c = cuts_at(&mut s, &op, 20.0);
        assert!(!found.iter().any(|(k, _)| k == "not_made" || k == "pick_left_out" || k == "part_blocked"), "{wide} wide, {round} round: {found:?}");
        assert!(!c.is_empty() && c.iter().all(|p| (p[1] - (1.0 + wide)).abs() < 1e-6), "{wide} wide, {round} round: {c:?}");
        let (lo, hi) = c.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p[0]), hi.max(p[0])));
        assert!(lo < -5.0 && hi > 85.0, "{wide} wide, {round} round: from {lo} to {hi}");
    }
}

/// Eight passes 2 apart along one side of a block with 5 of stock on it: the ones past the stock
/// are left out, unless full passes are asked for.
#[test]
fn an_open_contours_roughing_passes_are_cut_where_the_stock_is() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 80, "width": 60, "height": 30, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let stock = json!({"side": 5.0, "top": 0.0, "bottom": 0.0});
    let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": stock}));
    let setup = setup["setup"].as_str().unwrap().to_string();
    let side = edge_where(&s, |p| p.y.abs() < 1e-6 && (p.z - 30.0).abs() < 1e-6);
    let mut p = passes(30.0, 20.0);
    p["stepover"] = json!(2.0);
    let kind = |full: bool| json!({"kind": "three_axis", "strategy": "contour2d", "edges": [side], "passes": p, "side": "outside", "stepovers": 8, "open_chain": true, "full_passes": full});
    let rows = |s: &mut Session, op: &str| {
        findings_of(s, op);
        let mut ys: Vec<i64> = cuts_at(s, op, 20.0).iter().map(|p| (p[1] * 100.0).round() as i64).collect();
        ys.sort_unstable();
        ys.dedup();
        ys.len()
    };
    let trimmed = add_op(&mut s, &setup, kind(false));
    let full = add_op(&mut s, &setup, kind(true));
    assert_eq!((rows(&mut s, &trimmed), rows(&mut s, &full)), (3, 8));
}

/// Beside a block with 5 of stock on it, held by two jaws low on its long sides: a contour of its
/// front side starts far enough past the stock to come down at rapid to just over each depth, and
/// feeds only from there.
#[test]
fn a_contour_comes_down_at_rapid_past_the_end_of_the_stock() {
    /// How far the tool feeds straight down, how often, and how far off x 0..80 it does.
    fn fed_down(moves: &[Move], along: usize) -> (f64, usize, f64) {
        let (mut fed, mut times, mut off) = (0.0, 0, f64::INFINITY);
        for w in moves.windows(2) {
            let (a, b) = (w[0].to, w[1].to);
            if matches!(w[1].kind, MoveKind::Linear) && a[0] == b[0] && a[1] == b[1] && b[2] < a[2] {
                fed += a[2] - b[2];
                times += 1;
                off = off.min((-b[along]).max(b[along] - 80.0));
            }
        }
        (fed, times, off)
    }
    let gap = solidcraft_cam_toolpath::entry::ENTRY_GAP;
    let made = |stock: Value, jaws: bool, turned: bool| {
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 80, "width": 60, "height": 30, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
        run(&mut s, "solid.box", json!({"length": 90, "width": 70, "height": 30, "corner": [-5, -5, 0], "operation": "new", "body_name": "Blank"}));
        run(
            &mut s,
            "solid.box",
            json!({"length": 60, "width": 20, "height": 15, "corner": [10, -25, -10], "operation": "new", "body_name": "Jaw 1"}),
        );
        run(&mut s, "solid.box", json!({"length": 60, "width": 20, "height": 15, "corner": [10, 65, -10], "operation": "new", "body_name": "Jaw 2"}));
        run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
        let mut p = json!({"op_number": 10, "part_bodies": ["Part"]});
        for (k, v) in stock.as_object().unwrap() {
            p[k] = v.clone();
        }
        let setup = run(&mut s, "cam.setup.create", p)["setup"].as_str().unwrap().to_string();
        if jaws {
            run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Jaw 1", "Jaw 2"]}));
        }
        let side = edge_where(&s, |p| p.y.abs() < 1e-6 && (p.z - 30.0).abs() < 1e-6);
        let mut kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [side], "passes": passes(30.0, 20.0), "side": "outside", "open_chain": true});
        if turned {
            kind.as_object_mut().unwrap().remove("kind");
            kind = json!({"kind": "positional", "origin": [0.0, 0.0, 0.0], "x_axis": [0.0, 1.0, 0.0], "z_axis": [0.0, 0.0, 1.0], "strategy": kind});
        }
        let op = add_op(&mut s, &setup, kind);
        findings_of(&mut s, &op);
        // Turned a quarter, the part's X runs along the plane's -Y.
        let moves: Vec<Move> =
            moves_of(&mut s, &op).into_iter().map(|m| if turned { Move { to: [m.to[0], -m.to[1], m.to[2]], ..m } } else { m }).collect();
        fed_down(&moves, usize::from(turned))
    };
    let block = || json!({"stock_around": {"side": 5.0, "top": 0.0, "bottom": 0.0}});
    let tenth = 5.0 + 5.0 + 2.54 - 1e-6;
    for turned in [false, true] {
        let (fed, times, off) = made(block(), true, turned);
        assert!(times > 0 && (fed - gap * times as f64).abs() < 1e-6 && off >= tenth, "turned {turned}: {fed} in {times}, {off} off");
    }
    let (fed, times, _) = made(block(), false, false);
    assert!(fed > 2.0 * gap * times as f64, "no jaws in the setup, so nobody knows what holds it: {fed} in {times}");
    // The same block picked as a body may stand for a casting: a quarter inch off it.
    let (fed, times, off) = made(json!({"stock": {"kind": "body", "body": "Blank"}}), true, false);
    assert!(times > 0 && (fed - gap * times as f64).abs() < 1e-6 && off >= 5.0 + 5.0 + 6.35 - 1e-6, "{fed} in {times}, {off} off");
    // The part past the stock it is drawn in counts as metal too.
    let (fed, times, off) = made(json!({"stock": {"kind": "box", "min": [20.0, -5.0, 0.0], "max": [60.0, 65.0, 30.0]}}), true, false);
    assert!(times > 0 && (fed > 2.0 * gap * times as f64 || off >= 5.0 + 2.54 - 1e-6), "{fed} in {times}, {off} off");
}

/// A wall standing on a base a little wider than itself: an open contour along the wall's foot, the
/// ledge narrower than the tool, is cut the wall's whole length, whichever side it is on.
#[test]
fn an_open_chain_on_the_foot_of_a_wall_is_cut() {
    for foot in [12.0, 26.0] {
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 50, "width": 38, "height": 8, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
        run(&mut s, "solid.box", json!({"length": 50, "width": 14, "height": 30, "corner": [0, 12, 8], "operation": "join", "targets": ["Part"]}));
        run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
        let around = json!({"side": 2.0, "top": 1.0, "bottom": 0.0});
        let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": around}));
        let setup = setup["setup"].as_str().unwrap().to_string();
        let edge = edge_where(&s, |p| (p.y - foot).abs() < 1e-6 && (p.z - 8.0).abs() < 1e-6);
        let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(38.0, 8.0), "side": "outside", "open_chain": true});
        let op = add_op(&mut s, &setup, kind);
        let found = findings_of(&mut s, &op);
        let c = cuts_at(&mut s, &op, 8.0);
        let at = if foot < 19.0 { foot - 5.0 } else { foot + 5.0 };
        assert!(!c.is_empty() && c.iter().all(|p| (p[1] - at).abs() < 1e-6), "{foot}: {found:?} {c:?}");
    }
}

/// A pocket or a 2D adaptive with no ramp says how deep it comes straight down into stock, unless a
/// hole the tool fits was drilled there first. A face before it opens nothing, and a ramped one
/// says nothing.
#[test]
fn a_pocket_that_comes_straight_down_into_stock_says_so_unless_a_hole_is_there() {
    let said = |ramp: Value, strategy: &str, drilled: bool, faced: bool| {
        let (mut s, setup) = plate();
        let floor = floor_face(&s);
        if faced {
            add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
        }
        let mut p = passes(20.0, 15.0);
        p["ramp_angle"] = ramp;
        let kind = json!({"kind": "three_axis", "strategy": strategy, "faces": [floor], "optimal_load": 1.0, "passes": p});
        let op = add_op(&mut s, &setup, kind.clone());
        let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
        let deepest = |g: &Value| {
            let all = g["generated"][0]["findings"].as_array().unwrap().clone();
            all.iter().find(|f| f["kind"] == "straight_into_stock").map(|f| (f["depth"].as_f64().unwrap(), f["no_ramp"] == json!(true)))
        };
        if !drilled {
            return deepest(&g);
        }
        // Everything where it came down cut away first, by the same pocket ramped in.
        let mut ramped = kind.clone();
        ramped["passes"]["ramp_angle"] = json!(0.05);
        run(&mut s, "cam.operation.update", json!({"operation": op, "kind": ramped}));
        let after = add_op(&mut s, &setup, kind);
        let g = run(&mut s, "cam.operation.generate", json!({"setup": setup}));
        let made = g["generated"].as_array().unwrap().iter().find(|t| t["operation"] == json!(after)).unwrap().clone();
        deepest(&json!({"generated": [made]}))
    };
    for strategy in ["pocket2d", "adaptive2d"] {
        // From the raw top at 21, or the faced one at 20, to the first level at 17.5.
        assert_eq!(said(json!(null), strategy, false, false), Some((3.5, true)), "{strategy}");
        assert_eq!(said(json!(null), strategy, false, true), Some((2.5, true)), "{strategy}, faced");
        // The ramp starts at the top it was given, under what was never faced.
        assert_eq!(said(json!(0.05), strategy, false, false), Some((1.0, false)), "{strategy}, ramped from under the raw top");
        assert_eq!(said(json!(0.05), strategy, false, true), None, "{strategy}, ramped");
        assert_eq!(said(json!(null), strategy, true, false), None, "{strategy}, cut before");
    }
}

/// A small tool that takes the corners a big one left comes down on the big one's floor, close beside
/// its walls: the stock there, a grid cell fat sideways, is no stock it comes down into.
#[test]
fn a_small_tool_coming_down_beside_a_roughed_wall_is_not_said_to_hit_stock() {
    for (left_on, filled) in [(0.0, true), (0.3, true), (0.0, false)] {
        let (mut s, setup) = plate();
        // The hole in the floor is solid stock: coming down into it straight is said, and rightly.
        if filled {
            run(&mut s, "solid.cylinder", json!({"radius": 3.0, "height": 10.0, "base": [45, 20, 10], "operation": "join", "targets": ["Part"]}));
        }
        run(&mut s, "cam.tools.add", json!({"tools": [tool_of("T2", 2, "flat_end_mill", 3.0)]}));
        let floor = floor_face(&s);
        let mut rough = passes(21.0, 15.0);
        rough["ramp_angle"] = json!(0.05);
        rough["radial_stock_to_leave"] = json!(left_on);
        add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": rough}));
        let rest = |strategy: &str| {
            let mut p = passes(21.0, 15.0);
            p["stepover"] = json!(1.0);
            let faces = if strategy == "adaptive3d" { json!([]) } else { json!([floor]) };
            let mut kind = json!({"kind": "three_axis", "strategy": strategy, "faces": faces, "optimal_load": 0.6, "tolerance": 0.1,
                                  "rest": strategy == "adaptive3d", "passes": p});
            // Into the hole, though no drill has been there.
            if strategy == "adaptive3d" {
                kind["cover_undrilled"] = json!(false);
            }
            kind
        };
        for strategy in ["pocket2d", "adaptive2d", "adaptive3d"] {
            let op = add_op_with(&mut s, &setup, "T2", rest(strategy));
            let g = run(&mut s, "cam.operation.generate", json!({"setup": setup}));
            let made = g["generated"].as_array().unwrap().iter().find(|t| t["operation"] == json!(op)).unwrap();
            let found = made["findings"].as_array().unwrap();
            let said = found.iter().any(|f| f["kind"] == "straight_into_stock");
            // Only the 3D Adaptive goes into the open hole; the others clear the picked floor.
            assert_eq!(said, !filled && strategy == "adaptive3d", "{strategy}, {left_on} left: {found:?}");
            assert!(made["stats"]["cutting_length"].as_f64().unwrap() > 1.0, "{strategy} cuts: {made}");
            run(&mut s, "cam.operation.delete", json!({"operation": op}));
        }
    }
}

/// The foot of a dovetail, its walls leaning out over the floor beside them: an open contour along
/// it runs a dovetail cutter on the floor's side, and never an end mill into the overhang.
#[test]
fn an_open_chain_on_the_foot_of_a_dovetail_is_cut_from_the_floor() {
    use solidcraft_kernel_api::{BoolOp, Vec3};
    let v = Vec3::new;
    let base = solidcraft_kernel::box_solid(v(0.0, 0.0, 0.0), v(50.0, 60.0, 8.0)).unwrap();
    let tenon = solidcraft_kernel::box_solid(v(0.0, 18.0, 8.0), v(50.0, 42.0, 14.0)).unwrap();
    let tenon = solidcraft_kernel::chamfer(&tenon, &[v(25.0, 18.0, 8.0), v(25.0, 42.0, 8.0)], 4.0).unwrap();
    let part = solidcraft_kernel::boolean(&base, &tenon, BoolOp::Union).unwrap().unwrap();
    let text = solidcraft_kernel::step_export(&[&part], "look-alike").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Part.step");
    std::fs::write(&path, &text).unwrap();
    // The tenon's foot stands 4 mm in from its top: at y = 22 and y = 38.
    for (foot, out) in [(22.0, -1.0), (38.0, 1.0)] {
        let mut s = Session::default();
        run(&mut s, "file.insert_step", json!({"path": path.to_string_lossy()}));
        let name = s.world_state().unwrap().bodies[0].name.clone();
        if name != "Part" {
            run(&mut s, "body.rename", json!({"body": name, "name": "Part"}));
        }
        let mut dovetail = tool_of("D1", 2, "dovetail_mill", 16.0);
        dovetail["flute_length"] = json!(5.0);
        dovetail["shoulder_length"] = json!(20.0);
        dovetail["shaft_diameter"] = json!(6.0);
        dovetail["taper_angle"] = json!(std::f64::consts::FRAC_PI_4);
        run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1"), dovetail]}));
        let around = json!({"side": 1.0, "top": 0.0, "bottom": 0.0});
        let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": around}));
        let setup = setup["setup"].as_str().unwrap().to_string();
        let edge = edge_where(&s, |p| (p.y - foot).abs() < 1e-6 && (p.z - 8.0).abs() < 1e-6);
        let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(14.0, 8.0), "side": "outside", "open_chain": true});
        let op = add_op_with(&mut s, &setup, "D1", kind.clone());
        let found = findings_of(&mut s, &op);
        assert!(!found.iter().any(|(k, _)| k == "pick_left_out"), "{foot}: {found:?}");
        let c = cuts_at(&mut s, &op, 8.0);
        let along: Vec<_> = c.iter().filter(|p| p[0] > 1.0 && p[0] < 49.0).collect();
        assert!(c.iter().any(|p| (p[1] - (foot + 8.0 * out)).abs() < 1e-3), "{foot}: {found:?} {c:?}");
        assert!(along.iter().all(|p| (p[1] - foot) * out > 8.0 - 1e-3), "{foot}: {along:?}");
        // An end mill as long as the wall is high would cut the overhang off: kept out of it, or said.
        let op = add_op(&mut s, &setup, kind);
        let found = findings_of(&mut s, &op);
        let c = cuts_at(&mut s, &op, 8.0);
        assert!(c.iter().all(|p| p[0] < -4.0 || p[0] > 54.0 || (p[1] - foot) * out > 9.0 - 1e-2), "{foot}: {found:?} {c:?}");
    }
}

/// The same foot ending inside the part, at a wall across one end or both: the lip over the foot is
/// wider than the cutter's way beside it, so the cutter never comes straight down through the lip
/// without a word.
#[test]
fn a_dovetail_foot_that_ends_inside_the_part_is_not_entered_through_its_lip() {
    use solidcraft_kernel_api::{BoolOp, Vec3};
    let v = Vec3::new;
    for blind in [0, 1, 2] {
        let mut part = solidcraft_kernel::box_solid(v(0.0, 0.0, 0.0), v(70.0, 60.0, 8.0)).unwrap();
        let tenon = solidcraft_kernel::box_solid(v(0.0, 18.0, 8.0), v(70.0, 42.0, 14.0)).unwrap();
        let tenon = solidcraft_kernel::chamfer(&tenon, &[v(35.0, 18.0, 8.0), v(35.0, 42.0, 8.0)], 4.0).unwrap();
        part = solidcraft_kernel::boolean(&part, &tenon, BoolOp::Union).unwrap().unwrap();
        let walls = &[[0.0, 10.0], [60.0, 70.0]][..blind];
        for w in walls {
            let wall = solidcraft_kernel::box_solid(v(w[0], 0.0, 8.0), v(w[1], 60.0, 14.0)).unwrap();
            part = solidcraft_kernel::boolean(&part, &wall, BoolOp::Union).unwrap().unwrap();
        }
        let text = solidcraft_kernel::step_export(&[&part], "look-alike").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Part.step");
        std::fs::write(&path, &text).unwrap();
        let mut s = Session::default();
        run(&mut s, "file.insert_step", json!({"path": path.to_string_lossy()}));
        let name = s.world_state().unwrap().bodies[0].name.clone();
        if name != "Part" {
            run(&mut s, "body.rename", json!({"body": name, "name": "Part"}));
        }
        let mut dovetail = tool_of("D1", 2, "dovetail_mill", 16.0);
        dovetail["flute_length"] = json!(5.0);
        dovetail["shoulder_length"] = json!(20.0);
        dovetail["shaft_diameter"] = json!(6.0);
        dovetail["taper_angle"] = json!(std::f64::consts::FRAC_PI_4);
        run(&mut s, "cam.tools.add", json!({"tools": [dovetail]}));
        let around = json!({"side": 1.0, "top": 0.0, "bottom": 0.0});
        let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": around}));
        let setup = setup["setup"].as_str().unwrap().to_string();
        let edge = edge_where(&s, |p| (p.y - 22.0).abs() < 1e-6 && (p.z - 8.0).abs() < 1e-6);
        let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(14.0, 8.0), "side": "outside", "open_chain": true});
        let op = add_op_with(&mut s, &setup, "D1", kind);
        let found = findings_of(&mut s, &op);
        let moves = moves_of(&mut s, &op);
        // How far the tool's middle is from what stands to the part's top: the lip and the walls.
        let off = |p: [f64; 3]| {
            let from = |x0: f64, x1: f64, y0: f64, y1: f64| {
                let (dx, dy) = ((x0 - p[0]).max(p[0] - x1).max(0.0), (y0 - p[1]).max(p[1] - y1).max(0.0));
                (dx * dx + dy * dy).sqrt()
            };
            walls.iter().map(|w| from(w[0], w[1], 0.0, 60.0)).fold(from(0.0, 70.0, 18.0, 42.0), f64::min)
        };
        let through = moves.windows(2).find(|w| {
            let (a, b) = (w[0].to, w[1].to);
            b[2] < 13.0 && b[2] < a[2] - 1e-9 && off(b).min(off(a)) < 8.0 - 1e-2
        });
        let said = found.iter().any(|(k, _)| k != "note" && k != "pick_left_out");
        assert!(through.is_none() || said, "{blind} blind: {through:?} {found:?}");
        assert!(moves.iter().any(|m| (m.to[2] - 8.0).abs() < 1e-9) || !found.is_empty(), "{blind} blind: nothing cut and nothing said");
        // Open at both ends it runs out past both of them, and needs no word.
        if blind == 0 {
            let on = moves.iter().filter(|m| (m.to[2] - 8.0).abs() < 1e-9).map(|m| m.to[0]);
            let (from, to) = on.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), x| (a.min(x), b.max(x)));
            assert!(from < -8.0 && to > 78.0 && !said, "{from} to {to}: {through:?} {found:?}");
        }
    }
}

/// `text`, a STEP file, with every point moved by up to `by` mm each way: what faces stitched into a
/// solid are like, their edges missing each other by a hair at the corners.
pub(crate) fn loosened(text: &str, by: f64) -> String {
    let mut n = 3_u32;
    let mut out = String::new();
    for l in text.lines() {
        let from = l.find("CARTESIAN_POINT").and_then(|k| Some(k + l[k..].find(",(")? + 2));
        match from.and_then(|a| Some((a, a + l[a..].find(')')?))) {
            Some((a, e)) => {
                let moved = l[a..e].split(',').map(|t| {
                    n = n.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    format!("{:.9}", t.trim().parse::<f64>().unwrap() + by * (f64::from((n >> 16) & 1023) / 511.5 - 1.0))
                });
                out += &format!("{}{}{}", &l[..a], moved.collect::<Vec<_>>().join(","), &l[e..]);
            }
            None => out += l,
        }
        out.push('\n');
    }
    out
}

/// The floor of a step along a block's side is cleared on an imported part whose corners miss by a
/// hair, so that none of them lies truly in the floor's plane: from outside the stock or not.
#[test]
fn a_step_floor_on_a_loosely_fitted_part_is_cleared() {
    let mut exact = Session::default();
    run(&mut exact, "solid.box", json!({"length": 90, "width": 70, "height": 30, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    let cut = json!({"length": 110, "width": 34, "height": 20, "corner": [-10, -10, 21], "operation": "cut", "targets": ["Part"]});
    run(&mut exact, "solid.box", cut);
    let text = {
        let st = exact.world_state().unwrap();
        solidcraft_kernel::step_export(&[&st.body("Part").unwrap().body], "look-alike").unwrap()
    };
    for by in [0.0, 2e-6, 1e-5, 1e-4] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Part.step");
        std::fs::write(&path, loosened(&text, by)).unwrap();
        let mut s = Session::default();
        run(&mut s, "file.insert_step", json!({"path": path.to_string_lossy()}));
        run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
        let around = json!({"side": 2.0, "top": 0.0, "bottom": 0.0});
        let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": around}));
        let setup = setup["setup"].as_str().unwrap().to_string();
        let floor = {
            let st = s.world_state().unwrap();
            let b = st.body("Part").unwrap();
            let names = solidcraft_doc::naming::face_names(b);
            let at = |i: &usize| {
                matches!(solidcraft_kernel::face_surface(&b.body, *i),
                    Some(solidcraft_kernel::FaceSurface::Plane { normal, point }) if normal.z > 0.99 && (point.z - 21.0).abs() < 0.01)
            };
            format_geometry_ref("Part", &names[(0..names.len()).find(at).unwrap()])
        };
        for from_outside in [false, true] {
            let mut passes = passes(30.0, 21.0);
            passes["stepdown"] = json!(20.0);
            let kind = json!({"kind": "three_axis", "strategy": "adaptive2d", "faces": [floor], "optimal_load": 2.5, "from_outside": from_outside, "passes": passes});
            let op = add_op(&mut s, &setup, kind);
            let found = findings_of(&mut s, &op);
            let case = format!("loose {by}, from outside {from_outside}");
            assert!(!found.iter().any(|(k, _)| k == "pick_left_out" || k == "not_made"), "{case}: {found:?}");
            let cut = cuts_at(&mut s, &op, 21.0);
            assert!(cut.iter().any(|p| (p[1] - 19.0).abs() < 0.05), "{case}: the wall is not reached, {} cuts", cut.len());
            run(&mut s, "cam.operation.delete", json!({"operation": op}));
        }
    }
}

/// A slot open at both ends in an imported part, drawn exactly and with corners that miss by a hair:
/// a contour of its walls' two foot edges runs past both ends on every pass, and never comes down on
/// the floor inside. So with walls leaning a hair either way, and with the slot askew in the setup,
/// where a slanted wall's box reaches out over the floor. A wall hanging over too far is left in red.
#[test]
fn a_slot_open_at_both_ends_is_run_through_along_both_walls() {
    use solidcraft_kernel_api::Vec3;
    use solidcraft_kernel_api::record::{Loop2, Plane, Region2, Seg2, Vec2};
    // The block's end, drawn from its left: `lean` is how far the slot's walls hang over its floor.
    let made = |lean: f64, turn: f64| {
        let c = [(0.0, 0.0), (60.0, 0.0), (60.0, 20.0), (43.0 - lean, 20.0), (43.0, 9.0), (18.0, 9.0), (18.0 + lean, 20.0), (0.0, 20.0)];
        let c = c.map(|(y, z)| Vec2::new(y, z));
        let plane = Plane { origin: Vec3::ZERO, x: Vec3::new(-turn.sin(), turn.cos(), 0.0), y: Vec3::Z };
        let segs = (0..c.len()).map(|k| Seg2::Line { a: c[k], b: c[(k + 1) % c.len()] }).collect();
        let part = solidcraft_kernel::extrude(&plane, &[Region2 { outer: Loop2 { segs }, holes: vec![] }], 0.0, 70.0);
        solidcraft_kernel::step_export(&[&part.unwrap()[0]], "look-alike").unwrap()
    };
    let mut bad = Vec::new();
    for (by, off, lean, turn) in [
        (0.0, 0.0, 0.0, 0.0_f64),
        (2e-6, 0.0, 0.0, 0.0),
        (5e-5, 0.0, 0.0, 0.0),
        (0.0, -1e-4, 0.0, 0.0),
        (0.0, 1e-4, 0.0, 0.0),
        (5e-5, -1e-4, 0.0, 0.0),
        (0.0, 0.0, 0.008, 0.0),
        (0.0, 0.0, -0.5, 0.0),
        (0.0, 0.0, 0.0, 0.4),
        (5e-5, 0.0, 0.0, 0.4),
        (0.0, 0.0, 0.008, 0.4),
        (0.0, 0.0, -0.05, 0.4),
        (0.0, 0.0, 0.05, 0.0),
    ] {
        let case = format!("loose {by}, bottom {off}, lean {lean}, turned {turn}");
        // A place in the slot's own directions.
        let own = |x: f64, y: f64| [x * turn.cos() + y * turn.sin(), y * turn.cos() - x * turn.sin()];
        let text = made(lean, turn);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Part.step");
        std::fs::write(&path, loosened(&text, by)).unwrap();
        let mut s = Session::default();
        run(&mut s, "file.insert_step", json!({"path": path.to_string_lossy()}));
        let name = s.world_state().unwrap().bodies[0].name.clone();
        if name != "Part" {
            run(&mut s, "body.rename", json!({"body": name, "name": "Part"}));
        }
        run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
        let around = json!({"side": 2.0, "top": 0.0, "bottom": 0.0});
        let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": around}));
        let setup = setup["setup"].as_str().unwrap().to_string();
        let foot = |y: f64| edge_where(&s, |p| (own(p.x, p.y)[1] - y).abs() < 0.01 && (p.z - 9.0).abs() < 0.01);
        let edges = [foot(18.0), foot(43.0)];
        let mut passes = passes(20.0, 9.0 + off);
        passes["stepdown"] = json!(20.0);
        passes["stepover"] = json!(1.5);
        passes["lead_radius"] = json!(1.5);
        let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "passes": passes, "side": "outside", "open_chain": true, "stepovers": 2});
        let op = add_op(&mut s, &setup, kind);
        let found = findings_of(&mut s, &op);
        if lean > 0.01 {
            assert!(found.iter().any(|(k, _)| k == "part_blocked"), "{case}: {found:?}");
            continue;
        }
        let c: Vec<[f64; 2]> = cuts_at(&mut s, &op, 9.0 + off).iter().map(|p| own(p[0], p[1])).collect();
        for y in [23.0, 24.5, 38.0, 36.5] {
            let on: Vec<f64> = c.iter().filter(|p| (p[1] - y).abs() < 0.01).map(|p| p[0]).collect();
            let (from, to) = on.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), x| (a.min(*x), b.max(*x)));
            if from > -5.0 || to < 75.0 {
                bad.push(format!("{case}, pass {y}: {from} to {to}"));
            }
        }
        // It comes down and goes up clear of the part at both ends, and nothing is said in red.
        let moves = moves_of(&mut s, &op);
        let plunged = moves.windows(2).any(|w| {
            let x = own(w[1].to[0], w[1].to[1])[0];
            w[1].to[2] < 19.0 && w[1].to[2] < w[0].to[2] - 1e-9 && x > -4.9 && x < 74.9
        });
        if found.iter().any(|(k, _)| k != "note") || plunged {
            bad.push(format!("{case}: {found:?}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A pocket open at the front, its walls' foot rounded, in a part whose edges miss each other by a
/// hair at every corner. A contour of one top edge is made; the pocket's walls are cut out past the
/// open end; and nothing is read a second time than on the same part drawn exactly.
#[test]
fn corners_that_miss_by_a_hair_cost_no_toolpath_no_run_out_and_no_time() {
    use solidcraft_kernel_api::{BoolOp, Vec3};
    let v = Vec3::new;
    let mut b = solidcraft_kernel::box_solid(v(0.0, 0.0, 0.0), v(60.0, 40.0, 20.0)).unwrap();
    let pocket = solidcraft_kernel::box_solid(v(10.0, -5.0, 8.0), v(40.0, 28.0, 25.0)).unwrap();
    let pocket = solidcraft_kernel::fillet(&pocket, &[v(10.0, 28.0, 12.0), v(40.0, 28.0, 12.0)], 8.0).unwrap();
    let pocket = solidcraft_kernel::fillet(&pocket, &[v(25.0, 28.0, 8.0), v(10.0, 0.0, 8.0), v(40.0, 0.0, 8.0)], 1.0).unwrap();
    b = solidcraft_kernel::boolean(&b, &pocket, BoolOp::Cut).unwrap().unwrap();
    let text = solidcraft_kernel::step_export(&[&b], "look-alike").unwrap();
    let made = |by: f64| {
        let dir = tempfile::Builder::new().prefix("solidcraft-loose-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap();
        let path = dir.path().join("Part.step");
        std::fs::write(&path, loosened(&text, by)).unwrap();
        let mut s = Session::default();
        run(&mut s, "file.insert_step", json!({"path": path.to_string_lossy()}));
        let name = s.world_state().unwrap().bodies[0].name.clone();
        if name != "Part" {
            run(&mut s, "body.rename", json!({"body": name, "name": "Part"}));
        }
        run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
        let around = json!({"side": 1.0, "top": 0.0, "bottom": 0.0});
        let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": around}));
        let setup = setup["setup"].as_str().unwrap().to_string();
        let near = |a: f64, b: f64| (a - b).abs() < 1e-2;
        let foot: Vec<String> = {
            let st = s.world_state().unwrap();
            let b = st.body("Part").unwrap();
            let names = solidcraft_doc::naming::edge_names(b);
            let on = |pts: &[Vec3]| pts.len() >= 2 && pts.iter().all(|p| near(p.z, 8.0)) && !pts.iter().all(|p| near(p.y, 0.0));
            let edges = b.body.edge_faces_and_points();
            edges.iter().enumerate().filter(|(_, (_, pts))| on(pts)).map(|(i, _)| format_geometry_ref("Part", &names[i])).collect()
        };
        assert_eq!(foot.len(), 5, "{foot:?}");
        let back = edge_where(&s, |p| near(p.z, 20.0) && near(p.y, 40.0));
        let contour = |edges: &[String], bottom: f64| json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "passes": passes(20.0, bottom), "side": "outside", "open_chain": true});
        let one = add_op(&mut s, &setup, contour(&[back.clone()], 15.0));
        let around = add_op(
            &mut s,
            &setup,
            json!({"kind": "three_axis", "strategy": "contour2d", "edges": [back], "passes": passes(20.0, 15.0), "side": "outside"}),
        );
        let walls = add_op(&mut s, &setup, contour(&foot, 8.0));
        let notes: Vec<String> = [&one, &around, &walls].iter().flat_map(|op| findings_of(&mut s, op)).map(|(k, t)| format!("{k}: {t}")).collect();
        let first = cuts_at(&mut s, &one, 15.0).len().min(cuts_at(&mut s, &around, 15.0).len());
        let front = cuts_at(&mut s, &walls, 8.0).iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
        SECTIONS_READ.with(|n| n.set(0));
        let started = std::time::Instant::now();
        run(&mut s, "cam.operation.update", json!({"operation": walls, "cutting_feed": 900.0}));
        run(&mut s, "cam.operation.generate", json!({"operation": walls}));
        println!(
            "{by}: {first} cuts, front {front}, {} sections, {:.2} s, {notes:?}",
            SECTIONS_READ.with(std::cell::Cell::get),
            started.elapsed().as_secs_f64()
        );
        (first, front, notes)
    };
    for by in [0.0, 3e-6, 3e-5] {
        let (first, front, notes) = made(by);
        assert!(first > 0, "{by}: {notes:?}");
        // The tool's middle ends a radius or more out past the stock's front, 1 off the part.
        assert!(front < -6.0, "{by}: the walls end at {front}: {notes:?}");
        assert!(!notes.iter().any(|n| n.contains("stands past this end") || n.contains("could not be read")), "{by}: {notes:?}");
    }
}

/// A Face over a big part read every height of it, minutes for one with thousands of faces, though
/// the tool never goes below its bottom.
#[test]
fn a_face_reads_only_what_other_bodies_have_above_its_bottom() {
    use solidcraft_cam_toolpath::probe::ObstacleKind;
    let mut s = Session::default();
    // Steps at 10, 20 and 30 mm, and a lug beside them up to 30.5.
    for (z, length) in [(0, 90), (10, 60), (20, 30)] {
        let operation = if z == 0 { "new" } else { "join" };
        let targets: &[&str] = if z == 0 { &[] } else { &["Part"] };
        run(
            &mut s,
            "solid.box",
            json!({"length": length, "width": 40, "height": 10, "corner": [0, 0, z], "operation": operation, "targets": targets, "body_name": "Part"}),
        );
    }
    run(&mut s, "solid.box", json!({"length": 20, "width": 40, "height": 30.5, "corner": [100, 0, 0], "operation": "new", "body_name": "Lug"}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let around = json!({"side": 2.0, "top": 1.0, "bottom": 0.0});
    let made = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part", "Lug"], "stock_around": around}));
    let setup = made["setup"].as_str().unwrap().to_string();
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(31.5, 22.0)}));
    let st = s.world_state().unwrap();
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let setup = &s.doc.manufacture.setups[0];
    let OperationKind::ThreeAxis(strategy) = &setup.operations[0].kind else { panic!("{op}") };
    let OtherParts { parts, findings, read } = other_parts(&st, setup, &setup.part_bodies, &frame, strategy, &[], Stop::NEVER);
    assert!(findings.is_empty(), "{findings:?}");
    // The top step and the lug, as a whole reading has them; the two steps under the bottom are left out.
    let whole = |name: &str| prisms(&frame, st.body(name).unwrap(), ObstacleKind::Part).unwrap();
    let want = [whole("Part").split_off(2), whole("Lug")].concat();
    assert_eq!(parts, want);
    assert_eq!(read, ["Part", "Lug"]);
    // A stop is heard before the first reading.
    let stop = AtomicBool::new(true);
    assert!(other_parts(&st, setup, &setup.part_bodies, &frame, strategy, &[], Stop::on(&stop)).parts.is_empty());
}

#[test]
fn kept_sections_make_room_for_the_bodies_asked_for_last() {
    let mut s = Session::default();
    for (i, name) in ["A", "B", "C"].into_iter().enumerate() {
        run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10, "corner": [20 * i, 0, 0], "operation": "new", "body_name": name}));
    }
    let st = s.world_state().unwrap();
    let body = |name: &str| &st.body(name).unwrap().body;
    let square = || Some(vec![rectangle([0.0; 3], [1.0; 3])]);
    let mut kept = SectionStore { all: Vec::new(), bodies: 2, sides: 12 };
    kept.keep(body("A"), vec![1], square());
    kept.keep(body("B"), vec![1], None);
    assert_eq!(kept.had(body("A"), &[1]), Some(square()));
    assert_eq!(kept.had(body("B"), &[1]), Some(None), "a refusal is kept too");
    assert_eq!(kept.had(body("A"), &[2]), None);
    // A third body: the one asked for longest ago goes.
    kept.keep(body("C"), vec![1], square());
    assert_eq!(kept.had(body("A"), &[1]), None);
    assert_eq!(kept.had(body("B"), &[1]), Some(None));
    // Ten sides of it leave no room for B's one and another five; a third square doesn't fit at all.
    kept.keep(body("C"), vec![2], square());
    assert_eq!(kept.had(body("C"), &[2]), Some(square()));
    kept.keep(body("C"), vec![3], square());
    assert_eq!(kept.had(body("B"), &[1]), None);
    assert_eq!((kept.had(body("C"), &[1]), kept.had(body("C"), &[3])), (Some(square()), None));
}

/// A session with boxes on Z 0, each a name and its size, the first the setup's part, in stock 2 mm past it.
fn boxes(sizes: &[(&str, [f64; 3])]) -> (Session, String) {
    let mut s = Session::default();
    for (name, [x, y, z]) in sizes {
        run(&mut s, "solid.box", json!({"length": x, "width": y, "height": z, "corner": [0, 0, 0], "operation": "new", "body_name": name}));
    }
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let around = json!({"side": 2.0, "top": 1.0, "bottom": 0.0});
    let made = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": [sizes[0].0], "stock_around": around}));
    let setup = made["setup"].as_str().unwrap().to_string();
    (s, setup)
}

/// The names of `body`'s faces that look up at `z`, without the body.
fn faces_up(s: &Session, body: &str, z: f64) -> Vec<String> {
    let st = s.world_state().unwrap();
    let b = st.body(body).unwrap();
    let up = |i: &usize| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Plane { normal, point }) if normal.z > 0.99 && (point.z - z).abs() < 1e-6);
    let names = solidcraft_doc::naming::face_names(b);
    (0..names.len()).filter(up).map(|i| names[i].clone()).collect()
}

/// The names of `body`'s edges that lie at `z`, without the body.
fn edges_at(s: &Session, body: &str, z: f64) -> Vec<String> {
    let st = s.world_state().unwrap();
    let b = st.body(body).unwrap();
    let names = solidcraft_doc::naming::edge_names(b);
    let level = |p: &[solidcraft_kernel_api::Vec3]| p.iter().all(|q| (q.z - z).abs() < 1e-6);
    b.body.edge_faces_and_points().iter().enumerate().filter(|(_, (_, p))| level(&p[..])).map(|(i, _)| names[i].clone()).collect()
}

fn on_body(body: &str, names: &[String]) -> Vec<String> {
    names.iter().map(|n| format_geometry_ref(body, n)).collect()
}

fn in_place(s: &mut Session, op: &str, bodies: &[&str]) {
    run(s, "cam.operation.update", json!({"operation": op, "model": {"set": {"bodies": bodies, "in_place": true}}}));
}

/// A pocket toolpath machines a lower body in the part's place: between its two pockets the part itself
/// still stands, and the tool goes over it, whatever heights were typed.
#[test]
fn a_pocket_on_a_body_in_place_of_the_part_never_rapids_through_the_part() {
    let (mut s, setup) = boxes(&[("Part", [100.0, 40.0, 20.0]), ("Low", [100.0, 40.0, 12.0])]);
    for x in [10, 60] {
        run(
            &mut s,
            "solid.box",
            json!({"length": 30, "width": 20, "height": 20, "corner": [x, 10, 10], "operation": "cut", "targets": ["Part", "Low"]}),
        );
    }
    let floors = on_body("Low", &faces_up(&s, "Low", 10.0));
    assert_eq!(floors.len(), 2);
    let mut low = passes(12.0, 10.0);
    low["retract_height"] = json!(13.0);
    low["clearance_height"] = json!(14.0);
    for strategy in ["pocket2d", "adaptive2d"] {
        let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": strategy, "faces": floors, "optimal_load": 2.0, "passes": low}));
        in_place(&mut s, &op, &["Low"]);
        run(&mut s, "cam.operation.generate", json!({"operation": op}));
        let m = moves_of(&mut s, &op);
        let cut = |x0: f64| m.iter().any(|m| m.kind != MoveKind::Rapid && (m.to[2] - 10.0).abs() < 1e-6 && m.to[0] > x0 && m.to[0] < x0 + 30.0);
        assert!(cut(10.0) && cut(60.0), "{strategy}: both pockets are cut");
        // From one to the other the tool crosses X 50, where the part is 20 high under it.
        let over: Vec<f64> = m.windows(2).filter(|w| (w[0].to[0] - 50.0) * (w[1].to[0] - 50.0) <= 0.0).map(|w| w[0].to[2].min(w[1].to[2])).collect();
        assert!(!over.is_empty() && over.iter().all(|z| *z > 20.0), "{strategy}: {over:?}");
        let said = run(&mut s, "cam.simulate", json!({"setup": setup}))["alerts"].to_string().to_lowercase();
        assert!(!said.contains("rapid"), "{strategy}: {said}");
        run(&mut s, "cam.operation.delete", json!({"operation": op}));
    }
}

/// Bodies with edges of the same names: a contour goes round the one its pick is on, or, by a name alone,
/// the one it machines. With one body of the two in the part's place gone, the part is kept off again.
#[test]
fn a_contour_goes_round_the_body_it_machines() {
    let (mut s, setup) = boxes(&[("Part", [60.0, 40.0, 20.0]), ("Short", [40.0, 40.0, 20.0]), ("Extra", [10.0, 10.0, 20.0])]);
    let foot = |body| edges_at(&s, body, 0.0);
    let (part, short) = (foot("Part"), foot("Short"));
    let round =
        |edges: &[String]| json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "side": "outside", "passes": passes(21.0, 0.0)});
    let ops = [&part, &short, &short].map(|edges| add_op(&mut s, &setup, round(edges)));
    in_place(&mut s, &ops[1], &["Short"]);
    run(&mut s, "cam.operation.update", json!({"operation": ops[2], "kind": round(&on_body("Short", &short))}));
    in_place(&mut s, &ops[2], &["Short", "Extra"]);
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    // Cuts along the far end at X `x`, in the middle of the part's width.
    let along = |s: &mut Session, op: &str, x: f64| {
        let m = moves_of(s, op);
        m.windows(2).any(|w| {
            let side = w.iter().all(|m| (m.to[0] - x).abs() < 1e-6 && m.to[2] < 1e-6);
            w[1].kind != MoveKind::Rapid && side && (w[0].to[1] - 20.0) * (w[1].to[1] - 20.0) <= 0.0
        })
    };
    let ends = [0, 1, 2].map(|k| [along(&mut s, &ops[k], 65.0), along(&mut s, &ops[k], 45.0)]);
    assert_eq!(ends, [[true, false], [false, true], [false, true]]);

    // Out of date with either body changed.
    let current = |s: &Session, op: &str| shown_toolpaths(s).iter().any(|t| t.operation == *op);
    assert!(current(&s, &ops[1]));
    for body in ["Short", "Part"] {
        let nick = json!({"length": 2, "width": 2, "height": 2, "corner": [0, 0, 18], "operation": "cut", "targets": [body]});
        run(&mut s, "solid.box", nick);
        assert!(!current(&s, &ops[1]), "still current with {body} changed");
        run(&mut s, "cam.operation.generate", json!({"operation": ops[1]}));
        assert!(current(&s, &ops[1]));
    }

    // One of two gone: said in red, and the part isn't cut into.
    run(&mut s, "solid.remove", json!({"bodies": ["Extra"]}));
    let found = findings_of(&mut s, &ops[2]);
    assert!(found.iter().any(|(kind, _)| kind == "model_body_left_out"), "{found:?}");
    let inside = moves_of(&mut s, &ops[2]).iter().any(|m| m.to[2] < 19.9 && m.to[0] > 0.0 && m.to[0] < 60.0 && m.to[1] > 0.0 && m.to[1] < 40.0);
    assert!(!inside, "cut into the part");
}

/// Splits a body, and answers with its halves alone: the design has the setup's stock in it too.
fn halves_of(s: &mut Session, split: Value) -> Vec<String> {
    let of = split["body"].as_str().unwrap().to_string();
    let created: Vec<String> = serde_json::from_value(run(s, "solid.split_body", split)["created_bodies"].clone()).unwrap();
    std::iter::once(of).chain(created).collect()
}

/// Two halves of one block have like-named edges: a pick on the one that isn't machined is left out, not
/// read as the other's.
#[test]
fn a_pick_on_a_body_out_of_the_model_is_never_a_like_named_edge_of_one_in_it() {
    let (mut s, setup) = boxes(&[("Part", [100.0, 40.0, 20.0])]);
    let half = json!({"body": "Part", "plane": {"origin": [60, 0, 0], "normal": [1, 0, 0]}});
    let halves = halves_of(&mut s, half);
    let edge = edges_at(&s, &halves[0], 0.0).into_iter().find(|e| edges_at(&s, &halves[1], 0.0).contains(e)).expect("a like-named edge");
    let on = |body: &str| json!({"kind": "three_axis", "strategy": "contour2d", "edges": on_body(body, &[edge.clone()]), "side": "outside", "passes": passes(21.0, 0.0)});
    let op = add_op(&mut s, &setup, on(&halves[1]));
    in_place(&mut s, &op, &[&halves[1]]);
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op})).to_string();
    assert!(!g.contains("none of its picks"), "{g}");
    run(&mut s, "cam.operation.update", json!({"operation": op, "kind": on(&halves[0])}));
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op})).to_string();
    assert!(g.contains("none of its picks is on a body in this toolpath's model"), "{g}");
}

/// The part stands 30 over the body faced in its place: the cutter runs beside it as if it weren't
/// there, a holder wide enough to hit it stays off.
#[test]
fn a_face_on_a_body_in_place_of_the_part_keeps_its_holder_off_the_part() {
    use solidcraft_doc::manufacture::model::{Holder, HolderSegment};
    let (mut s, setup) = boxes(&[("Part", [80.0, 40.0, 10.0]), ("Low", [80.0, 40.0, 10.0])]);
    run(&mut s, "solid.box", json!({"length": 10, "width": 40, "height": 40, "corner": [35, 0, 10], "operation": "join", "targets": ["Part"]}));
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(11.0, 10.0)}));
    in_place(&mut s, &op, &["Low"]);
    // How far the straight cuts stay from the wall, 10 thick and as wide as the plate.
    let mut nearest = |stick_out: f64, flutes: f64| {
        let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
        let tool = m.tools.iter_mut().find(|t| t.id == "T1").unwrap();
        (tool.body_length, tool.shoulder_length, tool.flute_length) = (stick_out, flutes, flutes);
        let nose = HolderSegment { height: 30.0, lower_diameter: 30.0, upper_diameter: 30.0 };
        tool.holder = Some(Holder { description: "nose".into(), product_id: None, segments: vec![nose] });
        run(&mut s, "cam.operation.generate", json!({"operation": op}));
        let m = moves_of(&mut s, &op);
        let cuts = m.windows(2).filter(|w| w[1].kind == MoveKind::Linear && w[0].to[2].max(w[1].to[2]) < 10.5);
        let off = |v: f64, lo: f64, hi: f64| (lo - v).max(v - hi).max(0.0);
        let near = |w: &[Move]| {
            let at = |k: usize, i: i32| w[0].to[k] + (w[1].to[k] - w[0].to[k]) * f64::from(i) / 100.0;
            (0..=100).map(|i| off(at(0, i), 35.0, 45.0).hypot(off(at(1, i), 0.0, 40.0))).fold(f64::INFINITY, f64::min)
        };
        cuts.map(near).fold(f64::INFINITY, f64::min)
    };
    // Its flutes taller than the wall: the cutter goes by the plate alone.
    assert_eq!(nearest(80.0, 60.0), 0.0);
    // The holder is 15 round, and under the wall's top.
    let near = nearest(20.0, 15.0);
    assert!((14.989..19.0).contains(&near), "{near}");
}

/// A chamfer on an edge only the body in the part's place has, with the part's metal there: made as
/// asked, and the check of the real part says so in red.
#[test]
fn a_chamfer_on_a_body_in_place_of_the_part_is_a_gouge_where_the_part_stands() {
    let (mut s, setup) = boxes(&[("Part", [60.0, 40.0, 20.0]), ("Low", [60.0, 40.0, 10.0])]);
    let mut pointed = tool_of("C1", 2, "chamfer_mill", 10.0);
    pointed["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [pointed]}));
    let edge = on_body("Low", &edges_at(&s, "Low", 10.0));
    let op =
        add_op_with(&mut s, &setup, "C1", json!({"kind": "three_axis", "strategy": "chamfer2d", "edges": edge, "width": 1.0, "tip_offset": 0.5}));
    in_place(&mut s, &op, &["Low"]);
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!(moves_of(&mut s, &op).iter().any(|m| m.kind != MoveKind::Rapid && m.to[2] < 10.0));
    let said = run(&mut s, "cam.simulate", json!({"setup": setup}))["alerts"].to_string().to_lowercase();
    assert!(said.contains("gouge") || said.contains("cuts into"), "{said}");
}

/// A face picked on a step runs its passes past the step into the wall behind it: said in red, at the
/// wall and no higher than it stands. With nothing over the picked face there is nothing to say.
#[test]
fn a_face_on_a_step_says_where_its_passes_run_into_the_wall_behind_it() {
    let (mut s, setup) = boxes(&[("Part", [80.0, 40.0, 10.0])]);
    run(&mut s, "solid.box", json!({"length": 20, "width": 40, "height": 30, "corner": [60, 0, 10], "operation": "join", "targets": ["Part"]}));
    let walls = |s: &mut Session, z: f64| -> Vec<[f64; 3]> {
        let outline = faces_up(s, "Part", z);
        assert_eq!(outline.len(), 1, "{outline:?}");
        let op = add_op(s, &setup, json!({"kind": "three_axis", "strategy": "face", "outline": outline, "passes": passes(z + 1.0, z)}));
        run(s, "cam.operation.generate", json!({"operation": op}));
        let t = run(s, "cam.toolpath", json!({"operation": op}));
        let said: Vec<Finding> = serde_json::from_value(t["toolpath"]["findings"].clone()).unwrap_or_default();
        said.iter()
            .filter(|f| matches!(&f.kind, FindingKind::PartNotKept { why, .. } if why.contains("run past the outline into it")))
            .map(|f| f.at)
            .collect()
    };
    let low = walls(&mut s, 10.0);
    assert_eq!(low.len(), 1, "{low:?}");
    assert!(low[0][0] > 59.99 && low[0][2] < 10.01, "{low:?}");
    assert_eq!(walls(&mut s, 40.0), Vec::<[f64; 3]>::new());
}

/// Edges round a slanted top climb with it. Seen down the tool axis they lie on the upright walls under
/// them, so a contour picked on them cuts what one picked at the walls' foot does, and one of them alone
/// is an open contour along its own wall. An edge between two slants has no wall: left out in red.
#[test]
fn a_contour_of_climbing_edges_follows_the_walls_under_them() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    let low = |s: &mut Session, body: &str, normal: [f64; 3]| -> String {
        let halves = halves_of(s, json!({"body": body, "plane": {"origin": [30, 20, 14], "normal": normal}}));
        halves.into_iter().find(|n| !edges_at(s, n, 0.0).is_empty()).unwrap()
    };
    let part = low(&mut s, "Part", [0.2, 0.0, 1.0]);
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let around = json!({"side": 2.0, "top": 1.0, "bottom": 0.0});
    let made = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": [part], "stock_around": around}));
    let setup = made["setup"].as_str().unwrap().to_string();
    // The edges with a height range that `wanted` takes.
    let edges = |s: &Session, body: &str, wanted: &dyn Fn(f64, f64) -> bool| -> Vec<String> {
        let st = s.world_state().unwrap();
        let b = st.body(body).unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let range = |p: &[solidcraft_kernel_api::Vec3]| p.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), q| (lo.min(q.z), hi.max(q.z)));
        let all = b.body.edge_faces_and_points();
        let mine = all.iter().enumerate().filter(|(_, (_, p))| {
            let (lo, hi) = range(&p[..]);
            wanted(lo, hi)
        });
        mine.map(|(i, _)| format_geometry_ref(body, &names[i])).collect()
    };
    let top = edges(&s, &part, &|lo, _| lo > 1.0);
    let climbing = edges(&s, &part, &|lo, hi| lo > 1.0 && hi - lo > 1.0);
    assert_eq!((top.len(), climbing.len()), (4, 2));
    let contour = |edges: &[String], open: bool| json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "side": "outside", "open_chain": open, "passes": passes(21.0, 0.0)});
    let cuts = |s: &mut Session, kind: Value| -> Vec<[f64; 3]> {
        let op = add_op(s, &setup, kind);
        run(s, "cam.operation.generate", json!({"operation": op}));
        let m = moves_of(s, &op);
        m.iter().filter(|m| m.kind != MoveKind::Rapid && m.to[2] < 1e-6).map(|m| m.to.map(|v| (v * 1e4).round() / 1e4)).collect()
    };
    let bottom = on_body(&part, &edges_at(&s, &part, 0.0));
    let foot = cuts(&mut s, contour(&bottom, false));
    assert!(foot.len() > 4, "{foot:?}");
    // The same way round, from whichever long side it starts on.
    let round = |m: Vec<[f64; 3]>| {
        let mut sides: Vec<[[f64; 3]; 2]> =
            m.windows(2).map(|w| [w[0], w[1]]).filter(|[a, b]| a[1] != b[1] || (a[1] != -5.0 && a[1] != 45.0)).collect();
        sides.sort_by(|a, b| a.partial_cmp(b).unwrap());
        sides
    };
    let foot = round(foot);
    assert_eq!(round(cuts(&mut s, contour(&top, false))), foot);
    assert_eq!(round(cuts(&mut s, contour(&climbing[..1], false))), foot);
    let along = cuts(&mut s, contour(&climbing[..1], true));
    let y = along[0][1];
    assert!([-5.0, 45.0].contains(&y) && along.iter().all(|p| p[1] == y), "{along:?}");

    let roof = low(&mut s, &part, [0.0, 0.3, 1.0]);
    let ridge = edges(&s, &roof, &|lo, hi| lo > 1.0 && hi - lo > 1.0);
    let st = s.world_state().unwrap();
    let names = solidcraft_doc::naming::edge_names(st.body(&roof).unwrap());
    let inside = |p: &[solidcraft_kernel_api::Vec3]| {
        let mid = p.iter().fold([0.0; 2], |m, q| [m[0] + q.x / p.len() as f64, m[1] + q.y / p.len() as f64]);
        mid[0] > 1.0 && mid[0] < 59.0 && mid[1] > 1.0 && mid[1] < 39.0
    };
    let over: Vec<String> = st
        .body(&roof)
        .unwrap()
        .body
        .edge_faces_and_points()
        .iter()
        .enumerate()
        .filter(|(_, (_, p))| inside(&p[..]))
        .map(|(i, _)| format_geometry_ref(&roof, &names[i]))
        .collect();
    let ridge: Vec<String> = ridge.into_iter().filter(|e| over.contains(e)).collect();
    assert_eq!(ridge.len(), 1, "{ridge:?}");
    run(&mut s, "cam.setup.update", json!({"setup": setup, "part_bodies": [roof]}));
    let op = add_op(&mut s, &setup, contour(&ridge, false));
    let said = run(&mut s, "cam.operation.generate", json!({"operation": op})).to_string();
    assert!(said.contains("no upright wall runs along it"), "{said}");
}

/// A chain picked up and down the steps of a wall's top edge is one contour along the wall, at the
/// bottom height, and the upright edges between the steps are not left out in red.
#[test]
fn a_chain_up_and_down_the_steps_of_a_wall_is_one_contour_at_the_bottom() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 25, "width": 40, "height": 8, "corner": [20, 0, 12], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let made =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}));
    let setup = made["setup"].as_str().unwrap().to_string();
    // The front wall's edges but its foot and its two ends: three level, two upright.
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::edge_names(b);
    let all = b.body.edge_faces_and_points();
    let front = |p: &[Vec3]| p.iter().all(|p| p.y.abs() < 1e-9 && p.z > 1.0) && !p.iter().all(|q| q.x.abs() < 1e-9 || (q.x - 60.0).abs() < 1e-9);
    let mut steps: Vec<(f64, String)> = Vec::new();
    for (i, (_, p)) in all.iter().enumerate().filter(|(_, (_, p))| front(&p[..])) {
        steps.push((p.iter().map(|p| p.x).sum::<f64>() / p.len() as f64, format_geometry_ref("Part", &names[i])));
    }
    steps.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(steps.len(), 5, "{steps:?}");
    let steps: Vec<String> = steps.into_iter().map(|(_, e)| e).collect();
    let made = |s: &mut Session, edges: &[String]| -> (Vec<Move>, Value) {
        let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "side": "outside", "open_chain": true, "passes": passes(21.0, 0.0)});
        let op = add_op(s, &setup, kind);
        let said = run(s, "cam.operation.generate", json!({"operation": op}))["generated"][0]["findings"].clone();
        (moves_of(s, &op), said)
    };
    let foot = vec![front_bottom_edge(&s)];
    let cut = |m: &[Move]| -> Vec<[f64; 3]> {
        m.iter().filter(|m| m.kind != MoveKind::Rapid && m.to[2] < 1e-6).map(|m| m.to.map(|v| (v * 1e4).round() / 1e4)).collect()
    };
    let (along, said) = made(&mut s, &steps);
    let (at_foot, _) = made(&mut s, &foot);
    assert!(!cut(&at_foot).is_empty());
    let ends = |p: Vec<[f64; 3]>| p.iter().fold([f64::INFINITY, f64::NEG_INFINITY], |x, p| [x[0].min(p[0]), x[1].max(p[0])]);
    assert_eq!(ends(cut(&along)), ends(cut(&at_foot)));
    assert!(cut(&along).iter().all(|p| p[1] == -5.0), "{along:?}");
    assert!(!said.to_string().contains("left_out"), "{said}");
    // Once down, not once a step.
    let downs = |m: &[Move]| m.windows(2).filter(|w| w[1].to[2] < 1e-6 && w[0].to[2] > 1.0).count();
    assert_eq!(downs(&along), downs(&at_foot));
    // An upright edge alone says why there is nothing to follow.
    let (_, said) = made(&mut s, &steps[1..2]);
    assert!(said.to_string().contains("stands upright"), "{said}");
}

/// Edges along the foot of a wall whose floor steps up from 10 to 15 at x 30: cut at the lower
/// foot the chain runs through the higher floor, which the part check says; at the higher it is clear.
#[test]
fn a_chain_along_a_walls_foot_below_the_higher_floor_says_so() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 60, "height": 30, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 30, "width": 40, "height": 20, "corner": [0, 0, 10], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "solid.box", json!({"length": 30, "width": 40, "height": 15, "corner": [30, 0, 15], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let around = json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 2.0}});
    let setup = run(&mut s, "cam.setup.create", around)["setup"].as_str().unwrap().to_string();
    let foot = |z: f64| edge_where(&s, |p| (p.y - 40.0).abs() < 1e-6 && (p.z - z).abs() < 1e-6);
    let step = edge_where(&s, |p| (p.y - 40.0).abs() < 1e-6 && (p.x - 30.0).abs() < 1e-6 && p.z < 15.1);
    let edges = [foot(10.0), step, foot(15.0)];
    let highest = |edges: &[String]| {
        let st = s.world_state().unwrap();
        super::super::manufacture_plane::highest_foot(&st, &s, &setup, None, edges)
    };
    let zero = highest(&edges[..1]).expect("the lower floor");
    assert!((highest(&edges).unwrap() - zero - 5.0).abs() < 1e-9);
    // The rims over the same wall and at the front of the floors, and the part's lower edges, are no foot.
    let rim = |y: f64, z: f64| edge_where(&s, |p| (p.y - y).abs() < 1e-6 && (p.z - z).abs() < 1e-6);
    assert_eq!(highest(&[rim(40.0, 30.0), rim(0.0, 15.0), rim(0.0, 10.0), rim(0.0, 0.0), rim(60.0, 0.0)]), None);
    for (bottom, gouges) in [(10.0, true), (15.0, false)] {
        let op = json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "passes": passes(30.0, bottom), "side": "outside", "open_chain": true});
        let op = add_op(&mut s, &setup, op);
        let issues = run(&mut s, "cam.simulate", json!({"setup": setup}))["issues"].clone();
        let gouge = |i: &serde_json::Value| i["kind"] == "gouge" && i["operation"] == json!(op) && i["at"][0].as_f64().unwrap() > 30.0;
        assert_eq!(issues.as_array().unwrap().iter().any(gouge), gouges, "bottom {bottom}: {issues}");
        run(&mut s, "cam.operation.delete", json!({"operation": op}));
    }
}

/// Cuts a far corner off the stock of `setup` in its component, in the design's axes.
fn cut_the_stocks_corner(s: &mut Session, setup: &str, size: [f64; 3], corner: [f64; 3]) {
    let piece = s.doc.manufacture.setup(setup).unwrap().stock_piece.clone().unwrap();
    let body = crate::cmd::manufacture_fixture_piece::piece_bodies(s, &piece).remove(0);
    run(s, "component.activate", json!({"component": piece.component}));
    run(s, "solid.box", json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "cut", "targets": [body]}));
    run(s, "component.activate", json!({"component": 0}));
    assert!(s.doc.manufacture.setup(setup).unwrap().stock_typed.is_some());
}

/// Vera, 2026-12-27: a boss bored from outside the stock, and an open slot, make the same moves
/// after a far corner is cut off the stock in Design as before.
#[test]
fn a_corner_cut_off_the_stock_in_design_changes_no_bore() {
    let moves = |s: &mut Session, op: &str| {
        run(s, "cam.operation.generate", json!({"operation": op}));
        run(s, "cam.toolpath", json!({"operation": op}))["toolpath"]["moves"].clone()
    };
    let (mut s, setup) = plate();
    let on_plate = json!({"radius": 5, "height": 5, "base": [20, 20, 20], "axis": [0, 0, 1], "operation": "join", "targets": ["Part"]});
    run(&mut s, "solid.cylinder", on_plate);
    run(&mut s, "cam.tools.add", json!({"tools": [tool_of("T2", 2, "flat_end_mill", 6.0)]}));
    let wall = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 5.0).abs() < 1e-9));
    let boss = json!({"kind": "three_axis", "strategy": "bore", "holes": [wall], "internal": false, "passes": passes(25.0, 20.0)});
    let op = add_op_with(&mut s, &setup, "T2", boss);
    let before = moves(&mut s, &op);
    // Its own stock is no body for a toolpath to be made from.
    let stock = s.doc.manufacture.setup(&setup).unwrap().stock_piece.clone().unwrap();
    let stock = crate::cmd::manufacture_fixture_piece::piece_bodies(&s, &stock);
    let why = s.execute("cam.operation.update", &json!({"operation": op, "model": {"set": {"bodies": stock}}})).unwrap_err().to_string();
    assert!(why.contains("a fixture or the stock of a setup"), "{why}");
    // The corner farthest from the boss stays: the rounds from outside are as wide as it is far.
    cut_the_stocks_corner(&mut s, &setup, [10.0, 10.0, 100.0], [-8.0, 38.0, -20.0]);
    assert!(before.as_array().is_some_and(|m| !m.is_empty()));
    assert_eq!(moves(&mut s, &op), before, "the boss");

    // A slot through the plate's front, bored round its three walls and out through its mouth.
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 14, "width": 13, "height": 6, "corner": [44, -1, 15], "operation": "cut", "targets": ["Part"]}));
    let wall = |n: [f64; 2], at: f64| {
        face_named(&s, move |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x * n[0] + normal.y * n[1] > 0.99 && (point.x * n[0] + point.y * n[1] - at).abs() < 1e-9))
    };
    let walls = [wall([1.0, 0.0], 44.0), wall([-1.0, 0.0], -58.0), wall([0.0, -1.0], -12.0)];
    let slot = json!({"kind": "three_axis", "strategy": "bore", "holes": walls, "internal": true, "passes": passes(20.0, 15.0)});
    let op = add_op_with(&mut s, &setup, "T1", slot);
    let before = moves(&mut s, &op);
    cut_the_stocks_corner(&mut s, &setup, [10.0, 10.0, 100.0], [-8.0, 38.0, -20.0]);
    assert!(before.as_array().is_some_and(|m| !m.is_empty()));
    assert_eq!(moves(&mut s, &op), before, "the slot");
}

/// How often a contour along picked edges says that its passes cut into what reaches out below them.
fn said_under_the_edges(s: &mut Session, setup: &str, tool: &str, edges: &[String], side: &str, open: bool, bottom: f64) -> usize {
    let kind =
        json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "side": side, "open_chain": open, "passes": passes(31.0, bottom)});
    let op = add_op_with(s, setup, tool, kind);
    let said = run(s, "cam.operation.generate", json!({"operation": op})).to_string();
    let low = moves_of(s, &op).iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
    assert!((low - bottom).abs() < 1e-9, "cut as typed: {low} for {bottom}, {said}");
    said.matches("reaches out past the picked edges").count()
}

/// A block 40 x 40 x 30 with a shelf 12 up along its right side, and its setup.
fn block_with_a_shelf() -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 40, "height": 30, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 30, "width": 40, "height": 12, "corner": [40, 0, 0], "operation": "join", "targets": ["Part"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let around = json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 2.0}});
    let setup = run(&mut s, "cam.setup.create", around)["setup"].as_str().unwrap().to_string();
    (s, setup)
}

/// The edge of "Part" that lies on two planes, each an axis and where along it.
fn edge_on(s: &Session, a: (usize, f64), b: (usize, f64)) -> String {
    edge_where(s, |p| [a, b].iter().all(|(k, at)| ([p.x, p.y, p.z][*k] - at).abs() < 1e-6))
}

#[test]
fn a_bottom_under_a_shelf_beside_picked_edges_is_cut_and_said() {
    let (mut s, setup) = block_with_a_shelf();
    let top = |k: usize, at: f64| edge_on(&s, (k, at), (2, 30.0));
    let (left, right, front, back) = (top(0, 0.0), top(0, 40.0), top(1, 0.0), top(1, 40.0));
    let all = [left.clone(), right.clone(), front, back];
    for (bottom, over) in [(12.0, 0), (11.0, 1), (0.0, 1)] {
        assert_eq!(said_under_the_edges(&mut s, &setup, "T1", &all, "outside", false, bottom), over, "round it, {bottom}");
        assert_eq!(said_under_the_edges(&mut s, &setup, "T1", &[right.clone()], "outside", true, bottom), over, "along it, {bottom}");
        assert_eq!(said_under_the_edges(&mut s, &setup, "T1", &[left.clone()], "outside", true, bottom), 0, "on the other side, {bottom}");
    }
}

/// The shelf runs up into the wall in a fillet of 3: a sharp corner cuts it off at the shelf's own
/// height, a corner of the same radius leaves it. A pocket's floor is told the same way as a shelf.
#[test]
fn a_bottom_that_cuts_a_fillet_at_the_walls_foot_or_a_pockets_floor_is_said() {
    let (mut s, setup) = block_with_a_shelf();
    run(&mut s, "solid.fillet", json!({"edges": [[40, 20, 12]], "radius": 3.0, "body": "Part"}));
    let mut round = tool_of("T2", 2, "bull_nose_end_mill", 10.0);
    round["corner_radius"] = json!(3.0);
    run(&mut s, "cam.tools.add", json!({"tools": [round]}));
    let right = edge_on(&s, (0, 40.0), (2, 30.0));
    for (tool, bottom, over) in [("T1", 15.0, 0), ("T1", 12.0, 1), ("T2", 12.0, 0), ("T2", 11.0, 1)] {
        assert_eq!(said_under_the_edges(&mut s, &setup, tool, &[right.clone()], "outside", true, bottom), over, "{tool} at {bottom}");
    }
    run(&mut s, "solid.box", json!({"length": 24, "width": 24, "height": 10, "corner": [8, 8, 20], "operation": "cut", "targets": ["Part"]}));
    let rim: Vec<String> = [(0, 8.0), (0, 32.0), (1, 8.0), (1, 32.0)]
        .iter()
        .map(|a| {
            edge_where(&s, |p| {
                ([p.x, p.y][a.0] - a.1).abs() < 1e-6 && (p.z - 30.0).abs() < 1e-6 && p.x > 7.0 && p.x < 33.0 && p.y > 7.0 && p.y < 33.0
            })
        })
        .collect();
    for (bottom, over) in [(20.0, 0), (19.0, 1)] {
        assert_eq!(said_under_the_edges(&mut s, &setup, "T1", &rim, "inside", false, bottom), over, "in the pocket, {bottom}");
    }
}

#[test]
fn a_slot_that_runs_out_to_the_wall_is_milled_over_with_the_floor() {
    // A 4 x 3 x 1 in block with a pocket 3 x 2, .25 deep. A slot in its floor runs up to the wall
    // or under it: the floor's outline goes round it, and the stock over it was left standing.
    const IN: f64 = 25.4;
    // The slot (its size and corner), a spot over it, the tool, and whether it is milled over. The
    // fourth is wide enough for a toolpath of its own. The others are open above and leave the
    // pocket through its wall: they are milled over inside the pocket, and nothing goes on down
    // them.
    for (size, corner, spot, tool, over) in [
        ([0.4, 1.2, 0.5], [1.8, 1.6, 0.25], [2.0, 2.2], 10.0, true),
        ([0.75, 0.9, 0.5], [1.6, 1.6, 0.25], [1.975, 2.2], 10.0, true),
        ([3.0, 0.6, 0.5], [0.5, 1.9, 0.25], [2.0, 2.2], 10.0, true),
        ([1.4, 1.4, 0.5], [1.0, 1.1, 0.25], [1.7, 2.0], 10.0, false),
        ([0.25, 1.3, 0.75], [1.9, 1.55, 0.25], [2.025, 2.2], 10.0, true),
        ([0.25, 1.3, 0.75], [1.9, 1.55, 0.25], [2.025, 2.2], 4.0, true),
        ([0.25, 0.4, 0.75], [1.9, 2.5, 0.25], [2.025, 2.2], 4.0, true),
    ] {
        let mut s = Session::default();
        let mut block = |[l, w, h]: [f64; 3], [x, y, z]: [f64; 3], operation: &str| {
            let targets: &[&str] = if operation == "new" { &[] } else { &["Part"] };
            let p = json!({"length": l * IN, "width": w * IN, "height": h * IN, "corner": [x * IN, y * IN, z * IN], "operation": operation, "targets": targets, "body_name": "Part"});
            run(&mut s, "solid.box", p);
        };
        block([4.0, 3.0, 1.0], [0.0; 3], "new");
        block([3.0, 2.0, 0.25], [0.5, 0.5, 0.75], "cut");
        block(size, corner, "cut");
        run(&mut s, "cam.tools.add", json!({"tools": [tool_of("T1", 1, "flat_end_mill", tool)]}));
        let around = json!({"side": 0.0, "top": 0.0, "bottom": 0.0});
        let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": around}));
        let setup = setup["setup"].as_str().unwrap().to_string();
        let floor = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 0.75 * IN).abs() < 1e-6));
        for strategy in ["pocket2d", "adaptive2d"] {
            let mut kind = json!({"kind": "three_axis", "strategy": strategy, "faces": [&floor], "passes": passes(IN, 0.75 * IN)});
            kind["passes"]["stepover"] = json!(0.4 * tool);
            if strategy == "adaptive2d" {
                kind["optimal_load"] = json!(2.0);
                kind["from_outside"] = json!(false);
            }
            let op = add_op(&mut s, &setup, kind);
            // Only how it goes in and how much it takes is said, as in a pocket with no slot: no stock
            // is said to be left.
            let usual = ["straight_into_stock", "corner_engagement", "engagement_over_limit"];
            let said = findings_of(&mut s, &op);
            assert!(said.iter().all(|(kind, _)| usual.contains(&kind.as_str())), "{strategy}, slot {size:?}, tool {tool}: {said:?}");
            let moves = moves_of(&mut s, &op);
            let mut shown = moves.clone();
            shown.iter_mut().for_each(|m| m.to[2] += 15.0 - 0.75 * IN);
            assert_eq!(deep_near(&shown, spot[0] * IN, spot[1] * IN, tool / 2.0), over, "{strategy}, slot {size:?}, tool {tool}");
            // The walls stay: the tool's centre keeps its radius off them.
            let inside = |m: &&Move| m.to[2] < 0.7501 * IN;
            let half = tool / 2.0 / IN;
            for m in moves.iter().filter(inside) {
                let [x, y, _] = m.to.map(|v| v / IN);
                assert!(
                    x > 0.499 + half && x < 3.501 - half && y > 0.499 + half && y < 2.501 - half,
                    "{strategy}, slot {size:?}, tool {tool}: {x}, {y}"
                );
            }
        }
    }
}

/// Verify Vera, 2026-12-25: a look at one spot of the bar ran every earlier toolpath whole. Without
/// the moves that never come near it, the spot is cut just the same.
#[test]
fn a_block_is_cut_the_same_without_the_moves_that_stay_clear_of_it() {
    use solidcraft_cam_sim::{OperationRun, ProcessOptions, SetupRun, run_ends};
    let (s, _) = plate();
    let mut setup = s.doc.manufacture.setups[0].clone();
    setup.wcs = Wcs { origin: [3.0, -2.0, 1.0], x_axis: [0.0, 1.0, 0.0], z_axis: [0.0, 0.0, 1.0], ..setup.wcs };
    let tool = &s.doc.manufacture.tools[0];
    let go = |kind: MoveKind, to: [f64; 3]| Move { kind, to, axis: [0.0, 0.0, 1.0], feed: 500.0, role: Default::default() };
    let mut moves = vec![go(MoveKind::Rapid, [-20.0, -20.0, 30.0])];
    // Back and forth, stepping down, with an arc at each end and a rapid home between levels.
    for level in 0..6 {
        let z = 8.0 - 2.0 * f64::from(level);
        for row in 0..12 {
            let y = 4.0 * f64::from(row);
            let (from, to) = if row % 2 == 0 { (0.0, 50.0) } else { (50.0, 0.0) };
            moves.push(go(MoveKind::Linear, [from, y, z]));
            moves.push(go(MoveKind::Linear, [to, y, z - 0.5]));
            let arc = MoveKind::Arc { center: [to, y + 2.0, z - 0.5], normal: [0.0, 0.0, 1.0], ccw: row % 2 == 0 };
            moves.push(go(arc, [to, y + 4.0, z - 0.5]));
        }
        moves.push(go(MoveKind::Rapid, [50.0, 48.0, 30.0]));
        moves.push(go(MoveKind::Rapid, [-20.0, -20.0, 30.0]));
    }
    let whole = Arc::new(Toolpath {
        operation: "o".into(),
        tool: tool.id.clone(),
        spindle_rpm: 0.0,
        coolant: Coolant::Off,
        work_plane: None,
        moves,
        findings: Vec::new(),
        control_profile: None,
    });
    let cell = 0.2;
    for (min, max) in [([-3.0, 20.0, -5.0], [-1.0, 24.0, 9.0]), ([20.0, 45.0, -5.0], [26.0, 50.0, 3.0]), ([24.0, 18.0, -20.0], [26.0, 20.0, 9.0])] {
        let into = Frame::new(setup.wcs.origin, setup.wcs.x_axis, setup.wcs.z_axis).unwrap();
        let block: Vec<[f64; 3]> = box_corners(min, max).map(|c| into.point_out(c)).collect();
        let near = near_block(&whole, tool, &setup.wcs, &block, cell);
        assert!(near.moves.len() < whole.moves.len(), "{} of {}", near.moves.len(), whole.moves.len());
        setup.stock = Stock::Box { min, max, tenon: None };
        let end = |t: &Toolpath| {
            let run = [SetupRun { setup: &setup, operations: vec![OperationRun { toolpath: t, tool }] }];
            let options = ProcessOptions { cell: Some(cell), ..ProcessOptions::default() };
            run_ends(&run, &[], &options, &|| false).unwrap().after_setup(&setup.id).unwrap().clone()
        };
        let cut = end(&whole);
        assert!(cut == end(&near), "{min:?}");
        assert!(cut != end(&Toolpath { moves: whole.moves[..1].to_vec(), ..(*whole).clone() }), "nothing cut it: {min:?}");
    }
    // Far off, all that is left is where it starts; a tool that tips is left whole.
    let far = near_block(&whole, tool, &setup.wcs, &[[500.0, 500.0, 0.0]], cell);
    assert_eq!(far.moves.len(), 1);
    let mut tipped = (*whole).clone();
    tipped.moves[5].axis = [0.6, 0.0, 0.8];
    assert_eq!(near_block(&Arc::new(tipped), tool, &setup.wcs, &[[500.0, 500.0, 0.0]], cell).moves.len(), whole.moves.len());
}

/// The stock over a hole is read without the operations before it that could not be made, and they
/// are named. A probe among them takes nothing off, so it isn't.
#[test]
fn a_probe_that_cannot_be_made_is_not_named_in_the_stock_over_a_hole() {
    let (mut s, setup, hole, _) = counterbored_inch_plate();
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let probe = json!({"kind": "three_axis", "strategy": "probe", "probe": "surface_x", "target": ["Part::no such face"]});
    let probe = add_op_with(&mut s, &setup, "P", probe);
    let cycle = json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}});
    let before = add_op_with(&mut s, &setup, "drill", cycle.clone());
    let drill = add_op_with(&mut s, &setup, "drill", cycle);
    let named = |s: &Session| -> Vec<String> {
        let (si, oi) = s.doc.manufacture.find_operation(&drill).unwrap();
        let chain = rest_chain(&s.doc.manufacture, si, oi).unwrap();
        stock_before(s, &s.world_state().unwrap(), &chain, si, oi, Stop::NEVER).unwrap().1.into_iter().map(|(name, _)| name).collect()
    };
    let g = run(&mut s, "cam.operation.generate", json!({"operation": probe}));
    let made = g["generated"].as_array().unwrap().iter().any(|t| t["stats"]["moves"].as_u64() != Some(0));
    assert!(!made, "the probe could be made after all: {g}");
    assert!(named(&s).is_empty(), "{:?}", named(&s));
    for id in [&probe, &before] {
        let (si, oi) = s.doc.manufacture.find_operation(id).unwrap();
        Arc::make_mut(&mut s.doc_mut().manufacture).setups[si].operations[oi].tool = "T9".into();
    }
    let (si, oi) = s.doc.manufacture.find_operation(&before).unwrap();
    let name = s.doc.manufacture.setups[si].operations[oi].name.clone();
    assert_eq!(named(&s), [name]);
}
