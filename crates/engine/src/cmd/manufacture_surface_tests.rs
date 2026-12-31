//! 3D toolpaths made from an operation: the design's exact faces read into the toolpath's frame,
//! surface groups kept, every distance worked out by hand from the shape.

use cad_geom::det::DetMath;
use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{FindingKind, Move, MoveKind, MoveRole};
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

/// A place named as having no pass near enough, or none the tool can make.
fn is_gap(f: &solidcraft_doc::manufacture::model::Finding) -> bool {
    matches!(&f.kind, FindingKind::Unreached)
        || matches!(&f.kind, FindingKind::LeftUncut { why, .. } if why == solidcraft_cam_surface::steep::GAP_LEFT)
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
    assert!(t.findings.iter().all(|f| !is_gap(f)), "{:?}", t.findings);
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
    // Solid metal is never foil, however low the window it is looked at through, nor when stopped.
    let stop = std::sync::atomic::AtomicBool::new(true);
    assert_eq!(start.stands_in((20.0, 20.0), 3.0, (15.0, 16.0), None, None), Some(true));
    assert_eq!(start.stands_in((20.0, 20.0), 3.0, (15.0, 15.01), None, None), None);
    assert_eq!(start.stands_in((20.0, 20.0), 3.0, (15.0, 16.0), None, Some(&stop)), None);
    assert!(!start.only_foil((20.0, 20.0), 3.0, (15.0, 15.01), None));
    assert_eq!(start.stands_in((200.0, 200.0), 3.0, (15.0, 16.0), None, None), Some(false));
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
    assert!(t.findings.iter().all(|f| !is_gap(f)), "{:?}", t.findings);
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

/// 3+2 benchmarks (nearly every roughing and steep and shallow op is tilted):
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
/// a tool width, never out over the rest of the stock but for the one lane it comes in along from the
/// stock's edge, which it says; the stock boundary goes out to it.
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
    // The block is 15..25 square like the boss; the outline grown by 10 mm, plus a cell or two. Past it
    // only the lane: a tool diameter wide for the center, on one side.
    let past: Vec<[f64; 3]> = t.moves.iter().filter(|m| m.kind == MoveKind::Linear && off_boss(m.to) > 11.0).map(|m| m.to).collect();
    let wide = |k: usize| past.iter().map(|p| p[k]).fold(f64::NEG_INFINITY, f64::max) - past.iter().map(|p| p[k]).fold(f64::INFINITY, f64::min);
    assert!(!past.is_empty() && wide(0).min(wide(1)) <= 10.0 + 0.5, "{} by {} mm past the outline grown by a tool width", wide(0), wide(1));
    assert!(t.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("lane"))), "{:?}", t.findings);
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

