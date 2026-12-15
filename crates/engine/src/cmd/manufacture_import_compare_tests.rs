//! Comparing a rebuilt cut with its original's, on hand-made toolpaths whose difference is known.

use solidcraft_doc::manufacture::model::{Coolant, FindingKind, ImportCompare, ImportedFrom, Move, MoveKind, Stock, Tool, Toolpath};

use super::*;
use crate::cmd::manufacture_toolpath::tests::end_mill;

fn tool() -> Tool {
    serde_json::from_value(end_mill("T1")).unwrap()
}

fn tool_of(diameter: f64) -> Tool {
    let mut t = end_mill("T2");
    t["diameter"] = diameter.into();
    t["shaft_diameter"] = diameter.into();
    serde_json::from_value(t).unwrap()
}

fn mv(kind: MoveKind, to: [f64; 3]) -> Move {
    Move { role: solidcraft_doc::manufacture::model::MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed: 600.0 }
}

fn path(moves: Vec<Move>) -> Toolpath {
    Toolpath { moves, ..slot(0.0, 0.0) }
}

/// A plunge at `(x, y)` down to `z`, in and out at Z 15.
fn plunge(x: f64, y: f64, z: f64) -> [Move; 3] {
    [mv(MoveKind::Rapid, [x, y, 15.0]), mv(MoveKind::Linear, [x, y, z]), mv(MoveKind::Rapid, [x, y, 15.0])]
}

fn stock() -> Stock {
    Stock::Box { min: [0.0, 0.0, 0.0], max: [40.0, 20.0, 10.0], tenon: None }
}

/// A 10 mm slot along X at `y`, `z` deep, from X 5 to 35.
fn slot(y: f64, z: f64) -> Toolpath {
    let mv = |kind: MoveKind, to: [f64; 3]| Move {
        role: solidcraft_doc::manufacture::model::MoveRole::Auto,
        kind,
        to,
        axis: [0.0, 0.0, 1.0],
        feed: 600.0,
    };
    Toolpath {
        operation: "op".into(),
        tool: "T1".into(),
        spindle_rpm: 8000.0,
        coolant: Coolant::Flood,
        work_plane: None,
        moves: vec![
            mv(MoveKind::Rapid, [5.0, y, 15.0]),
            mv(MoveKind::Linear, [5.0, y, z]),
            mv(MoveKind::Linear, [35.0, y, z]),
            mv(MoveKind::Rapid, [35.0, y, 15.0]),
        ],
        findings: Vec::new(),
        control_profile: None,
    }
}

#[test]
fn the_same_cut_matches_on_a_grid_finer_than_the_tolerance() {
    let c = compare(&stock(), &tool(), &tool(), &slot(10.0, 5.0), &slot(10.0, 5.0)).unwrap();
    assert_eq!((c.deeper, c.leaves), (0.0, 0.0));
    assert!(c.cell <= ImportedFrom::COMPARE_TOLERANCE, "{}", c.cell);
    let f = findings(&c);
    assert!(matches!(f[..], [ref only] if matches!(only.kind, FindingKind::Note { .. })), "{f:?}");
}

#[test]
fn a_wall_half_a_millimetre_over_reads_as_half_a_millimetre_both_ways_not_the_wall_height() {
    let c = compare(&stock(), &tool(), &tool(), &slot(10.5, 5.0), &slot(10.0, 5.0)).unwrap();
    // Wider on one side by 0.5, leaving 0.5 more on the other; the slot is 5 deep.
    assert!((c.deeper - 0.5).abs() <= 2.0 * c.cell, "{c:?}");
    assert!((c.leaves - 0.5).abs() <= 2.0 * c.cell, "{c:?}");
    assert!(c.deeper_at.is_some_and(|p| p[1] > 15.0) && c.leaves_at.is_some_and(|p| p[1] < 5.5), "{c:?}");
    // Both numbers are how far across, so they are said as "at least".
    assert!(c.deeper_at_least && c.leaves_at_least, "{c:?}");
    // Both are red, the deeper cut first.
    let f = findings(&c);
    assert!(matches!(f[0].kind, FindingKind::ImportCutsDeeper { .. }) && matches!(f[1].kind, FindingKind::ImportLeavesMore { .. }), "{f:?}");
    assert!(f.iter().all(|f| f.kind.holds_post()));
}

