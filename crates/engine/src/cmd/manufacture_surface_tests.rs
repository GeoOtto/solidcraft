//! 3D toolpaths made from an operation: the design's exact faces read into the toolpath's frame,
//! surface groups kept, every distance worked out by hand from the shape.

use cad_geom::det::DetMath;
use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{FindingKind, MoveKind, MoveRole};
use solidcraft_kernel::FaceSurface;

use super::*;
use crate::Session;
use crate::cmd::manufacture_toolpath::format_geometry_ref;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// A 10 mm flat end mill, in the CAM model's JSON.
fn end_mill() -> Value {
    json!({
        "id": "T1", "number": 1, "length_offset": 1, "diameter_offset": 1,
        "kind": "flat_end_mill", "description": "10 mm 3 flute", "vendor": null, "product_id": null,
        "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0,
        "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null,
        "presets": []
    })
}

/// A 40 x 40 x 10 plate from the origin up with a 10 x 10 boss 10 high on its middle
/// (15..25, 15..25, 10..20). One setup with stock 2 mm round it and 1 mm on top.
fn boss() -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 40, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10, "corner": [15, 15, 10], "operation": "join", "targets": ["Part"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    (s, setup)
}

/// The boss's top and four sides.
fn boss_faces(s: &Session) -> Vec<String> {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::face_names(b);
    let on_boss = |f: &FaceSurface| match f {
        FaceSurface::Plane { normal, point } => {
            (normal.z.abs() > 0.99 && (point.z - 20.0).abs() < 1e-9)
                || (normal.x.abs() > 0.99 && ((point.x - 15.0).abs() < 1e-9 || (point.x - 25.0).abs() < 1e-9))
                || (normal.y.abs() > 0.99 && ((point.y - 15.0).abs() < 1e-9 || (point.y - 25.0).abs() < 1e-9))
        }
        _ => false,
    };
    let faces: Vec<String> = (0..names.len())
        .filter(|i| solidcraft_kernel::face_surface(&b.body, *i).is_some_and(|f| on_boss(&f)))
        .map(|i| format_geometry_ref("Part", &names[i]))
        .collect();
    assert_eq!(faces.len(), 5, "the boss has a top and four sides");
    faces
}

