//! Comparing a rebuilt cut with its original's, on hand-made toolpaths whose difference is known.

use solidcraft_doc::manufacture::model::{Coolant, FindingKind, ImportCompare, ImportedFrom, Move, MoveKind, Stock, Tool, Toolpath};

use super::*;
use crate::cmd::manufacture_toolpath::tests::end_mill;

fn tool() -> Tool {
    serde_json::from_value(end_mill("T1")).unwrap()
}

fn stock() -> Stock {
    Stock::Box { min: [0.0, 0.0, 0.0], max: [40.0, 20.0, 10.0], tenon: None }
}

/// A 10 mm slot along X at `y`, `z` deep, from X 5 to 35.
fn slot(y: f64, z: f64) -> Toolpath {
    let mv = |kind: MoveKind, to: [f64; 3]| Move { kind, to, axis: [0.0, 0.0, 1.0], feed: 600.0 };
    Toolpath {
        operation: "op".into(),
        tool: "T1".into(),
        spindle_rpm: 8000.0,
        coolant: Coolant::Flood,
        work_plane: None,
        moves: vec![mv(MoveKind::Rapid, [5.0, y, 15.0]), mv(MoveKind::Linear, [5.0, y, z]), mv(MoveKind::Linear, [35.0, y, z]), mv(MoveKind::Rapid, [35.0, y, 15.0])],
        findings: Vec::new(),
    }
}

#[test]
fn the_same_cut_matches_on_a_grid_finer_than_the_tolerance() {
    let c = compare(&stock(), &tool(), &slot(10.0, 5.0), &slot(10.0, 5.0)).unwrap();
    assert_eq!((c.deeper, c.leaves), (0.0, 0.0));
    assert!(c.cell <= ImportedFrom::COMPARE_TOLERANCE, "{}", c.cell);
    let f = findings(&c);
    assert!(matches!(f[..], [ref only] if matches!(only.kind, FindingKind::Note { .. })), "{f:?}");
}

#[test]
fn a_wall_half_a_millimetre_over_reads_as_half_a_millimetre_both_ways_not_the_wall_height() {
    let c = compare(&stock(), &tool(), &slot(10.5, 5.0), &slot(10.0, 5.0)).unwrap();
    // Wider on one side by 0.5, leaving 0.5 more on the other; the slot is 5 deep.
    assert!((c.deeper - 0.5).abs() <= 2.0 * c.cell, "{c:?}");
    assert!((c.leaves - 0.5).abs() <= 2.0 * c.cell, "{c:?}");
    assert!(c.deeper_at.is_some_and(|p| p[1] > 15.0) && c.leaves_at.is_some_and(|p| p[1] < 5.5), "{c:?}");
    // Both are red, the deeper cut first.
    let f = findings(&c);
    assert!(matches!(f[0].kind, FindingKind::ImportCutsDeeper { .. }) && matches!(f[1].kind, FindingKind::ImportLeavesMore { .. }), "{f:?}");
    assert!(f.iter().all(|f| f.kind.holds_post()));
}

#[test]
fn a_floor_a_millimetre_lower_is_a_millimetre_deeper_and_leaves_nothing_more() {
    let c = compare(&stock(), &tool(), &slot(10.0, 4.0), &slot(10.0, 5.0)).unwrap();
    assert!((c.deeper - 1.0).abs() <= 1e-9, "{c:?}");
    assert_eq!(c.leaves, 0.0);
    // The other way round it leaves a millimetre.
    let c = compare(&stock(), &tool(), &slot(10.0, 5.0), &slot(10.0, 4.0)).unwrap();
    assert!((c.leaves - 1.0).abs() <= 1e-9 && c.deeper == 0.0, "{c:?}");
}

#[test]
fn a_grid_coarser_than_the_tolerance_says_so_even_when_it_matches() {
    let c = ImportCompare { key: String::new(), cell: 0.2, deeper: 0.0, deeper_at: None, leaves: 0.0, leaves_at: None };
    let f = findings(&c);
    assert!(matches!(f[..], [ref only] if matches!(only.kind, FindingKind::ImportCompareCoarse { cell } if cell == 0.2)), "{f:?}");
    assert!(f[0].kind.holds_post());
}
