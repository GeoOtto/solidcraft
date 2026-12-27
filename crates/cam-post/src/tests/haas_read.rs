//! The Haas post's programs read back ([`crate::haas::read_back`]): every program posted here
//! reads back to the moves it was posted from, and every expanded cycle follows Haas's cycle
//! pages, worked out by hand.

use solidcraft_cam_model::{DrillCycle, Move, MoveKind, NcFinding, NcMode, NcMotion, NcMotionKind, NcReadBack, Toolpath, WorkOffset};

use super::{IN, UP, arc, cycle, line, p, path, post_probe, probe_at, probe_path, rapid, run, run_winding, spiral, umc, vf2};
use crate::haas::{CYCLE_DELTA_Z_IN, read_back};

/// Lengths are posted to 0.0001 in.
const WORD: f64 = 0.0001 * IN / 2.0 + 1.0e-9;

fn read(machine: &solidcraft_cam_model::Machine, text: &str, paths: &[Toolpath]) -> NcReadBack {
    let ops: Vec<&str> = paths.iter().map(|t| t.operation.as_str()).collect();
    read_back(text, machine, &ops)
}

fn near(a: [f64; 3], b: [f64; 3], tol: f64) -> bool {
    (0..3).all(|k| (a[k] - b[k]).abs() <= tol)
}

/// The motions that move, with X Y Z all known, in order.
fn moving(r: &NcReadBack) -> Vec<(&NcMotion, [f64; 3])> {
    r.motions
        .iter()
        .filter(|m| matches!(m.kind, NcMotionKind::Rapid | NcMotionKind::Linear | NcMotionKind::Arc { .. }) && m.mode != NcMode::Machine)
        .filter_map(|m| m.target.xyz().map(|t| (m, t)))
        .collect()
}

/// Every move end of `tp` (3-axis, no work plane) is a read-back target, in order, in its own
/// operation, and every read-back motion of the operation lies on the toolpath's moves (a
/// straight posted move ends where a toolpath move ends: nothing added between).
#[track_caller]
fn round_trip(r: &NcReadBack, tp: &Toolpath) {
    let ours: Vec<(&NcMotion, [f64; 3])> =
        moving(r).into_iter().filter(|(m, _)| m.section.as_deref() == Some(&*tp.operation.to_uppercase())).collect();
    let tm: Vec<&Move> = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Rapid | MoveKind::Linear | MoveKind::Arc { .. })).collect();
    let ends: Vec<[f64; 3]> = tm.iter().map(|m| m.to).collect();
    let mut k = 0;
    for (m, at) in &ours {
        if k < ends.len() && near(*at, ends[k], WORD) {
            k += 1;
        } else {
            // A posted point between two toolpath ends: an arc cut into pieces, or a rapid's Z
            // and XY in two blocks. It must lie on the move it is part of.
            let on = k > 0 && k < ends.len() && on_move(tm[k], ends[k - 1], *at);
            assert!(on || (k > 0 && near(*at, ends[k - 1], WORD)), "line {} at {at:?} is on no toolpath move (next {:?})", m.line, ends.get(k));
        }
    }
    assert_eq!(k, ends.len(), "only {k} of {} toolpath moves read back:\n{ours:#?}", ends.len());
}

/// Whether `at` is on move `m` from `from`: within the box of a straight move (a rapid may be
/// posted as a dog-leg), or at the arc's radius from its centre in its plane.
fn on_move(m: &Move, from: [f64; 3], at: [f64; 3]) -> bool {
    match m.kind {
        MoveKind::Arc { center, normal, .. } => {
            let d = |q: [f64; 3]| {
                let v = [q[0] - center[0], q[1] - center[1], q[2] - center[2]];
                let along = v[0] * normal[0] + v[1] * normal[1] + v[2] * normal[2];
                ((v[0] * v[0] + v[1] * v[1] + v[2] * v[2]) - along * along).max(0.0).sqrt()
            };
            (d(at) - d(from)).abs() < 2.0 * WORD
        }
        _ => (0..3).all(|k| at[k] >= from[k].min(m.to[k]) - WORD && at[k] <= from[k].max(m.to[k]) + WORD),
    }
}

#[test]
fn a_contour_reads_back_to_its_moves_with_its_modes_feeds_and_arc() {
    let moves = vec![
        rapid(p(0.0, 0.0, 1.0)),
        rapid(p(0.0, 0.0, 0.1)),
        line(p(0.0, 0.0, -0.1), 10.0),
        line(p(1.0, 0.0, -0.1), 20.0),
        arc(p(2.0, 1.0, -0.1), p(1.0, 1.0, -0.1), UP, true, 20.0),
        rapid(p(2.0, 1.0, 1.0)),
    ];
    let tp = path("Contour", "em", 5000.0, moves);
    let text = run(&vf2(), std::slice::from_ref(&tp));
    let r = read(&vf2(), &text, std::slice::from_ref(&tp));
    assert!(r.findings.is_empty(), "{:?}", r.findings);
    round_trip(&r, &tp);
    let kinds: Vec<&NcMotionKind> = r.motions.iter().map(|m| &m.kind).collect();
    assert!(matches!(kinds[0], NcMotionKind::Rapid) && r.motions[0].mode == NcMode::Machine && r.motions[0].target.z == Some(0.0));
    assert_eq!(kinds[1], &NcMotionKind::ToolChange { tool: 1, by_hand: false });
    // `G00 G90 G54 X0. Y0. S5000 M03`: Z is still at machine zero, not known in G54.
    let xy = &r.motions[2];
    assert_eq!((xy.target.x, xy.target.y, xy.target.z), (Some(0.0), Some(0.0), None));
    assert_eq!(xy.mode, NcMode::Work { offset: WorkOffset::Standard { number: 54 } });
    assert!(xy.spindle_on && xy.spindle == 5000.0 && xy.h.is_none());
    // `G43 H1 Z1. M08`, then the feed in, 10 in/min.
    assert_eq!((r.motions[3].h, r.motions[3].target.z), (Some(1), Some(IN)));
    let plunge = r.motions.iter().find(|m| m.kind == NcMotionKind::Linear).unwrap();
    assert!((plunge.feed - 10.0 * IN).abs() < 1e-9 && plunge.section.as_deref() == Some("CONTOUR"));
    let arc = r.motions.iter().find_map(|m| match m.kind {
        NcMotionKind::Arc { center, normal, ccw } => Some((center, normal, ccw)),
        _ => None,
    });
    let (center, normal, ccw) = arc.expect("the arc");
    assert!(near(center, p(1.0, 1.0, -0.1), WORD) && normal == UP && ccw);
    // The end: spindle stop, Z home, program end.
    let n = r.motions.len();
    assert!(matches!(r.motions[n - 3].kind, NcMotionKind::SpindleStop));
    assert!(r.motions[n - 2].mode == NcMode::Machine && r.motions[n - 2].target.z == Some(0.0));
    assert_eq!(r.motions[n - 1].kind, NcMotionKind::ProgramEnd);
}