/// Flow (George, 2026-12-22) on the boss's top: straight passes on that face alone, the tip on
/// it; with no face picked it says to pick some.
#[test]
fn flow_follows_the_picked_face_and_nothing_else() {
    let (mut s, setup) = boss();
    let top = [level_face(&s, 20.0)];
    let passes = json!({"top": 21.0, "bottom": 11.0, "stepdown": 1.0, "stepover": 1.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
                        "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0});
    let kind = |faces: &[String], along: &str| json!({"kind": "three_axis", "strategy": "flow3d", "faces": faces, "tolerance": 0.01, "along": along, "direction": "both", "passes": passes.clone()});
    for along in ["u", "v"] {
        let op = add_op(&mut s, &setup, kind(&top, along));
        let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        let cuts: Vec<[f64; 3]> = t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).map(|m| m.to).collect();
        assert!(cuts.len() >= 11, "{along}: {} cutting moves", cuts.len());
        let low = cuts.iter().map(|p| p[2]).fold(f64::INFINITY, f64::min);
        assert!((20.0 - 1e-9..20.0 + 0.011).contains(&low), "{along}: the tip runs on the picked top, not {low}");
        for p in &cuts {
            assert!(off_boss(*p) <= 5.0 + 0.02, "{along}: {p:?} left the picked face");
        }
    }
    let op = add_op(&mut s, &setup, kind(&[], "u"));
    let said = match made(&s, &op) {
        Err(why) => why,
        Ok(t) => format!("{:?}", t.map(|(t, _)| t.findings)),
    };
    assert!(said.contains("pick the faces for Flow to follow"), "{said}");
}

/// Picked faces in different surface groups are each cut at their own height, the lowest one too:
/// the boss's top at the operation's stock, and the plate 10 below it in a group that keeps 0.254
/// (Vera, 2026-12-23). The 4 mm tool is less than the drop between them.
#[test]
fn flow_and_blend_cut_a_picked_face_that_a_group_keeps_more_stock_on() {
    let (mut s, setup) = boss();
    let mut small = end_mill();
    for (k, v) in [("id", json!("T2")), ("number", json!(2)), ("diameter", json!(4.0)), ("shaft_diameter", json!(4.0))] {
        small[k] = v;
    }
    run(&mut s, "cam.tools.add", json!({"tools": [small]}));
    let (top, plate) = (level_face(&s, 20.0), level_face(&s, 10.0));
    // The typed top is the boss's own: a group's stock on it still gets cut.
    let passes = json!({"top": 20.0, "bottom": 0.0, "stepdown": 1.0, "stepover": 1.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
                        "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0});
    let keep = |face: &String| json!([{"faces": [face], "role": {"role": "cut", "radial_stock_to_leave": 0.254, "axial_stock_to_leave": 0.254}}]);
    for strategy in ["flow3d", "blend3d"] {
        for (faces, more, at_z) in
            [([&top, &plate], &plate, [20.0, 10.254]), ([&plate, &top], &plate, [20.0, 10.254]), ([&plate, &top], &top, [20.254, 10.0])]
        {
            let kind = json!({"kind": "three_axis", "strategy": strategy, "faces": faces, "tolerance": 0.01, "direction": "both",
                              "surfaces": keep(more), "passes": passes.clone()});
            let op = run(
                &mut s,
                "cam.operation.create",
                json!({"setup": setup, "tool": "T2", "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
            )["operation"]
                .as_str()
                .unwrap()
                .to_string();
            let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
            for z in at_z {
                let at = |m: &Move| (m.to[2] - z).abs() < 0.021;
                let cut: f64 = t
                    .moves
                    .windows(2)
                    .filter(|w| w[1].kind == MoveKind::Linear && at(&w[0]) && at(&w[1]))
                    .map(|w| (w[1].to[0] - w[0].to[0]).det_hypot(w[1].to[1] - w[0].to[1]))
                    .sum();
                assert!(cut > 80.0, "{strategy}, {faces:?}: only {cut} mm cut at {z}; {:?}", t.findings);
            }
        }
    }
}

/// Blend between two curves reads the picked edges: from the boss top's low-X edge to its high-X
/// one, every pass runs straight along Y, the first on the start edge, the last on the end edge
/// and none more than the stepover (1 mm) from the next.
#[test]
fn blend_between_two_picked_edges_runs_from_one_to_the_other() {
    let (mut s, setup) = boss();
    let top = level_face(&s, 20.0);
    let (low, high) = (edge_at(&s, 15.0, 20.0), edge_at(&s, 25.0, 20.0));
    let passes = json!({"top": 20.0, "bottom": 0.0, "stepdown": 1.0, "stepover": 1.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
                        "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0});
    let mut across = Vec::new();
    for (start, end) in [(&low, &high), (&high, &low)] {
        let kind = json!({"kind": "three_axis", "strategy": "blend3d", "faces": [&top], "curves": {"start": [start], "end": [end]}, "tolerance": 0.01,
                          "direction": "both", "passes": passes.clone()});
        let op = run(
            &mut s,
            "cam.operation.create",
            json!({"setup": setup, "tool": "T1", "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
        )["operation"]
            .as_str()
            .unwrap()
            .to_string();
        let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        let long: Vec<&[Move]> = t
            .moves
            .windows(2)
            .filter(|w| w[1].kind == MoveKind::Linear && (w[1].to[1] - w[0].to[1]).abs() > 5.0 && (w[0].to[2] - 20.0).abs() < 0.021)
            .collect();
        assert!(long.iter().all(|w| (w[1].to[0] - w[0].to[0]).abs() < 0.011), "a pass turned from the edges");
        let at: Vec<f64> = long.iter().map(|w| w[1].to[0]).collect();
        assert!(at.len() >= 11, "{at:?}; {:?}", t.findings);
        assert!(at.windows(2).all(|w| (w[1] - w[0]).abs() <= 1.0 + 1e-6), "{at:?}");
        across.push((at[0], at[at.len() - 1]));
    }
    let ((a, b), (c, d)) = (across[0], across[1]);
    assert!((b - a - 10.0).abs() < 0.03 && (d - c + 10.0).abs() < 0.03, "{across:?}");
    assert!((a - d).abs() < 0.03 && (b - c).abs() < 0.03, "{across:?}");
}

/// The horizontal face of "Part" at height `z`, and its edge at `x` and that height.
fn level_face(s: &Session, z: f64) -> String {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::face_names(b);
    let at = |i: &usize| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Plane { normal, point }) if normal.z.abs() > 0.99 && (point.z - z).abs() < 1e-9);
    format_geometry_ref("Part", &names[(0..names.len()).find(at).unwrap()])
}

fn edge_at(s: &Session, x: f64, z: f64) -> String {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::edge_names(b);
    let all = b.body.edge_faces_and_points();
    let i = all.iter().position(|(_, on)| on.len() >= 2 && on.iter().all(|p| (p.x - x).abs() < 1e-9 && (p.z - z).abs() < 1e-9)).unwrap();
    format_geometry_ref("Part", &names[i])
}

fn blend(face: &str, more: Value) -> Value {
    let mut kind = json!({"kind": "three_axis", "strategy": "blend3d", "faces": [face], "tolerance": 0.01, "direction": "both",
        "passes": {"top": 21.0, "bottom": 0.0, "stepdown": 1.0, "stepover": 1.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
                   "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0}});
    for (k, v) in more.as_object().unwrap() {
        kind[k.as_str()] = v.clone();
    }
    kind
}

/// Curves Blend can't run between are said, never cut some other way: none picked for one of
/// them, and one edge picked for both. An edge off the picked faces is named on the toolpath or
/// in the refusal.
#[test]
fn blend_says_what_is_wrong_with_the_curves_picked() {
    let (mut s, setup) = boss();
    let top = level_face(&s, 20.0);
    let (low, high, foot) = (edge_at(&s, 15.0, 20.0), edge_at(&s, 25.0, 20.0), edge_at(&s, 0.0, 10.0));
    for (start, end, words) in [
        (json!([low]), json!([]), "pick the end curve for Blend"),
        (json!([]), json!([high]), "pick the start curve for Blend"),
        (json!([low]), json!([low]), "the same edge is picked"),
        (json!([low]), json!([foot]), "picked faces"),
    ] {
        let op = add_op(&mut s, &setup, blend(&top, json!({"curves": {"start": start, "end": end}})));
        let said = match made(&s, &op) {
            Err(why) => why,
            Ok(t) => format!("{:?}", t.map(|(t, _)| t.findings)),
        };
        assert!(said.contains(words), "start {start}, end {end}: {said}");
    }
}

/// The passes carried on past the picked face's edge keep off another body standing there (a post
/// 2 mm from the boss's high-X side, 10 above its top), and still run on past the other side.
#[test]
fn blend_carried_on_past_the_edge_never_cuts_into_a_second_body() {
    let (mut s, setup) = boss();
    run(&mut s, "solid.box", json!({"length": 5, "width": 40, "height": 30, "corner": [27, 0, 0], "operation": "new", "body_name": "Post"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "part_bodies": ["Part", "Post"]}));
    let top = level_face(&s, 20.0);
    let op = add_op(&mut s, &setup, blend(&top, json!({"extension": 3.0})));
    let (t, used) = made(&s, &op).unwrap().expect("a 3D strategy");
    assert!(used.contains(&"Post".to_string()), "{used:?}");
    let cuts: Vec<[f64; 3]> = t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).map(|m| m.to).collect();
    assert!(!cuts.is_empty(), "{:?}", t.findings);
    for p in cuts.iter().filter(|p| p[2] < 30.0 - 0.02) {
        assert!(p[0] <= 22.0 + 0.02 || p[0] >= 37.0 - 0.02, "{p:?} stands in the post: the 10 mm tool's side is past x = 27");
    }
    let low = cuts.iter().filter(|p| p[2] < 20.02).map(|p| p[0]).fold(f64::INFINITY, f64::min);
    assert!(low < 15.0 - 2.5, "the passes carry on past the free side, to x = {low}");
}

/// Flow and Blend keep off a fixture as the other 3D finishing does: with a clamp 2 mm from the
/// boss's high-X side, 10 above its top, no move below the clamp's top brings the tool within the
/// avoid distance of it, the toolpath names it, and the free side is still cut.
#[test]
fn flow_and_blend_keep_off_a_fixture_beside_the_picked_face() {
    let (mut s, setup) = boss();
    let top = level_face(&s, 20.0);
    let ops = ["flow3d", "blend3d"].map(|strategy| add_op(&mut s, &setup, blend(&top, json!({"strategy": strategy}))));
    // Both ends of each move, those that are below the clamp's top (30): the 10 mm tool's middle.
    let low_x = |s: &mut Session, op: &String| {
        let made = run(s, "cam.operation.generate", json!({"operation": op}));
        let moves: Vec<Move> = serde_json::from_value(run(s, "cam.toolpath", json!({"operation": op}))["toolpath"]["moves"].clone()).unwrap();
        let ends = moves.windows(2).filter(|w| w[0].to[2].min(w[1].to[2]) < 30.0 - 0.02 && w[1].kind != MoveKind::Rapid);
        (ends.flat_map(|w| [w[0].to[0], w[1].to[0]]).collect::<Vec<f64>>(), made["generated"][0]["findings"].to_string())
    };
    for op in &ops {
        let (x, said) = low_x(&mut s, op);
        assert!(x.iter().any(|x| *x > 24.0) && !said.contains("fixture_blocked"), "with no clamp the whole top is cut: {said}");
    }
    run(&mut s, "solid.box", json!({"length": 5, "width": 40, "height": 30, "corner": [27, 0, 0], "operation": "new", "body_name": "Clamp"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    // The tool's radius (5) and the .100" avoid distance (2.54) off the clamp's near side (27).
    let limit = 27.0 - 5.0 - 2.54;
    for op in &ops {
        let (x, said) = low_x(&mut s, op);
        assert!(x.iter().all(|x| *x <= limit + 0.02), "by the clamp: {x:?}");
        assert!(x.iter().any(|x| *x < 16.0), "the free side is left: {x:?}");
        assert!(said.contains("fixture_blocked") && said.contains("Clamp"), "{said}");
    }
}

/// The picked faces stay the ones followed whatever else the setup reads and in whatever order its
/// bodies are listed (Verify Vera on #755): a fixture whose name sorts before the part's, and a
/// second part body listed out of name order, both low and well clear of the boss, change no move.
/// A face picked twice is followed once and isn't called unread.
#[test]
fn flow_and_blend_follow_the_picked_face_whatever_the_other_bodies_are_called() {
    let (mut s, setup) = boss();
    run(&mut s, "solid.box", json!({"length": 5, "width": 40, "height": 5, "corner": [80, 0, 0], "operation": "new", "body_name": "Aux"}));
    let top = level_face(&s, 20.0);
    let extended = blend(&top, json!({"extension": 1.0}));
    let mut flow = blend(&top, json!({"strategy": "flow3d"}));
    flow["faces"] = json!([top, top]);
    for kind in [extended, flow] {
        let op = add_op(&mut s, &setup, kind);
        let moves = |s: &mut Session, parts: Value, fixtures: Value| {
            // Refused when the setup already has these bodies: there is nothing to change then.
            let _ = s.execute("cam.setup.update", &json!({"setup": setup, "part_bodies": parts, "fixture_bodies": fixtures}));
            let is = s.doc.manufacture.setups.iter().find(|su| su.id == setup).unwrap();
            assert_eq!((json!(is.part_bodies), json!(is.fixture_bodies)), (parts, fixtures));
            let (t, used) = made(s, &op).unwrap().expect("a 3D strategy");
            assert!(!t.findings.iter().any(|f| format!("{f:?}").contains("could not be read")), "{:?}", t.findings);
            (t.moves, used)
        };
        let (plain, _) = moves(&mut s, json!(["Part"]), json!([]));
        assert!(plain.iter().filter(|m| m.kind == MoveKind::Linear && (m.to[2] - 20.0).abs() < 0.021).count() > 10, "{plain:?}");
        let (fixture, used) = moves(&mut s, json!(["Part"]), json!(["Aux"]));
        assert_eq!(used, ["Aux", "Part"]);
        assert!(fixture == plain, "a fixture named Aux changed the passes");
        // A second part body makes the box of stock longer, so the ways between may differ: the
        // cuts on the picked face may not (but for the last bits of a number).
        let cuts =
            |moves: &[Move]| moves.iter().filter(|m| m.kind == MoveKind::Linear && (m.to[2] - 20.0).abs() < 0.021).map(|m| m.to).collect::<Vec<_>>();
        let differ = |a: &[Move]| {
            let (a, b) = (cuts(a), cuts(&plain));
            let at = a.iter().zip(&b).position(|(p, q)| p.iter().zip(q).any(|(p, q)| (p - q).abs() > 1e-9));
            (a.len() != b.len() || at.is_some()).then(|| format!("{} cuts, {} alone; first other: {:?}", a.len(), b.len(), at.map(|n| (a[n], b[n]))))
        };
        let (in_order, _) = moves(&mut s, json!(["Aux", "Part"]), json!([]));
        assert_eq!(differ(&in_order), None, "a second part body changed the cuts");
        let (swapped, _) = moves(&mut s, json!(["Part", "Aux"]), json!([]));
        assert_eq!(differ(&swapped), None, "the part bodies' order changed the cuts");
        assert!(swapped == in_order, "the part bodies' order changed the passes");
    }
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

/// The toolpath of a finish after a roughing round the boss, as the program makes it, its links that
/// cross low (feeds, tagged as links) and the check's rapids through stock. `strategy` takes the
/// finish's own name; `more` goes into the operation.
fn finish_after_roughing(strategy: &str, more: Value, clamp: bool) -> (Toolpath, usize, Vec<Value>) {
    use crate::cmd::manufacture_toolpath::toolpath_of;
    let (mut s, setup) = boss();
    add_op(&mut s, &setup, adaptive(json!([])));
    let mut kind = steep_shallow();
    kind["strategy"] = json!(strategy);
    if strategy == "parallel3d" {
        kind["angle"] = json!(0.0);
    }
    // High and quick enough that a lift costs more than the way back over the whole part.
    kind["passes"]["retract_height"] = json!(200.0);
    kind["passes"]["clearance_height"] = json!(210.0);
    let op = add_op(&mut s, &setup, kind);
    run(&mut s, "cam.operation.update", json!({"operation": op, "cutting_feed": 1700.0}));
    if clamp {
        run(&mut s, "solid.box", json!({"length": 6, "width": 40, "height": 30, "corner": [64, 0, 0], "operation": "new", "body_name": "Clamp"}));
        run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    }
    if let Value::Object(more) = more
        && !more.is_empty()
    {
        let mut params = json!({"operation": op});
        for (k, v) in more {
            params[k] = v;
        }
        run(&mut s, "cam.operation.update", params);
    }
    let st = s.world_state().unwrap();
    let (t, _, _) = toolpath_of(&s, &st, &op).unwrap();
    let across = |w: &&[Move]| (w[1].to[0] - w[0].to[0]).abs() + (w[1].to[1] - w[0].to[1]).abs() > 1e-9;
    let moves: Vec<Move> = t.moves.iter().filter(|m| !matches!(m.kind, MoveKind::Section { .. })).cloned().collect();
    let low = moves.windows(2).filter(across).filter(|w| w[1].role == MoveRole::Link).count();
    // A low way across is a feed, never a rapid; and every lift is one.
    let high = moves.iter().map(|m| m.to[2]).fold(f64::MIN, f64::max);
    assert!(
        moves.windows(2).filter(across).all(|w| w[1].kind != MoveKind::Rapid || w[0].to[2].min(w[1].to[2]) >= high - 1e-6),
        "a rapid across below {high}"
    );
    let up = |a: &Move, b: &Move| b.kind == MoveKind::Rapid && b.to[2] > a.to[2] && a.to[..2] == b.to[..2];
    assert!(moves.windows(3).all(|w| !(up(&w[0], &w[1]) && up(&w[1], &w[2]))), "a lift in two rapids");
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let said = run(&mut s, "cam.simulate", json!({"setup": setup}));
    let rapids = said["issues"].as_array().unwrap().iter().filter(|i| i["kind"] == "rapid_into_stock").cloned().collect();
    (t.as_ref().clone(), low, rapids)
}

/// No fixtures handed over with one in the setup is not the same as none in it.
#[test]
fn fixtures_not_handed_over_are_not_taken_for_none() {
    let (mut s, setup) = boss();
    let id = add_op(&mut s, &setup, steep_shallow());
    let known = |s: &Session| {
        let setup = &s.doc.manufacture.setups[0];
        fixtures_known(setup, setup.operations.iter().find(|o| o.id == id).unwrap(), None)
    };
    assert!(known(&s), "a setup with none");
    run(&mut s, "solid.box", json!({"length": 6, "width": 40, "height": 30, "corner": [64, 0, 0], "operation": "new", "body_name": "Clamp"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    assert!(!known(&s), "a clamp nobody handed over");
}

/// Finishing passes are joined just over the part after a roughing, with a fixture out of the way or
/// none; over the lot beside a fixture the operation ignores. No rapid goes through stock.
#[test]
fn finishing_passes_are_joined_low_after_a_roughing() {
    for strategy in ["parallel3d", "steep_shallow3d"] {
        let (t, low, rapids) = finish_after_roughing(strategy, json!({}), false);
        assert!(low > 3, "{strategy}: {low} low links in {} moves", t.moves.len());
        assert!(rapids.is_empty(), "{strategy}: {rapids:?}");
        let (_, beside, rapids) = finish_after_roughing(strategy, json!({}), true);
        assert!(beside > 3, "{strategy}, a clamp out of the way: {beside}");
        assert!(rapids.is_empty(), "{strategy}: {rapids:?}");
        let (_, ignored, _) = finish_after_roughing(strategy, json!({"fixtures_ignored": ["Clamp"]}), true);
        assert_eq!(ignored, 0, "{strategy}, the clamp ignored");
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

/// Flow and Blend keep their rapids out of the stock left as the other finishing strategies do: with nothing roughed, every rapid stops 2.54 over the stock's
/// top (21) and a red warning says the finishing cuts stock no roughing took.
#[test]
fn flow_and_blend_rapids_stop_over_the_stock_left() {
    use crate::cmd::manufacture_toolpath::toolpath_of;
    for strategy in ["flow3d", "blend3d"] {
        // A setup each: after the first, the second would find the top already cut.
        let (mut s, setup) = boss();
        let top = level_face(&s, 20.0);
        let op = add_op(&mut s, &setup, blend(&top, json!({"strategy": strategy})));
        let (bare, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        let low = lowest_rapid_down(&bare).expect("rapids down");
        assert!(low < 21.0 + 2.54 - 1e-9, "{strategy}: the passes alone rapid down to {low}: the test needs them lower");
        let st = s.world_state().unwrap();
        let (t, _, _) = toolpath_of(&s, &st, &op).unwrap();
        let low = lowest_rapid_down(&t).expect("rapids down");
        assert!(low >= 21.0 + 2.54 - 1e-9, "{strategy}: a rapid comes down to {low}");
        assert!(matches!(t.findings.first().map(|f| &f.kind), Some(FindingKind::UnroughedStock { .. })), "{strategy}: {:?}", t.findings);
    }
}

/// A 3 x 2 in dome of a 12 in ball and a casting .1 in over it all round, with a Flow finish as the
/// shop runs one: a .375 ball, .0002 in scallops, .0004 in tolerance.
fn casting_dome(x: f64, y: f64) -> (Session, String) {
    const IN: f64 = 25.4;
    let mut s = Session::default();
    for (name, top, over) in [("Part", 2.0, 0.0), ("Casting", 2.1, 0.1)] {
        let (length, width) = ((x + 2.0 * over) * IN, (y + 2.0 * over) * IN);
        run(
            &mut s,
            "solid.box",
            json!({"length": length, "width": width, "height": 3.0 * IN, "corner": [-over * IN, -over * IN, 0], "operation": "new", "body_name": name}),
        );
        run(
            &mut s,
            "solid.sphere",
            json!({"radius": 12.0 * IN, "center": [0.5 * x * IN, 0.5 * y * IN, (top - 12.0) * IN], "operation": "intersect", "targets": [name]}),
        );
    }
    run(&mut s, "document.units", json!({"units": "in"}));
    let mut ball = end_mill();
    for (k, v) in [
        ("kind", json!("ball_end_mill")),
        ("diameter", json!(0.375 * IN)),
        ("shaft_diameter", json!(0.375 * IN)),
        ("corner_radius", json!(0.1875 * IN)),
    ] {
        ball[k] = v;
    }
    run(&mut s, "cam.tools.add", json!({"tools": [ball]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock": {"kind": "body", "body": "Casting"}}))["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let dome = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::face_names(b);
        let round = (0..names.len()).find(|i| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Sphere { .. }))).unwrap();
        format_geometry_ref("Part", &names[round])
    };
    let passes = json!({"top": 2.2 * IN, "bottom": 0.0, "stepdown": 1.0, "stepover": 0.0173 * IN, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
                        "clearance_height": 3.0 * IN, "retract_height": 2.5 * IN, "ramp_angle": null, "lead_radius": 0.0});
    let op = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "flow3d", "faces": [dome], "along": "longer", "cusp": 0.0002 * IN,
                                           "tolerance": 0.0004 * IN, "direction": "both", "passes": passes}),
    );
    (s, op)
}

/// George, 2026-12-24: "Stop still doesn't work." The part's facets are made to an eighth of the
/// tolerance, seconds of work on a casting, and nothing in that listened: a stop set before the
/// part is read ends the reading there, with no facets kept or taken for the part.
#[test]
fn a_stop_ends_the_reading_of_the_part() {
    use std::time::{Duration, Instant};
    let (s, _) = casting_dome(2.0, 1.0);
    let st = s.world_state().unwrap();
    let body = &st.body("Part").unwrap().body;
    let frame = SurfaceFrame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    // As fine as a face's facets go, so the press comes while the kernel is still making them.
    let read = || facets_of(&[(body, Vec::new())], &frame, 1.0e-5 * 25.4, None).map(|(f, ..)| f);
    let stop = solidcraft_kernel::Stop::new();
    let (refused, lag) = std::thread::scope(|scope| {
        let reading = scope.spawn(|| (stop.within(read).err(), Instant::now()));
        std::thread::sleep(Duration::from_millis(20));
        let pressed = Instant::now();
        stop.stop();
        let (refused, ended) = reading.join().unwrap();
        (refused, ended.saturating_duration_since(pressed))
    });
    // It is the kernel that ends, not the look at its facets once they are all made.
    let ends = solidcraft_kernel::KernelError::Stopped("mesh cancelled".into()).to_string();
    assert_eq!(refused, Some(ends));
    assert!(lag < Duration::from_secs(3), "ended {lag:?} after the press");
    // Nothing of it was kept.
    assert!(read().is_ok());
}

#[test]
#[ignore = "timing, prints only"]
fn how_long_a_stop_takes() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    let v = |k: &str, d: f64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let mut at = v("FROM", 0.1);
    loop {
        // A session of its own each time: nothing kept from the last one.
        let (mut s, op) = casting_dome(v("X", 6.0), v("Y", 4.0));
        // Rounds on the part and the casting, which make many facets.
        for (name, more) in [("Part", 0.0), ("Casting", 0.05)] {
            for n in 0..v("ROUNDS", 0.0) as usize {
                let at = [(0.5 + (n % 6) as f64) * 25.4, (0.5 + (n / 6) as f64) * 25.4, 2.0 * 25.4];
                run(&mut s, "solid.sphere", json!({"radius": (0.4 + more) * 25.4, "center": at, "operation": "join", "targets": [name]}));
            }
        }
        let stop = AtomicBool::new(false);
        let job = crate::cmd::manufacture_toolpath::begin_generate(&s, &json!({"operation": op})).unwrap();
        let began = Instant::now();
        let (took, done) = std::thread::scope(|scope| {
            let h = scope.spawn(|| {
                let r = job.run(&stop, &|_, _| {});
                (Instant::now(), r.stopped.len())
            });
            std::thread::sleep(Duration::from_secs_f64(at));
            stop.store(true, Ordering::Relaxed);
            let pressed = Instant::now();
            let (end, n) = h.join().unwrap();
            if n == 0 {
                println!("LAG the whole of it: {:.2} s", (end - began).as_secs_f64());
            }
            (end.checked_duration_since(pressed).unwrap_or_default().as_secs_f64(), n == 0)
        });
        println!("LAG stop at {at:.2} s: ended {took:.2} s later{}", if done { ", made whole" } else { "" });
        if done {
            break;
        }
        at += v("STEP", 0.5);
    }
}

/// A stepdown deeper than the flutes is one red line where the tool steps down a wall, whatever its
/// shape, and one as deep as they are none.
#[test]
fn stepping_down_past_the_flutes_is_said_in_red_in_3d() {
    let deep = |f: &solidcraft_doc::manufacture::model::Finding| match f.kind {
        FindingKind::DeeperThanFlutes { cut, flutes } => Some([cut, flutes]),
        _ => None,
    };
    for mut kind in [adaptive(json!([])), steep_shallow()] {
        let (mut s, setup) = boss();
        kind["passes"]["stepdown"] = json!(8.0);
        let op = add_op(&mut s, &setup, kind.clone());
        let mut said = |flutes: f64, corner: f64| {
            let tool = &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).tools[0];
            (tool.flute_length, tool.corner_radius) = (flutes, corner);
            let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
            assert!(!t.moves.is_empty());
            t.findings.iter().filter_map(deep).collect::<Vec<_>>()
        };
        let deepest = said(4.0, 0.0);
        assert!(matches!(deepest[..], [[cut, 4.0]] if cut > 4.1 && cut <= 8.0 + 1e-6), "{kind}: {deepest:?}");
        assert!(matches!(said(4.0, 1.0)[..], [[cut, 4.0]] if cut > 4.1 && cut <= 8.0 + 1e-6), "{kind}");
        assert_eq!(said(deepest[0][0], 0.0), Vec::<[f64; 2]>::new(), "{kind}");
    }
}

/// 3D Adaptive stays out of a loop drawn inside its boundary, whichever way round that loop runs.
#[test]
fn a_3d_adaptive_stays_out_of_a_loop_inside_its_boundary() {
    let (mut s, setup) = boss();
    let mut lengths = Vec::new();
    for turned in [None, Some(false), Some(true)] {
        let mut loops = vec![vec![[-3.0, -3.0], [43.0, -3.0], [43.0, 43.0], [-3.0, 43.0]]];
        let mut inner = vec![[1.0, 12.0], [8.0, 12.0], [8.0, 28.0], [1.0, 28.0]];
        if turned == Some(true) {
            inner.reverse();
        }
        if turned.is_some() {
            loops.push(inner);
        }
        let mut kind = adaptive(json!([]));
        kind["boundary"] = json!({"boundary": "region", "loops": loops});
        let op = add_op(&mut s, &setup, kind);
        let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        let low = t.moves.iter().map(|m| m.to[2]).fold(f64::MAX, f64::min);
        let cut = |m: &&solidcraft_doc::manufacture::model::Move| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < low + 0.01;
        let within = t.moves.iter().filter(cut).filter(|m| m.to[0] > 1.1 && m.to[0] < 7.9 && m.to[1] > 12.1 && m.to[1] < 27.9).count();
        lengths.push(within);
    }
    assert!(lengths[0] > 0 && lengths[1..] == [0, 0], "{lengths:?}");
}

/// A 3D toolpath held in the box round a picked body cuts inside it, each side moved by its own
/// offset, follows that body when it moves or goes, and cuts nothing where nothing is left of the box.
#[test]
fn a_box_round_a_picked_body_holds_the_tool_and_follows_the_body() {
    let (mut s, setup) = boss();
    run(&mut s, "solid.box", json!({"length": 10, "width": 8, "height": 2, "corner": [4, 6, 60], "operation": "new", "body_name": "Mark"}));
    let held = |mut kind: Value, offsets: [f64; 4]| {
        kind["boundary"] = json!({"boundary": "box", "around": {"what": "bodies", "bodies": ["Mark"]}, "offsets": offsets});
        kind
    };
    for kind in [steep_shallow(), adaptive(json!([]))] {
        let op = add_op(&mut s, &setup, held(kind.clone(), [1.0, 2.0, 3.0, 4.0]));
        let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        let cuts = t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }));
        let b =
            cuts.fold([f64::MAX, f64::MIN, f64::MAX, f64::MIN], |b, m| [b[0].min(m.to[0]), b[1].max(m.to[0]), b[2].min(m.to[1]), b[3].max(m.to[1])]);
        assert!(b[0] > 2.99 && b[1] < 16.01 && b[2] > 2.99 && b[3] < 18.01, "outside its box: {b:?}");
        assert!(b[1] - b[0] > 10.0 && b[3] - b[2] > 10.0, "only part of its box: {b:?}");
        let gone = add_op(&mut s, &setup, held(kind, [0.0, 0.0, -4.0, -4.0]));
        assert!(made(&s, &gone).unwrap_err().contains("nothing is left"));
    }
    let op = s.doc.manufacture.setups[0].operations[0].id.clone();
    let on_screen = |s: &crate::Session| crate::cmd::manufacture_toolpath::shown_toolpaths(s).iter().any(|t| t.operation == op);
    let generated = |s: &mut crate::Session| run(s, "cam.operation.generate", json!({"operation": op}))["generated"][0]["findings"].to_string();
    generated(&mut s);
    assert!(on_screen(&s));
    run(&mut s, "body.rename", json!({"body": "Mark", "name": "Stop"}));
    let kind = serde_json::to_string(&s.doc.manufacture.setups[0].operations[0].kind).unwrap();
    assert!(kind.contains("Stop") && !kind.contains("Mark"), "{kind}");
    generated(&mut s);
    run(&mut s, "solid.remove", json!({"bodies": ["Stop"]}));
    assert!(!on_screen(&s), "still current without the body its box goes round");
    assert!(generated(&mut s).contains("Stop"));
    run(&mut s, "edit.undo", json!({}));
    assert!(!on_screen(&s), "still said to be not made with the body back");
}

/// A 3D toolpath held in a sketch cuts inside it and beside its island, and is out of date when the
/// sketch changes; an open one cuts nothing and says so.
#[test]
fn a_sketched_boundary_holds_the_tool_and_follows_the_sketch() {
    let (mut s, setup) = boss();
    run(&mut s, "sketch.create", json!({"plane": "XY", "name": "Held"}));
    run(&mut s, "sketch.circle.center", json!({"center": [20, 20], "radius": 15}));
    run(&mut s, "sketch.circle.center", json!({"center": [20, 20], "radius": 5}));
    run(&mut s, "sketch.finish", json!({}));
    let sketch = s.world_state().unwrap().sketches.last().unwrap().feature;
    let mut kind = steep_shallow();
    kind["boundary"] = json!({"boundary": "sketch", "sketch_curves": [{"sketch": sketch, "curves": []}], "offset": 1.0});
    let op = add_op(&mut s, &setup, kind);
    let cut = |s: &crate::Session, op: &str| {
        let (t, _) = made(s, op).unwrap().expect("a 3D strategy");
        let away = |m: &Move| cad_geom::det::hypot(m.to[0] - 20.0, m.to[1] - 20.0);
        let far = t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).map(away);
        far.fold([f64::MAX, f64::MIN], |a, d| [a[0].min(d), a[1].max(d)])
    };
    let [near, far] = cut(&s, &op);
    assert!(near > 3.99 && far < 16.01 && far > 14.0, "{near} to {far}");
    // By where the tool touches, its center may go past the loop: 5 past the boss' corners, which
    // are 7.07 from its middle.
    run(&mut s, "sketch.create", json!({"plane": "XY", "name": "Close"}));
    run(&mut s, "sketch.circle.center", json!({"center": [20, 20], "radius": 8}));
    run(&mut s, "sketch.finish", json!({}));
    let close = s.world_state().unwrap().sketches.last().unwrap().feature;
    let [by_center, by_contact] = ["center", "contact"].map(|by| {
        let mut kind = steep_shallow();
        kind["boundary"] = json!({"boundary": "sketch", "sketch_curves": [{"sketch": close, "curves": []}], "offset": 0.0});
        kind["boundary_by"] = json!(by);
        let op = add_op(&mut s, &setup, kind);
        cut(&s, &op)[1]
    });
    assert!(by_center < 8.01 && by_contact > 11.5 && by_contact < 13.0, "{by_center}, {by_contact}");
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let current = |s: &crate::Session| crate::cmd::manufacture_toolpath::shown_toolpaths(s).iter().any(|t| t.operation == op);
    assert!(current(&s));
    run(&mut s, "sketch.edit", json!({"sketch": "Held"}));
    run(&mut s, "sketch.line", json!({"points": [[0, 0], [3, 0]]}));
    run(&mut s, "sketch.finish", json!({}));
    assert!(!current(&s), "still current with its sketch changed");
    assert!(made(&s, &op).unwrap_err().contains("doesn't close"));
}

/// The outline of a picked face holds the tool as the part's own outline does: its center goes past the
/// face by the tool's reach and no further.
#[test]
fn an_outline_of_picked_faces_holds_the_tool_beside_them() {
    let (mut s, setup) = boss();
    let top = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let level = |i: &usize| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Plane { normal, point }) if normal.z > 0.99 && (point.z - 20.0).abs() < 1e-9);
        let names = solidcraft_doc::naming::face_names(b);
        (0..names.len()).filter(level).map(|i| format_geometry_ref("Part", &names[i])).collect::<Vec<_>>()
    };
    assert_eq!(top.len(), 1);
    for (kind, past) in [(steep_shallow(), 0.5), (adaptive(json!([])), 1.0)] {
        let mut kind = kind;
        kind["boundary"] = json!({"boundary": "faces", "faces": top});
        let op = add_op(&mut s, &setup, kind);
        let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        let reach = past * end_mill()["diameter"].as_f64().unwrap() + 1.0;
        let cuts: Vec<_> = t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).collect();
        let on = |k: usize| cuts.iter().fold([f64::MAX, f64::MIN], |b, m| [b[0].min(m.to[k]), b[1].max(m.to[k])]);
        for [lo, hi] in [on(0), on(1)] {
            assert!(lo > 15.0 - reach && hi < 25.0 + reach && hi - lo > 9.0, "{lo} to {hi}, reach {reach}");
        }
    }
}

/// A finish beside stock taller than its stick-out, held against the stock check: read for the
/// cutter alone the way down stays a rapid and takes the holder through the stock; read for the
/// whole tool it is fed there, and the check still says that the holder rubs.
#[test]
fn a_finishs_rapid_down_beside_tall_stock_never_takes_the_holder_through_it() {
    use solidcraft_cam_sim::{EventKind, ToolPart};
    use solidcraft_doc::manufacture::model::{Coolant, Tool, ToolKind};
    let (s, setup_id) = boss();
    let setup = s.doc.manufacture.setup(&setup_id).unwrap();
    let mut tool: Tool = serde_json::from_value(end_mill()).unwrap();
    tool.kind = ToolKind::BallEndMill;
    (tool.diameter, tool.shaft_diameter, tool.corner_radius) = (6.0, 6.0, 3.0);
    (tool.flute_length, tool.shoulder_length, tool.body_length) = (10.0, 10.0, 10.0);
    let nose = json!({"height": 50.0, "lower_diameter": 28.0, "upper_diameter": 28.0});
    tool.holder = Some(serde_json::from_value(json!({"description": "Holder", "product_id": null, "segments": [nose]})).unwrap());
    let parts: Vec<(f64, f64)> = Stack::of(&tool, 0.0).unwrap().pieces.iter().map(|p| (p.lift, p.radius)).collect();
    let blank = || solidcraft_cam_sim::DexelStock::boxed([0.0, 0.0, 0.0], [40.0, 40.0, 20.0], 0.25).unwrap();
    let rapid = |to| Move::rapid(to);
    // The wall is at X 0, the tool a millimeter off it, its tip at 2: the holder is 8 under the top.
    let hits = |parts: &[(f64, f64)]| {
        let stock = InProcessStock { dexels: blank(), frame: solidcraft_math::Rigid3::IDENTITY };
        let left = StockLeft::new(&stock, setup, None).unwrap();
        let line = Move::linear([-4.0, 30.0, 2.0], 1000.0, MoveRole::Cut);
        let mut moves = vec![rapid([-4.0, 10.0, 60.0]), rapid([-4.0, 10.0, 2.0]), line, rapid([-4.0, 30.0, 60.0])];
        let feed_tool = FeedTool { parts, part_clear: &|_, _| true };
        finish_feed::feed_into_stock(&mut moves, &left, &feed_tool, PLUNGE_FROM, 0.0, 300.0, solidcraft_cam_toolpath::Stop::NEVER).unwrap();
        let toolpath = Toolpath {
            operation: "finish".into(),
            tool: "T1".into(),
            spindle_rpm: 10000.0,
            coolant: Coolant::Flood,
            work_plane: None,
            moves,
            findings: Vec::new(),
            control_profile: None,
        };
        let report = solidcraft_cam_sim::simulate(&toolpath, &tool, &mut blank(), &solidcraft_cam_sim::SimOptions::default()).unwrap();
        let count = |kind: EventKind| report.events.iter().filter(|e| e.kind == kind).count();
        (count(EventKind::RapidIntoStock { part: ToolPart::Holder }), count(EventKind::StockCollision { part: ToolPart::Holder }))
    };
    let (rapids, _) = hits(&parts[..1]);
    assert!(rapids > 0, "the holder goes through the stock at a rapid, or this shows nothing");
    let (rapids, rubs) = hits(&parts);
    assert!(rapids == 0 && rubs > 0, "{rapids} rapids and {rubs} feeds through the stock");
}

/// Made on a body in place of the part: the cutter goes by that body, and every way from cut to cut
/// goes over the real part too, which stands taller between the two pockets.
#[test]
fn a_finish_on_a_body_in_place_of_the_part_rapids_over_the_real_part() {
    let mut s = Session::default();
    // The same plate twice, two pockets in each 5 deep; between them the real part stands 15 higher.
    for name in ["Part", "Low"] {
        run(&mut s, "solid.box", json!({"length": 80, "width": 40, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": name}));
        for x in [5, 50] {
            let pocket = json!({"length": 25, "width": 30, "height": 10, "corner": [x, 5, 5], "operation": "cut", "targets": [name]});
            run(&mut s, "solid.box", pocket);
        }
    }
    run(&mut s, "solid.box", json!({"length": 10, "width": 30, "height": 15, "corner": [35, 5, 10], "operation": "join", "targets": ["Part"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let setup = |s: &mut Session, number: u32, part: &str| {
        // No higher than the plate: only the real part itself makes a way between the pockets go high.
        let stock = json!({"kind": "box", "min": [0, 0, 0], "max": [80, 40, 10]});
        run(s, "cam.setup.create", json!({"op_number": number, "part_bodies": [part], "stock": stock}))["setup"].as_str().unwrap().to_string()
    };
    let floors = |s: &Session, body: &str| {
        let st = s.world_state().unwrap();
        let b = st.body(body).unwrap();
        let names = solidcraft_doc::naming::face_names(b);
        let floor = |i: usize| matches!(solidcraft_kernel::face_surface(&b.body, i), Some(FaceSurface::Plane { normal, point }) if normal.z.abs() > 0.99 && (point.z - 5.0).abs() < 1e-9);
        (0..names.len()).filter(|i| floor(*i)).map(|i| format_geometry_ref(body, &names[i])).collect::<Vec<_>>()
    };
    // The tool's center stays in the two pockets: nothing but a way from one to the other crosses between them.
    let pocket = |x: f64| [[x, 9.0], [x + 17.0, 9.0], [x + 17.0, 31.0], [x, 31.0]];
    let parallel = |off: &[String]| {
        let surfaces: Vec<Value> = off.iter().map(|f| json!({"faces": [f], "role": {"role": "avoid", "clearance": 0.5}})).collect();
        json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "angle": 0.0, "tolerance": 0.05, "surfaces": surfaces,
               "boundary": {"boundary": "region", "loops": [pocket(9.0), pocket(54.0)]},
               "passes": {"top": 26.0, "bottom": 0.0, "stepdown": 2.5, "stepover": 3.0, "radial_stock_to_leave": 0.0,
                          "axial_stock_to_leave": 0.0, "clearance_height": 50.0, "retract_height": 45.0, "ramp_angle": null, "lead_radius": 0.0}})
    };
    let (alone, held) = (setup(&mut s, 50, "Low"), setup(&mut s, 60, "Part"));
    let (alone, held) = (add_op(&mut s, &alone, parallel(&[])), add_op(&mut s, &held, parallel(&[])));
    run(&mut s, "cam.operation.update", json!({"operation": held, "model": {"set": {"bodies": ["Low"], "in_place": true}}}));
    // With the stock left before it known, so that it may hop low.
    let get = |s: &Session, op: &str| super::super::manufacture_toolpath::toolpath_of(s, &s.world_state().unwrap(), op).unwrap().0;
    // The lowest the tool goes across between the pockets, by anything but a cut.
    let across = |t: &Toolpath| {
        let over = |w: &[Move]| w[0].to[0].min(w[1].to[0]) < 32.0 && w[0].to[0].max(w[1].to[0]) > 48.0;
        t.moves.windows(2).filter(|w| over(w)).map(|w| w[0].to[2].min(w[1].to[2])).fold(f64::INFINITY, f64::min)
    };
    let (alone, on_low) = (get(&s, &alone), get(&s, &held));
    assert!(across(&alone) < 25.0, "with nothing between them it hops low: {}", across(&alone));
    assert!(across(&on_low) > 25.0 && across(&on_low).is_finite(), "{}", across(&on_low));
    let cuts = |t: &Toolpath| t.moves.iter().filter(|m| m.kind == MoveKind::Linear && (m.to[2] - 5.0).abs() < 0.1).count();
    assert!(cuts(&on_low) > 10 && cuts(&on_low) >= cuts(&alone) * 9 / 10, "{} of {}", cuts(&on_low), cuts(&alone));

    // The part check reads the real part and finds nothing there; a change to either body puts it out of date.
    let kept = run(&mut s, "cam.operation.generate", json!({"operation": held}))["generated"][0]["findings"].to_string();
    assert!(!kept.contains("model_body_left_out"), "{kept}");
    assert!(kept.contains("Made from Low instead of the setup's part"), "{kept}");
    let shown = super::super::manufacture_toolpath::toolpath_of(&s, &s.world_state().unwrap(), &held).unwrap().0;
    let shown = super::super::manufacture_own_model::in_place_lines(&s.doc.manufacture.setups[1], &[(held.clone(), shown)]);
    assert_eq!(shown.len(), 1, "{shown:?}");
    let in_setup = s.doc.manufacture.setups[1].id.clone();
    let said = run(&mut s, "cam.simulate", json!({"setup": in_setup}))["alerts"].to_string().to_lowercase();
    assert!(!said.contains("rapid") && !said.contains("holder"), "{said}");
    let current = |s: &Session| super::super::manufacture_toolpath::shown_toolpaths(s).iter().any(|t| t.operation == held);
    assert!(current(&s));
    for body in ["Low", "Part"] {
        let nick = json!({"length": 2, "width": 2, "height": 2, "corner": [0, 0, 8], "operation": "cut", "targets": [body]});
        run(&mut s, "solid.box", nick);
        assert!(!current(&s), "still current with {body} changed");
        run(&mut s, "cam.operation.generate", json!({"operation": held}));
        assert!(current(&s));
    }

    // A pick on a body that isn't in the model is left out, never found on the one that is.
    let mixed = floors(&s, "Part");
    run(&mut s, "cam.operation.update", json!({"operation": held, "kind": parallel(&mixed)}));
    let one = get(&s, &held);
    assert!(one.findings.iter().any(|f| matches!(&f.kind, FindingKind::ModelBodyLeftOut { body, .. } if body == "Part")), "{:?}", one.findings);
    assert_eq!(cuts(&one), cuts(&on_low));
}

/// 3D Adaptive on a slab in place of a part with a post on it: links that would stay down through the
/// post go over it and over the clamp on top of it, and come down onto the cut at the plunge feed.
/// What it leaves is told against the slab, so the post is not said to be left.
#[test]
fn a_roughing_on_a_body_in_place_of_the_part_feeds_down_after_going_over_it() {
    let mut s = Session::default();
    for name in ["Part", "Low"] {
        run(&mut s, "solid.box", json!({"length": 80, "width": 40, "height": 5, "corner": [0, 0, 0], "operation": "new", "body_name": name}));
    }
    run(&mut s, "solid.box", json!({"length": 20, "width": 16, "height": 20, "corner": [30, 12, 5], "operation": "join", "targets": ["Part"]}));
    run(&mut s, "solid.box", json!({"length": 4, "width": 4, "height": 45, "corner": [38, 18, 25], "operation": "new", "body_name": "Clamp"}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let stock = json!({"kind": "box", "min": [0, 0, 0], "max": [80, 40, 10]});
    let params = json!({"op_number": 50, "part_bodies": ["Part"], "stock": stock, "fixture_bodies": ["Clamp"]});
    let setup = run(&mut s, "cam.setup.create", params)["setup"].as_str().unwrap().to_string();
    let mut kind = adaptive(json!([]));
    kind["passes"]["top"] = json!(10.0);
    kind["passes"]["bottom"] = json!(5.0);
    kind["passes"]["stepdown"] = json!(5.0);
    kind["passes"]["retract_height"] = json!(14.0);
    let op = add_op(&mut s, &setup, kind);
    run(&mut s, "cam.operation.update", json!({"operation": op, "model": {"set": {"bodies": ["Low"], "in_place": true}}}));
    let said = run(&mut s, "cam.operation.generate", json!({"operation": op}))["generated"][0]["findings"].to_string();
    assert!(!said.contains("left_uncut") && !said.contains("core_left"), "{said}");
    let t = super::super::manufacture_toolpath::toolpath_of(&s, &s.world_state().unwrap(), &op).unwrap().0;
    // Every point of a move, a millimeter apart, that isn't a cut, and stands lower than it may.
    let at_post = |x: f64, y: f64, by: f64| x > 30.0 - by && x < 50.0 + by && y > 12.0 - by && y < 28.0 + by;
    let (mut over, mut fed) = (0, 0);
    for w in t.moves.windows(2) {
        let (a, b, m) = (w[0].to, w[1].to, &w[1]);
        let along = cad_geom::det::hypot(b[0] - a[0], b[1] - a[1]);
        let cut = m.kind != MoveKind::Rapid && !matches!(m.role, MoveRole::Link | MoveRole::Plunge | MoveRole::Retract);
        if along > 1e-6 && !cut {
            let n = along.ceil() as usize;
            for i in 0..=n {
                let p: [f64; 3] = std::array::from_fn(|k| a[k] + (b[k] - a[k]) * i as f64 / n as f64);
                assert!(!at_post(p[0], p[1], 4.5) || p[2] > 25.0, "through the post at {p:?}: {m:?}");
                let clamp = (p[0] - 40.0).abs() < 6.5 && (p[1] - 20.0).abs() < 6.5;
                assert!(!clamp || p[2] > 70.0, "into the clamp at {p:?}: {m:?}");
                over += usize::from(at_post(p[0], p[1], 0.0));
            }
        }
        if along < 1e-6 && b[2] < a[2] && b[2] < 5.5 {
            assert!(m.kind == MoveKind::Linear, "a rapid down onto the floor: {a:?} {m:?}");
            fed += 1;
        }
    }
    assert!(over > 0 && fed > 1, "{over} over the post, {fed} down");
}

/// A holder that clears the body machined but not the part it stands in for stays off the part: beside a
/// wall only the real part has, the tool comes down as far out as its holder needs.
#[test]
fn a_holder_stays_off_the_part_where_the_body_in_its_place_is_lower() {
    use solidcraft_doc::manufacture::model::{Holder, HolderSegment};
    let mut s = Session::default();
    for name in ["Part", "Low"] {
        run(&mut s, "solid.box", json!({"length": 80, "width": 40, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": name}));
    }
    run(&mut s, "solid.box", json!({"length": 10, "width": 40, "height": 40, "corner": [35, 0, 10], "operation": "join", "targets": ["Part"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let stock = json!({"kind": "box", "min": [0, 0, 0], "max": [80, 40, 10]});
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 50, "part_bodies": ["Part"], "stock": stock}))["setup"].as_str().unwrap().to_string();
    let kind = json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "angle": 0.0, "tolerance": 0.05,
        "passes": {"top": 11.0, "bottom": 0.0, "stepdown": 2.5, "stepover": 4.0, "radial_stock_to_leave": 0.0,
                   "axial_stock_to_leave": 0.0, "clearance_height": 80.0, "retract_height": 75.0, "ramp_angle": null, "lead_radius": 0.0}});
    let op = add_op(&mut s, &setup, kind);
    run(&mut s, "cam.operation.update", json!({"operation": op, "model": {"set": {"bodies": ["Low"], "in_place": true}}}));
    // Of the cuts on the plate: whether there are any, and the nearest to the middle of the wall.
    let mut nearest = |stick_out: f64, flutes: f64| {
        let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
        let tool = m.tools.iter_mut().find(|t| t.id == "T1").unwrap();
        (tool.body_length, tool.shoulder_length, tool.flute_length) = (stick_out, flutes, flutes);
        let nose = HolderSegment { height: 30.0, lower_diameter: 30.0, upper_diameter: 30.0 };
        tool.holder = Some(Holder { description: "nose".into(), product_id: None, segments: vec![nose] });
        let (t, _) = made(&s, &op).unwrap().unwrap();
        let ends = t.moves.windows(2).filter(|w| w[1].kind == MoveKind::Linear && w[0].to[2].max(w[1].to[2]) < 11.0);
        let across = |w: &[Move]| {
            if (w[0].to[0] - 40.0) * (w[1].to[0] - 40.0) <= 0.0 { 0.0 } else { (w[0].to[0] - 40.0).abs().min((w[1].to[0] - 40.0).abs()) }
        };
        ends.map(across).fold(f64::INFINITY, f64::min)
    };
    // Its flutes taller than the wall: the cutter goes by the plate alone.
    assert!(nearest(80.0, 60.0) < 1.0);
    // The wall is 5 either side of its middle, the holder 15 round and under the wall's top.
    let near = nearest(20.0, 15.0);
    assert!((19.9..24.0).contains(&near), "{near}");
}

/// Two toolpaths alike but for the body they machine, made in one go: each has the heights of its own.
#[test]
fn toolpaths_alike_but_for_their_model_are_each_made_on_their_own() {
    let mut s = Session::default();
    for (name, height) in [("Part", 10), ("High", 14)] {
        run(&mut s, "solid.box", json!({"length": 80, "width": 40, "height": height, "corner": [0, 0, 0], "operation": "new", "body_name": name}));
    }
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let stock = json!({"kind": "box", "min": [0, 0, 0], "max": [80, 40, 16]});
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 50, "part_bodies": ["Part"], "stock": stock}))["setup"].as_str().unwrap().to_string();
    let kind = json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "angle": 0.0, "tolerance": 0.05,
        "passes": {"top": 16.0, "bottom": 9.0, "stepdown": 2.5, "stepover": 4.0, "radial_stock_to_leave": 0.0,
                   "axial_stock_to_leave": 0.0, "clearance_height": 30.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0}});
    let ops = [0, 1, 2].map(|_| add_op(&mut s, &setup, kind.clone()));
    run(&mut s, "cam.operation.update", json!({"operation": ops[1], "model": {"set": {"bodies": ["High"], "in_place": true}}}));
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    // The lowest cut over the plate.
    let mut height = |op: &str| {
        let t = run(&mut s, "cam.toolpath", json!({"operation": op}));
        let moves: Vec<Move> = serde_json::from_value(t["toolpath"]["moves"].clone()).unwrap();
        let over = |m: &&Move| m.kind == MoveKind::Linear && (0.0..=80.0).contains(&m.to[0]) && (0.0..=40.0).contains(&m.to[1]);
        moves.iter().filter(over).map(|m| m.to[2]).fold(f64::INFINITY, f64::min)
    };
    for (op, z) in ops.iter().zip([10.0, 14.0, 10.0]) {
        let at = height(op);
        assert!((at - z).abs() < 0.06, "{at} against {z}");
    }
}

/// Faces picked to machine are machined alone: the boundary is their outline,
/// a tool width (Adaptive's room) round it.
#[test]
fn picked_faces_bound_the_toolpath_to_their_outline() {
    let (mut s, setup) = boss();
    let faces = boss_faces(&s);
    let mut op = adaptive(json!([]));
    op["faces"] = json!(faces);
    let op = add_op(&mut s, &setup, op);
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    assert!(cuts_stay_off(&t, 5.0) > 0, "it cuts");
    for m in t.moves.iter().filter(|m| !matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. })) {
        // The boss's outline grown by the tool's width, and the outline fit's slack.
        assert!(off_boss(m.to) <= 10.0 + 0.5, "{:?} at {:?} is outside the picked boss's outline", m.kind, m.to);
    }
    assert!(t.findings.iter().all(|f| !matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("whole part"))), "{:?}", t.findings);
}

/// A pocket's floor picked alone: 3D Adaptive cuts the pocket from the top
/// down to its floor, not nothing.
#[test]
fn adaptive_roughing_on_a_picked_pocket_floor_clears_the_pocket() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 60, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 20, "height": 6, "base": [30, 30, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))
            ["setup"]
            .clone();
    let floor = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::face_names(b);
        let at = (0..names.len())
            .find(|i| {
                matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Plane { normal, point })
                    if normal.z.abs() > 0.99 && (point.z - 14.0).abs() < 1e-9)
            })
            .expect("the pocket has a floor");
        format_geometry_ref("Part", &names[at])
    };
    let mut kind = adaptive(json!([]));
    kind["faces"] = json!([floor]);
    kind["passes"]["bottom"] = json!(14.0);
    let op = add_op(&mut s, setup.as_str().unwrap(), kind);
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    let cuts = t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }));
    let lowest = cuts.map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
    assert!((14.0..=14.0 + 2.0 * 0.1 + 1e-6).contains(&lowest), "the floor at 14 is cleared, got {lowest}");
}

