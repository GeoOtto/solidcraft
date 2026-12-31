//! Comparing a rebuilt cut with its original's, on hand-made toolpaths whose difference is known.

use solidcraft_doc::manufacture::model::{Coolant, FindingKind, ImportCompare, ImportInAir, ImportedFrom, Move, MoveKind, Stock, Tool, Toolpath};

use super::*;
use crate::cmd::manufacture_toolpath::tests::end_mill;

/// [`super::compare`], with nobody stopping it.
fn compare(
    stock: &Stock,
    tool: &Tool,
    original_tool: &Tool,
    rebuilt: &Toolpath,
    original: &Toolpath,
    air: Option<&AirMap<'_>>,
) -> std::result::Result<ImportCompare, String> {
    super::compare(stock, tool, original_tool, rebuilt, original, air, &|| false)
}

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
    let c = compare(&stock(), &tool(), &tool(), &slot(10.0, 5.0), &slot(10.0, 5.0), None).unwrap();
    assert_eq!((c.deeper, c.leaves), (0.0, 0.0));
    assert!(c.cell <= ImportedFrom::COMPARE_TOLERANCE, "{}", c.cell);
    let f = findings(&c);
    assert!(matches!(f[..], [ref only] if matches!(only.kind, FindingKind::Note { .. })), "{f:?}");
}

#[test]
fn a_wall_half_a_millimetre_over_reads_as_half_a_millimetre_both_ways_not_the_wall_height() {
    let c = compare(&stock(), &tool(), &tool(), &slot(10.5, 5.0), &slot(10.0, 5.0), None).unwrap();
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
    let c = compare(&stock(), &tool(), &tool(), &slot(10.0, 4.0), &slot(10.0, 5.0), None).unwrap();
    assert!((c.deeper - 1.0).abs() <= 1e-9 && !c.deeper_at_least, "{c:?}");
    assert_eq!(c.leaves, 0.0);
    // The other way round it leaves a millimetre.
    let c = compare(&stock(), &tool(), &tool(), &slot(10.0, 5.0), &slot(10.0, 4.0), None).unwrap();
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
        in_air: None,
        air_not_known: None,
        stock_key: None,
    };
    let f = findings(&c);
    assert!(matches!(f[..], [ref only] if matches!(only.kind, FindingKind::ImportCompareCoarse { cell } if cell == 0.2)), "{f:?}");
    assert_eq!(f[0].kind.level(), solidcraft_doc::manufacture::model::Level::Yellow);
}

/// Three straight cuts 5 mm deep far enough apart to need strips: along X at Y 0 and Y 100, and
/// along Y at X `x`.
fn wide(x: f64) -> Toolpath {
    let cut = |from: [f64; 2], to: [f64; 2]| {
        [
            mv(MoveKind::Rapid, [from[0], from[1], 15.0]),
            mv(MoveKind::Linear, [from[0], from[1], 5.0]),
            mv(MoveKind::Linear, [to[0], to[1], 5.0]),
            mv(MoveKind::Rapid, [to[0], to[1], 15.0]),
        ]
    };
    path([cut([0.0, 0.0], [200.0, 0.0]), cut([x, 0.0], [x, 100.0]), cut([200.0, 100.0], [0.0, 100.0])].concat())
}

#[test]
fn a_part_too_big_for_one_grid_is_compared_in_strips_at_the_tolerance() {
    let c = compare(&stock(), &tool(), &tool(), &wide(60.0), &wide(60.0), None).unwrap();
    assert_eq!((c.deeper, c.leaves, c.cell), (0.0, 0.0, ImportedFrom::COMPARE_TOLERANCE), "{c:?}");
    // It matches, and isn't "too coarse to say".
    assert!(findings(&c).iter().all(|f| !f.kind.holds_post()), "{c:?}");
    // The strips are 212 / 3 mm wide from X -6, so the first ends at X 64.67, inside the cut at
    // X 60: its wall half a millimetre over is in the next one, and reads as in one grid.
    let c = compare(&stock(), &tool(), &tool(), &wide(60.5), &wide(60.0), None).unwrap();
    assert!((c.deeper - 0.5).abs() <= 2.0 * c.cell && c.deeper_at_least, "{c:?}");
    assert!((c.leaves - 0.5).abs() <= 2.0 * c.cell && c.leaves_at_least, "{c:?}");
    assert!(c.deeper_at.is_some_and(|p| p[0] > 65.0) && c.leaves_at.is_some_and(|p| p[0] < 55.6), "{c:?}");
}

