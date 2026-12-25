//! Hand edits on toolpaths with analytic answers: lengths of exact pieces, where cuts fall, links
//! that rise before crossing, edits found again after a regeneration, and edits that no longer
//! fit skipped by name.

use cad_geom::det::DetMath;
use std::f64::consts::{FRAC_PI_2, PI, TAU};

use solidcraft_cam_edit::pass_moves as moves_of_passes;
use solidcraft_cam_edit::{Context, Edited, apply, pass_refs};
use solidcraft_cam_model::{
    Boundary, BoundarySeg, Coolant, EditKind, Finding, FindingKind, Keep, LinkKind, Move, MoveKind, PassRef, SkipReason, Toolpath, ToolpathEdit, Vec3,
};

const Z: Vec3 = [0.0, 0.0, 1.0];
const FEED: f64 = 1000.0;
const RETRACT: f64 = 2.0;
const CLEAR: f64 = 10.0;

fn rapid(to: Vec3) -> Move {
    Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to, axis: Z, feed: 0.0 }
}
fn line(to: Vec3) -> Move {
    Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to, axis: Z, feed: FEED }
}
fn plunge(to: Vec3) -> Move {
    Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to, axis: Z, feed: 300.0 }
}
fn arc(to: Vec3, center: Vec3, ccw: bool) -> Move {
    Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Arc { center, normal: Z, ccw }, to, axis: Z, feed: FEED }
}

fn path(moves: Vec<Move>) -> Toolpath {
    Toolpath {
        operation: "op".into(),
        tool: "t".into(),
        spindle_rpm: 8000.0,
        coolant: Coolant::Flood,
        work_plane: None,
        moves,
        findings: vec![],
        control_profile: None,
    }
}

fn ctx() -> Context {
    Context {
        retract: RETRACT,
        clearance: CLEAR,
        top: 0.0,
        stepdown: 1.0,
        ramp_angle: Some(3f64.to_radians()),
        plunge_feed: 300.0,
        ramp_feed: 500.0,
        boundaries: vec![],
        skip: vec![],
    }
}

fn edit(id: &str, kind: EditKind) -> ToolpathEdit {
    ToolpathEdit { id: id.into(), on: true, kind }
}

/// One pass at height `z`: down from the retract height at `start`, then the given cutting moves.
fn pass_moves(start: [f64; 2], z: f64, cut: Vec<Move>) -> Vec<Move> {
    let mut m = vec![rapid([start[0], start[1], RETRACT]), plunge([start[0], start[1], z])];
    m.extend(cut);
    m.push(rapid([m.last().map_or(0.0, |l| l.to[0]), m.last().map_or(0.0, |l| l.to[1]), RETRACT]));
    m
}

/// A full circle of radius `r` about the origin at height `z`, starting at (r, 0), as two half
/// arcs, counter-clockwise.
fn circle(r: f64, z: f64) -> Vec<Move> {
    pass_moves([r, 0.0], z, vec![arc([-r, 0.0, z], [0.0, 0.0, z], true), arc([r, 0.0, z], [0.0, 0.0, z], true)])
}

/// Length at feed (lines, arcs and helices).
#[allow(dead_code)]
fn cut_length(t: &Toolpath) -> f64 {
    let mut at = [0.0; 3];
    let mut sum = 0.0;
    for m in &t.moves {
        match &m.kind {
            MoveKind::Linear => sum += d(at, m.to),
            MoveKind::Arc { center, ccw, .. } => {
                let a0 = (at[1] - center[1]).det_atan2(at[0] - center[0]);
                let a1 = (m.to[1] - center[1]).det_atan2(m.to[0] - center[0]);
                let mut sw = if *ccw { (a1 - a0).rem_euclid(TAU) } else { (a0 - a1).rem_euclid(TAU) };
                if sw < 1e-12 {
                    sw = TAU;
                }
                let r = ((at[0] - center[0]).det_powi(2) + (at[1] - center[1]).det_powi(2)).sqrt();
                sum += ((r * sw).det_powi(2) + (m.to[2] - at[2]).det_powi(2)).sqrt();
            }
            _ => {}
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = m.to;
        }
    }
    sum
}

/// Length at feed at exactly height `z`.
fn cut_length_at(t: &Toolpath, z: f64) -> f64 {
    let mut at = [0.0; 3];
    let mut sum = 0.0;
    for m in &t.moves {
        let flat = (at[2] - z).abs() < 1e-9 && (m.to[2] - z).abs() < 1e-9;
        match &m.kind {
            MoveKind::Linear if flat => sum += d(at, m.to),
            MoveKind::Arc { center, ccw, .. } if flat => {
                let a0 = (at[1] - center[1]).det_atan2(at[0] - center[0]);
                let a1 = (m.to[1] - center[1]).det_atan2(m.to[0] - center[0]);
                let mut sw = if *ccw { (a1 - a0).rem_euclid(TAU) } else { (a0 - a1).rem_euclid(TAU) };
                if sw < 1e-12 {
                    sw = TAU;
                }
                sum += ((at[0] - center[0]).det_powi(2) + (at[1] - center[1]).det_powi(2)).sqrt() * sw;
            }
            _ => {}
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = m.to;
        }
    }
    sum
}