/// Parallel, and Steep and Shallow, on the boss picked: every cut touches the boss, whichever
/// boundary was saved, and the whole part is cut without the pick.
#[test]
fn a_finish_cuts_only_the_picked_boss() {
    let (mut s, setup) = boss();
    let faces = boss_faces(&s);
    let mut furthest = |strategy: &str, faces: &[String], boundary: &str| {
        let mut op = steep_shallow();
        op["strategy"] = json!(strategy);
        if strategy == "parallel3d" {
            op["angle"] = json!(0.0);
            for only in ["slope", "overlap", "shallow_angle", "cusp", "edge_band"] {
                op.as_object_mut().unwrap().remove(only);
            }
        }
        op["faces"] = json!(faces);
        op["boundary"] = json!({"boundary": boundary});
        let op = add_op(&mut s, &setup, op);
        let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        let cuts: Vec<f64> = t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).map(|m| off_boss(m.to)).collect();
        assert!(cuts.len() > 10, "{:?}", t.findings);
        cuts.into_iter().fold(f64::NEG_INFINITY, f64::max)
    };
    for strategy in ["parallel3d", "steep_shallow3d"] {
        for boundary in ["stock", "part"] {
            let (alone, whole) = (furthest(strategy, &faces, boundary), furthest(strategy, &[], boundary));
            assert!(alone < 5.0 + 0.5 && whole > alone + 1.0, "{strategy}, {boundary}: {alone} on the pick, {whole} without");
        }
    }
}