#[test]
fn a_floor_a_millimetre_lower_is_a_millimetre_deeper_and_leaves_nothing_more() {
    let c = compare(&stock(), &tool(), &tool(), &slot(10.0, 4.0), &slot(10.0, 5.0)).unwrap();
    assert!((c.deeper - 1.0).abs() <= 1e-9 && !c.deeper_at_least, "{c:?}");
    assert_eq!(c.leaves, 0.0);
    // The other way round it leaves a millimetre.
    let c = compare(&stock(), &tool(), &tool(), &slot(10.0, 5.0), &slot(10.0, 4.0)).unwrap();
    assert!((c.leaves - 1.0).abs() <= 1e-9 && c.deeper == 0.0, "{c:?}");
}

#[test]
fn a_grid_coarser_than_the_tolerance_says_so_even_when_it_matches() {
    let c = ImportCompare {
        key: String::new(),
        cell: 0.2,
        deeper: 0.0,
        deeper_at: None,
        deeper_at_least: false,
        leaves: 0.0,
        leaves_at: None,
        leaves_at_least: false,
    };
    let f = findings(&c);
    assert!(matches!(f[..], [ref only] if matches!(only.kind, FindingKind::ImportCompareCoarse { cell } if cell == 0.2)), "{f:?}");
    assert!(f[0].kind.holds_post());
}

#[test]
fn each_toolpath_is_cut_with_its_own_tool() {
    // The same centre path: the rebuilt op's 12 mm tool cuts 1 mm wider each side than the
    // original's 10 mm one, and leaves nothing more.
    let c = compare(&stock(), &tool_of(12.0), &tool(), &slot(10.0, 5.0), &slot(10.0, 5.0)).unwrap();
    assert!((c.deeper - 1.0).abs() <= 2.0 * c.cell, "{c:?}");
    assert!(c.deeper_at_least && c.leaves == 0.0, "{c:?}");
    // The other way round it leaves the millimetre.
    let c = compare(&stock(), &tool(), &tool_of(12.0), &slot(10.0, 5.0), &slot(10.0, 5.0)).unwrap();
    assert!((c.leaves - 1.0).abs() <= 2.0 * c.cell && c.deeper == 0.0, "{c:?}");
}

#[test]
fn on_a_coarse_grid_a_floor_cut_low_beside_a_hole_reads_its_full_depth() {
    // Both drill a hole at (100, 100) to Z 0 and cut the same far corner (to stretch the grid
    // past its column budget, so it is coarse); the rebuilt one also sinks a 10 mm pocket 4 mm
    // into the top at (103, 100), beside the hole. Every low column is within 3 mm of the hole,
    // so a search across of 16 cells would read the gouge as under 3 mm.
    let far = plunge(1000.0, 1000.0, 9.0);
    let hole = plunge(100.0, 100.0, 0.0);
    let original = path([hole.clone(), far.clone()].concat());
    let rebuilt = path([hole, plunge(103.0, 100.0, 6.0), far].concat());
    let c = compare(&stock(), &tool(), &tool(), &rebuilt, &original).unwrap();
    assert!(c.cell > 0.25, "the grid is coarse: {c:?}");
    assert!((c.deeper - 4.0).abs() <= 1e-9 && !c.deeper_at_least, "{c:?}");
    assert_eq!(c.leaves, 0.0);
    let f = findings(&c);
    assert!(matches!(f[0].kind, FindingKind::ImportCutsDeeper { by, at_least: false, .. } if (by - 4.0).abs() <= 1e-9), "{f:?}");
}
