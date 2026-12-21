//! Tests for `cam.inspect.min_radius` and `cam.inspect.accessibility`: bodies built with real
//! commands, each expected radius worked out by hand from the fixture's dimensions.

use serde_json::{Value, json};

use crate::{Session, SurfaceAnalysis};

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    match s.execute(id, &p) {
        Ok(v) => v,
        Err(e) => panic!("{id} {p}: {e}"),
    }
}

fn close(x: &Value, want: f64) -> bool {
    x.as_f64().is_some_and(|x| (x - want).abs() < 1e-6)
}

fn plate(s: &mut Session, length: f64, width: f64, height: f64) {
    run(s, "solid.box", json!({"length": length, "width": width, "height": height, "body_name": "Plate"}));
}

/// A rectangular pocket with its corner at (x, y), `dx` by `dy`, its floor at `floor`.
fn pocket(s: &mut Session, (x, y): (f64, f64), (dx, dy): (f64, f64), floor: f64) {
    run(s, "solid.box", json!({"length": dx, "width": dy, "height": 100, "corner": [x, y, floor], "operation": "cut"}));
}

/// Round the four vertical corner edges of the pocket at (x, y) of `dx` by `dy`, picked at `z`.
fn round_corners(s: &mut Session, (x, y): (f64, f64), (dx, dy): (f64, f64), z: f64, radius: f64) {
    let edges = json!([[x, y, z], [x + dx, y, z], [x + dx, y + dy, z], [x, y + dy, z]]);
    run(s, "solid.fillet", json!({"edges": edges, "radius": radius}));
}

fn faces(size: &Value) -> usize {
    size["faces"].as_array().map_or(0, Vec::len)
}

#[test]
fn a_pocket_with_r5_corners_reads_r5_on_four_faces() {
    let mut s = Session::default();
    plate(&mut s, 40.0, 30.0, 20.0);
    pocket(&mut s, (10.0, 8.0), (20.0, 14.0), 5.0);
    round_corners(&mut s, (10.0, 8.0), (20.0, 14.0), 12.0, 5.0);
    let r = run(&mut s, "cam.inspect.min_radius", json!({}));
    assert!(close(&r["minimum"]["radius_mm"], 5.0), "{r}");
    assert_eq!(faces(&r["minimum"]), 4, "{r}");
    assert_eq!(r["sizes"].as_array().map(Vec::len), Some(1), "{r}");
    assert!(r["smallest_hole"].is_null(), "{r}");
    assert_eq!(r["sharp_corners"].as_array().map(Vec::len), Some(0), "{r}");
    assert_eq!(r["sharp_corners_checked"], true, "{r}");
    assert_eq!(r["unchecked"].as_array().map(Vec::len), Some(0), "{r}");
    assert_eq!(r["bodies"], json!(["Plate"]), "{r}");
}

#[test]
fn a_square_pocket_has_no_inside_radius_and_four_sharp_corners() {
    let mut s = Session::default();
    plate(&mut s, 40.0, 30.0, 10.0);
    pocket(&mut s, (10.0, 8.0), (20.0, 14.0), 4.0);
    let r = run(&mut s, "cam.inspect.min_radius", json!({}));
    assert!(r["minimum"].is_null(), "{r}");
    assert_eq!(r["sizes"].as_array().map(Vec::len), Some(0), "{r}");
    // Four vertical edges of 6 mm (the pocket is 10 - 4 deep).
    let corners = r["sharp_corners"].as_array().cloned().unwrap_or_default();
    assert_eq!(corners.len(), 4, "{r}");
    assert!(corners.iter().all(|c| close(&c["length_mm"], 6.0)), "{r}");
}