#[test]
fn every_three_axis_program_reads_back_to_the_moves_it_was_posted_from_in_both_units() {
    // Arcs in all three planes, both ways, a helix, and a mix of feeds.
    let moves = vec![
        rapid(p(0.0, 0.0, 1.0)),
        line(p(0.0, 0.0, 0.0), 5.0),
        arc(p(1.0, 1.0, 0.0), p(1.0, 0.0, 0.0), UP, false, 20.0),
        arc(p(2.0, 1.0, -1.0), p(2.0, 1.0, 0.0), [0.0, 1.0, 0.0], true, 20.0),
        arc(p(2.0, 2.0, 0.0), p(2.0, 1.0, 0.0), [1.0, 0.0, 0.0], false, 20.0),
        // A helix: a half turn about (2, 3) dropping 0.2.
        arc(p(2.0, 4.0, -0.2), p(2.0, 3.0, -0.2), UP, true, 15.0),
        line(p(3.0, 4.0, -0.2), 30.0),
        rapid(p(3.0, 4.0, 1.0)),
    ];
    let tp = path("Shapes", "em", 6000.0, moves);
    for units in [crate::Units::Inch, crate::Units::Millimetre] {
        let options = crate::PostOptions { units, ..crate::PostOptions::default() };
        let text = super::run_with(&vf2(), 55, std::slice::from_ref(&tp), options, None).unwrap();
        let r = read(&vf2(), &text, std::slice::from_ref(&tp));
        assert!(r.findings.is_empty(), "{:?}\n{text}", r.findings);
        round_trip(&r, &tp);
        // Every move is in G55 (the tool change before it is still in the power-on G54).
        assert!(moving(&r).iter().all(|(m, _)| m.mode == NcMode::Work { offset: WorkOffset::Standard { number: 55 } }));
        // Each arc is about the posted plane's normal with the toolpath's centre.
        let arcs: Vec<([f64; 3], [f64; 3], bool)> = r
            .motions
            .iter()
            .filter_map(|m| match m.kind {
                NcMotionKind::Arc { center, normal, ccw } => Some((center, normal, ccw)),
                _ => None,
            })
            .collect();
        let want = [
            (p(1.0, 0.0, 0.0), UP, false),
            (p(2.0, 1.0, 0.0), [0.0, 1.0, 0.0], true),
            (p(2.0, 1.0, 0.0), [1.0, 0.0, 0.0], false),
            (p(2.0, 3.0, 0.0), UP, true),
        ];
        assert_eq!(arcs.len(), want.len(), "{arcs:?}");
        for ((c, n, ccw), (wc, wn, wccw)) in arcs.iter().zip(want) {
            // A helix's centre is at its start's height: the third axis is the move's own.
            assert!(near([c[0], c[1], 0.0], [wc[0], wc[1], 0.0], WORD) || near(*c, wc, WORD), "{c:?} {wc:?}");
            assert!(*n == wn && *ccw == wccw);
        }
    }
}

/// The Z levels (inches) of operation `op`'s motions over (x, y), in order, each with whether it
/// is a feed.
fn hole(r: &NcReadBack, op: &str, x: f64, y: f64) -> Vec<(bool, f64)> {
    let (x, y) = (x * IN, y * IN);
    moving(r)
        .into_iter()
        .filter(|(m, t)| m.section.as_deref() == Some(op) && (t[0] - x).abs() < WORD && (t[1] - y).abs() < WORD)
        .map(|(m, t)| (m.kind == NcMotionKind::Linear, t[2] / IN))
        .collect()
}

#[track_caller]
fn levels(got: &[(bool, f64)], want: &[(bool, f64)]) {
    assert_eq!(got.len(), want.len(), "{got:?}\nwanted {want:?}");
    for (g, w) in got.iter().zip(want) {
        assert!(g.0 == w.0 && (g.1 - w.1).abs() < 1e-9, "{got:?}\nwanted {want:?}");
    }
}

#[test]
fn canned_cycles_expand_hole_by_hole_as_haas_runs_them() {
    // G83: R0.1, Q0.1 to Z-0.5 from the initial level Z0.1 (the G43 line). Each peck feeds 0.1 in
    // deeper; between pecks out to R at rapid and back down to 0.05 in (Setting 22) above the last
    // depth. G98: back to the initial level. Then the same at X1.
    let peck = DrillCycle::Peck { peck: 0.1 * IN };
    let drill = path("Drill", "drill", 2000.0, vec![cycle(p(0.0, 0.0, 0.0), peck, 0.5, 0.1, 5.0), cycle(p(1.0, 0.0, 0.0), peck, 0.5, 0.1, 5.0)]);
    let tap = path("Tap", "tap", 500.0, vec![cycle(p(0.0, 0.0, 0.0), DrillCycle::Tap { rigid: true }, 0.4, 0.2, 1.0)]);
    let bore = path("Bore", "drill", 500.0, vec![cycle(p(2.0, 0.0, 0.0), DrillCycle::Bore { dwell_s: 0.5 }, 0.3, 0.1, 2.0)]);
    let paths = [drill, tap, bore];
    let text = run(&vf2(), &paths);
    let r = read(&vf2(), &text, &paths);
    assert!(r.findings.is_empty(), "{:?}\n{text}", r.findings);
    let d = CYCLE_DELTA_Z_IN;
    // Over the hole at the R plane, the first peck to 0.0, then five more 0.1 deeper each.
    let pecks = |lead: usize| {
        let mut v = vec![(false, 0.1); lead];
        v.extend([(false, 0.1), (false, 0.1), (true, 0.0)]);
        for k in 1..6 {
            let last = 0.1 - 0.1 * f64::from(k);
            v.extend([(false, 0.1), (false, last + d), (true, last - 0.1)]);
        }
        v.push((false, 0.1));
        v
    };
    // The first hole also has the G43 line over it.
    levels(&hole(&r, "DRILL", 0.0, 0.0), &pecks(1));
    levels(&hole(&r, "DRILL", 1.0, 0.0), &pecks(0));
    // G84 at 20 tpi: down and up at the pitch (both feeds), R0.2, started at Z0.2.
    levels(&hole(&r, "TAP", 0.0, 0.0), &[(false, 0.2), (false, 0.2), (false, 0.2), (true, -0.4), (true, 0.2)]);
    let tap_feed = r.motions.iter().filter(|m| m.section.as_deref() == Some("TAP") && m.kind == NcMotionKind::Linear).map(|m| m.feed);
    assert!(tap_feed.into_iter().all(|f| (f - 25.0 * IN).abs() < 1e-9));
    // G89: down, dwell, up at feed.
    levels(&hole(&r, "BORE", 2.0, 0.0), &[(false, 0.1), (false, 0.1), (false, 0.1), (true, -0.3), (true, 0.1)]);
    assert!(r.motions.iter().any(|m| m.kind == NcMotionKind::Dwell { seconds: 0.5 } && m.section.as_deref() == Some("BORE")));
}