fn d(a: Vec3, b: Vec3) -> f64 {
    ((a[0] - b[0]).det_powi(2) + (a[1] - b[1]).det_powi(2) + (a[2] - b[2]).det_powi(2)).sqrt()
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Boundary {
    Boundary::Drawn {
        loops: vec![vec![
            BoundarySeg::Line { a: [x0, y0], b: [x1, y0] },
            BoundarySeg::Line { a: [x1, y0], b: [x1, y1] },
            BoundarySeg::Line { a: [x1, y1], b: [x0, y1] },
            BoundarySeg::Line { a: [x0, y1], b: [x0, y0] },
        ]],
    }
}

fn trim(boundary: Boundary, keep: Keep) -> EditKind {
    EditKind::Trim { boundary, keep, z_min: None, z_max: None }
}

fn skipped(e: &Edited) -> Vec<(String, SkipReason)> {
    e.toolpath
        .findings
        .iter()
        .filter_map(|f| match &f.kind {
            FindingKind::EditSkipped { edit, why } => Some((edit.clone(), *why)),
            _ => None,
        })
        .collect()
}

/// Every rapid across (a change in XY) happens at or above the retract height, and every rapid
/// down ends at or above it too: rapids never go into the cut.
fn rapids_stay_up(t: &Toolpath) {
    let mut at: Option<Vec3> = None;
    for m in &t.moves {
        if let (MoveKind::Rapid, Some(p)) = (&m.kind, at) {
            let across = (p[0] - m.to[0]).det_hypot(p[1] - m.to[1]) > 1e-9;
            if across {
                assert!(p[2] >= RETRACT - 1e-9 && m.to[2] >= RETRACT - 1e-9, "rapid across low: {p:?} -> {:?}", m.to);
            } else {
                assert!(m.to[2] >= RETRACT - 1e-9 || m.to[2] >= p[2], "rapid down into the cut: {p:?} -> {:?}", m.to);
            }
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = Some(m.to);
        }
    }
}

#[test]
fn no_edits_give_the_toolpath_back_unchanged() {
    let t = path([vec![rapid([10.0, 0.0, CLEAR])], circle(10.0, -1.0)].concat());
    let e = apply(&t, &[], &ctx());
    assert_eq!(e.toolpath, t);
    let off = ToolpathEdit { id: "e".into(), on: false, kind: trim(rect(-1.0, -1.0, 1.0, 1.0), Keep::Inside) };
    assert_eq!(apply(&t, &[off], &ctx()).toolpath, t);
}

#[test]
fn a_half_plane_trim_of_a_circle_keeps_exactly_half() {
    let r = 10.0;
    let t = path([vec![rapid([r, 0.0, CLEAR])], circle(r, -1.0)].concat());
    // Keep x >= 0: a box over the right half.
    // Plunging entries, so the length at depth is the kept cut alone.
    let c = Context { ramp_angle: None, ..ctx() };
    let e = apply(&t, &[edit("e1", trim(rect(0.0, -50.0, 50.0, 50.0), Keep::Inside))], &c);
    assert!(skipped(&e).is_empty(), "{:?}", e.toolpath.findings);
    assert!((cut_length_at(&e.toolpath, -1.0) - PI * r).abs() < 1e-6, "{}", cut_length_at(&e.toolpath, -1.0));
    // Every point cut at depth is on the kept side, and the cuts fall on x = 0 exactly.
    for m in &e.toolpath.moves {
        if (m.to[2] + 1.0).abs() < 1e-9 && !matches!(m.kind, MoveKind::Rapid) {
            assert!(m.to[0] >= -1e-9, "{m:?}");
        }
    }
    assert!(e.toolpath.moves.iter().any(|m| m.to[0].abs() < 1e-9 && (m.to[1].abs() - r).abs() < 1e-9));
    // Outside keeps the other half: the two add up to the whole.
    let o = apply(&t, &[edit("e1", trim(rect(0.0, -50.0, 50.0, 50.0), Keep::Outside))], &c);
    assert!((cut_length_at(&o.toolpath, -1.0) - PI * r).abs() < 1e-6);
    rapids_stay_up(&e.toolpath);
    rapids_stay_up(&o.toolpath);
}

#[test]
fn a_square_trims_a_circle_into_four_exact_arcs() {
    // Circle r = 10 against a square of side 2a = 12 centred on it: the circle is outside the
    // square except near the axes... inside are the four arcs where |x| < 6 or |y| < 6 fails.
    // Inside the square |x| <= 6 and |y| <= 6 there is nothing of a radius-10 circle beyond
    // sqrt(72) = 8.49 < 10, so keep-inside leaves nothing (skipped), and keep-outside keeps all.
    let t = path([vec![rapid([10.0, 0.0, CLEAR])], circle(10.0, -1.0)].concat());
    let e = apply(&t, &[edit("e1", trim(rect(-6.0, -6.0, 6.0, 6.0), Keep::Inside))], &ctx());
    assert_eq!(skipped(&e), vec![("e1".into(), SkipReason::LeftNothing)]);
    assert_eq!(e.toolpath.moves, t.moves);
    // A square of half side 8 crosses it: inside are 4 arcs, each from angle asin(8/10)... the
    // circle is inside where both |x| <= 8 and |y| <= 8: around 45 degrees, between angles
    // acos(8/10) and asin(8/10) in each quadrant.
    let c = Context { ramp_angle: None, ..ctx() };
    let e = apply(&t, &[edit("e2", trim(rect(-8.0, -8.0, 8.0, 8.0), Keep::Inside))], &c);
    let each = 10.0 * ((0.8f64).det_asin() - (0.8f64).det_acos());
    assert!((cut_length_at(&e.toolpath, -1.0) - 4.0 * each).abs() < 1e-6, "{} vs {}", cut_length_at(&e.toolpath, -1.0), 4.0 * each);
    // Four pieces: four new entries, so four ramps down to -1 from the top.
    rapids_stay_up(&e.toolpath);
}

#[test]
fn a_trim_cuts_a_helix_at_the_height_linear_in_its_angle() {
    // A helix from (10,0,0) a full turn down to (10,0,-4), as two half turns.
    let mv = vec![
        rapid([10.0, 0.0, CLEAR]),
        rapid([10.0, 0.0, RETRACT]),
        plunge([10.0, 0.0, 0.0]),
        arc([-10.0, 0.0, -2.0], [0.0, 0.0, 0.0], true),
        arc([10.0, 0.0, -4.0], [0.0, 0.0, -2.0], true),
        rapid([10.0, 0.0, CLEAR]),
    ];
    let t = path(mv);
    let e = apply(&t, &[edit("e1", trim(rect(-50.0, 0.0, 50.0, 50.0), Keep::Inside))], &ctx());
    // Kept: the upper half turn (y >= 0), from (10,0,0) to (-10,0,-2), and the cut lands at -2.
    assert!(e.toolpath.moves.iter().any(|m| matches!(m.kind, MoveKind::Arc { .. }) && d(m.to, [-10.0, 0.0, -2.0]) < 1e-9));
    assert!(!e.toolpath.moves.iter().any(|m| matches!(m.kind, MoveKind::Arc { .. }) && m.to[2] < -2.0 - 1e-9));
}

/// Two levels of a 20 mm line pocket floor: z -1 and z -2, each down at x = 0 and across to 20.
fn two_levels() -> Toolpath {
    let mut m = vec![rapid([0.0, 0.0, CLEAR])];
    m.extend(pass_moves([0.0, 0.0], -1.0, vec![line([20.0, 0.0, -1.0])]));
    m.extend(pass_moves([0.0, 0.0], -2.0, vec![line([20.0, 0.0, -2.0])]));
    m.push(rapid([20.0, 0.0, CLEAR]));
    path(m)
}

#[test]
fn a_trimmed_start_gets_a_ramp_from_the_level_above_never_a_plunge() {
    let t = two_levels();
    let e = apply(&t, &[edit("e1", trim(rect(5.0, -5.0, 30.0, 5.0), Keep::Inside))], &ctx());
    assert!(skipped(&e).is_empty());
    let m = &e.toolpath.moves;
    // Level 2's piece starts at x = 5: the tool feeds down to z -1 (the level above) there, then
    // ramps; nothing feeds straight down below -1 at x = 5.
    for w in m.windows(2) {
        let (a, b) = (w[0].to, w[1].to);
        if matches!(w[1].kind, MoveKind::Linear) && (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9 && b[2] < a[2] {
            assert!(b[2] >= -1.0 - 1e-9 || (a[2] - b[2]) < 1e-9, "plunge below the level above: {a:?} -> {b:?}");
        }
    }
    // The ramp's slope is the operation's: 1 mm down over 1/tan(3°) of path.
    let run = 1.0 / 3f64.to_radians().det_tan();
    let ramp: f64 = m
        .windows(2)
        .filter(|w| w[1].feed == 500.0 && w[1].to[2] < w[0].to[2])
        .map(|w| (w[1].to[0] - w[0].to[0]).det_hypot(w[1].to[1] - w[0].to[1]))
        .sum();
    // The first level's piece ramps from the top (0) to -1, the second from -1 to -2: two runs.
    assert!((ramp - 2.0 * run).abs() < 1e-6, "{ramp} vs {}", 2.0 * run);
    // Both levels are cut over x 5..20 at depth.
    assert!((cut_length_at(&e.toolpath, -2.0) - 15.0).abs() < 1e-6 + 2.0 * run, "{}", cut_length_at(&e.toolpath, -2.0));
    rapids_stay_up(&e.toolpath);
    // Each level lost 5 mm: one EditLeftUncut per level with that length.
    let uncut: Vec<f64> = e
        .toolpath
        .findings
        .iter()
        .filter_map(|f| match f.kind {
            FindingKind::EditLeftUncut { length, .. } => Some(length),
            _ => None,
        })
        .collect();
    assert_eq!(uncut.len(), 2, "{:?}", e.toolpath.findings);
    assert!(uncut.iter().all(|l| (l - 5.0).abs() < 1e-6), "{uncut:?}");
}

#[test]
fn without_a_ramp_angle_the_new_entry_plunges_as_the_operation_does() {
    let t = two_levels();
    let c = Context { ramp_angle: None, ..ctx() };
    let e = apply(&t, &[edit("e1", trim(rect(5.0, -5.0, 30.0, 5.0), Keep::Inside))], &c);
    assert!(e.toolpath.moves.iter().any(|m| m.feed == 300.0 && d(m.to, [5.0, 0.0, -2.0]) < 1e-9));
}

#[test]
fn delete_split_reverse_and_move_keep_their_promises() {
    let t = two_levels();
    let refs = pass_refs(&t);
    assert_eq!(refs.len(), 2);
    assert_eq!(refs[1].z, -2.0);

    // Delete the first level: one pass left; it is skipped if it would delete everything.
    let e = apply(&t, &[edit("d", EditKind::DeletePasses { passes: vec![refs[0].clone()] })], &ctx());
    assert_eq!(pass_refs(&e.toolpath).len(), 1);
    assert_eq!(cut_length_at(&e.toolpath, -1.0), 0.0);
    rapids_stay_up(&e.toolpath);
    let all = apply(&t, &[edit("d", EditKind::DeletePasses { passes: refs.clone() })], &ctx());
    assert_eq!(skipped(&all), vec![("d".into(), SkipReason::LeftNothing)]);

    // Split level 2 at x = 8: two passes there, same total length at depth.
    let e = apply(&t, &[edit("s", EditKind::Split { pass: refs[1].clone(), at: [8.0, 0.0, -2.0] })], &ctx());
    assert_eq!(pass_refs(&e.toolpath).len(), 3);
    assert!((cut_length_at(&e.toolpath, -2.0) - 20.0).abs() < 1e-6 + 1.0 / 3f64.to_radians().det_tan());
    rapids_stay_up(&e.toolpath);

    // Reverse level 1: it now starts at x = 20 with a new entry and ends at x = 0.
    let e = apply(&t, &[edit("r", EditKind::Reverse { pass: refs[0].clone() })], &ctx());
    let r = pass_refs(&e.toolpath);
    assert_eq!(r.len(), 2);
    assert!((r[0].end[0] - 0.0).abs() < 1e-9 && r[0].end[2] < RETRACT, "{r:?}");
    rapids_stay_up(&e.toolpath);

    // Moving the deeper level ahead of the level above it would cut z -2 before z -1: skipped.
    let e = apply(&t, &[edit("m", EditKind::MovePass { pass: refs[1].clone(), before: Some(refs[0].clone()) })], &ctx());
    assert_eq!(skipped(&e), vec![("m".into(), SkipReason::CutsUnclearedLevel)]);
    assert_eq!(e.toolpath.moves, t.moves);
}

#[test]
fn moving_passes_that_do_not_overlap_reorders_them_and_relinks_safely() {
    // Two separate pockets' passes, at the same depth, far apart.
    let mut m = vec![rapid([0.0, 0.0, CLEAR])];
    m.extend(pass_moves([0.0, 0.0], -1.0, vec![line([5.0, 0.0, -1.0])]));
    m.extend(pass_moves([50.0, 0.0], -1.0, vec![line([55.0, 0.0, -1.0])]));
    m.push(rapid([55.0, 0.0, CLEAR]));
    let t = path(m);
    let refs = pass_refs(&t);
    let e = apply(&t, &[edit("m", EditKind::MovePass { pass: refs[1].clone(), before: Some(refs[0].clone()) })], &ctx());
    let r = pass_refs(&e.toolpath);
    assert_eq!(r[0].end[0], 55.0);
    assert_eq!(r[1].end[0], 5.0);
    assert!(!e.added.is_empty(), "{:?}", e.added);
    rapids_stay_up(&e.toolpath);
    // The toolpath still starts and ends at the clearance height.
    assert_eq!(e.toolpath.moves.first().map(|m| m.to[2]), Some(CLEAR));
    assert_eq!(e.toolpath.moves.last().map(|m| m.to[2]), Some(CLEAR));

    // A link raised to a set height, and one below the cut refused.
    let e = apply(&t, &[edit("l", EditKind::Link { after: refs[0].clone(), link: LinkKind::Height { z: 25.0 } })], &ctx());
    assert!(e.toolpath.moves.iter().any(|m| matches!(m.kind, MoveKind::Rapid) && m.to[2] == 25.0));
    let low = apply(&t, &[edit("l", EditKind::Link { after: refs[0].clone(), link: LinkKind::Height { z: -5.0 } })], &ctx());
    assert_eq!(skipped(&low), vec![("l".into(), SkipReason::NotEditableHere)]);
}

#[test]
fn edits_survive_a_small_regeneration_and_are_skipped_by_name_when_their_pass_is_gone() {
    let t = two_levels();
    let refs = pass_refs(&t);
    let del = edit("d", EditKind::DeletePasses { passes: vec![refs[1].clone()] });
    // The same toolpath made again: found at its index.
    assert!(skipped(&apply(&t, std::slice::from_ref(&del), &ctx())).is_empty());
    // A new toolpath with an extra pass first: found by its anchor, not its old index.
    let mut m = vec![rapid([0.0, 0.0, CLEAR])];
    m.extend(pass_moves([0.0, 0.0], -0.5, vec![line([20.0, 0.0, -0.5])]));
    m.extend(t.moves[1..].iter().cloned());
    let t2 = path(m);
    let e = apply(&t2, std::slice::from_ref(&del), &ctx());
    assert!(skipped(&e).is_empty());
    assert_eq!(cut_length_at(&e.toolpath, -2.0), 0.0);
    assert!((cut_length_at(&e.toolpath, -1.0) - 20.0).abs() < 1e-9);
    // Regenerated deeper (-2.5): the pass is gone, the edit is skipped and the toolpath stands.
    let mut m = vec![rapid([0.0, 0.0, CLEAR])];
    m.extend(pass_moves([0.0, 0.0], -1.0, vec![line([20.0, 0.0, -1.0])]));
    m.extend(pass_moves([0.0, 0.0], -2.5, vec![line([20.0, 0.0, -2.5])]));
    let t3 = path(m);
    let e = apply(&t3, &[del], &ctx());
    assert_eq!(skipped(&e), vec![("d".into(), SkipReason::PassNotFound)]);
    assert_eq!(e.toolpath.moves, t3.moves);
    // The skipped edit is shown where its pass was.
    assert_eq!(e.toolpath.findings[0].at, refs[1].start);
}

#[test]
fn two_passes_matching_one_reference_are_never_guessed_between() {
    let t = two_levels();
    let r = pass_refs(&t)[0].clone();
    // Two identical passes, neither at the reference's index.
    let mut m = vec![rapid([0.0, 0.0, CLEAR])];
    m.extend(pass_moves([0.0, 0.0], -3.0, vec![line([20.0, 0.0, -3.0])]));
    m.extend(pass_moves([0.0, 0.0], -1.0, vec![line([20.0, 0.0, -1.0])]));
    m.extend(pass_moves([0.0, 0.0], -1.0, vec![line([20.0, 0.0, -1.0])]));
    let t2 = path(m);
    let e = apply(&t2, &[edit("r", EditKind::Reverse { pass: r })], &ctx());
    assert_eq!(skipped(&e), vec![("r".into(), SkipReason::PassNotFound)]);
}

#[test]
fn drill_cycles_are_kept_or_dropped_whole_and_cannot_be_reversed() {
    let cyc = |x: f64| Move {
        role: solidcraft_cam_model::MoveRole::Auto,
        kind: MoveKind::Cycle { cycle: solidcraft_cam_model::DrillCycle::Drill { dwell_s: 0.0 }, depth: 5.0, retract: RETRACT },
        to: [x, 0.0, 0.0],
        axis: Z,
        feed: 200.0,
    };
    let t =
        path(vec![rapid([0.0, 0.0, CLEAR]), rapid([0.0, 0.0, RETRACT]), cyc(0.0), rapid([10.0, 0.0, RETRACT]), cyc(10.0), rapid([10.0, 0.0, CLEAR])]);
    let e = apply(&t, &[edit("t", trim(rect(5.0, -5.0, 15.0, 5.0), Keep::Inside))], &ctx());
    let holes: Vec<f64> = e.toolpath.moves.iter().filter(|m| matches!(m.kind, MoveKind::Cycle { .. })).map(|m| m.to[0]).collect();
    assert_eq!(holes, vec![10.0]);
    let refs = pass_refs(&t);
    let e = apply(&t, &[edit("r", EditKind::Reverse { pass: refs[0].clone() })], &ctx());
    assert_eq!(skipped(&e), vec![("r".into(), SkipReason::NotEditableHere)]);
}

#[test]
fn a_geometry_boundary_the_caller_could_not_read_is_skipped_by_name() {
    let t = two_levels();
    let e = apply(&t, &[edit("g", trim(Boundary::Geometry { refs: vec!["Body1::Face3".into()] }, Keep::Inside))], &ctx());
    assert_eq!(skipped(&e), vec![("g".into(), SkipReason::BoundaryUnreadable)]);
    // Read by the caller, it trims like a drawn one.
    let c = Context {
        boundaries: vec![("g".into(), vec![vec![BoundarySeg::Arc { center: [20.0, 0.0], radius: 5.0, start: 0.0, sweep: TAU }]])],
        ..ctx()
    };
    let c = Context { ramp_angle: None, ..c };
    let e = apply(&t, &[edit("g", trim(Boundary::Geometry { refs: vec!["Body1::Face3".into()] }, Keep::Outside))], &c);
    assert!(skipped(&e).is_empty());
    assert!((cut_length_at(&e.toolpath, -1.0) - 15.0).abs() < 1e-6);
}

#[test]
fn an_edit_the_caller_found_would_gouge_is_skipped_and_named() {
    let t = two_levels();
    let refs = pass_refs(&t);
    let c = Context { skip: vec![("r".into(), SkipReason::WouldGouge)], ..ctx() };
    let e = apply(&t, &[edit("r", EditKind::Reverse { pass: refs[0].clone() })], &c);
    assert_eq!(skipped(&e), vec![("r".into(), SkipReason::WouldGouge)]);
    assert_eq!(e.toolpath.moves, t.moves);
}

#[test]
fn a_tilted_toolpath_is_not_edited_here() {
    let mut t = two_levels();
    t.moves[3].axis = [0.0, FRAC_PI_2.det_sin(), FRAC_PI_2.det_cos()];
    let e = apply(&t, &[edit("t", trim(rect(5.0, -5.0, 30.0, 5.0), Keep::Inside))], &ctx());
    assert_eq!(skipped(&e), vec![("t".into(), SkipReason::NotEditableHere)]);
}

#[test]
fn hostile_edits_never_panic() {
    let t = two_levels();
    let nan = f64::NAN;
    let bad_ref = PassRef { index: u32::MAX, start: [nan; 3], end: [f64::INFINITY; 3], z: nan, length: -1.0 };
    let kinds = vec![
        trim(Boundary::Drawn { loops: vec![] }, Keep::Inside),
        trim(Boundary::Drawn { loops: vec![vec![BoundarySeg::Arc { center: [nan, 0.0], radius: -1.0, start: nan, sweep: 0.0 }]] }, Keep::Outside),
        trim(Boundary::Drawn { loops: vec![vec![BoundarySeg::Line { a: [0.0, 0.0], b: [0.0, 0.0] }]] }, Keep::Inside),
        EditKind::DeletePasses { passes: vec![bad_ref.clone(); 3] },
        EditKind::DeleteSpan { pass: bad_ref.clone(), from: [nan; 3], to: [0.0; 3] },
        EditKind::Split { pass: pass_refs(&t)[0].clone(), at: [nan; 3] },
        EditKind::Split { pass: pass_refs(&t)[0].clone(), at: [0.0, 0.0, -1.0] },
        EditKind::MovePass { pass: bad_ref.clone(), before: None },
        EditKind::Link { after: pass_refs(&t)[1].clone(), link: LinkKind::StayDown },
        EditKind::Link { after: pass_refs(&t)[0].clone(), link: LinkKind::Height { z: nan } },
    ];
    for (i, k) in kinds.into_iter().enumerate() {
        let e = apply(&t, &[edit(&format!("e{i}"), k)], &ctx());
        assert!(e.toolpath.moves.iter().all(|m| m.to.iter().all(|c| c.is_finite())), "edit {i}: {:?}", e.toolpath.moves);
    }
    let bad_ctx = Context { ramp_feed: nan, stepdown: -1.0, ..ctx() };
    let e = apply(&t, &[edit("x", EditKind::Reverse { pass: pass_refs(&t)[0].clone() })], &bad_ctx);
    assert_eq!(skipped(&e), vec![("x".into(), SkipReason::NotEditableHere)]);
    let _ = apply(&path(vec![]), &[edit("x", EditKind::Reverse { pass: bad_ref })], &ctx());
}

#[test]
fn a_delete_span_takes_out_just_that_stretch() {
    let t = two_levels();
    let refs = pass_refs(&t);
    let e = apply(&t, &[edit("s", EditKind::DeleteSpan { pass: refs[0].clone(), from: [12.0, 0.0, -1.0], to: [4.0, 0.0, -1.0] })], &ctx());
    assert!(skipped(&e).is_empty(), "{:?}", e.toolpath.findings);
    // 8 mm gone at z -1; the piece after it re-enters with a ramp from the top (0) along x 12..20.
    let left: Vec<&Finding> = e.toolpath.findings.iter().filter(|f| matches!(f.kind, FindingKind::EditLeftUncut { .. })).collect();
    assert_eq!(left.len(), 1);
    assert!(matches!(left[0].kind, FindingKind::EditLeftUncut { length, .. } if (length - 8.0).abs() < 1e-9));
    assert!((left[0].at[0] - 8.0).abs() < 1e-9);
    rapids_stay_up(&e.toolpath);
}

/// The height a new entry's ramp starts from: the highest point of the moves at the ramp feed.
fn ramp_tops(t: &Toolpath) -> Vec<f64> {
    let mut at = [0.0; 3];
    let mut tops = Vec::new();
    let mut in_ramp = false;
    for m in &t.moves {
        let ramping = m.feed == 500.0 && matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. });
        if ramping && !in_ramp {
            tops.push(at[2]);
        }
        in_ramp = ramping;
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = m.to;
        }
    }
    tops
}