#[test]
fn the_smallest_of_two_pockets_is_the_minimum_and_the_rest_follow() {
    // An R5 pocket and a pocket with one R2.2 corner: 2.2 first (one face), then 5 (four).
    let mut s = Session::default();
    plate(&mut s, 80.0, 40.0, 20.0);
    pocket(&mut s, (5.0, 5.0), (30.0, 30.0), 5.0);
    round_corners(&mut s, (5.0, 5.0), (30.0, 30.0), 12.0, 5.0);
    pocket(&mut s, (50.0, 10.0), (20.0, 20.0), 5.0);
    run(&mut s, "solid.fillet", json!({"edges": [[50, 10, 12]], "radius": 2.2}));
    let r = run(&mut s, "cam.inspect.min_radius", json!({}));
    assert!(close(&r["minimum"]["radius_mm"], 2.2), "{r}");
    assert_eq!(faces(&r["minimum"]), 1, "{r}");
    let sizes = r["sizes"].as_array().cloned().unwrap_or_default();
    assert_eq!(sizes.len(), 2, "{r}");
    assert!(close(&sizes[1]["radius_mm"], 5.0) && faces(&sizes[1]) == 4, "{r}");
    // The second pocket's other three corners are square.
    assert_eq!(r["sharp_corners"].as_array().map(Vec::len), Some(3), "{r}");
    // Only one size asked for: the minimum alone.
    let one = run(&mut s, "cam.inspect.min_radius", json!({"sizes": 1}));
    assert_eq!(one["sizes"].as_array().map(Vec::len), Some(1), "{one}");
}

#[test]
fn a_drilled_hole_is_the_smallest_hole_not_the_minimum() {
    // An R5 pocket and a 6 mm hole through the plate: minimum 5, smallest hole radius 3.
    let mut s = Session::default();
    plate(&mut s, 60.0, 30.0, 20.0);
    pocket(&mut s, (5.0, 5.0), (20.0, 20.0), 5.0);
    round_corners(&mut s, (5.0, 5.0), (20.0, 20.0), 12.0, 5.0);
    run(&mut s, "solid.cylinder", json!({"diameter": 6, "height": 40, "base": [45, 15, -10], "operation": "cut"}));
    let r = run(&mut s, "cam.inspect.min_radius", json!({}));
    assert!(close(&r["minimum"]["radius_mm"], 5.0), "{r}");
    assert!(close(&r["smallest_hole"]["radius_mm"], 3.0), "{r}");
}

#[test]
fn a_hole_broken_into_a_slot_wall_is_an_inside_radius_not_a_hole() {
    // An R2 hole at (30, 15) and a through window whose wall at x = 31.5 cuts it: what is left
    // of the hole goes round x <= 31.5, cos θ <= 0.75, about 277 degrees. A cutter has to make
    // that radius as a corner, so it is the minimum (beside an R5 pocket), not a hole.
    let mut s = Session::default();
    plate(&mut s, 60.0, 30.0, 20.0);
    pocket(&mut s, (2.0, 5.0), (20.0, 20.0), 5.0);
    round_corners(&mut s, (2.0, 5.0), (20.0, 20.0), 12.0, 5.0);
    run(&mut s, "solid.cylinder", json!({"diameter": 4, "height": 40, "base": [30, 15, -10], "operation": "cut"}));
    pocket(&mut s, (31.5, 5.0), (20.0, 20.0), -10.0);
    let r = run(&mut s, "cam.inspect.min_radius", json!({}));
    assert!(close(&r["minimum"]["radius_mm"], 2.0), "{r}");
    assert!(r["smallest_hole"].is_null(), "{r}");
}

#[test]
fn the_batched_curvature_read_answers_as_one_read_at_a_time() {
    let mut s = Session::default();
    plate(&mut s, 40.0, 30.0, 10.0);
    pocket(&mut s, (10.0, 8.0), (20.0, 14.0), 4.0);
    round_corners(&mut s, (10.0, 8.0), (20.0, 14.0), 7.0, 3.0);
    run(&mut s, "solid.fillet", json!({"edges": [[20, 8, 4]], "radius": 1}));
    let st = s.world_state().unwrap_or_else(|e| panic!("{e}"));
    let b = &st.bodies[0];
    let q = solidcraft_kernel::query::Query::of(&b.body);
    let mut asked = Vec::new();
    for f in 0..b.body.face_count() {
        asked.extend(super::samples(b, &q, f, false, 4, 1e-6).into_iter().map(|p| (f, p)));
    }
    // A point off its face and a face that is not there read as nothing, as one at a time.
    asked.push((0, solidcraft_math::Vec3::new(500.0, 500.0, 500.0)));
    asked.push((9999, solidcraft_math::Vec3::new(0.0, 0.0, 0.0)));
    let many = b.body.face_principal_curvatures_at_many(&asked).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(many.len(), asked.len());
    for (&(f, p), m) in asked.iter().zip(&many) {
        let one = b.body.face_principal_curvatures_at(f, p);
        assert_eq!(format!("{m:?}"), format!("{one:?}"), "face {f} at {p:?}");
    }
}