/// A tap feeds one pitch a turn at the S the control reads, not at the speed before rounding: at
/// 244.46 rpm the program says S244, so 18 threads an inch feed 244 / 18 = 13.5556 in/min.
#[test]
fn a_taps_feed_comes_from_the_speed_posted_not_the_speed_worked_out() {
    let mut tools = super::tools();
    let posted = |tools: &[solidcraft_cam_model::Tool], rpm: f64, ipm: f64| {
        let tap = path("Tap", "tap", rpm, vec![cycle(p(0.0, 0.0, 0.0), DrillCycle::Tap { rigid: true }, 0.4, 0.2, ipm)]);
        let text = super::run_setup(&vf2(), &super::setup(54), tools, &[tap], super::PostOptions::default(), None).unwrap_or_else(|e| panic!("{e}"));
        let r = read_back(&text, &vf2(), &["Tap"]);
        assert!(r.findings.is_empty(), "{:?}", r.findings);
        let cut: Vec<(f64, f64)> = r.motions.iter().filter(|m| m.kind == NcMotionKind::Linear).map(|m| (m.spindle, m.feed / IN)).collect();
        assert!(!cut.is_empty(), "{text}");
        (text, cut)
    };
    for (tpi, rpm, s, f) in [
        (18.0, 244.46, "S244", "F13.5556"),
        (18.0, 244.5, "S245", "F13.6111"),
        (20.0, 611.2, "S611", "F30.55"),
        (13.0, 305.58, "S306", "F23.5385"),
        (32.0, 1119.9, "S1120", "F35."),
    ] {
        tools[2].thread_pitch = Some(IN / tpi);
        let (text, cut) = posted(&tools, rpm, 1.0);
        let words: Vec<&str> = text.split_whitespace().collect();
        assert!(words.contains(&s) && words.contains(&f), "{tpi} TPI at {rpm} rpm: {text}");
        // Read back: the feed is the speed read over the threads an inch, to the F word's 4 places.
        assert!(cut.iter().all(|(speed, feed)| (feed - speed / tpi).abs() <= 0.5e-4 + 1.0e-9), "{cut:?}");
    }
    // A tap with no pitch of its own keeps the move's feed a turn: 13.5811 in/min at 244.46 rpm.
    tools[2].thread_pitch = None;
    let (text, _) = posted(&tools, 244.46, 244.46 / 18.0);
    assert!(text.split_whitespace().any(|w| w == "F13.5556"), "{text}");
}

#[test]
fn three_plus_two_reads_the_turned_coordinates_under_dwo_with_the_table_angles() {
    let mut tp = path("Side hole", "drill", 3000.0, vec![cycle([0.0; 3], DrillCycle::Drill { dwell_s: 0.0 }, 0.25, 0.1, 5.0)]);
    tp.work_plane = Some((p(1.0, 0.0, -0.5), [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    let text = run(&umc(), std::slice::from_ref(&tp));
    let r = read(&umc(), &text, std::slice::from_ref(&tp));
    assert!(r.findings.is_empty(), "{:?}", r.findings);
    // `G00 G90 G54 B-90. C0.`, then G254: the hole at X0.5 Y0. from Z1.1 to Z0.75 and back.
    let turn = r.motions.iter().find(|m| m.target.b.is_some()).unwrap();
    assert_eq!(turn.mode, NcMode::Work { offset: WorkOffset::Standard { number: 54 } });
    assert!((turn.target.b.unwrap() + std::f64::consts::FRAC_PI_2).abs() < 1e-12 && turn.target.c == Some(0.0));
    let dwo = NcMode::Dwo { offset: WorkOffset::Standard { number: 54 } };
    let drilled: Vec<_> = moving(&r).into_iter().filter(|(m, _)| m.mode == dwo).map(|(m, t)| (m.kind == NcMotionKind::Linear, t)).collect();
    let want =
        [(false, p(0.5, 0.0, 1.1)), (false, p(0.5, 0.0, 1.1)), (false, p(0.5, 0.0, 1.1)), (true, p(0.5, 0.0, 0.75)), (false, p(0.5, 0.0, 1.1))];
    assert_eq!(drilled.len(), want.len(), "{drilled:?}");
    for ((l, t), (wl, wt)) in drilled.iter().zip(want) {
        assert!(*l == wl && near(*t, wt, WORD), "{drilled:?}");
    }
    // G255 ends it: the last B0. C0. is in work coordinates again.
    let last_turn = r.motions.iter().rev().find(|m| m.target.b == Some(0.0) && m.target.c == Some(0.0)).unwrap();
    assert!(matches!(last_turn.mode, NcMode::Work { .. }));
}

#[test]
fn under_tcpc_a_top_feed_line_is_a_rapid_and_the_tip_words_carry_the_angles() {
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let tilt_x = [s, 0.0, s];
    let tilt_y = [0.0, s, s];
    let moves = vec![
        rapid(p(0.0, 0.0, 2.0)),
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to: p(0.0, 0.0, 1.0), axis: tilt_x, feed: 0.0 },
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: p(0.5, 0.0, 1.0), axis: tilt_x, feed: 10.0 * IN },
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: p(0.5, 0.0, 0.5), axis: tilt_y, feed: 10.0 * IN },
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to: p(0.5, 0.0, 2.0), axis: tilt_y, feed: 0.0 },
    ];
    let tp = path("Swarf", "em", 8000.0, moves);
    let text = run(&umc(), std::slice::from_ref(&tp));
    let r = read(&umc(), &text, std::slice::from_ref(&tp));
    assert!(r.findings.is_empty(), "{:?}", r.findings);
    round_trip(&r, &tp);
    let tcpc = NcMode::Tcpc { offset: WorkOffset::Standard { number: 54 } };
    let under: Vec<&NcMotion> = r.motions.iter().filter(|m| m.mode == tcpc).collect();
    let kinds: Vec<bool> = under.iter().map(|m| m.kind == NcMotionKind::Rapid).collect();
    // G00 to Z2., G01 Z1. B-45. at F1000 (a rapid), X0.5 F10., Z0.5 C-90., Z2. F1000. (a rapid).
    assert_eq!(kinds, [true, true, false, false, true], "{under:#?}");
    assert!(under.iter().all(|m| m.h == Some(1)));
    let deg = |v: Option<f64>| v.map(f64::to_degrees);
    assert!((deg(under[1].target.b).unwrap() + 45.0).abs() < 1e-9 && (deg(under[3].target.c).unwrap() + 90.0).abs() < 1e-9);
    // G49 ends TCPC and the length offset.
    let after = r.motions.iter().skip_while(|m| m.mode != tcpc).find(|m| m.mode != tcpc).unwrap();
    assert!(after.h.is_none());
}