#[test]
fn a_ramp_starts_at_the_level_above_only_where_that_level_was_cut_first() {
    let t = two_levels();
    let refs = pass_refs(&t);
    let cut = edit("t", trim(rect(5.0, -5.0, 30.0, 5.0), Keep::Inside));
    // Both levels kept over x 5..20: level 2 ramps from -1, level 1 from the top.
    assert_eq!(ramp_tops(&apply(&t, std::slice::from_ref(&cut), &ctx()).toolpath), vec![0.0, -1.0]);
    // Level 1 deleted first: nothing was cut at -1, so level 2's ramp starts at the top.
    let del = edit("d", EditKind::DeletePasses { passes: vec![refs[0].clone()] });
    assert_eq!(ramp_tops(&apply(&t, &[del, cut.clone()], &ctx()).toolpath), vec![0.0]);
    // A trim limited to level 2 leaves level 1 whole, which cuts along level 2's ramp: from -1.
    let low_only = edit("t", EditKind::Trim { boundary: rect(5.0, -5.0, 30.0, 5.0), keep: Keep::Inside, z_min: None, z_max: Some(-1.5) });
    assert_eq!(ramp_tops(&apply(&t, &[low_only], &ctx()).toolpath), vec![-1.0]);
    // Level 1 trimmed to x 12..20 only, level 2 to x 5..20: level 1 is not cut along level 2's
    // ramp (which starts at x = 5), so it starts at the top.
    let upper = edit("u", EditKind::Trim { boundary: rect(12.0, -5.0, 30.0, 5.0), keep: Keep::Inside, z_min: Some(-1.5), z_max: None });
    let e = apply(&t, &[upper, cut], &ctx());
    let tops = ramp_tops(&e.toolpath);
    let pts: Vec<String> = e.toolpath.moves.iter().map(|m| format!("{:?} {:?} {}", m.to, std::mem::discriminant(&m.kind), m.feed)).collect();
    assert_eq!(tops, vec![0.0, 0.0], "{tops:?}\n{}", pts.join("\n"));
}

