//! Probing: start points, heights, the protected moves, and every cycle left out with its
//! reason. Expected values are worked by hand in each comment from the plan (`cam-plan/Plan -
//! Probing (2026-12-06).md`, section "Toolpath"), with the shop's 6 mm stylus (r = 3), 0.4 in
//! overtravel (Q = 10.16) and the manual's 0.2 in clearance (R = 5.08, p. 3-3).

use cad_values::{Loop2, Region2, Vec2};
use solidcraft_cam_model::{
    Compensation, Coolant, Finding, FindingKind, Move, MoveKind, Operation, OperationKind, Probe, ProbeAxis, ProbeCycle, ProbeKind, ProbeLeftOut,
    ProbeUpdate, Setup, Stock, Strategy, Tool, ToolKind, Wcs, WorkOffset,
};
use solidcraft_cam_model::{FixtureConfig, FixtureDef, FixtureKind, FixtureUse, Frame, ModelRef, Opening, QuarterTurn};
use solidcraft_cam_toolpath::probe::{
    Obstacle, ObstacleKind, ProbeFeature, ProbeTarget, STOCK_NOTE, ToolBand, WALL_MARGIN, kind_for, onto_stock, past_the_foot, probe, takes, tip_box,
    tool_bands,
};
use solidcraft_cam_toolpath::{Geometry, ToolpathError, drill, generate};
use solidcraft_kernel::backend::Solidcore;

const K: Solidcore = Solidcore;
const R_BALL: f64 = 3.0;
const Q: f64 = 10.16;
const RC: f64 = 5.08;
const FEED: f64 = 1016.0;
const SAFE: f64 = 15.0;

/// The stylus alone, carried on up (the tests of start points and heights).
fn ball() -> [ToolBand; 1] {
    [ToolBand { radius: R_BALL, from: 0.0, to: f64::INFINITY }]
}

fn settings(kind: ProbeKind) -> Probe {
    Probe {
        probe: kind,
        target: vec![],
        overtravel: Q,
        feed: FEED,
        clearance: RC,
        from_stock: false,
        picks: Vec::new(),
        stock_left: 0.0,
        update: Default::default(),
        angle: Default::default(),
        print: Default::default(),
        depth: None,
    }
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Region2 {
    Region2 { outer: Loop2::polygon(&[Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)]), holes: vec![] }
}

fn prism(kind: ObstacleKind, name: &str, regions: Vec<Region2>, bottom: f64, top: f64) -> Obstacle {
    Obstacle { kind, name: name.into(), regions, bottom, top }
}

/// The 100 x 50 block, Z -20 to 0.
fn block() -> Vec<Obstacle> {
    vec![prism(ObstacleKind::Part, "part", vec![rect(0.0, 0.0, 100.0, 50.0)], -20.0, 0.0)]
}

fn target(name: &str, feature: ProbeFeature) -> ProbeTarget {
    ProbeTarget { name: name.into(), feature }
}

fn side(axis: ProbeAxis, outward: f64, at: f64, along: (f64, f64), bottom: f64, top: f64) -> ProbeFeature {
    ProbeFeature::Side { axis, outward, at, along, bottom, top }
}

fn close(a: [f64; 3], b: [f64; 3]) {
    assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9), "{a:?} != {b:?}");
}

/// The four moves of one kept cycle: rapid over the start at the safe height, protected down,
/// the cycle, protected up.
fn assert_cycle(moves: &[Move], start: [f64; 3], cycle: &ProbeCycle) {
    assert_eq!(moves.len(), 4, "{moves:?}");
    assert_eq!(moves[0].kind, MoveKind::Rapid);
    close(moves[0].to, [start[0], start[1], SAFE]);
    assert_eq!(moves[1].kind, MoveKind::ProbeMove);
    close(moves[1].to, start);
    assert_eq!(moves[1].feed, FEED);
    match &moves[2].kind {
        MoveKind::Probe { cycle: c, overtravel, clearance, stylus_radius, .. } => {
            assert_eq!(c, cycle);
            assert_eq!((*overtravel, *clearance, *stylus_radius), (Q, RC, R_BALL));
        }
        k => panic!("expected the cycle, got {k:?}"),
    }
    close(moves[2].to, start);
    assert_eq!(moves[3].kind, MoveKind::ProbeMove);
    close(moves[3].to, [start[0], start[1], SAFE]);
}