#[test]
fn a_wound_c_rewinds_home_with_g28_and_reads_on() {
    let tp = path("Wrap", "em", 8000.0, spiral(5));
    let text = run_winding(std::slice::from_ref(&tp));
    let r = read(&umc(), &text, std::slice::from_ref(&tp));
    assert!(r.findings.is_empty(), "{:?}", r.findings);
    let wound = r.motions.iter().filter_map(|m| m.target.c).fold(0.0f64, f64::min);
    assert!((wound.to_degrees() + 450.0).abs() < 1e-9);
    let home = r.motions.iter().find(|m| matches!(m.kind, NcMotionKind::Home { .. })).unwrap();
    assert_eq!(home.kind, NcMotionKind::Home { axes: vec!['C'] });
    assert_eq!(home.target.c, Some(0.0));
}

#[test]
fn engraved_text_and_probing_cycles_are_read_but_not_followed_and_said_so() {
    let moves = vec![
        rapid(p(2.0, 2.0, 0.1)),
        super::engrave(super::text("MMT 2-18387"), p(2.0, 2.0, 0.0), 0.125, 45.0, 0.005, 0.1, false),
        rapid(p(3.0, 3.0, 0.5)),
    ];
    let tp = path("Engrave", "em", 10_000.0, moves);
    let text = run(&vf2(), std::slice::from_ref(&tp));
    let r = read(&vf2(), &text, std::slice::from_ref(&tp));
    assert_eq!(r.findings.len(), 1, "{:?}", r.findings);
    assert!(matches!(&r.findings[0], NcFinding::NotFollowed { what, .. } if what.contains("G47")));
    let at = r.motions.iter().position(|m| matches!(m.kind, NcMotionKind::Engrave { .. })).unwrap();
    let e = &r.motions[at];
    assert!(
        matches!(e.kind, NcMotionKind::Engrave { start, depth, retract } if near(start, p(2.0, 2.0, 0.1), WORD) && (depth + 0.005 * IN).abs() < WORD && (retract - 0.1 * IN).abs() < WORD)
    );
    assert_eq!(r.findings[0].line(), e.line);
    // After the text X and Y are not known until the program writes them again.
    assert_eq!((e.target.x, e.target.y), (None, None));
    assert_eq!(e.unknown, ['X', 'Y']);
    let next = r.motions[at + 1..].iter().find(|m| m.target.x.is_some()).unwrap();
    assert!(next.unknown.is_empty() && near(next.target.xyz().unwrap_or_default(), p(3.0, 3.0, 0.5), WORD), "{next:?}");

    use solidcraft_cam_model::{ProbeAxis, ProbeCycle};
    let probe = probe_path(
        "Probe top",
        vec![
            rapid(p(1.0, 1.0, 1.0)),
            super::guarded(p(1.0, 1.0, 0.4)),
            probe_at(p(1.0, 1.0, 0.4), ProbeCycle::Surface { axis: ProbeAxis::Z, target: 0.0 }),
            rapid(p(1.0, 1.0, 1.0)),
        ],
    );
    let text = post_probe(55, probe.clone(), crate::PostOptions::default()).unwrap();
    let r = read(&vf2(), &text, std::slice::from_ref(&probe));
    assert_eq!(r.findings.len(), 1, "{:?}", r.findings);
    assert!(matches!(&r.findings[0], NcFinding::NotFollowed { what, .. } if what.contains("P9811")));
    // The protected moves are feed moves at 40 in/min; the cycle ends where it started.
    let protected: Vec<_> = r.motions.iter().filter(|m| m.kind == NcMotionKind::Linear).collect();
    assert_eq!(protected.len(), 2);
    assert!(protected.iter().all(|m| (m.feed - 40.0 * IN).abs() < 1e-9));
    let cyc = r.motions.iter().find(|m| m.kind == NcMotionKind::Probe { program: 9811 }).unwrap();
    assert!(near(cyc.target.xyz().unwrap(), p(1.0, 1.0, 0.4), WORD));
    let moving = r.motions.iter().filter(|m| matches!(m.kind, NcMotionKind::Rapid | NcMotionKind::Linear | NcMotionKind::Probe { .. }));
    assert!(moving.into_iter().all(|m| m.mode == NcMode::Machine || m.mode == NcMode::Work { offset: WorkOffset::Standard { number: 55 } }));
}