/// A finish whose heights miss what it cuts gives no moves, and says why in red.
#[test]
fn a_3d_finish_that_cuts_nothing_says_why() {
    let (mut s, setup) = boss();
    let faces = boss_faces(&s);
    for (parallel, picked, whose) in [(true, faces, "picked faces"), (false, Vec::new(), "the part")] {
        let mut op = steep_shallow();
        if parallel {
            op["strategy"] = json!("parallel3d");
            op["angle"] = json!(0.0);
            op.as_object_mut().unwrap().remove("slope");
        }
        op["faces"] = json!(picked);
        // Heights over the part, as a part placed too low gives.
        for (height, z) in [("top", 40.0), ("bottom", 30.0), ("retract_height", 50.0), ("clearance_height", 60.0)] {
            op["passes"][height] = json!(z);
        }
        let op = add_op(&mut s, &setup, op);
        let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        assert!(!t.moves.iter().any(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })), "{whose}");
        let why: Vec<&String> =
            t.findings.iter().filter_map(|f| if let FindingKind::NotMade { why, .. } = &f.kind { Some(why) } else { None }).collect();
        assert!(why.len() == 1 && why[0].starts_with("Nothing cut") && why[0].contains(whose), "{whose}: {why:?}");
    }
}

/// A drawn boundary by the contact point: the boss's sides are cut where the tool touches them
/// inside the line, its center a radius past it; the same boundary for the center cuts none of
/// them. A file says which only where it isn't the center.
#[test]
fn a_boundary_by_the_contact_point_cuts_the_walls_that_stand_inside_it() {
    let (mut s, setup) = boss();
    let region = json!({"boundary": "region", "loops": [[[14.0, 14.0], [26.0, 14.0], [26.0, 20.0], [14.0, 20.0]]]});
    let mut kind = steep_shallow();
    kind["boundary"] = region;
    let mut sides = |by: Option<&str>| -> Vec<[f64; 3]> {
        let mut kind = kind.clone();
        if let Some(by) = by {
            kind["boundary_by"] = json!(by);
        }
        let op = add_op(&mut s, &setup, kind);
        let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
        let saved = serde_json::to_value(&s.doc.manufacture.setups[si].operations[oi]).unwrap().to_string();
        assert_eq!(saved.contains("boundary_by"), by == Some("contact"), "{saved}");
        let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).map(|m| m.to).filter(|p| off_boss(*p) > 4.9).collect()
    };
    assert!(sides(None).is_empty() && sides(Some("center")).is_empty(), "the center stays inside the line");
    let cut = sides(Some("contact"));
    let far = |k: usize| cut.iter().fold([f64::MAX, f64::MIN], |b, p| [b[0].min(p[k]), b[1].max(p[k])]);
    let ([x0, x1], [y0, y1]) = (far(0), far(1));
    assert!((x0 - 10.0).abs() < 0.1 && (x1 - 30.0).abs() < 0.1 && (y0 - 10.0).abs() < 0.1 && (y1 - 20.0).abs() < 0.2, "{x0} {x1} {y0} {y1}");
}