#[test]
fn after_cutting_is_removed_the_links_below_it_rise_to_the_clearance_height() {
    // Three levels; deleting the middle one rebuilds the link into the lowest at clearance.
    let mut m = vec![rapid([0.0, 0.0, CLEAR])];
    for z in [-1.0, -2.0, -3.0] {
        m.extend(pass_moves([0.0, 0.0], z, vec![line([20.0, 0.0, z])]));
    }
    m.push(rapid([20.0, 0.0, CLEAR]));
    let t = path(m);
    let refs = pass_refs(&t);
    let e = apply(&t, &[edit("d", EditKind::DeletePasses { passes: vec![refs[1].clone()] })], &ctx());
    let m = &e.toolpath.moves;
    // The rapid across into the last level is at the clearance height, not the retract height.
    let across: Vec<f64> =
        m.windows(2).filter(|w| matches!(w[1].kind, MoveKind::Rapid) && (w[0].to[0] - w[1].to[0]).abs() > 1e-9).map(|w| w[1].to[2]).collect();
    assert_eq!(across.last().copied(), Some(CLEAR), "{across:?}");
    // The first level's own link is the strategy's.
    assert_eq!(&m[..3], &t.moves[..3]);
}

#[test]
fn spring_passes_are_named_by_their_place_and_never_guessed_once_it_moves() {
    // A finish pass and its spring pass: the same moves twice.
    let mut m = vec![rapid([0.0, 0.0, CLEAR])];
    m.extend(pass_moves([0.0, 0.0], -1.0, vec![line([20.0, 0.0, -1.0])]));
    m.extend(pass_moves([0.0, 0.0], -1.0, vec![line([20.0, 0.0, -1.0])]));
    let t = path(m);
    let refs = pass_refs(&t);
    assert_eq!(refs[0].length, refs[1].length);
    // At its own index the spring pass is found and deleted.
    let e = apply(&t, &[edit("d", EditKind::DeletePasses { passes: vec![refs[1].clone()] })], &ctx());
    assert!(skipped(&e).is_empty());
    assert_eq!(pass_refs(&e.toolpath).len(), 1);
    // Regenerated with a roughing pass in front, the old index lands on the finish pass, which
    // is the same cut as its spring pass: deleting either one gives the same toolpath.
    let mut m = vec![rapid([0.0, 0.0, CLEAR])];
    m.extend(pass_moves([0.0, 0.0], -0.5, vec![line([20.0, 0.0, -0.5])]));
    m.extend(t.moves[1..].iter().cloned());
    let t2 = path(m);
    let at_old = apply(&t2, &[edit("d", EditKind::DeletePasses { passes: vec![refs[1].clone()] })], &ctx());
    let at_new = apply(&t2, &[edit("d", EditKind::DeletePasses { passes: vec![PassRef { index: 2, ..refs[1].clone() }] })], &ctx());
    assert!(skipped(&at_old).is_empty());
    // The same cuts (only the final lift can differ, as the last pass did or did not go).
    let n = at_old.toolpath.moves.len().min(at_new.toolpath.moves.len()) - 1;
    assert_eq!(at_old.toolpath.moves[..n], at_new.toolpath.moves[..n]);
    // With the index past the end, two passes match the anchor: skipped, never guessed.
    let far = apply(&t2, &[edit("d", EditKind::DeletePasses { passes: vec![PassRef { index: 9, ..refs[1].clone() }] })], &ctx());
    assert_eq!(skipped(&far), vec![("d".into(), SkipReason::PassNotFound)]);
}