#[test]
fn a_block_the_reader_does_not_know_is_named_by_line_and_the_rest_still_reads() {
    let tp = path("Face", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 30.0), line(p(2.0, 0.0, 1.0), 30.0)]);
    let text = run(&vf2(), std::slice::from_ref(&tp));
    let clean = read(&vf2(), &text, std::slice::from_ref(&tp));
    // A circle-milling cycle this post never writes, a macro variable and an M code it doesn't
    // know, each on its own line before the cut.
    let mut lines: Vec<&str> = text.lines().collect();
    let at = lines.iter().position(|l| l.starts_with("G01")).unwrap();
    for bad in ["G12 I0.5 D1", "X#101", "M77"] {
        lines.insert(at, bad);
    }
    let text = lines.join("\n");
    let r = read(&vf2(), &text, std::slice::from_ref(&tp));
    let unread: Vec<usize> = r.findings.iter().map(NcFinding::line).collect();
    assert_eq!(unread, [at + 1, at + 2, at + 3], "{:?}", r.findings);
    assert!(r.findings.iter().all(|f| matches!(f, NcFinding::Unread { .. })));
    assert_eq!(r.motions.len(), clean.motions.len());
    round_trip(&r, &tp);
    // Another program may leave the axes anywhere: the ones not written again after it are not
    // known, not where they were.
    let r = read(&vf2(), &text.replace("M77", "M97 P100"), std::slice::from_ref(&tp));
    assert_eq!(r.motions.len(), clean.motions.len());
    let cut = r.motions.iter().find(|m| m.line > at + 3 && m.kind == NcMotionKind::Linear).unwrap();
    assert_eq!((cut.target.x, cut.target.y, cut.target.z), (Some(IN), None, None));
    assert!(cut.unknown.contains(&'Y') && cut.unknown.contains(&'Z') && !cut.unknown.contains(&'X'), "{:?}", cut.unknown);
}

/// The findings' lines and whys, for the typed-line tests.
fn said(r: &NcReadBack) -> Vec<(usize, String)> {
    r.findings
        .iter()
        .map(|f| match f {
            NcFinding::Unread { line, why, .. } => (*line, why.clone()),
            NcFinding::NotFollowed { line, what } => (*line, what.clone()),
        })
        .collect()
}

#[test]
fn an_incremental_move_from_a_place_not_known_leaves_that_axis_unknown_and_says_so() {
    // After G53 Z0. the work Z is not known; G91 Z-1. then moves Z by an inch from nowhere known.
    let r = read_back("G20\nG90 G00 G54 X0. Y0. Z1.\nG53 Z0.\nG91 G01 Z-1. F10.\nX1.", &vf2(), &[]);
    let after = &r.motions[2];
    assert_eq!((after.line, after.target.z, after.target.x), (4, None, Some(0.0)));
    assert!(after.unknown.contains(&'Z'), "{:?}", after.unknown);
    // The next incremental X knows where X is: no finding; Z stays unknown until written.
    assert!(r.motions[3].unknown.contains(&'Z') && r.motions[3].target.x == Some(IN));
    let s = said(&r);
    assert_eq!(s.len(), 1, "{s:?}");
    assert_eq!(s[0].0, 4);
    assert!(s[0].1.contains("incremental") && s[0].1.contains('Z'), "{s:?}");
    // In absolute the same line is a known place, and nothing is said.
    let r = read_back("G20\nG90 G00 G54 X0. Y0. Z1.\nG53 Z0.\nG01 Z-1. F10.", &vf2(), &[]);
    assert!(r.findings.is_empty() && r.motions[2].target.z == Some(-IN), "{:?}", r.findings);
}

#[test]
fn a_canned_cycle_under_g91_is_named_not_guessed() {
    let base = "G20\nG90 G00 G54 X0. Y0. Z1.\n";
    let r = read_back(&format!("{base}G91 G81 X1. Y0. Z-0.5 R-0.9 F10."), &vf2(), &[]);
    let s = said(&r);
    assert_eq!(s.len(), 1, "{s:?}");
    assert!(s[0].0 == 3 && s[0].1.contains("G91"), "{s:?}");
    assert_eq!(r.motions.len(), 1, "no hole expanded: {:?}", r.motions);
    // The same hole in G90 reads: in to R, down, out.
    let r = read_back(&format!("{base}G81 X1. Y0. Z-0.5 R0.1 F10."), &vf2(), &[]);
    assert!(r.findings.is_empty() && r.motions.len() > 1, "{:?}", r.findings);
}

#[test]
fn a_typed_number_with_no_decimal_point_is_named_not_guessed() {
    let base = "G20\nG90 G00 G54 X0. Y0. Z1.\n";
    for (bad, letter) in [("G01 X1 F10.", 'X'), ("G04 P500", 'P'), ("G01 X1. F10", 'F'), ("G83 X1. Y0. Z-1. R0.1 Q1 F5.", 'Q'), ("G01 Y 2 F10.", 'Y')]
    {
        let r = read_back(&format!("{base}{bad}"), &vf2(), &[]);
        let s = said(&r);
        assert_eq!(s.len(), 1, "{bad}: {s:?}");
        assert!(s[0].0 == 3 && s[0].1.contains(&format!("the {letter} word has no decimal point")), "{bad}: {s:?}");
        assert_eq!(r.motions.len(), 1, "{bad}: nothing read from it");
    }
    // A point anywhere is enough; whole numbers that are numbers (S, H, T, G154 P, G65 P, G47 P)
    // and letters inside comments are left alone.
    for good in ["G01 X1. Y.5 Z-0. F10.", "G04 P0.5", "S5000 M03", "G43 H1 Z1.", "G154 P7 G00 X0. Y0.", "G65 P9832", "G00 X1. (X1 Y2)", "T2 M06"] {
        let r = read_back(&format!("{base}{good}"), &vf2(), &[]);
        assert!(r.findings.is_empty(), "{good}: {:?}", r.findings);
    }
}

#[test]
fn units_never_stated_are_read_as_inch_and_said_once() {
    let r = read_back("G90 G00 G54 X1. Y0. Z1.\nG01 X2. F10.", &vf2(), &[]);
    let s = said(&r);
    assert_eq!(s.len(), 1, "{s:?}");
    assert!(s[0].0 == 1 && s[0].1.contains("units not stated") && s[0].1.contains("Setting 9"), "{s:?}");
    assert_eq!(r.motions[1].target.x, Some(2.0 * IN));
    // Stated either way, nothing is said.
    for units in ["G20", "G21"] {
        let r = read_back(&format!("{units}\nG90 G00 G54 X1. Y0. Z1."), &vf2(), &[]);
        assert!(r.findings.is_empty(), "{units}: {:?}", r.findings);
    }
}

#[test]
fn a_hand_loaded_tool_is_read_from_its_comment() {
    let mut t = super::tools();
    let mut big = super::tool("big", 9, solidcraft_cam_model::ToolKind::FaceMill, 4.0 * IN, "4IN FACE MILL");
    big.manual_tool_change = true;
    t.push(big);
    let face = path("Face", "big", 1000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 10.0)]);
    let m = vf2();
    let s = super::setup(54);
    let text = super::run_setup(&m, &s, &t, std::slice::from_ref(&face), crate::PostOptions::default(), None).unwrap();
    let r = read(&m, &text, std::slice::from_ref(&face));
    assert!(r.findings.is_empty(), "{:?}\n{text}", r.findings);
    let change = r.motions.iter().find(|m| matches!(m.kind, NcMotionKind::ToolChange { .. })).unwrap();
    assert_eq!(change.kind, NcMotionKind::ToolChange { tool: 9, by_hand: true });
    assert!(r.motions.iter().filter(|m| m.kind == NcMotionKind::Linear).all(|m| m.tool == Some(9)));
}