#[test]
fn the_grid_stays_at_the_tolerance_until_the_strips_run_out_and_every_strip_fits() {
    let tol = ImportedFrom::COMPARE_TOLERANCE;
    assert_eq!(grid_for(1000.0), (tol / 2.0, 1));
    assert_eq!(grid_for(212.0 * 112.0), (tol, 3));
    for side in [90.0, 100.0, 150.0, 320.0, 330.0, 1000.0_f64] {
        let (cell, strips) = grid_for(side * side);
        assert_eq!(cell <= tol, side <= 320.0, "{side}: {cell} in {strips}");
        // With what it overlaps the ones beside it by, on both sides.
        let across = ((side / strips as f64 + 2.0 * (REACH_MM + cell)).min(side) / cell).ceil();
        assert!(across * (side / cell).ceil() <= MAX_COLUMNS as f64, "{side}: {strips} strips of {cell}");
    }
}

#[test]
fn stop_is_heard_while_a_long_toolpath_is_cut() {
    // 3,000 short moves back and forth along one slot.
    let moves = (0..3000).map(|k| mv(MoveKind::Linear, [5.0 + f64::from(k % 30), 10.0, 5.0])).collect();
    let long = path(moves);
    let asked = std::cell::Cell::new(0);
    let run = |stop_at: usize| {
        asked.set(0);
        super::compare(&stock(), &tool(), &tool(), &long, &long, None, &|| {
            asked.set(asked.get() + 1);
            asked.get() >= stop_at
        })
    };
    // Stopped at the third time of asking, with the first toolpath part cut.
    assert_eq!(run(3).unwrap_err(), crate::cmd::manufacture_toolpath::STOPPED);
    assert_eq!(asked.get(), 3);
    // Left alone, both are cut and match.
    let c = run(usize::MAX).unwrap();
    assert_eq!((c.deeper, c.leaves), (0.0, 0.0));
    assert!(asked.get() > 2 * 3000 / 256, "{}", asked.get());
}

#[test]
fn a_move_that_cannot_be_followed_is_said_and_never_a_match() {
    let mut bad = slot(10.0, 5.0);
    bad.moves.insert(2, mv(MoveKind::Linear, [f64::NAN, 10.0, 5.0]));
    let e = compare(&stock(), &tool(), &tool(), &slot(10.0, 5.0), &bad, None).unwrap_err();
    assert!(e.contains("move 3 of the original toolpath can't be followed"), "{e}");
}

#[test]
fn each_toolpath_is_cut_with_its_own_tool() {
    // The same centre path: the rebuilt op's 12 mm tool cuts 1 mm wider each side than the
    // original's 10 mm one, and leaves nothing more.
    let c = compare(&stock(), &tool_of(12.0), &tool(), &slot(10.0, 5.0), &slot(10.0, 5.0), None).unwrap();
    assert!((c.deeper - 1.0).abs() <= 2.0 * c.cell, "{c:?}");
    assert!(c.deeper_at_least && c.leaves == 0.0, "{c:?}");
    // The other way round it leaves the millimetre.
    let c = compare(&stock(), &tool(), &tool_of(12.0), &slot(10.0, 5.0), &slot(10.0, 5.0), None).unwrap();
    assert!((c.leaves - 1.0).abs() <= 2.0 * c.cell && c.deeper == 0.0, "{c:?}");
}