#[test]
fn a_later_edit_names_passes_as_the_edited_toolpath_shows_them() {
    let t = two_levels();
    let split = edit("s", EditKind::Split { pass: pass_refs(&t)[1].clone(), at: [8.0, 0.0, -2.0] });
    let after = apply(&t, std::slice::from_ref(&split), &ctx()).toolpath;
    let shown = pass_refs(&after);
    assert_eq!(shown.len(), 3);
    // Delete the second half of the split pass, named from the edited toolpath.
    let del = edit("d", EditKind::DeletePasses { passes: vec![shown[2].clone()] });
    let e = apply(&t, &[split, del], &ctx());
    assert!(skipped(&e).is_empty(), "{:?}", e.toolpath.findings);
    assert_eq!(pass_refs(&e.toolpath).len(), 2);
}

#[test]
fn a_compensated_toolpath_is_not_edited() {
    use solidcraft_cam_model::CompSide;
    // A straight cut with a G41 span around it: an edit could split the span or bend its
    // straight lead-in, so every edit is skipped, named, and the moves are left alone.
    let marker =
        |side| Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Compensation { side }, to: [0.0; 3], axis: [0.0; 3], feed: 0.0 };
    let mut moves = vec![rapid([0.0, 0.0, RETRACT]), plunge([0.0, 0.0, -1.0]), marker(Some(CompSide::Left))];
    moves.extend([line([10.0, 0.0, -1.0]), line([20.0, 0.0, -1.0])]);
    moves.extend([marker(None), rapid([20.0, 0.0, RETRACT])]);
    for profile in [None, Some(moves.clone())] {
        let mut t = path(moves.clone());
        t.control_profile = profile;
        let refs = pass_refs(&t);
        let e = apply(&t, &[edit("r", EditKind::Reverse { pass: refs[0].clone() })], &ctx());
        assert_eq!(e.toolpath.moves, t.moves);
        assert!(e.applied.is_empty());
        assert!(
            matches!(&e.toolpath.findings[..], [Finding { kind: FindingKind::EditSkipped { why: SkipReason::NotEditableHere, .. }, .. }]),
            "{:?}",
            e.toolpath.findings
        );
    }
    // Without the markers the same reverse is applied.
    let plain: Vec<Move> = moves.into_iter().filter(|m| !m.kind.is_marker()).collect();
    let t = path(plain);
    let refs = pass_refs(&t);
    assert_eq!(apply(&t, &[edit("r", EditKind::Reverse { pass: refs[0].clone() })], &ctx()).applied, vec!["r".to_string()]);
}