fn adaptive(surfaces: Value) -> Value {
    json!({"kind": "three_axis", "strategy": "adaptive3d", "faces": [], "optimal_load": 2.0, "tolerance": 0.1,
           "surfaces": surfaces,
           "passes": {"top": 21.0, "bottom": 11.0, "stepdown": 2.5, "stepover": 4.0, "radial_stock_to_leave": 0.0,
                      "axial_stock_to_leave": 0.0, "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0}})
}

fn add_op(s: &mut Session, setup: &str, kind: Value) -> String {
    run(
        s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T1", "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string()
}

fn made(s: &Session, op_id: &str) -> Result<Option<(Toolpath, Vec<String>)>, String> {
    let st = s.world_state().unwrap();
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(op_id).unwrap();
    let setup = &mfg.setups[si];
    let op = &setup.operations[oi];
    let tool = mfg.tool(&op.tool).unwrap();
    generate_3d(&st, &mfg.setups, setup, op, tool, None, Stop::NEVER)
}

/// How far the tool centre at `p` is from the boss's square seen from above.
fn off_boss(p: [f64; 3]) -> f64 {
    let dx = (15.0 - p[0]).max(p[0] - 25.0).max(0.0);
    let dy = (15.0 - p[1]).max(p[1] - 25.0).max(0.0);
    dx.det_hypot(dy)
}

/// Every cutting move's ends, at or below the boss's top, stand at least `need` off it.
fn cuts_stay_off(t: &Toolpath, need: f64) -> usize {
    let mut n = 0;
    for m in &t.moves {
        if matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. }) || m.to[2] > 20.0 {
            continue;
        }
        n += 1;
        let d = off_boss(m.to);
        assert!(d >= need - 1e-6, "{:?} at {:?} is {d} off the boss, inside {need}", m.kind, m.to);
        assert!(m.to[2] >= 11.0 - 1e-9, "below the bottom: {:?}", m.to);
    }
    n
}

#[test]
fn adaptive_roughing_round_a_boss_clears_every_level_and_stays_a_radius_off() {
    let (mut s, setup) = boss();
    let op = add_op(&mut s, &setup, adaptive(json!([])));
    let (t, used) = made(&s, &op).unwrap().expect("a 3D strategy");
    assert_eq!(used, vec!["Part".to_string()]);
    assert!(cuts_stay_off(&t, 5.0) > 0, "it cuts");
    for z in [18.5, 16.0, 13.5, 11.0] {
        assert!(t.moves.iter().any(|m| !matches!(m.kind, MoveKind::Rapid) && (m.to[2] - z).abs() < 1e-9), "nothing cut at {z}");
    }
    assert!(t.findings.iter().all(|f| !matches!(f.kind, FindingKind::Unreached)), "{:?}", t.findings);
}

#[test]
fn an_avoided_boss_is_kept_its_clearance_further_off() {
    let (mut s, setup) = boss();
    let faces = boss_faces(&s);
    let op = add_op(&mut s, &setup, adaptive(json!([{"faces": faces, "role": {"role": "avoid", "clearance": 2.0}}])));
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    assert!(cuts_stay_off(&t, 7.0) > 0, "it cuts");
}

#[test]
fn strategies_not_built_yet_say_so_and_2d_ones_are_left_to_the_toolpath_command() {
    let (mut s, setup) = boss();
    let scallop = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "scallop3d", "faces": [],
               "passes": {"top": 21.0, "bottom": 11.0, "stepdown": 2.5, "stepover": 1.0, "radial_stock_to_leave": 0.0,
                          "axial_stock_to_leave": 0.0, "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0}}),
    );
    let e = made(&s, &scallop).unwrap_err();
    assert!(e.contains("not built yet"), "{e}");
    let face = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "face",
               "passes": {"top": 21.0, "bottom": 20.0, "stepdown": 1.0, "stepover": 4.0, "radial_stock_to_leave": 0.0,
                          "axial_stock_to_leave": 0.0, "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0}}),
    );
    assert!(made(&s, &face).unwrap().is_none());
}

/// Feed length (chords for arcs: enough to compare two toolpaths).
fn cut_length(t: &Toolpath) -> f64 {
    let mut at: Option<[f64; 3]> = None;
    let mut n = 0.0;
    for m in &t.moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        if let Some(p) = at
            && !matches!(m.kind, MoveKind::Rapid)
        {
            n += ((m.to[0] - p[0]).det_powi(2) + (m.to[1] - p[1]).det_powi(2) + (m.to[2] - p[2]).det_powi(2)).sqrt();
        }
        at = Some(m.to);
    }
    n
}

#[test]
fn rest_roughing_after_the_same_roughing_reads_the_conservative_stock_and_cuts_far_less() {
    use solidcraft_cam_sim::process::{OperationRun, ProcessOptions, SetupRun, StockModel, run};
    let (mut s, setup_id) = boss();
    let first = add_op(&mut s, &setup_id, adaptive(json!([])));
    let (full, _) = made(&s, &first).unwrap().expect("a 3D strategy");
    let rest = add_op(&mut s, &setup_id, adaptive(json!([])));
    let st = s.world_state().unwrap();
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(&rest).unwrap();
    let setup = &mfg.setups[si];
    let op = &setup.operations[oi];
    let tool = mfg.tool(&op.tool).unwrap();
    let options = ProcessOptions { cell: None, model: StockModel::Conservative, ..ProcessOptions::default() };
    let runs = [SetupRun { setup, operations: vec![OperationRun { toolpath: &full, tool }] }];
    let stock = run(&runs, &[], &options, &|| false).unwrap();
    let before = stock.after(&setup_id, &first).expect("the first operation's stock");

    // Untouched stock: the section at any height is the whole stock box (-2..42), and rest
    // roughing over it is the full roughing.
    let start = StockLeft::new(stock.start(&setup_id).unwrap(), setup, None).unwrap();
    let whole = start.section(15.0, 16.0, 0.1).unwrap();
    assert_eq!(whole.len(), 1, "{whole:?}");
    assert!(whole[0].holes.is_empty(), "{whole:?}");
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for seg in &whole[0].outer.segs {
        let (a, b) = match seg {
            Seg2::Line { a, b } => ([a.x, a.y], [b.x, b.y]),
            Seg2::Arc { center, radius, .. } => ([center.x - radius, center.y - radius], [center.x + radius, center.y + radius]),
            other => panic!("a section is lines and arcs: {other:?}"),
        };
        for p in [a, b] {
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
    }
    assert!(lo[0] <= -2.0 + 1e-6 && lo[1] <= -2.0 + 1e-6 && hi[0] >= 42.0 - 1e-6 && hi[1] >= 42.0 - 1e-6, "{lo:?} {hi:?}");

    let left = StockLeft::new(before, setup, None).unwrap();
    let (again, _) = generate_3d(&st, &mfg.setups, setup, op, tool, Some(&left), Stop::NEVER).unwrap().expect("a 3D strategy");
    let (a, b) = (cut_length(&full), cut_length(&again));
    // Before the floor skin: 2,347 of 8,855 mm at the automatic cell (0.1 mm), all of it the
    // bottom level clearing again the floor the first roughing had cut there.
    assert!(b < 0.05 * a, "rest roughing cut {b} mm after a roughing of {a} mm");
    // What it cuts is still a tool radius off the boss.
    cuts_stay_off(&again, 5.0);
}

#[test]
fn rest_roughing_after_a_shallower_roughing_still_clears_the_levels_below_it() {
    use solidcraft_cam_sim::process::{OperationRun, ProcessOptions, SetupRun, StockModel, run};
    let (mut s, setup_id) = boss();
    let mut shallow = adaptive(json!([]));
    shallow["passes"]["bottom"] = json!(16.0);
    let first = add_op(&mut s, &setup_id, shallow);
    let (upper, _) = made(&s, &first).unwrap().expect("a 3D strategy");
    let rest = add_op(&mut s, &setup_id, adaptive(json!([])));
    let st = s.world_state().unwrap();
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(&rest).unwrap();
    let setup = &mfg.setups[si];
    let op = &setup.operations[oi];
    let tool = mfg.tool(&op.tool).unwrap();
    let options = ProcessOptions { cell: None, model: StockModel::Conservative, ..ProcessOptions::default() };
    let runs = [SetupRun { setup, operations: vec![OperationRun { toolpath: &upper, tool }] }];
    let stock = run(&runs, &[], &options, &|| false).unwrap();
    let left = StockLeft::new(stock.after(&setup_id, &first).expect("the first operation's stock"), setup, None).unwrap();
    let (again, _) = generate_3d(&st, &mfg.setups, setup, op, tool, Some(&left), Stop::NEVER).unwrap().expect("a 3D strategy");
    let (full, _) = generate_3d(&st, &mfg.setups, setup, op, tool, None, Stop::NEVER).unwrap().expect("a 3D strategy");
    // The levels below 16 were never cut: rest roughing clears each as the full roughing does.
    let below = |t: &Toolpath| -> f64 {
        let mut at: Option<[f64; 3]> = None;
        let mut n = 0.0;
        for m in &t.moves {
            if matches!(m.kind, MoveKind::Section { .. }) {
                continue;
            }
            if let Some(p) = at
                && !matches!(m.kind, MoveKind::Rapid)
                && m.to[2] < 15.0
                && p[2] < 15.0
            {
                n += ((m.to[0] - p[0]).det_powi(2) + (m.to[1] - p[1]).det_powi(2)).sqrt();
            }
            at = Some(m.to);
        }
        n
    };
    let (a, b) = (below(&full), below(&again));
    assert!(a > 1000.0, "{a}");
    assert!(b > 0.9 * a, "rest roughing cut {b} mm below 15 where the full roughing cut {a} mm");
    cuts_stay_off(&again, 5.0);
}

#[test]
fn rest_roughing_still_cuts_a_ledge_just_thicker_than_the_floor_skin() {
    use solidcraft_cam_sim::process::{OperationRun, ProcessOptions, SetupRun, StockModel, run};
    let (mut s, setup_id) = boss();
    // The first roughing stops 0.24 mm above the rest's bottom level: a real ledge, 0.05 mm more
    // than the skin the stock reader shows over a cut floor at the automatic 0.1 mm cell.
    let mut higher = adaptive(json!([]));
    higher["passes"]["bottom"] = json!(11.24);
    let first = add_op(&mut s, &setup_id, higher);
    let (upper, _) = made(&s, &first).unwrap().expect("a 3D strategy");
    let rest = add_op(&mut s, &setup_id, adaptive(json!([])));
    let st = s.world_state().unwrap();
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(&rest).unwrap();
    let setup = &mfg.setups[si];
    let op = &setup.operations[oi];
    let tool = mfg.tool(&op.tool).unwrap();
    let options = ProcessOptions { cell: None, model: StockModel::Conservative, ..ProcessOptions::default() };
    let runs = [SetupRun { setup, operations: vec![OperationRun { toolpath: &upper, tool }] }];
    let stock = run(&runs, &[], &options, &|| false).unwrap();
    let left = StockLeft::new(stock.after(&setup_id, &first).expect("the first operation's stock"), setup, None).unwrap();
    assert!(0.24 > left.floor_skin() + 0.05 - 1e-9, "skin {}", left.floor_skin());
    let (again, _) = generate_3d(&st, &mfg.setups, setup, op, tool, Some(&left), Stop::NEVER).unwrap().expect("a 3D strategy");
    let (full, _) = generate_3d(&st, &mfg.setups, setup, op, tool, None, Stop::NEVER).unwrap().expect("a 3D strategy");
    let bottom = |t: &Toolpath| -> f64 {
        let mut at: Option<[f64; 3]> = None;
        let mut n = 0.0;
        for m in &t.moves {
            if matches!(m.kind, MoveKind::Section { .. }) {
                continue;
            }
            if let Some(p) = at
                && !matches!(m.kind, MoveKind::Rapid)
                && (m.to[2] - 11.0).abs() < 1e-9
                && (p[2] - 11.0).abs() < 1e-9
            {
                n += ((m.to[0] - p[0]).det_powi(2) + (m.to[1] - p[1]).det_powi(2)).sqrt();
            }
            at = Some(m.to);
        }
        n
    };
    let (a, b) = (bottom(&full), bottom(&again));
    assert!(a > 1000.0, "{a}");
    assert!(b > 0.9 * a, "rest roughing cut {b} mm at 11 where the full roughing cut {a} mm: the 0.24 mm ledge is left");
}

fn steep_shallow() -> Value {
    json!({"kind": "three_axis", "strategy": "steep_shallow3d", "faces": [], "slope": 45f64.to_radians(),
           "passes": {"top": 21.0, "bottom": 10.0, "stepdown": 2.5, "stepover": 3.0, "radial_stock_to_leave": 0.0,
                      "axial_stock_to_leave": 0.0, "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0}})
}

/// The highest a rapid that moves across stands (both its ends), or `None` with no such rapid.
fn lowest_crossing(t: &Toolpath) -> Option<f64> {
    let mut at: Option<[f64; 3]> = None;
    let mut low: Option<f64> = None;
    for m in &t.moves {
        if let Some(p) = at
            && m.kind == MoveKind::Rapid
            && (m.to[0] - p[0]).det_hypot(m.to[1] - p[1]) > 1e-9
        {
            let z = p[2].min(m.to[2]);
            low = Some(low.map_or(z, |l: f64| l.min(z)));
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = Some(m.to);
        }
    }
    low
}

/// Steep and shallow round the boss: contours a radius off its sides, and the links between
/// passes cross over a fixture body taller than the part (a clamp 40 high beside the plate), not
/// at the operation's retract height through it (Verify Vera, 2026-12-06).
#[test]
fn steep_and_shallow_contours_the_boss_and_links_over_a_fixture_taller_than_the_part() {
    let (mut s, setup) = boss();
    let op = add_op(&mut s, &setup, steep_shallow());
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    let tol = 0.0004 * 25.4;
    let mut contour = 0;
    for m in &t.moves {
        if m.kind == MoveKind::Linear && m.to[2] > 10.5 && m.to[2] < 19.5 {
            let d = off_boss(m.to);
            assert!(d >= 5.0 - 1e-6 && d <= 5.0 + tol, "{:?} is {d} off the boss, want 5", m.to);
            contour += 1;
        }
    }
    assert!(contour > 8, "only {contour} contour moves");
    assert!(t.findings.iter().all(|f| !matches!(f.kind, FindingKind::Unreached)), "{:?}", t.findings);
    let low = lowest_crossing(&t).expect("links");
    assert!(low < 40.0, "with no fixture the links cross at {low}");

    // The same with a clamp 40 high beside the plate as a fixture body of the setup.
    run(&mut s, "solid.box", json!({"length": 6, "width": 40, "height": 40, "corner": [44, 0, 0], "operation": "new", "body_name": "Clamp"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    let low = lowest_crossing(&t).expect("links");
    assert!(low >= 40.0, "a link crosses at {low}, below the clamp's top (40)");
}

/// A scallop height asked of a flat end mill (no round end, so no ridge height to space by):
/// the same passes as the typed stepdown and stepover, and a warning at the first cut.
#[test]
fn a_cusp_height_on_a_flat_end_mill_keeps_the_typed_spacing_and_says_so() {
    let (mut s, setup) = boss();
    let plain = add_op(&mut s, &setup, steep_shallow());
    let mut asked = steep_shallow();
    asked["cusp"] = json!(0.005);
    let with_cusp = add_op(&mut s, &setup, asked);
    let (a, _) = made(&s, &plain).unwrap().expect("a 3D strategy");
    let (b, _) = made(&s, &with_cusp).unwrap().expect("a 3D strategy");
    assert_eq!(a.moves, b.moves);
    let first_cut = b.moves.iter().find(|m| m.kind != MoveKind::Rapid).unwrap().to;
    assert_eq!(b.findings.first().map(|f| (f.at, f.kind.clone())), Some((first_cut, FindingKind::Other)));
    assert_eq!(b.findings.len(), a.findings.len() + 1);
}

#[test]
fn a_blend_band_adds_passes_round_the_boss_and_leaves_no_gap() {
    let (mut s, setup) = boss();
    let plain = add_op(&mut s, &setup, steep_shallow());
    let mut asked = steep_shallow();
    asked["edge_band"] = json!(0.3);
    let blended = add_op(&mut s, &setup, asked);
    let (a, _) = made(&s, &plain).unwrap().expect("a 3D strategy");
    let (b, _) = made(&s, &blended).unwrap().expect("a 3D strategy");
    assert_ne!(a.moves, b.moves, "the band changes the shallow passes");
    assert!(!b.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached)), "{:?}", b.findings);
    // Nothing below the plate's top (the passes' bottom).
    assert!(b.moves.iter().all(|m| m.to[2] >= 10.0 - 1e-9), "below the plate");
}

/// `strategy` in a work plane through the plate's middle tilted `deg` about X (3+2).
fn tilted(mut strategy: Value, deg: f64) -> Value {
    let (sn, cs) = deg.to_radians().det_sin_cos();
    let obj = strategy.as_object_mut().unwrap();
    obj.remove("kind");
    obj["passes"]["top"] = json!(30.0);
    json!({"kind": "positional", "origin": [20.0, 20.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, -sn, cs], "strategy": strategy})
}

/// 3+2 benchmarks (P-4141A, P-4142: nearly every roughing and steep and shallow op is tilted):
/// tilted roughing and steep and shallow make toolpaths with nothing unreached, and a rest
/// roughing in a plane tilted the other way reads the stock the first one left.
#[test]
fn tilted_roughing_and_finishing_work_and_rest_reads_stock_across_tilts() {
    use solidcraft_cam_sim::process::{OperationRun, ProcessOptions, SetupRun, StockModel, run};
    let (mut s, setup_id) = boss();
    let first = add_op(&mut s, &setup_id, tilted(adaptive(json!([])), 15.0));
    let other = add_op(&mut s, &setup_id, tilted(adaptive(json!([])), -15.0));
    let finish = add_op(&mut s, &setup_id, tilted(steep_shallow(), 15.0));
    let (a, _) = made(&s, &first).unwrap().expect("a 3D strategy");
    let (full_other, _) = made(&s, &other).unwrap().expect("a 3D strategy");
    let (f, _) = made(&s, &finish).unwrap().expect("a 3D strategy");
    for t in [&a, &full_other, &f] {
        assert!(t.work_plane.is_some(), "a 3+2 toolpath carries its plane");
        assert!(t.moves.len() > 20, "{} moves", t.moves.len());
        assert!(!t.findings.iter().any(|x| matches!(x.kind, FindingKind::Unreached)), "{:?}", t.findings);
    }
    let st = s.world_state().unwrap();
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(&other).unwrap();
    let setup = &mfg.setups[si];
    let op = &setup.operations[oi];
    let tool = mfg.tool(&op.tool).unwrap();
    let (_, fi) = mfg.find_operation(&first).unwrap();
    let options = ProcessOptions { cell: None, model: StockModel::Conservative, ..ProcessOptions::default() };
    let runs = [SetupRun { setup, operations: vec![OperationRun { toolpath: &a, tool }] }];
    let stock = run(&runs, &[], &options, &|| false).unwrap();
    let before = stock.after(&setup_id, &setup.operations[fi].id).expect("the first operation's stock");
    let plane = match &op.kind {
        OperationKind::Positional { origin, x_axis, z_axis, .. } => Some((*origin, *x_axis, *z_axis)),
        _ => None,
    };
    let left = StockLeft::new(before, setup, plane).unwrap();
    let (rest, _) = generate_3d(&st, &mfg.setups, setup, op, tool, Some(&left), Stop::NEVER).unwrap().expect("a 3D strategy");
    // The passes alone: the tool stays down on its way back to the next one, over floor already
    // cut, and those ways are longer the more pieces the stock left is in.
    let passes = |t: &Toolpath| -> f64 {
        t.moves.windows(2).filter(|w| w[1].role == MoveRole::Cut).map(|w| (w[1].to[0] - w[0].to[0]).det_hypot(w[1].to[1] - w[0].to[1])).sum()
    };
    let (full, after) = (passes(&full_other), passes(&rest));
    assert!(after < 0.6 * full, "rest in the other tilt cut {after} mm of the {full} mm it cuts from fresh stock");
    assert!(!rest.findings.iter().any(|x| matches!(x.kind, FindingKind::Unreached)), "{:?}", rest.findings);
}

/// The part's outline as the boundary (George, 2026-12-08: "It should just be the profile of the
/// part"): a 10 mm block in stock 20 mm bigger all round is cut only within its outline grown by
/// a tool width, never out over the rest of the stock; the stock boundary goes out to it.
#[test]
fn the_part_outline_boundary_keeps_the_tool_round_the_part_not_over_the_whole_stock() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10, "corner": [15, 15, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 20.0, "top": 1.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let mut op = adaptive(json!([]));
    op["passes"]["top"] = json!(11.0);
    op["passes"]["bottom"] = json!(5.0);
    let farthest = |t: &Toolpath| t.moves.iter().filter(|m| m.kind == MoveKind::Linear).map(|m| off_boss(m.to)).fold(0.0, f64::max);
    let mut part = op.clone();
    part["boundary"] = json!({"boundary": "part"});
    let part = add_op(&mut s, &setup, part);
    let (t, _) = made(&s, &part).unwrap().expect("a 3D strategy");
    assert!(t.moves.iter().any(|m| m.kind == MoveKind::Linear), "it cuts");
    // The block is 15..25 square like the boss; the outline grown by 10 mm, plus a cell or two.
    let d = farthest(&t);
    assert!(d <= 10.0 + 1.0, "a cut {d} mm off the block, outside its outline grown by a tool width");
    let stock = add_op(&mut s, &setup, op);
    let (all, _) = made(&s, &stock).unwrap().expect("a 3D strategy");
    assert!(farthest(&all) > 15.0, "the stock boundary goes out over the stock: {}", farthest(&all));
}

/// 3D adaptive's links cross over a fixture body standing above the operation's retract height
/// (Verify Vera on #365): the retract is raised to the setup's ceiling, as finishing's is.
#[test]
fn adaptive_links_cross_over_a_fixture_above_the_retract() {
    let (mut s, setup) = boss();
    run(&mut s, "solid.box", json!({"length": 6, "width": 40, "height": 40, "corner": [60, 0, 0], "operation": "new", "body_name": "Clamp"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    let op = add_op(&mut s, &setup, adaptive(json!([])));
    let (t, used) = made(&s, &op).unwrap().expect("a 3D strategy");
    assert!(used.contains(&"Clamp".to_string()), "{used:?}");
    let low = lowest_crossing(&t).expect("links");
    assert!(low >= 40.0, "a link crosses at {low}, below the clamp's top (40), over the retract (26)");
}

/// A 3D toolpath is made again when a fixture body it links over is raised, and when the stock
/// an earlier setup's chain starts from changes (Verify Vera on #365: the link height is part of
/// what the toolpath was made from).
#[test]
fn a_raised_fixture_or_an_earlier_setups_stock_makes_the_3d_toolpath_again() {
    let (mut s, setup) = boss();
    run(
        &mut s,
        "solid.box",
        json!({"length": 6, "width": 40, "height": 30, "corner": [60, 0, 0], "operation": "new", "body_name": "Clamp", "name": "ClampBox"}),
    );
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    let op = add_op(&mut s, &setup, steep_shallow());
    let generated = |s: &mut Session, op: &str| run(s, "cam.operation.generate", json!({"operation": op}))["generated"][0].clone();
    assert_eq!(generated(&mut s, &op)["reused"], json!(false));
    assert_eq!(generated(&mut s, &op)["reused"], json!(true));
    // The clamp raised to 45: made again, and its links clear it.
    run(&mut s, "timeline.edit", json!({"feature": "ClampBox", "set": {"height": "45"}}));
    assert_eq!(generated(&mut s, &op)["reused"], json!(false));
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    let low = lowest_crossing(&t).expect("links");
    assert!(low >= 45.0, "a link crosses at {low}, below the raised clamp (45)");

    // A second setup on what the first left: changing the first setup's stock makes it again.
    let second = run(&mut s, "cam.setup.create", json!({"op_number": 20, "part_bodies": ["Part"], "stock": {"kind": "from_setup", "setup": setup}}))
        ["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let later = add_op(&mut s, &second, steep_shallow());
    assert_eq!(generated(&mut s, &later)["reused"], json!(false));
    assert_eq!(generated(&mut s, &later)["reused"], json!(true));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "stock_around": {"side": 2.0, "top": 6.0, "bottom": 0.0}}));
    assert_eq!(generated(&mut s, &later)["reused"], json!(false), "the first setup's stock changed");
}

#[test]
fn the_stock_left_on_a_big_plate_is_read_at_a_fine_tolerance() {
    // George's plate (2026-12-07): about 10 x 8 in, roughed at 0.004 in. 2,523 x 2,032 squares
    // of 0.1016 mm was refused as too much work; it is read in slightly larger squares instead.
    use solidcraft_cam_sim::process::{ProcessOptions, SetupRun, StockModel, run as simulate};
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 252, "width": 202, "height": 50, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    let setup_id =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let mfg = &s.doc.manufacture;
    let setup = mfg.setups.iter().find(|x| x.id == setup_id).unwrap();
    let options = ProcessOptions { cell: None, model: StockModel::Conservative, ..ProcessOptions::default() };
    let runs = [SetupRun { setup, operations: vec![] }];
    let stock = simulate(&runs, &[], &options, &|| false).unwrap();
    let left = StockLeft::new(stock.start(&setup_id).unwrap(), setup, None).unwrap();
    let whole = left.section(20.0, 25.0, 0.1016).expect("a big plate is read, never refused");
    assert_eq!(whole.len(), 1, "{} regions", whole.len());
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for seg in &whole[0].outer.segs {
        if let Seg2::Line { a, b } = seg {
            for p in [[a.x, a.y], [b.x, b.y]] {
                for k in 0..2 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
    }
    // The whole stock (-2..254, -2..204) is inside, and nothing reaches far past it.
    assert!(lo[0] <= -2.0 + 1e-6 && lo[1] <= -2.0 + 1e-6 && hi[0] >= 254.0 - 1e-6 && hi[1] >= 204.0 - 1e-6, "{lo:?} {hi:?}");
    assert!(lo[0] >= -3.0 && lo[1] >= -3.0 && hi[0] <= 255.0 && hi[1] <= 205.0, "{lo:?} {hi:?}");
}

fn lowest_rapid_down(t: &Toolpath) -> Option<f64> {
    let mut at: Option<[f64; 3]> = None;
    let mut low: Option<f64> = None;
    for m in &t.moves {
        if let Some(p) = at
            && m.kind == MoveKind::Rapid
            && m.to[2] < p[2]
        {
            low = Some(low.map_or(m.to[2], |l: f64| l.min(m.to[2])));
        }
        at = Some(m.to);
    }
    low
}

/// Finishing knows only the part: with nothing roughed first, Steep and shallow's plunges came
/// down at a rapid to 2.54 over each contour, deep in the stock (Sid, 2026-12-10, on George's
/// plate: 195 rapids into the stock). Made as the program makes it, each rapid stops 2.54 over
/// the stock left before it (the whole stock here, top 21) and the rest is fed, and a red
/// warning at the top says the finishing cuts stock no roughing took (Verify Vera); after a
/// roughing that cleared round the boss, the rapids come down low again.
#[test]
fn finishing_rapids_stop_over_the_stock_left_and_say_when_nothing_was_roughed() {
    use crate::cmd::manufacture_toolpath::toolpath_of;
    let (mut s, setup) = boss();
    let op = add_op(&mut s, &setup, steep_shallow());
    let (bare, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    let low = lowest_rapid_down(&bare).expect("rapids down");
    assert!(low < 21.0, "the passes alone rapid down to {low}: the test needs them inside the stock");
    let st = s.world_state().unwrap();
    let (t, _, _) = toolpath_of(&s, &st, &op).unwrap();
    let low = lowest_rapid_down(&t).expect("rapids down");
    assert!(low >= 21.0 + 2.54 - 1e-9, "a rapid comes down to {low}, inside 2.54 of the stock's top (21)");
    assert!(t.moves.iter().any(|m| m.kind == MoveKind::Linear && m.feed == 300.0), "the plunges feed at the plunge feed");
    let red = t.findings.first().expect("findings");
    assert!(matches!(red.kind, FindingKind::UnroughedStock { length } if length > 0.0), "{:?}", t.findings);
    assert!(red.kind.holds_post());
    assert!(!t.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("could not be read"))), "{:?}", t.findings);

    // A roughing first clears round the boss: plunges there rapid well below the stock's top.
    let (mut s, setup) = boss();
    add_op(&mut s, &setup, adaptive(json!([])));
    let op = add_op(&mut s, &setup, steep_shallow());
    let st = s.world_state().unwrap();
    let (t, _, _) = toolpath_of(&s, &st, &op).unwrap();
    let low = lowest_rapid_down(&t).expect("rapids down");
    assert!(low < 21.0, "after the roughing the rapids still stop at {low}");
    // No rapid ends with the tool's disc on the boss's wall below its top plus 2.54, except one
    // whose disc stays off the boss (the boss is the part: a pass's start touches it, the
    // conservative copy shows its skin there).
    let mut at: Option<[f64; 3]> = None;
    for m in &t.moves {
        if let Some(p) = at
            && m.kind == MoveKind::Rapid
            && m.to[2] < p[2]
            && m.to[2] < 20.0 + 2.54 - 1e-9
        {
            assert!(off_boss(m.to) > 5.0, "a rapid down to {:?} has the tool on the boss", m.to);
        }
        at = Some(m.to);
    }
}

/// An edge's vertices may be listed against its interval's direction: each is measured from the
/// end of the face's boundary it is nearer, so a sound edge reads no gap (it read its whole
/// length, and the toolpath stood that far off the part), and a vertex off its end reads that much.
#[test]
fn an_edge_listed_backwards_measures_no_gap() {
    use solidcraft_kernel_api::record::brep::Loop;
    let plate = solidcraft_kernel::box_solid(solidcraft_kernel_api::Vec3::ZERO, solidcraft_kernel_api::Vec3::new(152.4, 101.6, 19.05)).unwrap();
    let rec = plate.record();
    let mut uses = 0;
    for face in &rec.faces {
        let surface = solidcraft_kernel::probe::surface_eval(face.parameters()).unwrap();
        for lp in &face.loops {
            let Loop::Edges { edges } = lp else { continue };
            for oe in edges {
                let edge = &rec.edges[oe.edge as usize];
                let [a, b] = [edge.vertices[0], edge.vertices[1]].map(|v| rec.vertices[v as usize].point);
                let gap = |ends| use_off_face(&surface, edge, &oe.pcurve, ends).unwrap();
                assert!(gap([Some(a), Some(b)]) < 1e-9);
                assert!(gap([Some(b), Some(a)]) < 1e-9, "backwards: {}", gap([Some(b), Some(a)]));
                let moved = [a[0], a[1], a[2] + 0.004];
                assert!((gap([Some(b), Some(moved)]) - 0.004).abs() < 1e-9);
                uses += 1;
            }
        }
    }
    assert_eq!(uses, 24, "a box's 12 edges, each used by two faces");
}

/// How far a toolpath feeds (mm), cuts and plunges alike.
fn fed_length(t: &Toolpath) -> f64 {
    let mut at: Option<[f64; 3]> = None;
    let mut sum = 0.0;
    for m in &t.moves {
        if let Some(p) = at
            && m.kind != MoveKind::Rapid
        {
            sum += ((m.to[0] - p[0]).det_powi(2) + (m.to[1] - p[1]).det_powi(2) + (m.to[2] - p[2]).det_powi(2)).sqrt();
        }
        at = Some(m.to);
    }
    sum
}

#[test]
fn a_3d_adaptive_with_rest_on_cuts_only_what_the_roughing_before_it_left() {
    use crate::cmd::manufacture_toolpath::toolpath_of;
    use solidcraft_cam_sim::process::{OperationRun, ProcessOptions, SetupRun, StockModel, run};
    let rest = |on: bool| {
        let mut a = adaptive(json!([]));
        a["rest"] = json!(on);
        a
    };
    // First in a setup on its own stock, rest on is ordinary roughing.
    let (mut s, setup) = boss();
    let first = add_op(&mut s, &setup, rest(true));
    let again = add_op(&mut s, &setup, rest(false));
    let after = add_op(&mut s, &setup, rest(true));
    let st = s.world_state().unwrap();
    let (one, _, _) = toolpath_of(&s, &st, &first).unwrap();
    let (two, _, _) = toolpath_of(&s, &st, &again).unwrap();
    let (after, _, _) = toolpath_of(&s, &st, &after).unwrap();
    // Rest on reads the box of stock itself, so its passes start at the stock's edges and not
    // move for move where rest off's do: it feeds no more, and leaves only the boss (15..25 each
    // way) standing over the bottom level, as rest off does.
    let mfg = &s.doc.manufacture;
    let options = ProcessOptions { cell: None, model: StockModel::Conservative, ..ProcessOptions::default() };
    for (id, t) in [(&first, &one), (&again, &two)] {
        let (si, oi) = mfg.find_operation(id).unwrap();
        let op = &mfg.setups[si].operations[oi];
        let runs = [SetupRun { setup: &mfg.setups[si], operations: vec![OperationRun { toolpath: t, tool: mfg.tool(&op.tool).unwrap() }] }];
        let stock = run(&runs, &[], &options, &|| false).unwrap();
        let left = StockLeft::new(stock.after(&setup, id).expect("the operation's stock"), &mfg.setups[si], None).unwrap();
        for region in left.section(12.0, 13.0, 0.1).unwrap() {
            for q in region.outer.segs.iter().map(solidcraft_math::Seg2Geom::start) {
                assert!(q.x > 14.5 && q.x < 25.5 && q.y > 14.5 && q.y < 25.5, "stock left at {q:?}");
            }
        }
    }
    assert!(fed_length(&one) <= fed_length(&two) + 1e-6, "rest on feeds {} mm, rest off {}", fed_length(&one), fed_length(&two));
    let (whole, left) = (fed_length(&two), fed_length(&after));
    assert!(whole > 0.0);
    assert!(left < 0.5 * whole, "after the same roughing, rest roughing still feeds {left} of {whole} mm");
    assert!(
        !after.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("could not read"))),
        "{:?}",
        after.findings
    );
}

#[test]
fn adaptive_roughing_comes_down_beside_the_stock_and_says_nothing_of_a_vise_there_is_not() {
    // George (2026-12-09): 3D Adaptive comes in from outside the stock. The stock runs 2 mm round
    // the 40 x 40 plate (-2..42) up to 21; the tool (radius 5) comes straight down where it
    // stands clear of it, and cuts in from the side: no helix, no ramp. Later entries on a level
    // may come down where that level is already cut; the first one on each level is the one
    // that meets uncut stock, so it must stand beside it.
    let (mut s, setup) = boss();
    let op = add_op(&mut s, &setup, adaptive(json!([])));
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    first_entries_stand_beside_the_stock(&t);
}

/// A first operation with rest on has nothing to rest from: it roughs plainly and comes in from
/// outside too (George, 2026-12-09: "we want to avoid these little circles when it is open").
#[test]
fn rest_adaptive_roughing_also_comes_down_beside_the_stock() {
    let (mut s, setup) = boss();
    let mut op = adaptive(json!([]));
    op["rest"] = json!(true);
    let op = add_op(&mut s, &setup, op);
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    first_entries_stand_beside_the_stock(&t);
}

/// Every level's first descent is straight down and a tool radius clear of the stock (-2..42),
/// and nothing is said of a vise in a setup that has none (George, 2026-12-25: "No line at all").
fn first_entries_stand_beside_the_stock(t: &Toolpath) {
    let mut last: Option<[f64; 3]> = None;
    let mut levels: Vec<f64> = Vec::new();
    for m in &t.moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        if let Some(p) = last
            && !matches!(m.kind, MoveKind::Rapid)
            && m.to[2] < p[2] - 1e-9
        {
            assert!((p[0] - m.to[0]).abs() < 1e-9 && (p[1] - m.to[1]).abs() < 1e-9, "straight down: {p:?} -> {:?}", m.to);
            if m.to[2] < 21.0 && !levels.iter().any(|z| (z - m.to[2]).abs() < 1e-6) {
                levels.push(m.to[2]);
                let out = (-2.0 - m.to[0]).max(m.to[0] - 42.0).max((-2.0 - m.to[1]).max(m.to[1] - 42.0));
                assert!(out >= 5.0 - 1e-6, "a level's first entry beside the stock, a radius clear of it: {:?}", m.to);
            }
        }
        last = Some(m.to);
    }
    assert!(!levels.is_empty());
    assert!(!t.findings.iter().any(|f| matches!(f.kind, FindingKind::FixtureUnchecked { .. })), "{:?}", t.findings);
}

/// George, 2026-12-24: "this stock box is shrink wrapped to the part, and it's still going all the way
/// around even though there's zero stock to cut there." A block the size of its stock with one corner
/// to cut away: the first toolpath, rest on, stays by that corner.
#[test]
fn a_first_adaptive_in_a_box_close_to_the_part_cuts_only_where_stock_is() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 80, "width": 60, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 68, "width": 60, "height": 10, "corner": [0, 0, 10], "operation": "join", "targets": ["Part"]}));
    run(&mut s, "solid.box", json!({"length": 12, "width": 48, "height": 10, "corner": [68, 0, 10], "operation": "join", "targets": ["Part"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let around = json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 0.0, "top": 0.0, "bottom": 0.0}});
    let setup = run(&mut s, "cam.setup.create", around)["setup"].as_str().unwrap().to_string();
    let mut kind = adaptive(json!([]));
    (kind["rest"], kind["passes"]["top"]) = (json!(true), json!(20.0));
    let id = add_op(&mut s, &setup, kind);
    let (path, _) = made(&s, &id).unwrap().unwrap();
    let low: Vec<_> = path.moves.iter().filter(|m| m.to[2] < 19.9).map(|m| m.to).collect();
    assert!(low.iter().any(|p| p[2] < 11.1 && p[0] > 68.0 && p[1] > 48.0), "the corner is not cut: {:?}", path.findings);
    assert!(low.iter().all(|p| p[0] > 40.0 && p[1] > 20.0), "the tool goes round where nothing is left: {low:?}");
}

/// Flats (George, 2026-12-10: "I also want it to detect where flats are"): the boss's top at 20
/// lies between the stock's top (21) and the first level (18.5). With flats on, a level just
/// above it clears over the boss; the plate's top (10) is below the bottom and adds nothing.
#[test]
fn adaptive_with_flats_clears_just_above_the_boss_top() {
    let (mut s, setup) = boss();
    let over_boss = |t: &Toolpath| {
        t.moves
            .iter()
            .filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && off_boss(m.to) == 0.0)
            .map(|m| m.to[2])
            .fold(f64::INFINITY, f64::min)
    };
    let plain = add_op(&mut s, &setup, adaptive(json!([])));
    let (t, _) = made(&s, &plain).unwrap().expect("a 3D strategy");
    assert!(over_boss(&t) > 21.0 - 1e-9, "without flats nothing is cut over the boss: {}", over_boss(&t));
    let mut op = adaptive(json!([]));
    op["flats"] = json!(true);
    op["fine_stepdown"] = json!(0.5);
    let op = add_op(&mut s, &setup, op);
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    let z = over_boss(&t);
    assert!((20.0..=20.0 + 2.0 * 0.1 + 1e-6).contains(&z), "a level just above the boss top: {z}");
    assert!(
        !t.moves.iter().any(|m| !matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. }) && m.to[2] < 11.0 - 1e-9),
        "nothing below the bottom"
    );
}