#[test]
fn on_a_coarse_grid_a_floor_cut_low_beside_a_hole_reads_its_full_depth() {
    // Both drill a hole at (100, 100) to Z 0 and cut the same far corner (to stretch the grid
    // past what its strips hold, so it is coarse); the rebuilt one also sinks a 10 mm pocket 4 mm
    // into the top at (103, 100), beside the hole. Every low column is within 3 mm of the hole,
    // so a search across of 16 cells would read the gouge as under 3 mm.
    let far = plunge(1800.0, 1800.0, 9.0);
    let hole = plunge(100.0, 100.0, 0.0);
    let original = path([hole.clone(), far.clone()].concat());
    let rebuilt = path([hole, plunge(103.0, 100.0, 6.0), far].concat());
    let c = compare(&stock(), &tool(), &tool(), &rebuilt, &original, None).unwrap();
    assert!(c.cell > 0.25, "the grid is coarse: {c:?}");
    assert!((c.deeper - 4.0).abs() <= 1e-9 && !c.deeper_at_least, "{c:?}");
    assert_eq!(c.leaves, 0.0);
    let f = findings(&c);
    assert!(matches!(f[0].kind, FindingKind::ImportCutsDeeper { by, at_least: false, .. } if (by - 4.0).abs() <= 1e-9), "{f:?}");
}

/// The stock before the operation: the 40 x 20 x 10 blank with everything at X 20 and below
/// already cut down to Z 2 by an earlier operation.
fn stepped() -> AirMap<'static> {
    AirMap::sample([-10.0, -10.0], [50.0, 30.0], 0.25, ImportedFrom::COMPARE_TOLERANCE, |x, _| Ok(Some(if x <= 20.0 { 2.0 } else { 10.0 }))).unwrap()
}

#[test]
fn a_lead_that_differs_only_above_the_stock_left_before_it_is_a_note_not_red() {
    // Both plunge the same hole at X 30; the rebuilt one also leads in at X 5, Z 4: above the
    // step the earlier operation left at Z 2, and over 10 mm from the stock still at Z 10.
    let original = path(plunge(30.0, 10.0, 5.0).to_vec());
    let rebuilt = path([plunge(5.0, 10.0, 4.0), plunge(30.0, 10.0, 5.0)].concat());
    // Against the blank alone it reads as a cut 6 mm deeper.
    let c = compare(&stock(), &tool(), &tool(), &rebuilt, &original, None).unwrap();
    assert!((c.deeper - 6.0).abs() <= 1e-9, "{c:?}");
    // With the stock before it, it is air: not counted, and said.
    let c = compare(&stock(), &tool(), &tool(), &rebuilt, &original, Some(&stepped())).unwrap();
    assert_eq!((c.deeper, c.leaves), (0.0, 0.0), "{c:?}");
    let air = c.in_air.as_ref().unwrap();
    assert!((air.most - 6.0).abs() <= 1e-9 && air.lo[0] >= -0.5 && air.hi[0] <= 10.5, "{air:?}");
    let f = findings(&c);
    assert!(matches!(f[0].kind, FindingKind::Note { .. }) && !f[0].kind.holds_post(), "{f:?}");
    assert!(matches!(&f[1].kind, FindingKind::Note { text, .. } if text.starts_with("Leads and links differ in air")), "{f:?}");
    assert!(f.iter().all(|f| !f.kind.holds_post()));
}

#[test]
fn a_lead_half_a_millimetre_into_the_stock_left_before_it_is_red_by_that_much() {
    let original = path(plunge(30.0, 10.0, 5.0).to_vec());
    let rebuilt = path([plunge(5.0, 10.0, 1.5), plunge(30.0, 10.0, 5.0)].concat());
    let c = compare(&stock(), &tool(), &tool(), &rebuilt, &original, Some(&stepped())).unwrap();
    // Read against the stock it reaches, not the whole blank above it.
    assert!((c.deeper - 0.5).abs() <= 1e-9 && !c.deeper_at_least, "{c:?}");
    assert!(c.in_air.is_none(), "{c:?}");
    let f = findings(&c);
    assert!(matches!(f[0].kind, FindingKind::ImportCutsDeeper { by, .. } if (by - 0.5).abs() <= 1e-9) && f[0].kind.holds_post(), "{f:?}");
}