#[test]
fn hostile_programs_never_panic() {
    let m = umc();
    let texts = [
        "",
        "%\n%",
        "G01 X",
        "G02 X1. Y1. I0.5",
        "G83 X1. Y1. Z-1. R0.1",
        "G83 X1. Y1. Z-1. R0.1 Q0.",
        "G81 X0 Y0 Z1. R0.",
        "(((",
        "G154 P0",
        "G154 P1e9",
        "G43",
        "M06",
        "G91 G28",
        "G90 G28 Z0.",
        "G47 X1.",
        "G65",
        "G65 P1",
        "X1e308 Y-1e308 Z1e308 B1e308 C1e308",
        "G00 X0. Y0. Z0.\nG83 Z-1e9 R0. Q1e-300 X0. Y0.",
        "N1 N2 G00",
        "G00 X1. X2.",
        "GG00",
        "G-1",
        "M-1",
        "G1.5 X1.",
    ];
    for t in texts {
        let r = read_back(t, &m, &["A"]);
        let _ = (r.motions.len(), r.findings.len());
    }
}

#[test]
fn a_program_turned_by_a_probed_angle_reads_unturned_and_says_how_far_it_may_turn() {
    use solidcraft_cam_model::AngleUse;
    let paths = [super::angle_probe("Probe angle", 2.0, AngleUse::Rotate), super::face("Face A")];
    let (text, _) = super::run_warned(&vf2(), &super::setup(54), &super::probe_tools(), &paths, crate::PostOptions::default(), None).unwrap();
    let r = read(&vf2(), &text, &paths);
    let lines: Vec<&str> = text.lines().collect();
    let line_of = |l: &str| lines.iter().position(|x| x.starts_with(l)).map_or(0, |i| i + 1);
    // The angle cycle, the guard and the turn are each said; nothing is unread.
    let got: Vec<(usize, String)> = r
        .findings
        .iter()
        .map(|f| match f {
            NcFinding::NotFollowed { line, what } => (*line, what.clone()),
            NcFinding::Unread { line, text, why } => panic!("line {line} unread: {text}: {why}"),
        })
        .collect();
    assert_eq!(got.iter().map(|(l, _)| *l).collect::<Vec<_>>(), [line_of("G65 P9843"), line_of("IF[ABS[#520]"), line_of("G68")], "{got:?}\n{text}");
    assert!(got[0].1.contains("P9843"), "{got:?}");
    assert!(got[1].1.contains("read as passing"), "{got:?}");
    assert_eq!(
        got[2].1,
        "G68 turns the moves after it by the angle probed at the machine, up to 0.5 degrees (the check before it) until G69: they are read unturned"
    );
    let cyc = r.motions.iter().find(|m| m.kind == NcMotionKind::Probe { program: 9843 });
    assert!(cyc.is_some(), "{:?}", r.motions);
    // The face reads back to its own moves, unturned.
    round_trip(&r, &paths[1]);
}

#[test]
fn a_typed_g68_with_a_number_or_a_move_in_it_is_unread_and_its_moves_left_out() {
    let tp = path("Face", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 30.0)]);
    let text = run(&vf2(), std::slice::from_ref(&tp));
    for turn in ["N50 G68 X0. Y0. R1.5", "G68 X0. Y0. Z1. R1.5"] {
        let mut lines: Vec<&str> = text.lines().collect();
        let at = lines.iter().position(|l| l.starts_with("G01")).unwrap();
        lines.insert(at, turn);
        lines.insert(at + 2, "G69");
        lines.insert(at + 3, "G01 X2. F30.");
        let r = read(&vf2(), &lines.join("\n"), std::slice::from_ref(&tp));
        assert!(
            matches!(&r.findings[..], [NcFinding::Unread { line, why, .. }] if *line == at + 1 && why.contains("not checked")),
            "{turn}: {:?}",
            r.findings
        );
        // The move under the turn has X and Y unknown; the move after G69 names X again.
        let under = r.motions.iter().find(|m| m.line == at + 2).unwrap();
        assert!(under.unknown.contains(&'X') && under.unknown.contains(&'Y'), "{turn}: {under:?}");
        let after = r.motions.iter().find(|m| m.line == at + 4).unwrap();
        assert!(!after.unknown.contains(&'X') && after.unknown.contains(&'Y'), "{turn}: {after:?}");
    }
}

#[test]
fn a_g68_by_a_variable_is_followed_only_after_a_check_on_that_same_variable() {
    let tp = path("Face", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 30.0)]);
    let text = run(&vf2(), std::slice::from_ref(&tp));
    let with = |extra: &[&str]| {
        let mut lines: Vec<&str> = text.lines().collect();
        let at = lines.iter().position(|l| l.starts_with("G01")).unwrap();
        for (i, l) in extra.iter().enumerate() {
            lines.insert(at + i, l);
        }
        (at, read(&vf2(), &lines.join("\n"), std::slice::from_ref(&tp)))
    };
    // No check at all.
    let (at, r) = with(&["G68 X0. Y0. R#521"]);
    assert!(matches!(&r.findings[..], [NcFinding::Unread { line, .. }] if *line == at + 1), "{:?}", r.findings);
    // A check on a different variable gives no limit to this one.
    let (at, r) = with(&["IF[ABS[#520]GT0.5]#3000=2(ANGLE OUT OF TOLERANCE)", "G68 X0. Y0. R#521"]);
    assert!(matches!(&r.findings[..], [NcFinding::NotFollowed { .. }, NcFinding::Unread { line, .. }] if *line == at + 2), "{:?}", r.findings);
    // A check that no longer holds: the variable is set again after it.
    let (at, r) = with(&["IF[ABS[#520]GT1.]#3000=2(ANGLE OUT OF TOLERANCE)", "N40 #520=45.", "G68 X0. Y0. R#520"]);
    assert!(matches!(&r.findings[..], [NcFinding::NotFollowed { .. }, NcFinding::Unread { line, .. }] if *line == at + 3), "{:?}", r.findings);
    // The check on the turn's own variable.
    let (_, r) = with(&["IF[ABS[#521]GT0.5]#3000=2(ANGLE OUT OF TOLERANCE)", "G68 X0. Y0. R#521"]);
    assert!(
        matches!(&r.findings[..], [NcFinding::NotFollowed { .. }, NcFinding::NotFollowed { what, .. }] if what.contains("up to 0.5 degrees")),
        "{:?}",
        r.findings
    );
}

