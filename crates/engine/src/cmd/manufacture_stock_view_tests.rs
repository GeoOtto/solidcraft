use std::sync::atomic::AtomicBool;

use serde_json::json;

use super::{STOPPED, begin_stock_view};
use crate::cmd::manufacture_toolpath::tests::{add_op, floor_face, passes, plate, run};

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
    // The stock box around the plate: 2 to the sides, 1 on top.
    let (lo, hi) = bounds(&shown.positions);
    let want = ([-2.0, -2.0, 0.0], [62.0, 42.0, 21.0]);
    for k in 0..3 {
        assert!((lo[k] - want.0[k]).abs() < 1e-6 && (hi[k] - want.1[k]).abs() < 1e-6, "{lo:?} {hi:?}");
    }
    // Less the 20 x 20 pocket (corners rounded by the 5 mm tool radius) from 21 down to 15, within a cell all round.
    let full = 64.0 * 44.0 * 21.0;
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
    // The stock is still shown, uncut: the whole 64 x 44 x 21 box.
    assert!((volume(&shown) - 64.0 * 44.0 * 21.0).abs() < 1e-6, "{}", volume(&shown));
    assert_eq!(begin_stock_view(&s, &empty).unwrap().run(&AtomicBool::new(true)).unwrap_err(), STOPPED);
    assert!(begin_stock_view(&s, "no such operation").is_err());
    // Suppressed, it still shows: the stock before it, said in words (things go through).
    run(&mut s, "cam.operation.update", json!({"operation": empty, "suppressed": true}));
    let shown = begin_stock_view(&s, &empty).unwrap().run(&AtomicBool::new(false)).unwrap();
    assert!(shown.notes[0].contains("is suppressed"), "{:?}", shown.notes);
    assert!((volume(&shown) - 64.0 * 44.0 * 21.0).abs() < 1e-6, "{}", volume(&shown));
}