#[test]
fn a_lead_in_air_beside_the_stock_is_a_note_however_near_the_tool_comes() {
    // At X 12 the lead's own columns are X 7 to 17: nearer than the tool's radius to the stock at
    // Z 10 past X 20, but not in it. What the tool sweeps is in the columns already, so growing the
    // stock by its radius too counted it twice (Verify Vera, 2026-12-24).
    let original = path(plunge(30.0, 10.0, 5.0).to_vec());
    let rebuilt = path([plunge(12.0, 10.0, 4.0), plunge(30.0, 10.0, 5.0)].concat());
    let c = compare(&stock(), &tool(), &tool(), &rebuilt, &original, Some(&stepped())).unwrap();
    assert_eq!((c.deeper, c.leaves), (0.0, 0.0), "{c:?}");
    assert!(c.in_air.as_ref().is_some_and(|a| a.hi[0] > 16.9 && a.hi[0] < 17.1), "{c:?}");
    assert!(findings(&c).iter().all(|f| !f.kind.holds_post()));
}

#[test]
fn a_lead_that_goes_into_the_stock_beside_it_is_red_by_the_smaller_of_its_depth_and_how_far_across() {
    // The original's lead stops at the step (X 10 to 20), the rebuilt one goes 1 mm into the stock
    // past it, 6 mm below its top.
    let original = path([plunge(15.0, 10.0, 4.0), plunge(30.0, 10.0, 5.0)].concat());
    let rebuilt = path([plunge(16.0, 10.0, 4.0), plunge(30.0, 10.0, 5.0)].concat());
    let c = compare(&stock(), &tool(), &tool(), &rebuilt, &original, Some(&stepped())).unwrap();
    assert!((c.deeper - 1.0).abs() <= 2.0 * c.cell && c.deeper_at_least, "{c:?}");
    // With no lead of the original's near it, the whole 6 mm.
    let alone = path(plunge(30.0, 10.0, 5.0).to_vec());
    let c = compare(&stock(), &tool(), &tool(), &rebuilt, &alone, Some(&stepped())).unwrap();
    assert!((c.deeper - 6.0).abs() <= 1e-9, "{c:?}");
    assert!(findings(&c).iter().any(|f| matches!(f.kind, FindingKind::ImportCutsDeeper { .. })));
}

/// A facing of the 40 x 20 blank a millimetre deep, along X and off both its ends, its last pass
/// at Y `last`.
fn facing(last: f64) -> Toolpath {
    let pass = |y: f64| {
        [
            mv(MoveKind::Rapid, [-6.0, y, 15.0]),
            mv(MoveKind::Linear, [-6.0, y, 9.0]),
            mv(MoveKind::Linear, [46.0, y, 9.0]),
            mv(MoveKind::Rapid, [46.0, y, 15.0]),
        ]
    };
    path([0.0, 8.0, 13.0, last].into_iter().flat_map(pass).collect())
}

/// The blank with nothing before the operation: no stock at all past its sides.
fn blank(toolpaths: [&Toolpath; 2]) -> AirMap<'static> {
    let (lo, hi) = area(&tool(), &tool(), toolpaths[0], toolpaths[1]).unwrap();
    let top = |x: f64, y: f64| Ok(((0.0..=40.0).contains(&x) && (0.0..=20.0).contains(&y)).then_some(10.0));
    let tol = ImportedFrom::COMPARE_TOLERANCE;
    let near = |x: f64, y: f64, within: f64| Ok((x.clamp(0.0, 40.0) - x).det_hypot(y.clamp(0.0, 20.0) - y).le(&within).then_some(10.0));
    AirMap::sample(lo, hi, 0.25, tol, top).unwrap().asking(near)
}