#[test]
fn a_setup_whose_part_is_not_found_says_so() {
    let mut s = Session::default();
    plate(&mut s, 40.0, 30.0, 20.0);
    run(&mut s, "solid.box", json!({"length": 5, "width": 5, "height": 5, "corner": [100, 0, 0], "body_name": "Gone"}));
    let made = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Gone"]}));
    run(&mut s, "solid.remove", json!({"bodies": ["Gone"]}));
    let id = made["setup"].as_str().unwrap_or_default().to_string();
    let r = run(&mut s, "cam.inspect.min_radius", json!({"setup": id}));
    assert_eq!(r["bodies"], json!(["Plate"]), "{r}");
    assert_eq!(r["setup_part"], false, "{r}");
    assert_eq!(r["unchecked"][0]["body"], json!(id), "{r}");
    assert!(r["unchecked"][0]["face"].is_null(), "{r}");
}

#[test]
fn a_floor_fillet_is_an_inside_radius_across_the_tool_axis() {
    // A square pocket with an R1 fillet along one floor edge: a concave cylinder lying flat, the
    // ball or bull nose a finisher needs there.
    let mut s = Session::default();
    plate(&mut s, 40.0, 30.0, 10.0);
    pocket(&mut s, (10.0, 8.0), (20.0, 14.0), 4.0);
    run(&mut s, "solid.fillet", json!({"edges": [[20, 8, 4]], "radius": 1}));
    let r = run(&mut s, "cam.inspect.min_radius", json!({}));
    assert!(close(&r["minimum"]["radius_mm"], 1.0), "{r}");
    assert!(r["smallest_hole"].is_null(), "{r}");
}

#[test]
fn a_setup_names_its_part_and_its_tool_axis() {
    let mut s = Session::default();
    plate(&mut s, 40.0, 30.0, 20.0);
    pocket(&mut s, (10.0, 8.0), (20.0, 14.0), 5.0);
    round_corners(&mut s, (10.0, 8.0), (20.0, 14.0), 12.0, 5.0);
    run(&mut s, "solid.box", json!({"length": 5, "width": 5, "height": 5, "corner": [100, 0, 0], "body_name": "Other"}));
    // Tool along design -X: the WCS Z is (-1, 0, 0).
    let made = run(
        &mut s,
        "cam.setup.create",
        json!({"part_bodies": ["Plate"], "wcs": {"origin": [0.0, 0.0, 0.0], "x_axis": [0.0, 1.0, 0.0], "z_axis": [-1.0, 0.0, 0.0]}}),
    );
    let id = made["setup"].as_str().unwrap_or_default().to_string();
    let r = run(&mut s, "cam.inspect.min_radius", json!({"setup": id}));
    assert_eq!(r["bodies"], json!(["Plate"]), "{r}");
    assert_eq!(r["tool_axis"], json!([-1.0, 0.0, 0.0]), "{r}");
    assert_eq!(r["setup_part"], true, "{r}");
    assert!(r["unchecked"].as_array().is_some_and(Vec::is_empty), "{r}");
    // Seen from the side, the two floor edges that run along X (y = 8 and y = 22, 10 long
    // between the R5 corners) are square inside corners along the tool; the vertical corners
    // are not along it.
    let corners = r["sharp_corners"].as_array().cloned().unwrap_or_default();
    assert_eq!(corners.len(), 2, "{r}");
    assert!(corners.iter().all(|c| close(&c["length_mm"], 10.0) && close(&c["at"][2], 5.0)), "{r}");
    assert!(close(&r["minimum"]["radius_mm"], 5.0), "{r}");

    let a = run(&mut s, "cam.inspect.accessibility", json!({"setup": id}));
    assert_eq!(a, json!({"on": true, "direction": [-1.0, 0.0, 0.0]}));
    assert!(matches!(s.analysis, Some(SurfaceAnalysis::Access { dir }) if dir.x == -1.0 && dir.y == 0.0 && dir.z == 0.0));
    assert_eq!(s.active_analysis(), Some("inspect.accessibility"));
    let off = run(&mut s, "cam.inspect.accessibility", json!({"clear": true}));
    assert_eq!(off["on"], false);
    assert!(s.analysis.is_none());
}