#[test]
fn only_an_if_that_raises_an_alarm_is_read_as_passing() {
    let tp = path("Face", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 30.0)]);
    let text = run(&vf2(), std::slice::from_ref(&tp));
    let mut lines: Vec<&str> = text.lines().collect();
    let at = lines.iter().position(|l| l.starts_with("G01")).unwrap();
    lines.insert(at, "N60 IF[#100GT1.]#3000=3(STOP)");
    lines.insert(at + 1, "IF[#1GT0]GOTO10");
    lines.insert(at + 2, "IF[[#1+#2]GT0]#5=1");
    let r = read(&vf2(), &lines.join("\n"), std::slice::from_ref(&tp));
    assert!(
        matches!(&r.findings[..], [
            NcFinding::NotFollowed { line: a, what },
            NcFinding::Unread { line: b, .. },
            NcFinding::Unread { line: c, .. },
        ] if *a == at + 1 && what.contains("IF") && *b == at + 2 && *c == at + 3),
        "{:?}",
        r.findings
    );
}

/// `tp` turned about Z through the work offset's origin by `deg` (counter-clockwise from +Z).
fn turned_about_z(tp: &Toolpath, deg: f64) -> Toolpath {
    let (s, c) = deg.to_radians().sin_cos();
    let q = |v: [f64; 3]| [c * v[0] - s * v[1], s * v[0] + c * v[1], v[2]];
    let mut t = tp.clone();
    for m in &mut t.moves {
        m.to = q(m.to);
        if let MoveKind::Arc { center, normal, .. } = &mut m.kind {
            *center = q(*center);
            *normal = q(*normal);
        }
    }
    t
}

#[test]
fn a_program_turned_by_a_probed_angle_reads_turned_when_the_angle_is_given() {
    use solidcraft_cam_model::AngleUse;
    let contour = path(
        "Contour B",
        "em",
        5000.0,
        vec![
            rapid(p(1.0, 0.5, 1.0)),
            rapid(p(1.0, 0.5, 0.1)),
            line(p(1.0, 0.5, -0.1), 10.0),
            line(p(2.0, 0.5, -0.1), 20.0),
            arc(p(3.0, 1.5, -0.1), p(2.0, 1.5, -0.1), UP, true, 20.0),
            rapid(p(3.0, 1.5, 1.0)),
        ],
    );
    let paths = [super::angle_probe("Probe angle", 2.0, AngleUse::Rotate), super::face("Face A"), contour];
    let (text, _) = super::run_warned(&vf2(), &super::setup(54), &super::probe_tools(), &paths, crate::PostOptions::default(), None).unwrap();
    let ops: Vec<&str> = paths.iter().map(|t| t.operation.as_str()).collect();
    // Within the check's 0.5 degrees: the ops after G68 read turned about the WCS origin, the
    // way the control turns them (+R counter-clockwise), arcs with them.
    for deg in [0.3, -0.45] {
        let r = crate::haas::read_back_probed(&text, &vf2(), &ops, &[(520, deg)]);
        assert!(!r.findings.iter().any(|f| matches!(f, NcFinding::Unread { .. })), "{deg}: {:?}", r.findings);
        assert!(
            r.findings.iter().any(|f| matches!(f, NcFinding::NotFollowed { what, .. } if what.contains(&format!("taken here as {deg} degrees"))))
        );
        round_trip(&r, &turned_about_z(&paths[1], deg));
        round_trip(&r, &turned_about_z(&paths[2], deg));
        let arc = r.motions.iter().find(|m| matches!(m.kind, NcMotionKind::Arc { .. })).unwrap();
        let want = turned_about_z(&paths[2], deg).moves[4].kind.clone();
        match (&arc.kind, want) {
            (NcMotionKind::Arc { center, .. }, MoveKind::Arc { center: c, .. }) => assert!(near(*center, c, WORD), "{deg}: {center:?} {c:?}"),
            (got, want) => panic!("{got:?} {want:?}"),
        }
        // The probing cycle itself is never turned (G69 is in force for it).
        let probe = r.motions.iter().find(|m| m.kind == NcMotionKind::Probe { program: 9843 }).unwrap();
        let plain = read(&vf2(), &text, &paths);
        let probe0 = plain.motions.iter().find(|m| m.kind == NcMotionKind::Probe { program: 9843 }).unwrap();
        assert_eq!(probe.target, probe0.target);
    }
    // A variable not given reads unturned, as before.
    let r = crate::haas::read_back_probed(&text, &vf2(), &ops, &[(521, 0.3)]);
    round_trip(&r, &paths[1]);
    // Past the check: the control stops at its alarm, so what follows is not known.
    let r = crate::haas::read_back_probed(&text, &vf2(), &ops, &[(520, 0.6)]);
    assert!(
        r.findings.iter().any(|f| matches!(f, NcFinding::Unread { why, .. } if why.contains("#3000 alarm") && why.contains("0.6 degrees"))),
        "{:?}",
        r.findings
    );
    let face = r.motions.iter().find(|m| m.section.as_deref() == Some("FACE A") && matches!(m.kind, NcMotionKind::Linear)).unwrap();
    assert!(face.unknown.contains(&'X') && face.unknown.contains(&'Y'), "{face:?}");
}

/// The program's length step is the control's for its units: 0.0001 in for the post's inch
/// program, 0.001 mm once G21 is read, whatever places the words happen to have.
#[test]
fn the_length_step_follows_the_programs_units() {
    let tp = path("Face", "em", 5000.0, vec![rapid(p(0.0, 0.0, 1.0)), line(p(1.0, 0.0, 1.0), 30.0)]);
    let posted = read(&vf2(), &run(&vf2(), std::slice::from_ref(&tp)), std::slice::from_ref(&tp));
    assert!((posted.resolution - 0.00254).abs() < 1e-12, "{}", posted.resolution);
    let metric = read(&vf2(), "G21\nG00 G90 G54 X1.5 Y2.125\nG01 Z-1. F100.", &[]);
    assert!((metric.resolution - 0.001).abs() < 1e-12, "{}", metric.resolution);
}