fn left_out(f: &[Finding]) -> Vec<(String, ProbeLeftOut)> {
    f.iter()
        .filter_map(|f| match &f.kind {
            FindingKind::ProbeCycleLeftOut { feature, why, .. } => Some((feature.clone(), *why)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_z_surface_starts_r_above_the_middle_of_the_face() {
    // The block's top, 100 x 50 at Z0. Moved in by r = 3 it is 3..97 x 3..47; its middle (50, 25)
    // is inside, so the tip starts R = 5.08 above it and the cycle measures Z0 (P9811 Z, p. 7-2).
    let t = [target("part::top", ProbeFeature::Top { z: 0.0, outline: vec![rect(0.0, 0.0, 100.0, 50.0)] })];
    let (moves, findings) = probe(&K, &settings(ProbeKind::SurfaceZ), &t, &block(), &ball(), SAFE).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    assert_cycle(&moves, [50.0, 25.0, 5.08], &ProbeCycle::Surface { axis: ProbeAxis::Z, target: 0.0 });
    // A face too small for the ball (5 x 5, under 2r = 6 across): left out, too narrow.
    let t = [target("part::pad", ProbeFeature::Top { z: 0.0, outline: vec![rect(10.0, 10.0, 15.0, 15.0)] })];
    let (moves, findings) = probe(&K, &settings(ProbeKind::SurfaceZ), &t, &block(), &ball(), SAFE).unwrap();
    assert!(moves.is_empty());
    assert_eq!(left_out(&findings), vec![("part::pad".to_string(), ProbeLeftOut::TooNarrow)]);
}

#[test]
fn a_side_surface_starts_r_plus_r_off_the_wall_with_the_ball_1_mm_under_its_top() {
    // The block's +X wall at X100, Z -20 to 0. Equator at 0 - 3 - 1 = -4, tip at -7; the ball's
    // centre r + R = 8.08 off the wall: start (108.08, 25, -7), measuring X100.
    let t = [target("part::east", side(ProbeAxis::X, 1.0, 100.0, (0.0, 50.0), -20.0, 0.0))];
    let (moves, findings) = probe(&K, &settings(ProbeKind::SurfaceX), &t, &block(), &ball(), SAFE).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    assert_cycle(&moves, [108.08, 25.0, -7.0], &ProbeCycle::Surface { axis: ProbeAxis::X, target: 100.0 });
    // The -Y wall: start (50, -8.08, -7), measuring Y0.
    let t = [target("part::south", side(ProbeAxis::Y, -1.0, 0.0, (0.0, 100.0), -20.0, 0.0))];
    let (moves, _) = probe(&K, &settings(ProbeKind::SurfaceY), &t, &block(), &ball(), SAFE).unwrap();
    assert_cycle(&moves, [50.0, -8.08, -7.0], &ProbeCycle::Surface { axis: ProbeAxis::Y, target: 0.0 });
}

#[test]
fn a_wall_shorter_than_the_ball_plus_two_millimetres_is_left_out() {
    // A step 4 mm tall: the wall must run 1 mm below the equator, which is r + 1 = 4 under its top,
    // so it needs 5 mm. 4 is left out; 5 is measured.
    assert_eq!(WALL_MARGIN, 1.0);
    let step = |bottom: f64| [target("part::step", side(ProbeAxis::X, 1.0, 100.0, (0.0, 50.0), bottom, 0.0))];
    let (moves, findings) = probe(&K, &settings(ProbeKind::SurfaceX), &step(-4.0), &[], &ball(), SAFE).unwrap();
    assert!(moves.is_empty());
    assert_eq!(left_out(&findings), vec![("part::step".to_string(), ProbeLeftOut::WallTooShort)]);
    close(findings[0].at, [100.0, 25.0, -4.0]);
    let (moves, findings) = probe(&K, &settings(ProbeKind::SurfaceX), &step(-5.0), &[], &ball(), SAFE).unwrap();
    assert!(findings.is_empty());
    assert_eq!(moves.len(), 4);
}

/// A 40 x 40 block (Z -20 to 0) between vise jaws on its X sides: jaws X -10..0 and 40..50,
/// Y -20..60, up to `jaw_top`.
fn boss_in_vise(jaw_top: f64) -> (Vec<ProbeTarget>, Vec<Obstacle>) {
    let walls = vec![
        target("part::west", side(ProbeAxis::X, -1.0, 0.0, (0.0, 40.0), -20.0, 0.0)),
        target("part::east", side(ProbeAxis::X, 1.0, 40.0, (0.0, 40.0), -20.0, 0.0)),
        target("part::south", side(ProbeAxis::Y, -1.0, 0.0, (0.0, 40.0), -20.0, 0.0)),
        target("part::north", side(ProbeAxis::Y, 1.0, 40.0, (0.0, 40.0), -20.0, 0.0)),
    ];
    let obstacles = vec![
        prism(ObstacleKind::Part, "part", vec![rect(0.0, 0.0, 40.0, 40.0)], -20.0, 0.0),
        prism(ObstacleKind::Fixture, "jaw", vec![rect(-10.0, -20.0, 0.0, 60.0), rect(40.0, -20.0, 50.0, 60.0)], -30.0, jaw_top),
    ];
    (walls, obstacles)
}

#[test]
fn a_rectangular_boss_across_the_vise_jaws_leaves_out_the_drop_onto_a_jaw() {
    // X web: centre 20, width 40; the drop is at 20 -/+ (20 + R + r) = -8.08 and 48.08. The jaws
    // reach up to -3 there, over the highest the tip can go (-4, the ball's middle 1 mm down the
    // wall), so it stays at its own depth (equator -4): a collision, left out. Y web: the
    // drops at Y -8.08 and 48.08 over X 20, clear of the jaws (X -10..0 and 40..50 are 17 mm away
    // past the ball's 3): measured, starting R above the top at (20, 20, 5.08).
    // Jaws up to -5: the X web at the default -7 would hit them, and goes 1 mm over them instead.
    let (walls, obstacles) = boss_in_vise(-5.0);
    let (moves, findings) = probe(&K, &settings(ProbeKind::RectBoss), &walls, &obstacles, &ball(), SAFE).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(moves.iter().filter(|m| matches!(m.kind, MoveKind::Probe { .. })).count(), 2);
    assert!((web_tip(&moves) + 4.0).abs() < 1e-9);
    let (walls, obstacles) = boss_in_vise(-3.0);
    let (moves, findings) = probe(&K, &settings(ProbeKind::RectBoss), &walls, &obstacles, &ball(), SAFE).unwrap();
    assert_eq!(left_out(&findings), vec![("part::west, part::east".to_string(), ProbeLeftOut::Collision)]);
    close(findings[0].at, [20.0, 20.0, -4.0]);
    assert_cycle(&moves, [20.0, 20.0, 5.08], &ProbeCycle::Web { axis: ProbeAxis::Y, width: 40.0, z: -7.0 });
    // The same block turned so the jaws hold its Y sides: the X web is the one measured.
    let turned: Vec<Obstacle> = obstacles
        .into_iter()
        .map(|o| {
            if o.kind == ObstacleKind::Fixture {
                prism(ObstacleKind::Fixture, "jaw", vec![rect(-20.0, -10.0, 60.0, 0.0), rect(-20.0, 40.0, 60.0, 50.0)], -30.0, -3.0)
            } else {
                o
            }
        })
        .collect();
    let (moves, findings) = probe(&K, &settings(ProbeKind::RectBoss), &walls, &turned, &ball(), SAFE).unwrap();
    assert_eq!(left_out(&findings), vec![("part::south, part::north".to_string(), ProbeLeftOut::Collision)]);
    assert_cycle(&moves, [20.0, 20.0, 5.08], &ProbeCycle::Web { axis: ProbeAxis::X, width: 40.0, z: -7.0 });
    // With jaws gripping only below Z -8 (1 mm under the tip), both webs are measured.
    let low: Vec<Obstacle> = boss_in_vise(-5.0)
        .1
        .into_iter()
        .map(|mut o| {
            if o.kind == ObstacleKind::Fixture {
                o.top = -8.0;
            }
            o
        })
        .collect();
    let (moves, findings) = probe(&K, &settings(ProbeKind::RectBoss), &walls, &low, &ball(), SAFE).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(moves.len(), 8);
}

/// A 100 x 50 block (Z -20 to 0) with a pocket X 20..60, Y 10..40, floor at Z -15.
fn pocketed() -> Vec<Obstacle> {
    let mut walls = rect(0.0, 0.0, 100.0, 50.0);
    walls.holes.push(Loop2::polygon(&[Vec2::new(20.0, 10.0), Vec2::new(20.0, 40.0), Vec2::new(60.0, 40.0), Vec2::new(60.0, 10.0)]));
    vec![
        prism(ObstacleKind::Part, "part above the floor", vec![walls], -15.0, 0.0),
        prism(ObstacleKind::Part, "part under the floor", vec![rect(0.0, 0.0, 100.0, 50.0)], -20.0, -15.0),
    ]
}

#[test]
fn a_pocket_starts_at_its_centre_at_the_measuring_height() {
    // Walls X20 (facing +X) and X60 (facing -X), Y 10..40: width 40, centre 40, middle Y 25; tip
    // at 0 - 3 - 1 - 3 = -7, above the floor at -15. Start (40, 25, -7).
    let walls = [
        target("part::pocket_west", side(ProbeAxis::X, 1.0, 20.0, (10.0, 40.0), -15.0, 0.0)),
        target("part::pocket_east", side(ProbeAxis::X, -1.0, 60.0, (10.0, 40.0), -15.0, 0.0)),
    ];
    let (moves, findings) = probe(&K, &settings(ProbeKind::PocketX), &walls, &pocketed(), &ball(), SAFE).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    assert_cycle(&moves, [40.0, 25.0, -7.0], &ProbeCycle::Pocket { axis: ProbeAxis::X, width: 40.0 });
    // 6 mm wide is under 2r + WALL_MARGIN = 7: too narrow, left out. (The overtravel runs into
    // the material, so it does not count: 26 mm, under 2r + 2Q, is measured.)
    let narrow =
        [target("a", side(ProbeAxis::X, 1.0, 37.0, (10.0, 40.0), -15.0, 0.0)), target("b", side(ProbeAxis::X, -1.0, 43.0, (10.0, 40.0), -15.0, 0.0))];
    let (moves, findings) = probe(
        &K,
        &settings(ProbeKind::PocketX),
        &[
            target("a", side(ProbeAxis::X, 1.0, 27.0, (10.0, 40.0), -15.0, 0.0)),
            target("b", side(ProbeAxis::X, -1.0, 53.0, (10.0, 40.0), -15.0, 0.0)),
        ],
        &[],
        &ball(),
        SAFE,
    )
    .unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    assert_cycle(&moves, [40.0, 25.0, -7.0], &ProbeCycle::Pocket { axis: ProbeAxis::X, width: 26.0 });
    let (moves, findings) = probe(&K, &settings(ProbeKind::PocketX), &narrow, &[], &ball(), SAFE).unwrap();
    assert!(moves.is_empty());
    assert_eq!(left_out(&findings), vec![("a, b".to_string(), ProbeLeftOut::TooNarrow)]);
    // 7.5 mm wide: 1.5 mm to spare, under TIGHT_ROOM: probed, with a note to check the first run.
    let tight = [
        target("a", side(ProbeAxis::X, 1.0, 36.25, (10.0, 40.0), -15.0, 0.0)),
        target("b", side(ProbeAxis::X, -1.0, 43.75, (10.0, 40.0), -15.0, 0.0)),
    ];
    let (moves, findings) = probe(&K, &settings(ProbeKind::PocketX), &tight, &[], &ball(), SAFE).unwrap();
    assert_cycle(&moves, [40.0, 25.0, -7.0], &ProbeCycle::Pocket { axis: ProbeAxis::X, width: 7.5 });
    assert!(
        matches!(&findings[..], [f] if matches!(&f.kind, FindingKind::Note { text, lengths } if text == solidcraft_cam_toolpath::probe::TIGHT_NOTE && (lengths[0] - 1.5).abs() < 1e-9)),
        "{findings:?}"
    );
    // 6 mm deep: the tip at -7 would be below the floor at -6, so the wall is too short.
    let shallow =
        [target("a", side(ProbeAxis::X, 1.0, 20.0, (10.0, 40.0), -6.0, 0.0)), target("b", side(ProbeAxis::X, -1.0, 60.0, (10.0, 40.0), -6.0, 0.0))];
    let (_, findings) = probe(&K, &settings(ProbeKind::PocketX), &shallow, &[], &ball(), SAFE).unwrap();
    assert_eq!(left_out(&findings), vec![("a, b".to_string(), ProbeLeftOut::WallTooShort)]);
}

#[test]
fn a_bore_and_a_boss_take_their_size_from_the_cylinder() {
    // A 30 mm bore at (50, 25), Z -20 to 0: start at its centre at the tip height -7.
    let bore =
        [target("part::bore", ProbeFeature::Cylinder { center: Vec2::new(50.0, 25.0), diameter: 30.0, internal: true, bottom: -20.0, top: 0.0 })];
    let (moves, findings) = probe(&K, &settings(ProbeKind::Bore), &bore, &[], &ball(), SAFE).unwrap();
    assert!(findings.is_empty());
    assert_cycle(&moves, [50.0, 25.0, -7.0], &ProbeCycle::Bore { diameter: 30.0 });
    // A 20 mm boss Z 0 to 10 on the block (top Z0): equator 10 - 4 = 6, tip 3, above the block;
    // start R over its top (50, 25, 15.08) with the safe height raised to it. The drops at
    // 10 + R + r = 18.08 from the centre come down to 3, clear of the block's top at 0.
    let boss =
        [target("part::boss", ProbeFeature::Cylinder { center: Vec2::new(50.0, 25.0), diameter: 20.0, internal: false, bottom: 0.0, top: 10.0 })];
    let (moves, findings) = probe(&K, &settings(ProbeKind::Boss), &boss, &block(), &ball(), 15.08).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(moves.len(), 4);
    close(moves[1].to, [50.0, 25.0, 15.08]);
    assert_eq!(
        moves[2].kind,
        MoveKind::Probe {
            cycle: ProbeCycle::Boss { diameter: 20.0, z: 3.0 },
            overtravel: Q,
            clearance: RC,
            stylus_radius: R_BALL,
            update: Default::default()
        }
    );
    // A 2 mm tall boss would put the ball on the block: its wall is too short.
    let short =
        [target("part::boss", ProbeFeature::Cylinder { center: Vec2::new(50.0, 25.0), diameter: 20.0, internal: false, bottom: 0.0, top: 2.0 })];
    let (_, findings) = probe(&K, &settings(ProbeKind::Boss), &short, &block(), &ball(), SAFE).unwrap();
    assert_eq!(left_out(&findings), vec![("part::boss".to_string(), ProbeLeftOut::WallTooShort)]);
}

#[test]
fn a_tall_fixture_on_the_way_down_is_no_clear_approach() {
    // A clamp over the block's middle up to Z 30, above the safe height: the drop to the top
    // surface lands on it.
    let t = [target("part::top", ProbeFeature::Top { z: 0.0, outline: vec![rect(0.0, 0.0, 100.0, 50.0)] })];
    let mut obstacles = block();
    obstacles.push(prism(ObstacleKind::Fixture, "clamp", vec![rect(45.0, -10.0, 55.0, 60.0)], 0.0, 30.0));
    let (moves, findings) = probe(&K, &settings(ProbeKind::SurfaceZ), &t, &obstacles, &ball(), SAFE).unwrap();
    assert!(moves.is_empty());
    assert_eq!(left_out(&findings), vec![("part::top".to_string(), ProbeLeftOut::NoClearApproach)]);
}

#[test]
fn an_angle_starts_like_a_side_surface_with_its_touches_1_mm_inside_the_wall_ends() {
    use solidcraft_cam_model::{AngleSettings, AngleUse};
    // The block's +X wall at X100, Y 0..50, Z -20 to 0: start (108.08, 25, -7) as a side surface;
    // touches 50 - 2 x (3 + 1) = 42 apart, so the ball stays 1 mm inside each end. The angle's
    // use and tolerance come from the operation.
    let t = [target("part::east", side(ProbeAxis::X, 1.0, 100.0, (0.0, 50.0), -20.0, 0.0))];
    let mut s = settings(ProbeKind::AngleX);
    s.angle = AngleSettings { apply: AngleUse::Rotate, tolerance_deg: 0.25 };
    let (moves, findings) = probe(&K, &s, &t, &block(), &ball(), SAFE).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    assert_cycle(
        &moves,
        [108.08, 25.0, -7.0],
        &ProbeCycle::Angle { axis: ProbeAxis::X, target: 100.0, spacing: 42.0, nominal_deg: 90.0, angle: s.angle },
    );
    // A Y-plane angle on the -Y wall.
    let t = [target("part::south", side(ProbeAxis::Y, -1.0, 0.0, (0.0, 100.0), -20.0, 0.0))];
    let (moves, _) = probe(&K, &settings(ProbeKind::AngleY), &t, &block(), &ball(), SAFE).unwrap();
    assert_cycle(
        &moves,
        [50.0, -8.08, -7.0],
        &ProbeCycle::Angle { axis: ProbeAxis::Y, target: 0.0, spacing: 92.0, nominal_deg: 0.0, angle: AngleSettings::default() },
    );
    // A wall 14 mm long leaves 6 mm between touches, not more than the 6 mm ball: left out.
    let t = [target("part::tab", side(ProbeAxis::X, 1.0, 100.0, (0.0, 14.0), -20.0, 0.0))];
    let (moves, findings) = probe(&K, &settings(ProbeKind::AngleX), &t, &block(), &ball(), SAFE).unwrap();
    assert!(moves.is_empty());
    assert_eq!(left_out(&findings), vec![("part::tab".to_string(), ProbeLeftOut::TooNarrow)]);
    // One wall only, square to the cycle's axis.
    let two = [
        target("part::east", side(ProbeAxis::X, 1.0, 100.0, (0.0, 50.0), -20.0, 0.0)),
        target("part::west", side(ProbeAxis::X, -1.0, 0.0, (0.0, 50.0), -20.0, 0.0)),
    ];
    assert!(probe(&K, &settings(ProbeKind::AngleX), &two, &block(), &ball(), SAFE).is_err());
    assert!(probe(&K, &settings(ProbeKind::AngleY), &two[..1], &block(), &ball(), SAFE).is_err());
}

#[test]
fn an_external_corner_starts_r_plus_r_off_both_walls_on_the_diagonal_at_the_measuring_height() {
    // The block's corner at X0 Y0: its -X wall (X0, Y 0..50) and its -Y wall (Y0, X 0..100), Z -20
    // to 0. The ball's centre r + R = 8.08 off each: start (-8.08, -8.08), tip at 0 - 3 - 1 - 3 = -7.
    // The cycle (P9816, p. 7-17) then touches each wall 8.08 along it from the corner, on the
    // walls (they run 50 and 100).
    let west = target("part::west", side(ProbeAxis::X, -1.0, 0.0, (0.0, 50.0), -20.0, 0.0));
    let south = target("part::south", side(ProbeAxis::Y, -1.0, 0.0, (0.0, 100.0), -20.0, 0.0));
    let (moves, findings) = probe(&K, &settings(ProbeKind::CornerExternal), &[west.clone(), south.clone()], &block(), &ball(), SAFE).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    assert_cycle(&moves, [-8.08, -8.08, -7.0], &ProbeCycle::Corner { internal: false, x: 0.0, y: 0.0 });
    // The picks in the other order, and the far corner (X100 Y50) from its +X and +Y walls.
    let east = target("part::east", side(ProbeAxis::X, 1.0, 100.0, (0.0, 50.0), -20.0, 0.0));
    let north = target("part::north", side(ProbeAxis::Y, 1.0, 50.0, (0.0, 100.0), -20.0, 0.0));
    let (moves, findings) = probe(&K, &settings(ProbeKind::CornerExternal), &[north, east.clone()], &block(), &ball(), SAFE).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    assert_cycle(&moves, [108.08, 58.08, -7.0], &ProbeCycle::Corner { internal: false, x: 100.0, y: 50.0 });
    // A wall that stops 9 mm from the corner cannot be touched 8.08 along it with 1 mm to spare:
    // left out, named by both picks, at the corner.
    let stub = target("part::stub", side(ProbeAxis::X, -1.0, 0.0, (0.0, 9.0), -20.0, 0.0));
    let (moves, findings) = probe(&K, &settings(ProbeKind::CornerExternal), &[stub, south.clone()], &block(), &ball(), SAFE).unwrap();
    assert!(moves.is_empty());
    assert_eq!(left_out(&findings), vec![("part::stub, part::south".to_string(), ProbeLeftOut::TooNarrow)]);
    close(findings[0].at, [0.0, 0.0, -4.0]);
    // A vise jaw along the -Y wall where the probe would come down, 2 mm higher than the tip can
    // be with the ball on the wall (-4): the cycle is left out.
    let mut held = block();
    held.push(prism(ObstacleKind::Fixture, "jaw", vec![rect(-20.0, -20.0, 120.0, 0.0)], -20.0, -2.0));
    let (moves, findings) = probe(&K, &settings(ProbeKind::CornerExternal), &[west.clone(), south.clone()], &held, &ball(), SAFE).unwrap();
    assert!(moves.is_empty());
    assert_eq!(left_out(&findings), vec![("part::west, part::south".to_string(), ProbeLeftOut::NoClearApproach)]);
    // An outside corner's walls picked for an inside corner (and the other way round, below):
    // refused in words, not measured as something else.
    let r = probe(&K, &settings(ProbeKind::CornerInternal), &[west.clone(), south], &block(), &ball(), SAFE);
    assert!(matches!(&r, Err(ToolpathError::Probe(why)) if why.contains("outside corner")), "{r:?}");
    // One wall, or two walls square to the same axis, is not a corner.
    let r = probe(&K, &settings(ProbeKind::CornerExternal), std::slice::from_ref(&west), &block(), &ball(), SAFE);
    assert!(matches!(r, Err(ToolpathError::Probe(_))), "{r:?}");
    let r = probe(&K, &settings(ProbeKind::CornerExternal), &[west, east], &block(), &ball(), SAFE);
    assert!(matches!(r, Err(ToolpathError::Probe(_))), "{r:?}");
}

#[test]
fn an_internal_corner_starts_inside_both_walls_above_the_floor() {
    // The pocket's corner at X20 Y10: its wall X20 facing +X (Y 10..40) and its wall Y10 facing
    // +Y (X 20..60), floor at -15. Start r + R = 8.08 inside each: (28.08, 18.08), tip at -7, above
    // the floor. P9815 (p. 7-13) touches each wall straight from there.
    let west = target("part::pocket_west", side(ProbeAxis::X, 1.0, 20.0, (10.0, 40.0), -15.0, 0.0));
    let south = target("part::pocket_south", side(ProbeAxis::Y, 1.0, 10.0, (20.0, 60.0), -15.0, 0.0));
    let (moves, findings) = probe(&K, &settings(ProbeKind::CornerInternal), &[west.clone(), south.clone()], &pocketed(), &ball(), SAFE).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    assert_cycle(&moves, [28.08, 18.08, -7.0], &ProbeCycle::Corner { internal: true, x: 20.0, y: 10.0 });
    // Picked for an outside corner: refused in words.
    let r = probe(&K, &settings(ProbeKind::CornerExternal), &[west, south], &pocketed(), &ball(), SAFE);
    assert!(matches!(&r, Err(ToolpathError::Probe(why)) if why.contains("inside corner")), "{r:?}");
    // A pocket 6 deep: the tip at -7 would be under its floor, so the walls are too short.
    let west = target("a", side(ProbeAxis::X, 1.0, 20.0, (10.0, 40.0), -6.0, 0.0));
    let south = target("b", side(ProbeAxis::Y, 1.0, 10.0, (20.0, 60.0), -6.0, 0.0));
    let (moves, findings) = probe(&K, &settings(ProbeKind::CornerInternal), &[west, south], &[], &ball(), SAFE).unwrap();
    assert!(moves.is_empty());
    assert_eq!(left_out(&findings), vec![("a, b".to_string(), ProbeLeftOut::WallTooShort)]);
}

#[test]
fn a_tool_offset_update_rides_on_the_bore_cycle_and_is_refused_on_a_surface() {
    let update = ProbeUpdate::ToolOffset { tool: "em-6".into(), null_band: 0.0, limit: 0.127 };
    let bore =
        [target("part::bore", ProbeFeature::Cylinder { center: Vec2::new(50.0, 25.0), diameter: 30.0, internal: true, bottom: -20.0, top: 0.0 })];
    let mut s = settings(ProbeKind::Bore);
    s.update = update.clone();
    let (moves, findings) = probe(&K, &s, &bore, &[], &ball(), SAFE).unwrap();
    assert!(findings.is_empty());
    assert!(matches!(&moves[2].kind, MoveKind::Probe { update: u, .. } if *u == update), "{:?}", moves[2]);
    // The work offset is the default on every cycle.
    let (moves, _) = probe(&K, &settings(ProbeKind::Bore), &bore, &[], &ball(), SAFE).unwrap();
    assert!(matches!(&moves[2].kind, MoveKind::Probe { update: ProbeUpdate::WorkOffset, .. }));
    // A surface cannot correct a tool: refused, never measured into the work offset instead.
    let mut s = settings(ProbeKind::SurfaceX);
    s.update = update;
    let east = target("e", side(ProbeAxis::X, 1.0, 100.0, (0.0, 50.0), -20.0, 0.0));
    let r = probe(&K, &s, &[east], &[], &ball(), SAFE);
    assert!(matches!(&r, Err(ToolpathError::Probe(why)) if why.contains("only from a size")), "{r:?}");
}

#[test]
fn two_bores_in_one_operation_correct_the_tool_once() {
    // Both bores carry the same tool error e: correcting from each would move the offset by 2e.
    // The first corrects, the second is checked to the same limit.
    let bore = |name: &str, x: f64| {
        target(name, ProbeFeature::Cylinder { center: Vec2::new(x, 25.0), diameter: 30.0, internal: true, bottom: -20.0, top: 0.0 })
    };
    let mut s = settings(ProbeKind::Bore);
    s.update = ProbeUpdate::ToolOffset { tool: "em-6".into(), null_band: 0.0, limit: 0.05 };
    let (moves, _) = probe(&K, &s, &[bore("a", 20.0), bore("b", 70.0)], &[], &ball(), SAFE).unwrap();
    let updates: Vec<_> = moves
        .iter()
        .filter_map(|m| match &m.kind {
            MoveKind::Probe { update, .. } => Some(update.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(updates, vec![s.update.clone(), ProbeUpdate::CheckSize { tolerance: 0.05 }]);
}

#[test]
fn stock_left_is_measured_as_part_of_the_size() {
    // 0.25 left all round: a 30 bore is expected at 29.5, a 30 boss at 30.5, a web 0..100 at
    // 100.5, a pocket 0..100 at 99.5, a top at 0 at 0.25.
    let cycle = |kind: ProbeKind, targets: &[ProbeTarget]| {
        let mut s = settings(kind);
        s.stock_left = 0.25;
        let (moves, findings) = probe(&K, &s, targets, &[], &ball(), SAFE).unwrap();
        assert!(findings.is_empty(), "{findings:?}");
        moves
            .iter()
            .find_map(|m| match &m.kind {
                MoveKind::Probe { cycle, .. } => Some(cycle.clone()),
                _ => None,
            })
            .unwrap()
    };
    let round =
        |internal: bool| [target("c", ProbeFeature::Cylinder { center: Vec2::new(50.0, 25.0), diameter: 30.0, internal, bottom: -20.0, top: 0.0 })];
    assert_eq!(cycle(ProbeKind::Bore, &round(true)), ProbeCycle::Bore { diameter: 29.5 });
    assert!(matches!(cycle(ProbeKind::Boss, &round(false)), ProbeCycle::Boss { diameter, .. } if diameter == 30.5));
    let walls = |out: f64| {
        [target("w", side(ProbeAxis::X, -out, 0.0, (0.0, 50.0), -20.0, 0.0)), target("e", side(ProbeAxis::X, out, 100.0, (0.0, 50.0), -20.0, 0.0))]
    };
    assert!(matches!(cycle(ProbeKind::WebX, &walls(1.0)), ProbeCycle::Web { width, .. } if width == 100.5));
    assert!(matches!(cycle(ProbeKind::PocketX, &walls(-1.0)), ProbeCycle::Pocket { width, .. } if width == 99.5));
    // Not a length above or at 0: refused by name.
    let mut s = settings(ProbeKind::Bore);
    s.stock_left = -0.1;
    assert!(matches!(probe(&K, &s, &round(true), &[], &ball(), SAFE), Err(ToolpathError::Parameter { .. })));
}

#[test]
fn picks_that_do_not_make_the_cycle_are_refused() {
    let east = target("e", side(ProbeAxis::X, 1.0, 100.0, (0.0, 50.0), -20.0, 0.0));
    let west_facing_in = target("w", side(ProbeAxis::X, 1.0, 0.0, (0.0, 50.0), -20.0, 0.0));
    // One wall for a web; two walls facing the same way.
    for walls in [vec![east.clone()], vec![east.clone(), west_facing_in]] {
        let r = probe(&K, &settings(ProbeKind::WebX), &walls, &[], &ball(), SAFE);
        assert!(matches!(r, Err(ToolpathError::Probe(_))), "{r:?}");
    }
    // A wall for a Z surface; nothing picked; a feed of zero.
    assert!(matches!(probe(&K, &settings(ProbeKind::SurfaceZ), std::slice::from_ref(&east), &[], &ball(), SAFE), Err(ToolpathError::Probe(_))));
    assert!(matches!(probe(&K, &settings(ProbeKind::SurfaceX), &[], &[], &ball(), SAFE), Err(ToolpathError::NoGeometry)));
    let mut zero = settings(ProbeKind::SurfaceX);
    zero.feed = 0.0;
    assert!(matches!(probe(&K, &zero, &[east], &[], &ball(), SAFE), Err(ToolpathError::Parameter { .. })));
}

/// A 100 by 60 block's four sides with a 40 by 20 pocket in it, a 20 mm bore and a 20 mm boss.
fn walls_of_a_block() -> [(&'static str, ProbeFeature); 11] {
    use ProbeAxis::{X, Y};
    let round = |internal| ProbeFeature::Cylinder { center: Vec2::new(20.0, 15.0), diameter: 20.0, internal, bottom: -20.0, top: 0.0 };
    [
        ("left", side(X, -1.0, 0.0, (0.0, 60.0), -20.0, 0.0)),
        ("right", side(X, 1.0, 100.0, (0.0, 60.0), -20.0, 0.0)),
        ("front", side(Y, -1.0, 0.0, (0.0, 100.0), -20.0, 0.0)),
        ("back", side(Y, 1.0, 60.0, (0.0, 100.0), -20.0, 0.0)),
        ("pocket left", side(X, 1.0, 30.0, (20.0, 40.0), -20.0, 0.0)),
        ("pocket right", side(X, -1.0, 70.0, (20.0, 40.0), -20.0, 0.0)),
        ("pocket front", side(Y, 1.0, 20.0, (30.0, 70.0), -20.0, 0.0)),
        ("pocket back", side(Y, -1.0, 40.0, (30.0, 70.0), -20.0, 0.0)),
        ("bore", round(true)),
        ("boss", round(false)),
        ("top", ProbeFeature::Top { z: 0.0, outline: vec![rect(0.0, 0.0, 100.0, 60.0)] }),
    ]
}

/// George, 2026-12-26: the probe "should be able to determine that from the faces I select". What
/// is said measures the faces: a probing of that type on them makes its cycles.
#[test]
fn the_faces_picked_say_what_the_probe_measures() {
    use ProbeKind as K;
    let walls = walls_of_a_block();
    let picked = |names: &[&str]| -> Vec<ProbeTarget> {
        names.iter().map(|n| target(n, walls.iter().find(|(name, _)| name == n).unwrap().1.clone())).collect()
    };
    let features = |names: &[&str]| -> Vec<ProbeFeature> { picked(names).into_iter().map(|t| t.feature).collect() };
    for (names, kind, cycles) in [
        (&["top"][..], K::SurfaceZ, 1),
        (&["left"], K::SurfaceX, 1),
        (&["back"], K::SurfaceY, 1),
        // Both face right: each is a surface of its own.
        (&["right", "pocket left"], K::SurfaceX, 2),
        (&["left", "right"], K::WebX, 1),
        (&["back", "front"], K::WebY, 1),
        (&["pocket right", "pocket left"], K::PocketX, 1),
        (&["pocket front", "pocket back"], K::PocketY, 1),
        (&["left", "right", "front", "back"], K::RectBoss, 2),
        (&["pocket front", "pocket left", "pocket back", "pocket right"], K::RectPocket, 2),
        (&["left", "front"], K::CornerExternal, 1),
        (&["back", "right"], K::CornerExternal, 1),
        (&["pocket left", "pocket front"], K::CornerInternal, 1),
        (&["pocket back", "pocket right"], K::CornerInternal, 1),
        (&["bore"], K::Bore, 1),
        (&["boss"], K::Boss, 1),
        // With a top: that first, then what the walls are.
        (&["left", "right", "top", "front", "back"], K::RectBoss, 3),
        (&["top", "left", "front"], K::CornerExternal, 2),
        (&["top", "left"], K::SurfaceX, 2),
        (&["bore", "top"], K::Bore, 2),
        (&["top", "boss"], K::Boss, 2),
    ] {
        let f = features(names);
        assert_eq!(kind_for(&f), Some(kind), "{names:?}");
        assert!(takes(kind, &f), "{names:?}");
        let (moves, findings) = probe(&Solidcore, &settings(kind), &picked(names), &[], &ball(), 500.0).unwrap();
        assert!(left_out(&findings).is_empty(), "{names:?}: {findings:?}");
        assert_eq!(moves.iter().filter(|m| matches!(m.kind, MoveKind::Probe { .. })).count(), cycles, "{names:?}");
    }
    // Three walls are a rectangle with one to go.
    assert_eq!(kind_for(&features(&["left", "right", "front"])), Some(K::RectBoss));
    assert_eq!(kind_for(&features(&["pocket back", "pocket left", "pocket right"])), Some(K::RectPocket));
    // No one type measures these.
    for names in [&[][..], &["top", "bore", "boss"], &["bore", "boss"], &["bore", "left"], &["left", "right", "pocket front", "pocket back"]] {
        assert_eq!(kind_for(&features(names)), None, "{names:?}");
    }
}

/// The top and the center of a rectangle in one toolpath. Whatever order they were
/// picked in, Z is set from the top before the probe goes down beside the walls. A size is measured on
/// the walls alone.
#[test]
fn a_top_picked_with_its_walls_is_touched_first() {
    let walls = walls_of_a_block();
    let picked = |names: &[&str]| -> Vec<ProbeTarget> {
        names.iter().map(|n| target(n, walls.iter().find(|(name, _)| name == n).unwrap().1.clone())).collect()
    };
    let cycles = |moves: &[Move]| -> Vec<ProbeCycle> {
        moves.iter().filter_map(|m| if let MoveKind::Probe { cycle, .. } = &m.kind { Some(cycle.clone()) } else { None }).collect()
    };
    let alone = |kind, names: &[&str]| probe(&Solidcore, &settings(kind), &picked(names), &[], &ball(), 500.0).unwrap().0;
    for (kind, sides) in [
        (ProbeKind::RectBoss, &["left", "right", "front", "back"][..]),
        (ProbeKind::CornerExternal, &["left", "front"]),
        (ProbeKind::Boss, &["boss"]),
        (ProbeKind::Bore, &["bore"]),
    ] {
        let both = [sides, &["top"]].concat();
        let moves = alone(kind, &both);
        let z = ProbeCycle::Surface { axis: ProbeAxis::Z, target: 0.0 };
        assert_eq!(cycles(&moves)[0], z, "{kind:?}");
        assert_eq!(moves, [alone(ProbeKind::SurfaceZ, &["top"]), alone(kind, sides)].concat(), "{kind:?}");
    }
    // A top too small for the ball is said as a Z surface, and the bore is still measured.
    let sliver = [target("sliver", ProbeFeature::Top { z: 0.0, outline: vec![rect(0.0, 0.0, 100.0, 2.0)] }), picked(&["bore"]).remove(0)];
    let (moves, findings) = probe(&Solidcore, &settings(ProbeKind::Bore), &sliver, &[], &ball(), 500.0).unwrap();
    assert_eq!(cycles(&moves), [ProbeCycle::Bore { diameter: 20.0 }]);
    assert!(findings.iter().any(|f| matches!(&f.kind, FindingKind::ProbeCycleLeftOut { cycle: ProbeKind::SurfaceZ, .. })), "{findings:?}");
    let mut sized = settings(ProbeKind::Bore);
    sized.update = ProbeUpdate::CheckSize { tolerance: 0.1 };
    let why = probe(&Solidcore, &sized, &picked(&["top", "bore"]), &[], &ball(), 500.0).unwrap_err().to_string();
    assert!(why.contains("the walls alone"), "{why}");
}

/// A type chosen by hand stays while the picks can still make it.
#[test]
fn a_type_takes_only_the_faces_it_can_measure() {
    use ProbeKind as K;
    let walls = walls_of_a_block();
    let features =
        |names: &[&str]| -> Vec<ProbeFeature> { names.iter().map(|n| walls.iter().find(|(name, _)| name == n).unwrap().1.clone()).collect() };
    for (kind, yes, no) in [
        (K::AngleX, &["left"][..], &["left", "right"][..]),
        (K::AngleY, &["front"], &["left"]),
        (K::WebX, &["left"], &["pocket left", "pocket right"]),
        (K::PocketX, &["pocket left"], &["left", "right"]),
        (K::WebY, &["front", "back"], &["left"]),
        (K::RectBoss, &["left", "front"], &["left", "right", "pocket front", "pocket back"]),
        (K::RectPocket, &["pocket left", "pocket front"], &["bore"]),
        (K::CornerExternal, &["left"], &["pocket left", "pocket front"]),
        (K::CornerInternal, &["pocket left", "pocket front"], &["left", "front"]),
        (K::SurfaceX, &["left", "right"], &["left", "front"]),
        (K::SurfaceZ, &["top"], &["left"]),
        (K::Bore, &["bore"], &["boss"]),
        (K::RectBoss, &["top", "left"], &["top"]),
        (K::AngleX, &["left"], &["top", "left"]),
        (K::SurfaceZ, &["top"], &["top", "left"]),
    ] {
        assert!(takes(kind, &features(yes)), "{kind:?} {yes:?}");
        assert!(!takes(kind, &features(no)), "{kind:?} {no:?}");
        assert!(takes(kind, &[]), "{kind:?} with nothing picked yet");
    }
}

#[test]
fn from_stock_measures_the_stock_box_and_checks_against_it() {
    // Stock 1 mm round the block: X -1..101, Y -1..51, Z -21..1. The picked top and +X wall move
    // onto the stock: top Z1, wall X101 spanning Y -1..51 and Z -21..1.
    let stock = Stock::Box { min: [-1.0, -1.0, -21.0], max: [101.0, 51.0, 1.0], tenon: None };
    let picks = [
        target("part::top", ProbeFeature::Top { z: 0.0, outline: vec![rect(0.0, 0.0, 100.0, 50.0)] }),
        target("part::east", side(ProbeAxis::X, 1.0, 100.0, (0.0, 50.0), -20.0, 0.0)),
    ];
    let (t, obs) = onto_stock(ProbeKind::SurfaceX, &picks, &block(), &stock).unwrap();
    assert_eq!(t[1].feature, side(ProbeAxis::X, 1.0, 101.0, (-1.0, 51.0), -21.0, 1.0));
    assert!(obs.iter().all(|o| o.kind == ObstacleKind::Fixture || o.name == "stock"));
    let (moves, findings) = probe(&K, &settings(ProbeKind::SurfaceZ), &t[..1], &obs, &ball(), SAFE).unwrap();
    assert!(findings.is_empty());
    // The stock top's middle (50, 25), tip R above Z1.
    assert_cycle(&moves, [50.0, 25.0, 6.08], &ProbeCycle::Surface { axis: ProbeAxis::Z, target: 1.0 });
    // The stock's own top, width and four sides need no picks, and wrong ones don't matter: this
    // part has one wall. X 102 wide about 50, Y 52 about 25.
    for (kind, names) in [
        (ProbeKind::SurfaceZ, &["stock top"][..]),
        (ProbeKind::WebX, &["stock X-", "stock X+"]),
        (ProbeKind::WebY, &["stock Y-", "stock Y+"]),
        (ProbeKind::RectBoss, &["stock X-", "stock X+", "stock Y-", "stock Y+"]),
    ] {
        for picks in [&[][..], &picks[1..]] {
            let (t, obs) = onto_stock(kind, picks, &block(), &stock).unwrap();
            assert_eq!(t.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), names);
            let (moves, findings) = probe(&K, &settings(kind), &t, &obs, &ball(), SAFE).unwrap();
            assert!(findings.is_empty(), "{kind:?}: {findings:?}");
            let widths: Vec<(ProbeAxis, f64)> = moves
                .iter()
                .filter_map(|m| match &m.kind {
                    MoveKind::Probe { cycle: ProbeCycle::Web { axis, width, .. }, .. } => Some((*axis, *width)),
                    _ => None,
                })
                .collect();
            let (x, y) = ((ProbeAxis::X, 102.0), (ProbeAxis::Y, 52.0));
            let want = match kind {
                ProbeKind::WebX => vec![x],
                ProbeKind::WebY => vec![y],
                ProbeKind::RectBoss => vec![x, y],
                _ => vec![],
            };
            assert_eq!(widths, want, "{kind:?}");
        }
    }
    // Little clearance on a saw-cut blank is named, and still probed.
    let (t, obs) = onto_stock(ProbeKind::WebX, &[], &[], &stock).unwrap();
    let mut close = settings(ProbeKind::WebX);
    (close.from_stock, close.clearance) = (true, 2.0);
    let (moves, findings) = probe(&K, &close, &t, &obs, &ball(), SAFE).unwrap();
    assert!(moves.iter().any(|m| matches!(m.kind, MoveKind::Probe { .. })));
    assert_eq!(findings.iter().map(|f| f.kind.clone()).collect::<Vec<_>>(), [FindingKind::note(STOCK_NOTE, &[2.0])]);
    // A round blank is a boss of its own.
    let round = Stock::Cylinder { center: [5.0, 6.0, 0.0], radius: 20.0, z_min: -30.0, z_max: 0.0 };
    let (t, _) = onto_stock(ProbeKind::Boss, &[], &[], &round).unwrap();
    assert_eq!(t[0].feature, ProbeFeature::Cylinder { center: Vec2::new(5.0, 6.0), diameter: 40.0, internal: false, bottom: -30.0, top: 0.0 });
    // One side of a box is still a pick, asked for in words.
    let why = onto_stock(ProbeKind::SurfaceX, &[], &[], &stock).unwrap_err().to_string();
    assert!(why.contains("facing each side of the stock"), "{why}");
    // A bore has no place on a box stock.
    let bore = [target("b", ProbeFeature::Cylinder { center: Vec2::new(0.0, 0.0), diameter: 10.0, internal: true, bottom: -5.0, top: 0.0 })];
    assert!(matches!(onto_stock(ProbeKind::Bore, &bore, &[], &stock), Err(ToolpathError::Probe(_))));
}

fn probe_tool() -> Tool {
    Tool {
        id: "probe".into(),
        number: 24,
        length_offset: 24,
        diameter_offset: 24,
        kind: ToolKind::Probe,
        description: "6 mm probe".into(),
        vendor: None,
        product_id: None,
        diameter: 6.0,
        corner_radius: 3.0,
        tip_angle: None,
        flute_length: 30.0,
        shoulder_length: 50.0,
        body_length: 50.0,
        overall_length: 100.0,
        shaft_diameter: 6.0,
        neck_diameter: None,
        shaft: Vec::new(),
        taper_angle: None,
        flutes: 0,
        thread_pitch: None,
        thread_teeth: None,
        centre_cutting: None,
        profile_angle: None,
        tip_diameter: None,
        material: None,
        coolant: Coolant::Off,
        manual_tool_change: false,
        holder: None,
        presets: vec![],
        extra: Default::default(),
        source: None,
    }
}

fn probe_op(p: Probe) -> Operation {
    Operation {
        fixture_avoid: None,
        fixtures_ignored: Vec::new(),
        model: None,
        id: "probe1".into(),
        name: "Probe top".into(),
        tool: "probe".into(),
        preset: None,
        spindle_rpm: 0.0,
        cutting_feed: FEED,
        plunge_feed: FEED,
        coolant: Coolant::Off,
        compensation: Compensation::Computer,
        kind: OperationKind::ThreeAxis(Strategy::Probe(p)),
        suppressed: false,
        edits: Vec::new(),
        feeds_source: Default::default(),
        feeds_filled: Vec::new(),
        imported: None,
        copy_of: None,
        speed_up_light_cuts: true,
        pasted: None,
        both_ways: false,
        free_feed: None,
        note: String::new(),
        formulas: Vec::new(),
        auto: Vec::new(),
        same_size: None,
    }
}

fn probe_setup() -> Setup {
    Setup {
        fixture_avoid: None,
        id: "s1".into(),
        name: "OP1".into(),
        op_number: Some(1),
        machine: None,
        wcs: Wcs { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0], offset: WorkOffset::G54 },
        stock: Stock::Box { min: [0.0, 0.0, -20.0], max: [100.0, 50.0, 1.0], tenon: None },
        stock_rule: None,
        fixture_bodies: vec![],
        workholding: vec![],
        fixture_links: vec![],
        stock_piece: None,
        stock_typed: None,
        copy_of: None,
        findings: vec![],
        part_bodies: vec![],
        zero_from: None,
        made_by: None,
        offset_place: None,
        run_on: Vec::new(),
        run_order: Default::default(),
        operations: vec![],
        material: None,
        material_text: None,
    }
}

#[test]
fn generate_makes_a_probing_toolpath_with_no_spindle_or_coolant_and_only_with_a_probe() {
    let geo = Geometry {
        probe_targets: vec![target("part::top", ProbeFeature::Top { z: 0.0, outline: vec![rect(0.0, 0.0, 100.0, 50.0)] })],
        obstacles: block(),
        ..Default::default()
    };
    let op = probe_op(settings(ProbeKind::SurfaceZ));
    let tp = generate(&K, &probe_setup(), &op, &probe_tool(), &geo).unwrap();
    assert_eq!((tp.spindle_rpm, tp.coolant), (0.0, Coolant::Off));
    // The safe height: the stock top (Z1) plus the clearance the drilling rapids use.
    let safe = 1.0 + drill::DEFAULT_CLEARANCE_ABOVE;
    assert_eq!(tp.moves[0].kind, MoveKind::Rapid);
    close(tp.moves[0].to, [50.0, 25.0, safe]);
    close(tp.moves[1].to, [50.0, 25.0, 5.08]);
    // Every move the post writes for the cycle checks out against the contract's expansion.
    let MoveKind::Probe { cycle, .. } = &tp.moves[2].kind else { panic!("{:?}", tp.moves[2]) };
    assert!(cycle.expanded(tp.moves[2].to, R_BALL, Q, RC, FEED).is_ok());
    // An end mill is refused.
    let mut mill = probe_tool();
    mill.kind = ToolKind::FlatEndMill;
    // An end mill makes no probing toolpath, saying why (George's go-through rule: never a refusal).
    let made = generate(&K, &probe_setup(), &op, &mill, &geo).expect("generate never refuses");
    assert!(made.moves.is_empty());
    assert!(
        matches!(&made.findings[..], [f] if matches!(&f.kind, solidcraft_cam_model::FindingKind::NotMade { why, .. } if why.starts_with("Nothing probed: tool"))),
        "{:?}",
        made.findings
    );
}

/// An OMP40-like probe: a 6 mm ball on a 30 mm stylus, a 40 mm body to 80 mm above the tip,
/// in a holder 40 mm tall, 50 mm across at the bottom and 63 at the top.
fn omp40() -> Tool {
    let mut t = probe_tool();
    t.shaft_diameter = 40.0;
    t.body_length = 80.0;
    t.holder = Some(solidcraft_cam_model::Holder {
        description: "BT40 probe shank".into(),
        product_id: None,
        segments: vec![solidcraft_cam_model::HolderSegment { height: 40.0, lower_diameter: 50.0, upper_diameter: 63.0 }],
    });
    t
}

#[test]
fn the_probe_is_its_stylus_body_and_holder_each_at_its_own_size() {
    let bands = tool_bands(&omp40()).unwrap();
    assert_eq!(
        bands,
        vec![
            ToolBand { radius: 3.0, from: 0.0, to: 30.0 },
            ToolBand { radius: 20.0, from: 30.0, to: 80.0 },
            // The holder's wider end, carried on up to the spindle.
            ToolBand { radius: 31.5, from: 80.0, to: f64::INFINITY },
        ]
    );
    // No body size: refused by name, never checked as if the body were the ball.
    for bodiless in [Tool { shaft_diameter: 0.0, ..omp40() }, Tool { body_length: 0.0, ..omp40() }, Tool { body_length: 30.0, ..omp40() }] {
        let e = tool_bands(&bodiless);
        assert!(matches!(&e, Err(ToolpathError::Probe(why)) if why.contains("T24 has no probe body size")), "{e:?}");
    }
    // No stylus length: refused by name.
    let mut t = omp40();
    t.flute_length = 0.0;
    assert!(matches!(tool_bands(&t), Err(ToolpathError::Parameter { name: "stylus length (flute length)", .. })), "{:?}", tool_bands(&t));
}

#[test]
fn a_tall_clamp_the_stylus_misses_but_the_probe_body_meets_leaves_the_cycle_out() {
    // The +X wall again: the drop is straight down at (108.08, 25) from the safe height to the
    // tip at -7. A clamp stands 5 mm past the stylus (X 116.08 on, the ball reaching 111.08), up
    // to Z 33, 40 mm above the tip. The stylus (radius 3, up to 30 above the tip) never reaches
    // it; the body (radius 20, from 30 above the tip: Z 23 at the bottom of the drop) does, at
    // X 128.08 > 116.08, over Z 23 to 33.
    let t = [target("part::east", side(ProbeAxis::X, 1.0, 100.0, (0.0, 50.0), -20.0, 0.0))];
    let bands = [ToolBand { radius: 3.0, from: 0.0, to: 30.0 }, ToolBand { radius: 20.0, from: 30.0, to: f64::INFINITY }];
    let clamp = |top: f64| {
        let mut o = block();
        o.push(prism(ObstacleKind::Fixture, "clamp", vec![rect(116.08, 15.0, 125.0, 35.0)], -20.0, top));
        o
    };
    let (moves, findings) = probe(&K, &settings(ProbeKind::SurfaceX), &t, &clamp(33.0), &bands, SAFE).unwrap();
    assert!(moves.is_empty());
    assert_eq!(left_out(&findings), vec![("part::east".to_string(), ProbeLeftOut::NoClearApproach)]);
    // The stylus alone would have gone: the body is what meets it.
    let (moves, findings) = probe(&K, &settings(ProbeKind::SurfaceX), &t, &clamp(33.0), &ball()[..1], SAFE).unwrap();
    assert!(findings.is_empty() && moves.len() == 4, "{findings:?}");
    // A clamp up to Z 22, under the body's bottom (23) at the drop's lowest: clear.
    let (moves, findings) = probe(&K, &settings(ProbeKind::SurfaceX), &t, &clamp(22.0), &bands, SAFE).unwrap();
    assert!(findings.is_empty() && moves.len() == 4, "{findings:?}");
}

#[test]
fn the_touch_is_checked_against_the_part_to_the_simulations_touch_tolerance() {
    // The +X wall is picked at X100. The touch takes the ball's centre to 103 (contact) and on by
    // the overtravel; the stretch checked against the part stops Q + TOUCH_TOL (0.1) short of the
    // end, the ball's side then at 100.1. A part 0.05 proud of the pick is not met before the
    // contact; one 0.2 proud is (the probe would trip on it early): a collision.
    let t = [target("part::east", side(ProbeAxis::X, 1.0, 100.0, (0.0, 50.0), -20.0, 0.0))];
    let proud = |x: f64| vec![prism(ObstacleKind::Part, "part", vec![rect(0.0, 0.0, x, 50.0)], -20.0, 0.0)];
    let (_, findings) = probe(&K, &settings(ProbeKind::SurfaceX), &t, &proud(100.05), &ball(), SAFE).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    let (_, findings) = probe(&K, &settings(ProbeKind::SurfaceX), &t, &proud(100.2), &ball(), SAFE).unwrap();
    assert_eq!(left_out(&findings), vec![("part::east".to_string(), ProbeLeftOut::Collision)]);
}

#[test]
fn library_workholding_not_read_is_named_on_the_probing_toolpath() {
    let geo = Geometry {
        probe_targets: vec![target("part::top", ProbeFeature::Top { z: 0.0, outline: vec![rect(0.0, 0.0, 100.0, 50.0)] })],
        obstacles: block(),
        ..Default::default()
    };
    let op = probe_op(settings(ProbeKind::SurfaceZ));
    let tp = generate(&K, &probe_setup(), &op, &probe_tool(), &geo).unwrap();
    assert!(tp.findings.is_empty(), "{:?}", tp.findings);
    let vise = FixtureDef {
        proshop: None,
        id: "vise-6".into(),
        name: "6 in vise".into(),
        kind: FixtureKind::Vise,
        source: "hand-made test vise".into(),
        model: ModelRef { path: "vises/vise-6.step".into(), sha256: "00".repeat(32) },
        parts: vec![],
        slide: None,
        jaw_sets: vec![],
        seat: None,
        mounts: vec![],
        stations: vec![],
        min_grip: None,
        dovetail: None,
        configs: vec![],
        datums: vec![],
        nickname: None,
    };
    let config = FixtureConfig {
        name: String::new(),
        jaw_set: None,
        plain_jaws: false,
        gripper: false,
        opening: Opening::Value { mm: 0.0 },
        grip: None,
        turn: QuarterTurn::R0,
        on: None,
        parallels: None,
        cut: None,
        reversed: None,
    };
    let mut held = probe_setup();
    held.workholding = vec![FixtureUse { def: vise.clone(), config: config.clone(), at: Some(Frame::IDENTITY), id: String::new(), offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None }];
    let tp = generate(&K, &held, &op, &probe_tool(), &geo).unwrap();
    // The cycle is still made (the toolpath default), and the vise is named at its start as not
    // checked, which holds Post.
    assert_eq!(tp.moves.len(), 4);
    assert_eq!(tp.findings.len(), 1, "{:?}", tp.findings);
    assert_eq!(
        tp.findings[0].kind,
        FindingKind::FixtureUnchecked { fixture: "vise-6".into(), reason: solidcraft_cam_toolpath::probe::WORKHOLDING_NOT_PASSED.into() }
    );
    assert!(tp.findings[0].kind.holds_post());
    close(tp.findings[0].at, [50.0, 25.0, 5.08]);

    // Two of the same vise in one setup are two fixtures: each is named by its own use id. A use
    // with no id of its own goes by its definition's.
    let fixtures = |tp: &solidcraft_cam_model::Toolpath| -> Vec<String> {
        tp.findings
            .iter()
            .map(|f| match &f.kind {
                FindingKind::FixtureUnchecked { fixture, .. } => fixture.clone(),
                other => panic!("{other:?}"),
            })
            .collect()
    };
    held.workholding = vec![
        FixtureUse { def: vise.clone(), config: config.clone(), at: Some(Frame::IDENTITY), id: String::new(), offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None },
        FixtureUse { def: vise.clone(), config: config.clone(), at: Some(Frame::IDENTITY), id: "vise-6#2".into(), offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None },
        FixtureUse { def: vise.clone(), config: config.clone(), at: Some(Frame::IDENTITY), id: "vise-6#2".into(), offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None },
    ];
    let tp = generate(&K, &held, &op, &probe_tool(), &geo).unwrap();
    assert_eq!(fixtures(&tp), ["vise-6", "vise-6#2"]);

    // Workholding with no id is still named, once, as "workholding", also beside a named one.
    let mut bare = vise.clone();
    bare.id = String::new();
    held.workholding = vec![
        FixtureUse { def: bare.clone(), config: config.clone(), at: Some(Frame::IDENTITY), id: String::new(), offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None },
        FixtureUse { def: bare, config: config.clone(), at: None, id: String::new(), offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None },
    ];
    let tp = generate(&K, &held, &op, &probe_tool(), &geo).unwrap();
    assert_eq!(tp.findings.len(), 1, "{:?}", tp.findings);
    assert!(matches!(&tp.findings[0].kind, FindingKind::FixtureUnchecked { fixture, .. } if fixture == "workholding"));
    assert!(tp.findings[0].kind.holds_post());
    held.workholding.push(FixtureUse { def: vise, config: held.workholding[0].config.clone(), at: Some(Frame::IDENTITY), id: String::new(), offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None });
    let tp = generate(&K, &held, &op, &probe_tool(), &geo).unwrap();
    assert_eq!(fixtures(&tp), ["vise-6", "workholding"]);
}

/// A round hole `d` across at the origin through a 60 x 60 plate, `bottom` to `top`.
fn holed(d: f64, bottom: f64, top: f64) -> Obstacle {
    let mut plate = rect(-30.0, -30.0, 30.0, 30.0);
    plate.holes.push(Loop2::circle(Vec2::new(0.0, 0.0), d / 2.0));
    prism(ObstacleKind::Part, "part", vec![plate], bottom, top)
}

fn hole(d: f64, bottom: f64) -> [ProbeTarget; 1] {
    [target("part::bore", ProbeFeature::Cylinder { center: Vec2::new(0.0, 0.0), diameter: d, internal: true, bottom, top: 0.0 })]
}

#[test]
fn a_bore_with_a_short_wall_is_touched_halfway_down_it() {
    // The shop's trial part turned over: a .5 in bore, .075 in (1.905 mm) of wall, a slot 1.0625 in
    // (26.9875 mm) wide under it. The ball's middle is at -0.9525, the tip r lower, 2.0475 past the
    // wall's foot in the open slot. Its touch runs on into the slot's own wall only past the bore's.
    let (d, foot) = (12.7, -1.905);
    let slot = 13.49375;
    let under = prism(ObstacleKind::Part, "part", vec![rect(-30.0, -30.0, -slot, 30.0), rect(slot, -30.0, 30.0, 30.0)], -6.35, foot);
    let part = [holed(d, foot, 0.0), under];
    let bore = settings(ProbeKind::Bore);
    let (moves, findings) = probe(&K, &bore, &hole(d, foot), &part, &ball(), SAFE).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    assert_cycle(&moves, [0.0, 0.0, -3.9525], &ProbeCycle::Bore { diameter: d });
    // What the stock is looked at for: the hole's circle from the wall's foot to the tip.
    let past = past_the_foot(&K, &bore, &hole(d, foot), &ball(), &moves);
    assert_eq!(past.len(), 1);
    assert!((past[0].radius - 6.35).abs() < 1e-9 && past[0].foot == foot && (past[0].tip + 3.9525).abs() < 1e-9, "{past:?}");
    // .125 in of wall, as the print has it: halfway down too, or as deep as typed on it.
    let wall = -3.175;
    for (depth, tip) in [(None, -4.5875), (Some(4.0), -4.0), (Some(5.5), -5.5)] {
        let typed = Probe { depth, ..bore.clone() };
        let (moves, findings) = probe(&K, &typed, &hole(d, wall), &[holed(d, wall, 0.0)], &ball(), SAFE).unwrap();
        assert!(findings.is_empty(), "{findings:?}");
        assert_cycle(&moves, [0.0, 0.0, tip], &ProbeCycle::Bore { diameter: d });
    }
    // Seen from below, everything 1 mm under the tip still counts.
    assert!((tip_box(&K, &bore, &hole(d, foot), &ball()).unwrap().0[2] + 4.9525).abs() < 1e-9);
    // A vise's jaw or a parallel standing under the hole, .9 mm below the tip: left out; 1.1: made.
    for (gap, made) in [(0.9, false), (1.1, true)] {
        let mut with = part.to_vec();
        with.push(prism(ObstacleKind::Fixture, "jaw", vec![rect(-5.0, -5.0, 5.0, 5.0)], -20.0, -3.9525 - gap));
        let (moves, findings) = probe(&K, &bore, &hole(d, foot), &with, &ball(), SAFE).unwrap();
        assert_eq!(!moves.is_empty(), made, "{gap}: {findings:?}");
        assert_eq!(left_out(&findings).first().map(|f| f.1), (!made).then_some(ProbeLeftOut::FixtureUnder));
        let named = findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.starts_with("jaw is too close under")));
        assert_eq!(named, !made, "{findings:?}");
    }
}

#[test]
fn a_short_bore_needs_a_millimetre_of_wall_and_of_room_under_the_ball() {
    let bore = settings(ProbeKind::Bore);
    let run = |foot: f64, floor: f64| {
        let part = [holed(12.7, foot, 0.0), prism(ObstacleKind::Part, "part", vec![rect(-30.0, -30.0, 30.0, 30.0)], -30.0, floor)];
        let (moves, findings) = probe(&K, &bore, &hole(12.7, foot), &part, &ball(), SAFE).unwrap();
        (!moves.is_empty(), left_out(&findings).first().map(|f| f.1))
    };
    let short = (false, Some(ProbeLeftOut::WallTooShort));
    // .9 mm of wall leaves less than .5 over and under the touch.
    assert_eq!(run(-0.9, -30.0), short);
    assert_eq!(run(-1.0, -30.0), (true, None));
    // A blind hole 2 mm deep in an undercut: the tip is at -4, its floor .9 and 1.1 lower.
    assert_eq!(run(-2.0, -4.9), short);
    assert_eq!(run(-2.0, -5.1), (true, None));
    // A plain blind hole: the floor is in the ball's way.
    assert_eq!(run(-2.0, -2.0), short);
    // A smaller hole under the wall: the ball's lower half would touch it first.
    let part = [holed(12.7, -2.0, 0.0), holed(11.0, -30.0, -2.0)];
    let (moves, findings) = probe(&K, &bore, &hole(12.7, -2.0), &part, &ball(), SAFE).unwrap();
    assert!(moves.is_empty());
    assert_eq!(left_out(&findings)[0].1, ProbeLeftOut::WallTooShort);
}

/// The trial part after the flip: a .500 bore over a wall .075 tall, centered between jaws 1.0
/// apart, the ball between them. The shop runs it with .4 of overtravel, which would carry the
/// ball over the jaws only through the wall that stops it.
#[test]
fn a_short_bore_between_the_jaws_is_probed_whatever_the_overtravel() {
    let run = |overtravel: f64, depth: Option<f64>, apart: f64| {
        let bore = Probe { overtravel, depth, ..settings(ProbeKind::Bore) };
        let foot = -0.075 * 25.4;
        let y = apart * 25.4 / 2.0;
        let part = [
            holed(12.7, foot, 0.0),
            holed(20.0, -20.0, foot),
            prism(ObstacleKind::Fixture, "fixed jaw", vec![rect(-50.0, y, 50.0, y + 30.0)], -30.0, foot),
            prism(ObstacleKind::Fixture, "moving jaw", vec![rect(-50.0, -y - 30.0, 50.0, -y)], -30.0, foot),
        ];
        let (moves, findings) = probe(&K, &bore, &hole(12.7, foot), &part, &ball(), SAFE).unwrap();
        (!moves.is_empty(), findings)
    };
    for overtravel in [0.1, 0.2, 0.4] {
        for depth in [None, Some(0.16 * 25.4)] {
            let (made, findings) = run(overtravel * 25.4, depth, 1.0);
            assert!(made && findings.is_empty(), "{overtravel} {depth:?}: {findings:?}");
        }
    }
    // Jaws .54 apart leave the ball under a millimetre past the touch: left out, whatever it is.
    for overtravel in [0.1, 0.4] {
        let (made, findings) = run(overtravel * 25.4, None, 0.54);
        assert!(!made && left_out(&findings)[0].1 == ProbeLeftOut::FixtureUnder, "{findings:?}");
    }
}

/// The trial part's bar in the vise: 2.25 x 1.25 x .375 in, its bottom at Z0, the jaws .0964 up
/// both long sides.
fn bar_in_jaws(jaw_top: f64) -> (Vec<ProbeTarget>, Vec<Obstacle>) {
    let (x, y, z) = (28.575, 15.875, 9.525);
    let walls = [(-1.0, -y), (1.0, y)].map(|(o, at)| target(&format!("stock {at}"), side(ProbeAxis::Y, o, at, (-x, x), 0.0, z)));
    let obstacles = vec![
        prism(ObstacleKind::Part, "stock", vec![rect(-x, -y, x, y)], 0.0, z),
        prism(ObstacleKind::Fixture, "fixed jaw", vec![rect(-50.0, y, 50.0, y + 30.0)], -30.0, jaw_top),
        prism(ObstacleKind::Fixture, "moving jaw", vec![rect(-50.0, -y - 30.0, 50.0, -y)], -30.0, jaw_top),
    ];
    (walls.to_vec(), obstacles)
}

fn web_tip(moves: &[Move]) -> f64 {
    moves
        .iter()
        .find_map(|m| if let MoveKind::Probe { cycle: ProbeCycle::Web { z, .. }, .. } = &m.kind { Some(*z) } else { None })
        .unwrap_or_else(|| panic!("no web: {moves:?}"))
}

fn near_fixture(f: &[Finding]) -> Option<(String, f64)> {
    f.iter().find_map(|f| if let FindingKind::ProbeNearFixture { fixture, gap } = &f.kind { Some((fixture.clone(), *gap)) } else { None })
}

#[test]
fn a_probe_beside_the_bar_stays_a_millimetre_over_the_jaws() {
    let web = settings(ProbeKind::WebY);
    let run = |s: &Probe, jaw_top: f64| {
        let (walls, obstacles) = bar_in_jaws(jaw_top);
        probe(&K, s, &walls, &obstacles, &ball(), 25.0).unwrap()
    };
    // Jaws well under: 9.525 - 7 = 2.525, as with no vise.
    let (moves, findings) = run(&web, 1.0);
    assert!(findings.is_empty(), "{findings:?}");
    assert!((web_tip(&moves) - 2.525).abs() < 1e-9);
    // The trial part's: .0964 in (2.44856 mm), .003 in under that. The tip goes to 3.44856.
    let (moves, findings) = run(&web, 2.44856);
    assert!(findings.is_empty(), "{findings:?}");
    assert!((web_tip(&moves) - 3.44856).abs() < 1e-9);
    // Jaws the default would have hit are cleared too, up to the ball's middle 1 mm down the wall:
    // the tip at 9.525 - 4 = 5.525 is the highest, .525 over jaws at 5, and red.
    let (moves, findings) = run(&web, 5.0);
    assert!((web_tip(&moves) - 5.525).abs() < 1e-9);
    let (jaw, gap) = near_fixture(&findings).unwrap();
    assert!(jaw.ends_with("jaw") && (gap - 0.525).abs() < 1e-9, "{jaw} {gap}");
    // Higher than that there is no room: left out.
    let (moves, findings) = run(&web, 6.0);
    assert!(moves.is_empty() && left_out(&findings).len() == 1, "{findings:?}");
    // A web across the bar's ends has no jaw under it: not lifted.
    let ends = [(-1.0, -28.575), (1.0, 28.575)].map(|(o, at)| target("stock end", side(ProbeAxis::X, o, at, (-15.875, 15.875), 0.0, 9.525)));
    let (moves, findings) = probe(&K, &settings(ProbeKind::WebX), &ends, &bar_in_jaws(2.44856).1, &ball(), 25.0).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    assert!((web_tip(&moves) - 2.525).abs() < 1e-9);
}

#[test]
fn a_typed_depth_is_where_the_tip_goes() {
    let typed = |depth: f64| Probe { depth: Some(depth), ..settings(ProbeKind::WebY) };
    let run = |depth: f64, jaw_top: f64| {
        let (walls, obstacles) = bar_in_jaws(jaw_top);
        probe(&K, &typed(depth), &walls, &obstacles, &ball(), 25.0)
    };
    // The shop's own: .25 in under the bar's top, .029 in over the jaws: as typed, and a note.
    let (moves, findings) = run(6.35, 2.44856).unwrap();
    assert!((web_tip(&moves) - 3.175).abs() < 1e-9);
    let note = |f: &Finding| matches!(&f.kind, FindingKind::Note { text, lengths } if text.contains("jaw") && (lengths[0] - 0.72644).abs() < 1e-9);
    assert!(findings.len() == 1 && note(&findings[0]), "{findings:?}");
    // Under .02 in over them it is red: .003 in, where Typed once started.
    let (moves, findings) = run(7.0, 2.44856).unwrap();
    assert!((web_tip(&moves) - 2.525).abs() < 1e-9);
    assert!((near_fixture(&findings).unwrap().1 - 0.07644).abs() < 1e-9, "{findings:?}");
    let (moves, findings) = run(6.35, 1.0).unwrap();
    assert!((web_tip(&moves) - 3.175).abs() < 1e-9 && findings.is_empty(), "{findings:?}");
    // Into the jaws, or past the bar's bottom edge: left out.
    assert!(run(8.0, 2.44856).unwrap().0.is_empty());
    assert_eq!(left_out(&run(12.1, -20.0).unwrap().1)[0].1, ProbeLeftOut::WallTooShort);
    // The ball's widest point over the wall's edge touches nothing.
    assert!(matches!(run(3.4, 1.0), Err(ToolpathError::Probe(_))));
    // A bore too: 5 mm down one 20 deep, its middle at -2.
    let bore = Probe { depth: Some(5.0), ..settings(ProbeKind::Bore) };
    let (moves, findings) = probe(&K, &bore, &hole(30.0, -20.0), &[holed(30.0, -20.0, 0.0)], &ball(), SAFE).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    assert_cycle(&moves, [0.0, 0.0, -5.0], &ProbeCycle::Bore { diameter: 30.0 });
}

/// A typed depth .020 in or more over a jaw is a note, under it red, on a web and a round bar, and
/// with only one of the jaws that high (Verify Vera, 2026-12-25).
#[test]
fn a_typed_depth_close_over_a_jaw_is_red_only_under_twenty_thousandths() {
    let bar = [target("stock round", ProbeFeature::Cylinder { center: Vec2::new(0.0, 0.0), diameter: 31.75, internal: false, bottom: 0.0, top: 9.525 })];
    for kind in [ProbeKind::WebY, ProbeKind::Boss] {
        // The tip goes to 3.175.
        let s = Probe { depth: Some(6.35), ..settings(kind) };
        let run = |gap_in: f64, one_side: bool| {
            let (walls, mut obstacles) = bar_in_jaws(3.175 - gap_in * 25.4);
            if one_side {
                obstacles[2].top = -5.0;
            }
            let walls = if kind == ProbeKind::Boss {
                let round = Region2 { outer: Loop2::circle(Vec2::new(0.0, 0.0), 15.875), holes: vec![] };
                obstacles[0] = prism(ObstacleKind::Part, "stock", vec![round], 0.0, 9.525);
                bar.to_vec()
            } else {
                walls
            };
            let (moves, findings) = probe(&K, &s, &walls, &obstacles, &ball(), 25.0).unwrap();
            assert!(moves.iter().any(|m| matches!(m.kind, MoveKind::Probe { .. })), "{findings:?}");
            findings
        };
        for one_side in [false, true] {
            let is_note = |f: &[Finding], gap_in: f64| {
                matches!(f, [f] if matches!(&f.kind, FindingKind::Note { text, lengths }
                    if text.ends_with("above fixed jaw") && (lengths[0] - gap_in * 25.4).abs() < 1e-9))
            };
            // Right at .020 too, also where the jaw's top is a rounding higher.
            for gap in [0.0201, 0.02, 0.02 - 1e-9] {
                assert!(is_note(&run(gap, one_side), gap), "{kind:?} {:?}", run(gap, one_side));
            }
            let red = run(0.0199, one_side);
            assert!(red.len() == 1 && near_fixture(&red).is_some_and(|(jaw, _)| jaw == "fixed jaw"), "{kind:?} {red:?}");
            assert!(run(0.0394, one_side).is_empty(), "{kind:?}");
        }
    }
}

/// Metal of a fixture close beside the ball is as uncertain a place as close under it (Verify Vera,
/// 2026-12-26): it cleared a stop by a hair, higher than its tip, and nothing was said.
#[test]
fn a_fixture_close_beside_the_ball_is_red_as_one_close_under_it_is() {
    let (walls, jaws) = bar_in_jaws(1.0);
    let r = ball()[0].radius;
    // The tip goes to 2.525 beside the bar, in the plane of X 0; a stop on the jaw, `gap` in to the
    // side of the ball there.
    let run = |kind: ObstacleKind, gap: f64, top: f64| {
        let x = r + gap * 25.4;
        let mut obstacles = jaws.clone();
        obstacles.push(prism(kind, "stop", vec![rect(x, 15.875, x + 5.0, 30.0)], -30.0, top));
        let (moves, findings) = probe(&K, &settings(ProbeKind::WebY), &walls, &obstacles, &ball(), 25.0).unwrap();
        assert!((web_tip(&moves) - 2.525).abs() < 1e-9);
        findings
    };
    let beside = |f: &[Finding]| match f {
        [Finding { kind: FindingKind::ProbeWarning { why, lengths }, .. }] if why.contains("beside stop") => lengths[0] / 25.4,
        _ => panic!("{f:?}"),
    };
    assert!((beside(&run(ObstacleKind::Fixture, 0.0199, 20.0)) - 0.0199).abs() < 1e-4);
    assert!((beside(&run(ObstacleKind::Fixture, 0.001, 20.0)) - 0.001).abs() < 1e-4);
    assert!(run(ObstacleKind::Fixture, 0.0201, 20.0).is_empty());
    // As high as the tip less .020 counts, lower doesn't.
    assert!((beside(&run(ObstacleKind::Fixture, 0.01, 2.525 - 0.0199 * 25.4)) - 0.01).abs() < 1e-4);
    assert!(run(ObstacleKind::Fixture, 0.01, 2.525 - 0.0201 * 25.4).is_empty());
    // The body probed stands where the probe finds it; another body of its vise is told.
    assert!(run(ObstacleKind::Touched, 0.01, 20.0).is_empty());
    assert!((beside(&run(ObstacleKind::Picked, 0.01, 20.0)) - 0.01).abs() < 1e-4);
    // A jaw behind the thin wall of a bore, .024 in, is not beside the ball: it stops at the wall.
    let jaw = prism(ObstacleKind::Fixture, "jaw", vec![rect(-20.0, 15.6, 20.0, 30.0)], -30.0, 5.0);
    let (_, findings) = probe(&K, &settings(ProbeKind::Bore), &hole(30.0, -20.0), &[holed(30.0, -20.0, 0.0), jaw], &ball(), SAFE).unwrap();
    assert!(!findings.iter().any(|f| matches!(f.kind, FindingKind::ProbeWarning { .. })), "{findings:?}");
}

#[test]
fn a_short_side_of_the_stock_is_touched_halfway_down_unless_a_ledge_is_beside_it() {
    // What is left of a bar's side after the first setup: 3 mm of it, over a part 2 mm narrower.
    let t = [target("stock +X", side(ProbeAxis::X, 1.0, 100.0, (0.0, 50.0), -3.0, 0.0))];
    let mut s = settings(ProbeKind::SurfaceX);
    s.picks = vec![solidcraft_cam_model::ZeroPick::Stock { geometry: solidcraft_cam_model::ZeroGeometry::Face { name: "+x".into() } }];
    let slab = |below: f64| {
        vec![
            prism(ObstacleKind::Part, "stock", vec![rect(0.0, 0.0, 100.0, 50.0)], -3.0, 0.0),
            prism(ObstacleKind::Part, "stock", vec![rect(0.0, 0.0, below, 50.0)], -20.0, -3.0),
        ]
    };
    let (moves, findings) = probe(&K, &s, &t, &slab(98.0), &ball(), SAFE).unwrap();
    assert!(
        findings.is_empty() && moves.iter().any(|m| matches!(m.kind, MoveKind::Probe { .. }) && (m.to[2] + 4.5).abs() < 1e-9),
        "{moves:?} {findings:?}"
    );
    // A ledge that stands out under it is in the ball's way.
    let (moves, findings) = probe(&K, &s, &t, &slab(104.0), &ball(), SAFE).unwrap();
    assert!(moves.is_empty() && !left_out(&findings).is_empty(), "{findings:?}");
    // The part's own side that short is still left out.
    s.picks.clear();
    let (_, findings) = probe(&K, &s, &t, &slab(98.0), &ball(), SAFE).unwrap();
    assert_eq!(left_out(&findings), vec![("stock +X".to_string(), ProbeLeftOut::WallTooShort)]);
}