/// A rebuilt facing read "1.0 mm deeper" where both cleared the whole top and only ran out past the
/// stock by different amounts (proshop-project #40).
#[test]
fn a_facing_that_runs_further_or_less_far_past_the_stock_still_matches() {
    // The original reaches Y 23, and then only just past the stock's edge at Y 20: 0.1 mm, less than
    // the map's nodes can tell from the stock.
    for (original, last) in [(18.0, 16.0), (18.0, 20.0), (15.1, 17.0), (17.0, 15.1)] {
        let (original, rebuilt) = (facing(original), facing(last));
        let c = compare(&stock(), &tool(), &tool(), &rebuilt, &original, Some(&blank([&rebuilt, &original]))).unwrap();
        assert_eq!((c.deeper, c.leaves), (0.0, 0.0), "last pass at Y {last}: {c:?}");
        assert!(c.cell <= ImportedFrom::COMPARE_TOLERANCE, "{c:?}");
        // Said all the same: the stock may really be bigger than typed.
        assert!(c.in_air.as_ref().is_some_and(|a| (a.most - 1.0).abs() <= 1e-9 && a.hi[1] > 21.0), "{c:?}");
        assert!(findings(&c).iter().all(|f| !f.kind.holds_post()));
    }
}

#[test]
fn the_same_difference_is_air_just_past_the_stocks_edge_and_red_just_inside_it() {
    // The rebuilt facing's last pass is a millimetre further than the original's, whose own reaches
    // 0.1 mm past the stock's edge at Y 20, then 0.1 mm short of it.
    for (original, by) in [(15.1, None), (14.9, Some(0.1))] {
        let (original, rebuilt) = (facing(original), facing(original + 1.0));
        let c = compare(&stock(), &tool(), &tool(), &rebuilt, &original, Some(&blank([&rebuilt, &original]))).unwrap();
        // How far across, to a column or two of the grid and what is looked for past the edge.
        assert!((c.deeper - by.unwrap_or(0.0)).abs() <= by.map_or(0.0, |_| 0.1), "{c:?}");
        assert_eq!(findings(&c).iter().any(|f| f.kind.holds_post()), by.is_some(), "{c:?}");
    }
}

#[test]
fn there_is_no_stock_past_the_blanks_own_sides_though_its_columns_reach_further() {
    // 40.1 x 20.1 mm in 0.25 mm columns: they stand 0.075 mm past every side.
    let max = [40.1, 20.1, 10.0];
    let dexels = DexelStock::boxed([0.0; 3], max, 0.25).unwrap();
    let blank = Stock::Box { min: [0.0; 3], max, tenon: None };
    let b = StockBefore { stock: InProcessStock { dexels, frame: Rigid3::IDENTITY }, frame: Rigid3::IDENTITY, blank: (blank, Rigid3::IDENTITY) };
    let m = b.air_map([-5.0, -5.0], [45.0, 25.0], &|| false).unwrap();
    let tol = ImportedFrom::COMPARE_TOLERANCE;
    for (x, y, depth) in [(20.0, 10.0, Some(5.0)), (40.14, 10.0, Some(5.0)), (40.2, 10.0, None), (20.0, -0.04, Some(5.0)), (20.0, -0.1, None)] {
        assert_eq!(m.depth_in_stock(x, y, 5.0, Some(tol)), depth, "at {x}, {y}");
    }
    let round = Stock::Cylinder { center: [0.0; 3], radius: 10.0, z_min: 0.0, z_max: 5.0 };
    assert!(outside(&round, 6.0, 6.0) == 0.0 && (outside(&round, 0.0, -10.5) - 0.5).abs() <= 1e-12);
}

#[test]
fn a_stopped_compare_ends_and_gives_no_result() {
    let (original, rebuilt) = (facing(18.0), facing(16.0));
    assert!(super::compare(&stock(), &tool(), &tool(), &rebuilt, &original, None, &|| true).is_err());
}

#[test]
fn a_facing_that_stops_short_and_leaves_a_strip_on_the_stock_is_red() {
    let (original, rebuilt) = (facing(18.0), facing(13.0));
    let c = compare(&stock(), &tool(), &tool(), &rebuilt, &original, Some(&blank([&rebuilt, &original]))).unwrap();
    assert!((c.leaves - 1.0).abs() <= 1e-9 && c.deeper == 0.0, "{c:?}");
    assert!(c.leaves_at.is_some_and(|p| p[1] > 18.0 && p[1] < 21.0), "{c:?}");
    assert!(findings(&c).iter().any(|f| matches!(f.kind, FindingKind::ImportLeavesMore { .. })));
}