#[test]
fn cutter_comp_down_a_helix_reads_back_to_the_moves() {
    let mut tp = path("Contour", "em", 5000.0, super::comped_bore(true, true));
    let text = super::post_comp(solidcraft_cam_model::Compensation::Wear, tp.clone(), &vf2(), crate::PostOptions::default()).unwrap();
    // The program names the operation, not its id.
    tp.operation = "Contour name".into();
    let posted = |text: &str| crate::haas::read_back_posted(text, &vf2(), &[("Contour name", solidcraft_cam_model::Compensation::Wear)]);
    let r = posted(&text);
    assert!(r.findings.is_empty(), "{:?}", r.findings);
    round_trip(&r, &tp);
    // The arcs go down as the toolpath's do.
    let depths: Vec<Option<f64>> = r.motions.iter().filter(|m| matches!(m.kind, NcMotionKind::Arc { .. })).map(|m| m.target.z).collect();
    assert_eq!(depths.len(), 4);
    for (z, inch) in depths.into_iter().zip([-0.05, -0.1, -0.1, -0.1]) {
        assert!((z.unwrap() - inch * IN).abs() < WORD);
    }
    // G41 with no D names no offset: unread.
    let bare = text.replace(" D1", "");
    assert!(posted(&bare).findings.iter().any(|f| matches!(f, NcFinding::Unread { why, .. } if why.contains("no D word"))));
}

/// Angle plan step 6: the post's `G10 L2 P1 G91 C#521` after its check (and `C-#521` taking it
/// back off) reads as a named NotFollowed (the moves keep C as written), `G91` stays in force until the post's `G90`, and
/// the face after it reads back. A G10 with no check before it, or setting more than C, is
/// unread.
#[test]
fn an_angle_added_to_the_work_offsets_c_is_named_and_the_moves_after_it_read_back() {
    use solidcraft_cam_model::AngleUse;
    let paths = [super::angle_probe("Probe angle", 2.0, AngleUse::TurnC), super::face("Face A")];
    let (text, _) = super::run_warned(&umc(), &super::setup(54), &super::probe_tools(), &paths, crate::PostOptions::default(), None).unwrap();
    let r = read(&umc(), &text, &paths);
    assert!(!r.findings.iter().any(|f| matches!(f, NcFinding::Unread { .. })), "{:?}", r.findings);
    assert!(
        r.findings
            .iter()
            .any(|f| matches!(f, NcFinding::NotFollowed { what, .. } if what.contains("work offset's C") && what.contains("up to 0.5 degrees"))),
        "{:?}",
        r.findings
    );
    assert!(r.findings.iter().any(|f| matches!(f, NcFinding::NotFollowed { what, .. } if what.contains("back off"))), "{:?}", r.findings);
    round_trip(&r, &paths[1]);
    // No check before it, or an X in it: unread.
    for (from, to) in [
        ("IF[ABS[#189-90.]GT0.5]#3000=2(ANGLE OUT OF TOLERANCE)", "(NO CHECK)"),
        ("#521=[#189-90.]", "#521=[#189-91.]"),
        ("G10 L2 P1 G91 C#521", "G10 L2 P1 G91 X1. C#521"),
    ] {
        let changed = text.replacen(from, to, 1);
        let r = read(&umc(), &changed, &paths);
        assert!(
            r.findings.iter().any(|f| matches!(f, NcFinding::Unread { text, why, .. } if text.starts_with("G10") && why.contains("G10"))),
            "{from}: {:?}",
            r.findings
        );
    }
}

#[test]
fn two_operations_of_one_name_in_a_row_are_two_starts() {
    let m = vf2();
    let text = "%\nO00001\nG20 G90 G54\n(FACE)\nG00 X0. Y0.\n(DRILL)\nG00 X1.\n(DRILL)\nG00 X2.\nM30\n%\n";
    let r = crate::haas::read_back(text, &m, &["Face", "Drill", "Drill"]);
    let starts: Vec<(usize, &str)> = r.sections.iter().map(|s| (s.line, s.name.as_str())).collect();
    assert_eq!(starts, [(4, "FACE"), (6, "DRILL"), (8, "DRILL")]);
}

#[test]
fn a_rotary_lost_on_a_line_not_read_is_known_again_once_it_is_sent_home() {
    let r = read_back("G20\nG90 G54 G00 X0. Y0. B0. C0.\nM98 P1000\nG00 X1.\nG91 G28 B0 C0\nG90 X2.", &umc(), &[]);
    let on = |line: usize| r.motions.iter().find(|m| m.line == line).unwrap();
    assert!(on(4).unknown.contains(&'B') && on(4).unknown.contains(&'C') && on(4).target.b.is_none(), "{:?}", on(4));
    assert!(!on(6).unknown.contains(&'B') && !on(6).unknown.contains(&'C'), "{:?}", on(6));
    assert_eq!((on(6).target.b, on(6).target.c), (Some(0.0), Some(0.0)));
}

/// Threads of two starts under Wear read back to the toolpath's moves, and `G40` stands before
/// every move that leaves the hole.
#[test]
fn a_compensated_thread_reads_back_and_g40_stands_before_every_lift() {
    use solidcraft_cam_model::Compensation;
    let mut moves = super::comped_thread(0.04);
    moves.extend(super::comped_thread(0.04).into_iter().skip(1));
    let mut tp = path("Contour", "em", 5000.0, moves);
    let mut s = super::setup(54);
    s.operations = vec![super::operation("Contour", Compensation::Wear)];
    let (text, _) =
        super::run_warned(&vf2(), &s, &super::thread_mill_tools(), std::slice::from_ref(&tp), crate::PostOptions::default(), None).unwrap();
    let mut on = false;
    let mut seen = 0;
    for line in text.lines() {
        if line.contains("G41") {
            assert!(!on, "{text}");
            (on, seen) = (true, seen + 1);
        } else if line.contains("G01 G40") {
            on = false;
        }
        assert!(!(on && line.starts_with("G00")), "a rapid under G41: {line}\n{text}");
    }
    assert!(!on && seen == 2, "{text}");
    tp.operation = "Contour name".into();
    let r = crate::haas::read_back_posted(&text, &vf2(), &[("Contour name", Compensation::Wear)]);
    assert!(r.findings.is_empty(), "{:?}", r.findings);
    round_trip(&r, &tp);
}