/// Slopes from 85 to 90 degrees finish the boss's sides alone, from 0 to 30 only what is flat, with
/// every strategy that has them; a file says the slopes only where not all of them are asked for.
#[test]
fn a_finish_held_to_steep_or_to_flat_slopes_leaves_the_rest_alone() {
    let (mut s, setup) = boss();
    for strategy in ["steep_shallow3d", "parallel3d"] {
        for (from, to) in [(0.0f64, 90.0f64), (85.0, 90.0), (0.0, 30.0)] {
            let mut kind = steep_shallow();
            kind["strategy"] = json!(strategy);
            if strategy == "parallel3d" {
                kind.as_object_mut().unwrap().remove("slope");
                kind["angle"] = json!(0.0);
            }
            if from > 0.0 {
                kind["slope_from"] = json!(from.to_radians());
            }
            if to < 90.0 {
                kind["slope_to"] = json!(to.to_radians());
            }
            let op = add_op(&mut s, &setup, kind);
            let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
            let saved = serde_json::to_value(&s.doc.manufacture.setups[si].operations[oi]).unwrap().to_string();
            assert_eq!([saved.contains("slope_from"), saved.contains("slope_to")], [from > 0.0, to < 90.0], "{saved}");
            let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
            let cut: Vec<[f64; 3]> = t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).map(|m| m.to).collect();
            // Beside a side, between the plate and the boss's top; on the plate well off the boss; over its top.
            let side = cut.iter().filter(|p| (off_boss(**p) - 5.0).abs() < 0.3 && p[2] > 11.0 && p[2] < 19.0).count();
            let plate = cut.iter().filter(|p| off_boss(**p) > 7.0 && p[2] < 10.2).count();
            // A row over the top may be one straight cut with both its ends past the edge.
            let over_top = |w: &&[Move]| {
                let (a, b) = (w[0].to, w[1].to);
                let level = [a, b].iter().all(|p| (p[2] - 20.0).abs() < 0.2);
                w[1].kind == MoveKind::Linear && level && off_boss([0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]), 20.0]) < 4.0
            };
            let top = t.moves.windows(2).filter(over_top).count();
            let what = format!("{strategy} from {from} to {to}: {side} beside, {plate} on the plate, {top} on top");
            assert_eq!([plate > 0, top > 0], [from == 0.0; 2], "{what}");
            // Parallel climbs a side only where its rows cross it.
            assert!(if to < 90.0 { side == 0 } else { side > 0 || strategy == "parallel3d" }, "{what}");
        }
    }
    // Slopes the part has none of cut nothing, and the reason names them.
    let mut kind = steep_shallow();
    (kind["slope_from"], kind["slope_to"]) = (json!(30f64.to_radians()), json!(60f64.to_radians()));
    let op = add_op(&mut s, &setup, kind);
    let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
    let mut why = t.findings.iter().filter_map(|f| if let FindingKind::NotMade { why, .. } = &f.kind { Some(why) } else { None });
    assert!(why.any(|w| w.contains("from 30 to 60 degrees")), "{:?}", t.findings);
    // A range the wrong way round is refused.
    let mut kind = steep_shallow();
    kind["slope_from"] = json!(1.0);
    kind["slope_to"] = json!(0.5);
    let op = json!({"setup": setup, "tool": "T1", "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0});
    assert!(s.execute("cam.operation.create", &op).is_err());
}

/// Shallow passes that follow the edge go round the boss in loops, not in straight rows across.
#[test]
fn shallow_passes_that_follow_the_edge_go_round_the_boss() {
    let (mut s, setup) = boss();
    let mut round = |follow: bool| {
        let mut kind = steep_shallow();
        if follow {
            kind["shallow_passes"] = json!("follow_edge");
        }
        let op = add_op(&mut s, &setup, kind);
        let (t, _) = made(&s, &op).unwrap().expect("a 3D strategy");
        // Of the feed on the plate: how much runs along Y beside the boss's two sides in X.
        let (mut along, mut all) = (0.0, 0.0);
        for w in t.moves.windows(2).filter(|w| w[1].kind == MoveKind::Linear && w[1].to[2] < 10.2 && w[0].to[2] < 10.2) {
            let (dx, dy) = ((w[1].to[0] - w[0].to[0]).abs(), (w[1].to[1] - w[0].to[1]).abs());
            all += dx.det_hypot(dy);
            along += dy;
        }
        assert!(all > 100.0, "{follow}: {all} mm on the plate");
        along / all
    };
    let (rows, loops) = (round(false), round(true));
    assert!(rows < 0.4 && loops > 0.4 && loops < 0.6, "straight {rows}, round {loops}");
}

/// Roughing goes straight over a hole the stock still fills, with rest on and off, and says so; with
/// the option off it goes down it, and so it does once the hole is drilled. An opening no wider than
/// the typed width is ridden over whatever its shape.
#[test]
fn a_3d_adaptive_passes_over_a_hole_until_it_is_drilled() {
    use crate::cmd::manufacture_toolpath::toolpath_of;
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 70, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    // A hole through, a blind one with a flat floor, and a square pocket.
    for (x, deep) in [(14.0, 20.0), (56.0, 14.0)] {
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": 9.0, "height": deep, "base": [x, 20, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
        );
    }
    run(&mut s, "solid.box", json!({"length": 16, "width": 16, "height": 12, "corner": [27, 12, 8], "operation": "cut", "targets": ["Part"]}));
    let mut drill = end_mill();
    for (key, value) in
        [("id", json!("T2")), ("number", json!(2)), ("kind", json!("drill")), ("diameter", json!(18.0)), ("shaft_diameter", json!(18.0))]
    {
        drill[key] = value;
    }
    drill["tip_angle"] = json!(118f64.to_radians());
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill(), drill]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 2.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    // Left out of a command, passing over holes is on.
    let kind = json!({"kind": "three_axis", "strategy": "adaptive3d", "faces": [], "optimal_load": 3.0, "tolerance": 0.1, "surfaces": [],
        "boundary": {"boundary": "stock"}, "flats": true, "rest": true,
        "passes": {"top": 22.0, "bottom": 0.0, "stepdown": 6.0, "stepover": 3.0, "radial_stock_to_leave": 0.3,
                   "axial_stock_to_leave": 0.3, "clearance_height": 46.0, "retract_height": 36.0, "ramp_angle": null, "lead_radius": 0.0}});
    let with = |fields: Value| {
        let mut kind = kind.clone();
        for (key, value) in fields.as_object().unwrap() {
            kind[key] = value.clone();
        }
        kind
    };
    let read = |s: &Session, op: &str| {
        let (t, _, _) = toolpath_of(s, &s.world_state().unwrap(), op).unwrap();
        // The lowest anything is cut over an opening, also by a move that ends far from it; laps can close
        // round the middle with no move through it.
        let low = |x: f64| {
            let over = |w: &[solidcraft_doc::manufacture::model::Move]| {
                let (a, b) = (w[0].to, w[1].to);
                let near = |k: i32| {
                    let at = |i: usize| a[i] + (b[i] - a[i]) * f64::from(k) / 40.0;
                    (at(0) - x).abs() < 6.0 && (at(1) - 20.0).abs() < 6.0
                };
                (w[1].kind != MoveKind::Rapid && (0..=40).any(near)).then_some(b[2])
            };
            t.moves.windows(2).filter_map(over).fold(f64::INFINITY, f64::min)
        };
        let notes: Vec<String> = t
            .findings
            .iter()
            .filter_map(|f| match &f.kind {
                FindingKind::Note { text, .. } => Some(text.clone()),
                FindingKind::PickLeftOut { why, .. } | FindingKind::LeftUncut { why, .. } => Some(why.clone()),
                _ => None,
            })
            .collect();
        ([low(14.0), low(56.0), low(35.0)], notes)
    };
    let over = |z: f64| (20.3 - 1e-6..20.6).contains(&z);
    let says = |notes: &[String], what: &str| notes.iter().any(|n| n.contains(what));
    let left_standing = |notes: &[String]| says(notes, "flat floor");

    let covered = add_op(&mut s, &setup, with(json!({})));
    let ([through, blind, pocket], notes) = read(&s, &covered);
    assert!(over(through) && over(blind), "the stock fills them: passed over ({through}, {blind})");
    // Its floor at 8, the stock left on it, and the two tolerances a flat's level stands above that.
    assert!(pocket < 8.51, "a square pocket is roughed: {pocket}");
    assert!(says(&notes, "Holes not drilled yet passed over: 2") && !left_standing(&notes), "{notes:?}");

    let whole = add_op(&mut s, &setup, with(json!({"rest": false})));
    let ([through, blind, pocket], notes) = read(&s, &whole);
    assert!(over(through) && over(blind) && pocket < 8.51, "rest off: {through} {blind} {pocket}");
    assert!(says(&notes, "Holes passed over: 2") && !left_standing(&notes), "{notes:?}");

    let down = add_op(&mut s, &setup, with(json!({"rest": false, "cover_undrilled": false})));
    let ([through, blind, _], notes) = read(&s, &down);
    assert!(through < 1.0 && blind < 6.51 && !says(&notes, "passed over"), "off, it goes in: {through} {blind} {notes:?}");

    let ridden = add_op(&mut s, &setup, with(json!({"rest": false, "cover_undrilled": false, "cap_openings": 17.0})));
    let ([through, _, pocket], notes) = read(&s, &ridden);
    assert!(over(pocket) && through < 1.0 && says(&notes, "Rode over 1 opening"), "only the pocket is that narrow: {pocket} {through} {notes:?}");

    // Drilled first, the part is roughed as it is, down to the drill's own floor.
    let wall = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::face_names(b);
        let i = (0..names.len())
            .find(|i| {
                matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Cylinder { radius, origin, .. })
                    if (radius - 9.0).abs() < 1e-9 && (origin.x - 14.0).abs() < 1e-6)
            })
            .unwrap();
        format_geometry_ref("Part", &names[i])
    };
    run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T2", "before": covered, "spindle_rpm": 800.0, "cutting_feed": 80.0, "plunge_feed": 80.0,
               "kind": {"kind": "three_axis", "strategy": "drill", "holes": [wall], "cycle": {"cycle": "drill", "dwell_s": 0.0}}}),
    );
    let ([_, blind, _], notes) = read(&s, &covered);
    assert!(over(blind) && says(&notes, "Holes not drilled yet passed over: 1"), "the other is still full: {blind} {notes:?}");
}

