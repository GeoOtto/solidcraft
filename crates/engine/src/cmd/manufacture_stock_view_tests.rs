use std::sync::atomic::AtomicBool;

use serde_json::json;

use std::sync::Arc;

use super::{KeptStocks, STOPPED, begin_stock_view};
use crate::cmd::manufacture_toolpath::tests::{add_op, floor_face, passes, plate, probe_tool, run};

fn bounds(p: &[[f64; 3]]) -> ([f64; 3], [f64; 3]) {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for q in p {
        for k in 0..3 {
            lo[k] = lo[k].min(q[k]);
            hi[k] = hi[k].max(q[k]);
        }
    }
    (lo, hi)
}

/// The uncut stock as shown: the box `want` rounded out to the grid, so each side lies on it or
/// up to half a cell outside it (the grid is centred on the box and covers it with whole cells),
/// top and bottom exact. Answers the volume of that rounded-out box.
pub(crate) fn rounded_out(shown: &super::ShownStock, want: ([f64; 3], [f64; 3])) -> f64 {
    let (lo, hi) = bounds(&shown.positions);
    let half = shown.cell / 2.0 + 1e-9;
    for k in 0..2 {
        assert!(lo[k] <= want.0[k] + 1e-9 && lo[k] >= want.0[k] - half, "{lo:?} {hi:?} cell {}", shown.cell);
        assert!(hi[k] >= want.1[k] - 1e-9 && hi[k] <= want.1[k] + half, "{lo:?} {hi:?} cell {}", shown.cell);
    }
    assert!((lo[2] - want.0[2]).abs() < 1e-6 && (hi[2] - want.1[2]).abs() < 1e-6, "{lo:?} {hi:?}");
    (hi[0] - lo[0]) * (hi[1] - lo[1]) * (hi[2] - lo[2])
}

fn volume(s: &super::ShownStock) -> f64 {
    s.triangles
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|k| s.positions[k as usize]);
            a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])
        })
        .sum::<f64>()
        / 6.0
}

#[test]
fn the_stock_after_a_pocket_is_the_box_less_the_pocket_with_its_edges() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let shown = begin_stock_view(&s, &op).unwrap().run(&AtomicBool::new(false)).unwrap();
    assert_eq!(shown.operation, op);
    assert!(shown.notes.is_empty(), "{:?}", shown.notes);
    // The stock box around the plate (2 to the sides, 1 on top), rounded out to the grid.
    let full = rounded_out(&shown, ([-2.0, -2.0, 0.0], [62.0, 42.0, 21.0]));
    // Less the 20 x 20 pocket (corners rounded by the 5 mm tool radius) from 21 down to 15, within a cell all round.
    let pocket = (20.0 * 20.0 - (4.0 - std::f64::consts::PI) * 25.0) * 6.0;
    let slack = 2.0 * 80.0 * 6.0 * shown.cell;
    assert!((volume(&shown) - (full - pocket)).abs() < slack, "{} vs {}", volume(&shown), full - pocket);
    // The box's 12 edges and the pocket's rim and floor at least.
    assert!(shown.edges.len() >= 12 + 8, "{}", shown.edges.len());
}

#[test]
fn an_operation_with_no_toolpath_is_named_and_a_stop_or_unknown_operation_is_refused() {
    let (mut s, setup) = plate();
    // A pocket on no faces makes no toolpath.
    let empty = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [], "passes": passes(20.0, 15.0)}));
    let shown = begin_stock_view(&s, &empty).unwrap().run(&AtomicBool::new(false)).unwrap();
    assert_eq!(shown.notes.len(), 1, "{:?}", shown.notes);
    assert!(shown.notes[0].contains("has no toolpath yet") && !shown.notes[0].contains("cam."), "{:?}", shown.notes);
    // The stock is still shown, uncut: the whole 64 x 44 x 21 box, rounded out to the grid.
    let full = rounded_out(&shown, ([-2.0, -2.0, 0.0], [62.0, 42.0, 21.0]));
    assert!((volume(&shown) - full).abs() < 1e-6, "{} vs {full}", volume(&shown));
    assert_eq!(begin_stock_view(&s, &empty).unwrap().run(&AtomicBool::new(true)).unwrap_err(), STOPPED);
    assert!(begin_stock_view(&s, "no such operation").is_err());
    run(&mut s, "cam.operation.update", json!({"operation": empty, "suppressed": true}));
    assert!(begin_stock_view(&s, &empty).is_err());
}