#[test]
fn differences_in_air_never_make_a_cut_match_by_themselves_and_an_unknown_stock_is_said() {
    let air = ImportInAir { most: 6.0, at: [5.0, 10.0, 4.0], lo: [0.0, 5.0], hi: [10.0, 15.0] };
    let c = ImportCompare {
        key: String::new(),
        cell: 0.025,
        deeper: 0.3,
        deeper_at: Some([30.0, 10.0, 4.7]),
        deeper_at_least: false,
        leaves: 0.0,
        leaves_at: None,
        leaves_at_least: false,
        in_air: Some(air),
        air_not_known: None,
        stock_key: None,
    };
    let f = findings(&c);
    assert!(matches!(f[0].kind, FindingKind::ImportCutsDeeper { .. }) && f.len() == 2, "{f:?}");
    let c =
        ImportCompare { deeper: 0.0, deeper_at: None, in_air: None, air_not_known: Some("the stock before it could not be worked out".into()), ..c };
    let f = findings(&c);
    assert!(matches!(&f[1].kind, FindingKind::Note { text, .. } if text.contains("counted too")), "{f:?}");
}

#[test]
fn a_map_off_its_area_is_never_air_and_bad_areas_are_refused() {
    let m = stepped();
    assert_eq!(m.depth_in_stock(100.0, 100.0, 50.0, Some(ImportedFrom::COMPARE_TOLERANCE)), Some(f64::INFINITY));
    assert!(m.depth_in_stock(-5.0, 10.0, 3.0, Some(ImportedFrom::COMPARE_TOLERANCE)).is_none());
    assert!(AirMap::sample([0.0, 0.0], [f64::NAN, 1.0], 0.1, 1.0, |_, _| Ok(None)).is_err());
    assert!(AirMap::sample([0.0, 0.0], [1.0, 1.0], 0.0, 1.0, |_, _| Ok(None)).is_err());
    assert!(AirMap::sample([0.0, 0.0], [1.0, 1.0], 0.1, 1.0, |_, _| Err("tilted".into())).is_err());
}

#[test]
fn a_wall_thinner_than_a_coarsened_map_still_reads_as_stock() {
    // 600 x 400 mm read every 0.25 mm: far past the nodes a map keeps, so they are about a
    // millimetre apart. A 0.5 mm wall between two of them is still stock.
    let wall = |x: f64, _: f64| Ok((100.1..=100.6).contains(&x).then_some(10.0));
    let m = AirMap::sample([0.0, 0.0], [600.0, 400.0], 0.25, 0.1, wall).unwrap();
    assert!(m.step > 0.9, "{}", m.step);
    for x in [99.9, 100.3, 100.5, 100.8] {
        assert_eq!(m.depth_in_stock(x, 50.0, 5.0, Some(ImportedFrom::COMPARE_TOLERANCE)), Some(5.0), "at X {x}");
    }
    assert!(m.depth_in_stock(110.0, 50.0, 5.0, Some(ImportedFrom::COMPARE_TOLERANCE)).is_none());
    // Asked itself, the stock says where the wall really is, and one that can't answer stays stock.
    let m = m.asking(|x, _, r| if x > 101.0 { Err("no answer".into()) } else { Ok((100.1 - r..=100.6 + r).contains(&x).then_some(10.0)) });
    for (x, depth) in [(99.9, None), (100.06, Some(5.0)), (100.3, Some(5.0)), (100.7, None), (101.2, Some(5.0))] {
        assert_eq!(m.depth_in_stock(x, 50.0, 5.0, Some(ImportedFrom::COMPARE_TOLERANCE)), depth, "at X {x}");
    }
    // Too many points to read: refused, so the stock is said to be not known.
    assert!(AirMap::sample([0.0, 0.0], [2000.0, 2000.0], 0.25, 0.1, |_, _| Ok(None)).is_err());
}