/// Riding over openings: a 14 mm square hole through a 40 mm plate. Without the option the 10 mm
/// tool drops into it; with openings up to 20 mm capped no cut goes below the plate's top over
/// it, and the toolpath says one opening was ridden over.
#[test]
fn finishing_rides_over_a_capped_hole_instead_of_dropping_in() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 40, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 14, "width": 14, "height": 10, "corner": [13, 13, 0], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill()]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let op = |cap: Value| {
        json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "angle": 0.0, "tolerance": 0.1, "surfaces": [],
               "boundary": {"boundary": "stock"}, "cap_openings": cap,
               "passes": {"top": 11.0, "bottom": 0.0, "stepdown": 2.0, "stepover": 3.0, "radial_stock_to_leave": 0.0,
                          "axial_stock_to_leave": 0.0, "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0}})
    };
    let in_hole = |t: &Toolpath| {
        t.moves
            .iter()
            .filter(|m| m.kind == MoveKind::Linear && (16.0..24.0).contains(&m.to[0]) && (16.0..24.0).contains(&m.to[1]))
            .map(|m| m.to[2])
            .fold(f64::INFINITY, f64::min)
    };
    let open = add_op(&mut s, &setup, op(Value::Null));
    let (t, _) = made(&s, &open).unwrap().expect("a 3D strategy");
    assert!(in_hole(&t) < 9.0, "without caps the tool goes into the hole: lowest {}", in_hole(&t));
    let capped = add_op(&mut s, &setup, op(json!(20.0)));
    let (t, _) = made(&s, &capped).unwrap().expect("a 3D strategy");
    assert!(in_hole(&t) >= 10.0 - 1e-6, "capped, nothing goes below the top over the hole: lowest {}", in_hole(&t));
    let said = t.findings.iter().any(|f| format!("{:?}", f.kind).contains("Rode over 1 opening"));
    assert!(said, "{:?}", t.findings);
}