#[test]
fn a_stock_is_cut_again_only_when_its_operation_or_one_before_it_changes() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let first = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 17.0)}));
    let second = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 16.0)}));
    let kept = KeptStocks::default();
    let go = |s: &crate::Session, op: &str| begin_stock_view(s, op).unwrap().run_kept(&AtomicBool::new(false), &kept).unwrap();
    let a = go(&s, &first);
    let b = go(&s, &second);
    assert_eq!(kept.len(), 2);
    assert!(volume(&b) < volume(&a) - 1.0, "{} {}", volume(&b), volume(&a));
    // Picking them again answers with the very stocks worked out.
    assert!(Arc::ptr_eq(&go(&s, &first), &a) && Arc::ptr_eq(&go(&s, &second), &b));
    // An edit to the second leaves the stock after the first as it was.
    run(
        &mut s,
        "cam.operation.update",
        json!({"operation": second, "kind": {"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.5)}}),
    );
    assert!(Arc::ptr_eq(&go(&s, &first), &a));
    let b2 = go(&s, &second);
    assert!(!Arc::ptr_eq(&b2, &b) && volume(&b2) < volume(&b) - 1.0, "{} {}", volume(&b2), volume(&b));
    // An edit to the first cuts both again.
    run(
        &mut s,
        "cam.operation.update",
        json!({"operation": first, "kind": {"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 18.0)}}),
    );
    let a2 = go(&s, &first);
    assert!(!Arc::ptr_eq(&a2, &a) && volume(&a2) > volume(&a) + 1.0, "{} {}", volume(&a2), volume(&a));
    assert!(!Arc::ptr_eq(&go(&s, &second), &b2));
    // Without kept stocks every run cuts afresh, to the same stock.
    let fresh = begin_stock_view(&s, &first).unwrap().run(&AtomicBool::new(false)).unwrap();
    assert!((volume(&fresh) - volume(&a2)).abs() < 1e-9);
}

#[test]
fn a_probe_with_no_toolpath_says_nothing_about_the_stock() {
    let (mut s, setup) = plate();
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    // A probe on nothing picked makes no toolpath; it never cuts, so the stock lacks nothing.
    run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "P", "kind": {"kind": "three_axis", "strategy": "probe", "probe": "surface_x", "target": []},
               "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"}),
    );
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let shown = begin_stock_view(&s, &op).unwrap().run(&AtomicBool::new(false)).unwrap();
    assert!(shown.notes.is_empty(), "{:?}", shown.notes);
    // The pocket after it is cut all the same.
    let full = rounded_out(&shown, ([-2.0, -2.0, 0.0], [62.0, 42.0, 21.0]));
    assert!(volume(&shown) < full - 1000.0, "{} vs {full}", volume(&shown));
    // A pocket with no toolpath is still named (the check trips).
    let empty = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [], "passes": passes(20.0, 15.0)}));
    let shown = begin_stock_view(&s, &empty).unwrap().run(&AtomicBool::new(false)).unwrap();
    assert!(shown.notes.len() == 1 && shown.notes[0].contains("has no toolpath yet"), "{:?}", shown.notes);
}

#[test]
fn a_bad_arc_mid_toolpath_and_a_setup_that_could_not_run_are_named_in_the_notes() {
    use solidcraft_cam_sim::process::{self, OperationRun, ProcessOptions, SetupRun};
    use solidcraft_doc::manufacture::model::{Move, MoveKind, Stock};

    use crate::cmd::manufacture_toolpath::toolpath_of;

    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let st = s.world_state().unwrap();
    let (made, _, _) = toolpath_of(&s, &st, &op).unwrap();
    // An arc whose ends are not on one circle, put in the middle of the pocket's moves.
    let mut bad = (*made).clone();
    let k = bad.moves.len() / 2;
    let at = bad.moves[k - 1].to;
    let mut arc = bad.moves[k].clone();
    arc.kind = MoveKind::Arc { center: [at[0] + 3.0, at[1], at[2]], normal: [0.0, 0.0, 1.0], ccw: true };
    arc.to = [at[0] + 3.0, at[1] + 1.0, at[2]];
    let back = Move { kind: MoveKind::Linear, to: at, ..arc.clone() };
    bad.moves.splice(k..k, [arc, back]);
    let mfg = &s.doc.manufacture;
    let su = mfg.setup(&setup).unwrap();
    let tool = mfg.tool(&su.operations[0].tool).unwrap();
    let opts = ProcessOptions { cell: Some(0.5), ..ProcessOptions::default() };
    let done = process::run(&[SetupRun { setup: su, operations: vec![OperationRun { toolpath: &bad, tool }] }], &[], &opts, &|| false).unwrap();
    let notes = super::run_notes(mfg, &done);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains(&format!("move {} could not be followed and is not cut", k + 1)) && notes[0].contains("arc"), "{notes:?}");
    // The good toolpath leaves nothing to say.
    let done = process::run(&[SetupRun { setup: su, operations: vec![OperationRun { toolpath: &made, tool }] }], &[], &opts, &|| false).unwrap();
    assert!(super::run_notes(mfg, &done).is_empty());
    // A setup whose stock body is not given is named, and the run goes on.
    let mut gone = su.clone();
    gone.stock = Stock::Body { body: "Gone".into() };
    let done = process::run(&[SetupRun { setup: &gone, operations: vec![] }], &[], &opts, &|| false).unwrap();
    let notes = super::run_notes(mfg, &done);
    assert!(notes.len() == 1 && notes[0].contains("could not be simulated") && notes[0].contains(&su.name), "{notes:?}");
}