#[test]
fn with_no_setup_accessibility_looks_down_z() {
    let mut s = Session::default();
    plate(&mut s, 10.0, 10.0, 10.0);
    let a = run(&mut s, "cam.inspect.accessibility", json!({}));
    assert_eq!(a, json!({"on": true, "direction": [0.0, 0.0, 1.0]}));
}

#[test]
fn hostile_params_are_refused_not_panicked() {
    let mut s = Session::default();
    assert!(s.execute("cam.inspect.min_radius", &json!({})).is_err(), "no part at all");
    plate(&mut s, 10.0, 10.0, 10.0);
    for p in [json!({"setup": "nope"}), json!({"sizes": 0}), json!({"sizes": 51}), json!({"setup": 3})] {
        assert!(s.execute("cam.inspect.min_radius", &p).is_err(), "{p}");
    }
    for p in [json!({"setup": "nope"}), json!({"clear": "yes"})] {
        assert!(s.execute("cam.inspect.accessibility", &p).is_err(), "{p}");
    }
    let plain = run(&mut s, "cam.inspect.min_radius", json!(null));
    assert!(plain["minimum"].is_null(), "a plain box has no inside radius: {plain}");
}

/// Timing on a many-pocket plate: `GRID` pockets a side, R3 corners, R1 floor fillets (tori at
/// the corners). Prints the time; run with `--ignored --nocapture`.
#[test]
#[ignore = "timing, prints only"]
fn timing_on_a_plate_of_filleted_pockets() {
    let n: usize = std::env::var("GRID").ok().and_then(|v| v.parse().ok()).unwrap_or(4);
    let mut s = Session::default();
    let side = 25.0 * n as f64 + 5.0;
    plate(&mut s, side, side, 30.0);
    for i in 0..n {
        for j in 0..n {
            let (x, y) = (5.0 + 25.0 * i as f64, 5.0 + 25.0 * j as f64);
            pocket(&mut s, (x, y), (20.0, 20.0), 15.0);
            round_corners(&mut s, (x, y), (20.0, 20.0), 22.0, 3.0);
            let floor = json!([[x + 10.0, y, 15.0], [x + 20.0, y + 10.0, 15.0], [x + 10.0, y + 20.0, 15.0], [x, y + 10.0, 15.0]]);
            run(&mut s, "solid.fillet", json!({"edges": floor, "radius": 1.0}));
        }
    }
    if let Ok(st) = s.world_state() {
        for b in &st.bodies {
            let q = solidcraft_kernel::query::Query::of(&b.body);
            let accept = (b.body.ray_tolerance().max(b.body.size() * 1e-9) * 10.0).max(1e-9);
            let t = std::time::Instant::now();
            let pts: Vec<(usize, Vec<solidcraft_math::Vec3>)> =
                (0..b.body.face_count()).map(|f| (f, super::samples(b, &q, f, false, super::GRID, accept))).collect();
            let samples_ms = t.elapsed().as_secs_f64() * 1000.0;
            let t = std::time::Instant::now();
            let all: Vec<(usize, solidcraft_math::Vec3)> = pts.iter().flat_map(|(f, ps)| ps.iter().map(|&p| (*f, p))).collect();
            let n = all.len();
            let _ = b.body.face_principal_curvatures_at_many(&all);
            let curv_ms = t.elapsed().as_secs_f64() * 1000.0;
            let t = std::time::Instant::now();
            let _ = solidcraft_feature_fabrication::machinability_body::analyse(&b.body, &[[0.0, 0.0, 1.0]], 0.0, 0.0);
            let mach_ms = t.elapsed().as_secs_f64() * 1000.0;
            let t = std::time::Instant::now();
            let edges: usize = (0..b.body.face_count()).map(|f| super::boundary(b, f).len()).sum();
            let edge_ms = t.elapsed().as_secs_f64() * 1000.0;
            println!(
                "{} faces {}: samples {samples_ms:.0} ms (edges alone {edge_ms:.0} ms, {edges} edges), curvature {curv_ms:.0} ms for {n}, machinability {mach_ms:.0} ms",
                b.name,
                b.body.face_count()
            );
        }
    }
    let t = std::time::Instant::now();
    let r = run(&mut s, "cam.inspect.min_radius", json!({}));
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    println!(
        "min_radius {n}x{n} pockets: {ms:.0} ms, faces {} points {} minimum {}",
        r["faces_measured"], r["points_measured"], r["minimum"]["radius_mm"]
    );
}