#[test]
fn each_pass_names_its_moves_for_picking() {
    let cycle = Move {
        role: solidcraft_cam_model::MoveRole::Auto,
        kind: MoveKind::Cycle { cycle: solidcraft_cam_model::DrillCycle::Drill { dwell_s: 0.0 }, depth: 3.0, retract: RETRACT },
        to: [30.0, 0.0, 0.0],
        axis: Z,
        feed: 200.0,
    };
    let t = path(
        [
            vec![rapid([0.0, 0.0, CLEAR])],
            pass_moves([0.0, 0.0], -1.0, vec![line([10.0, 0.0, -1.0])]),
            pass_moves([20.0, 0.0], -1.0, vec![line([25.0, 0.0, -1.0])]),
            vec![cycle],
        ]
        .concat(),
    );
    // Moves: 0 rapid; 1 rapid, 2 plunge, 3 line, 4 rapid; 5 rapid, 6 plunge, 7 line, 8 rapid; 9 cycle.
    let ranges = moves_of_passes(&t);
    assert_eq!(ranges, vec![2..4, 6..8, 9..10]);
    assert_eq!(ranges.len(), pass_refs(&t).len());
}

#[test]
fn a_probing_toolpath_is_never_edited() {
    use solidcraft_cam_model::{ProbeAxis, ProbeCycle};
    // Down to r + R off a face at X0, touch it, back up (cam-model's probe tests).
    let probe = Move {
        role: solidcraft_cam_model::MoveRole::Auto,
        kind: MoveKind::Probe {
            cycle: ProbeCycle::Surface { axis: ProbeAxis::X, target: 0.0 },
            overtravel: 10.16,
            clearance: 5.08,
            stylus_radius: 3.0,
            update: Default::default(),
        },
        to: [-8.08, 0.0, -4.0],
        axis: Z,
        feed: 1016.0,
    };
    let protected = |to: Vec3| Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::ProbeMove, to, axis: Z, feed: 1016.0 };
    let t = path(vec![rapid([-8.08, 0.0, CLEAR]), protected([-8.08, 0.0, -4.0]), probe, protected([-8.08, 0.0, CLEAR])]);
    let refs = pass_refs(&t);
    let kinds: Vec<EditKind> = match refs.first() {
        Some(r) => vec![EditKind::Reverse { pass: r.clone() }, EditKind::DeletePasses { passes: refs.clone() }],
        None => vec![EditKind::DeletePasses { passes: vec![] }],
    };
    for kind in kinds {
        let e = apply(&t, &[edit("p", kind)], &ctx());
        assert_eq!(e.toolpath.moves, t.moves);
        assert!(e.applied.is_empty());
        assert!(
            matches!(&e.toolpath.findings[..], [Finding { kind: FindingKind::EditSkipped { why: SkipReason::NotEditableHere, .. }, .. }]),
            "{:?}",
            e.toolpath.findings
        );
    }
}