/// A hole the stock still fills is passed over, and cut as the part shows it once it is drilled:
/// a 14 mm hole through a 40 mm plate, a 10 mm tool. A command that leaves the option out has it on, one that says no goes down the hole, and a round pocket too
/// shallow for a hole is cut either way.
#[test]
fn finishing_passes_over_a_hole_until_it_is_drilled() {
    use crate::cmd::manufacture_toolpath::toolpath_of;
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    let mut cut = |x: f64, r: f64, deep: f64| {
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": r, "height": deep, "base": [x, 20, 10], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
        )
    };
    cut(15.0, 7.0, 10.0);
    cut(42.0, 10.0, 3.0);
    let mut drill = end_mill();
    for (key, value) in
        [("id", json!("T2")), ("number", json!(2)), ("kind", json!("drill")), ("diameter", json!(14.0)), ("shaft_diameter", json!(14.0))]
    {
        drill[key] = value;
    }
    drill["tip_angle"] = json!(118f64.to_radians());
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill(), drill]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    let mut kind = json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "angle": 0.0, "tolerance": 0.1, "surfaces": [],
        "boundary": {"boundary": "stock"},
        "passes": {"top": 11.0, "bottom": 0.0, "stepdown": 2.0, "stepover": 3.0, "radial_stock_to_leave": 0.0,
                   "axial_stock_to_leave": 0.0, "clearance_height": 36.0, "retract_height": 26.0, "ramp_angle": null, "lead_radius": 0.0}});
    let covered = add_op(&mut s, &setup, kind.clone());
    kind["cover_undrilled"] = json!(false);
    let open = add_op(&mut s, &setup, kind.clone());
    let wall = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::face_names(b);
        let i = (0..names.len())
            .find(
                |i| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Cylinder { radius, .. }) if (radius - 7.0).abs() < 1e-9),
            )
            .unwrap();
        format_geometry_ref("Part", &names[i])
    };
    kind["cover_undrilled"] = json!(true);
    kind["surfaces"] = json!([{"faces": [wall], "role": {"role": "cut", "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0}}]);
    let picked = add_op(&mut s, &setup, kind);
    // The lowest cut near the hole's middle, near the shallow pocket's, and whether it was said.
    let read = |s: &Session, op: &str| {
        let (t, _, _) = toolpath_of(s, &s.world_state().unwrap(), op).unwrap();
        let low = |x: f64| {
            // Along each cut, not at its ends alone: one across a flat floor is a single long move.
            t.moves
                .windows(2)
                .filter(|w| w[1].kind == MoveKind::Linear)
                .flat_map(|w| {
                    (0..=100).map(move |k| {
                        let f = k as f64 / 100.0;
                        [0, 1, 2].map(|c| w[0].to[c] + f * (w[1].to[c] - w[0].to[c]))
                    })
                })
                .filter(|p| (p[0] - x).det_hypot(p[1] - 20.0) < 1.9)
                .map(|p| p[2])
                .fold(f64::INFINITY, f64::min)
        };
        let said = t
            .findings
            .iter()
            .any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.starts_with("Holes not drilled yet passed over: 1 (")));
        (low(15.0), low(42.0), said)
    };
    let (hole, pocket, said) = read(&s, &covered);
    assert!((10.0 - 1e-6..10.2).contains(&hole) && said, "still full: passed over and said ({hole}, {said})");
    assert!((pocket - 7.0).abs() < 0.2, "a shallow round pocket is cut to its floor: {pocket}");
    let (hole, _, said) = read(&s, &open);
    assert!(hole < 9.0 && !said, "with the option off it goes in ({hole}, {said})");
    let (hole, _, said) = read(&s, &picked);
    assert!(hole < 9.0 && !said, "its own wall was picked: cut ({hole}, {said})");

    run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T2", "before": covered, "spindle_rpm": 800.0, "cutting_feed": 80.0, "plunge_feed": 80.0,
               "kind": {"kind": "three_axis", "strategy": "drill", "holes": [wall], "cycle": {"cycle": "drill", "dwell_s": 0.0}}}),
    );
    let (hole, _, said) = read(&s, &covered);
    assert!(hole < 9.0 && !said, "drilled: cut as the part shows it ({hole}, {said})");
}
