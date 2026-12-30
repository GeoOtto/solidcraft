//! The program read back and cut ([`solidcraft_cam_sim::machine::program_moves`]) beside the
//! toolpaths it was posted from: the stock comes out the same, but for what the control really
//! does otherwise.

use cad_geom::det::DetMath;
use solidcraft_cam_model::{DrillCycle, Move, NcReadBack, RapidMode, Toolpath, WorkOffset};
use solidcraft_cam_sim::machine::{program_moves, program_moves_on};
use solidcraft_cam_sim::{DexelStock, EventKind, SimEvent, SimOptions, simulate};

use super::{IN, UP, arc, cycle, line, p, path, rapid, tools, vf2};
use crate::PostOptions;
use crate::haas::read_back;

const CELL: f64 = 0.5;

fn block() -> DexelStock {
    DexelStock::boxed([-0.5 * IN, -0.5 * IN, -IN], [3.5 * IN, 4.5 * IN, 0.0], CELL).unwrap()
}

/// Cuts `paths` out of a fresh block, in order.
fn cut<'a>(paths: impl IntoIterator<Item = (&'a Toolpath, u32)>) -> (DexelStock, Vec<SimEvent>) {
    let mut stock = block();
    let mut events = Vec::new();
    for (tp, tool) in paths {
        let tool = tools().into_iter().find(|t| t.number == tool).unwrap();
        let report = simulate(tp, &tool, &mut stock, &SimOptions::default()).unwrap();
        assert!(report.left_out.is_empty(), "{:?}", report.left_out);
        events.extend(report.events);
    }
    (stock, events)
}

/// The stretches of a program as toolpaths, each with its tool's number.
fn played(read: &NcReadBack) -> Vec<(Toolpath, u32)> {
    let m = program_moves(read, RapidMode::PerAxis);
    assert!(m.not_followed.is_empty(), "{:?}", m.not_followed);
    m.runs
        .into_iter()
        .map(|r| {
            assert_eq!(r.offset, WorkOffset::Standard { number: 54 });
            assert_eq!(r.moves.len(), r.lines.len());
            assert!(r.lines.windows(2).all(|w| w[0] <= w[1]), "{:?}", r.lines);
            (path("played", "", 0.0, r.moves), r.tool)
        })
        .collect()
}

fn program(paths: &[Toolpath]) -> NcReadBack {
    let text = super::run_with(&vf2(), 54, paths, PostOptions::default(), None).unwrap();
    let ops: Vec<&str> = paths.iter().map(|t| t.operation.as_str()).collect();
    let r = read_back(&text, &vf2(), &ops);
    assert!(r.findings.is_empty(), "{:?}\n{text}", r.findings);
    r
}

/// How many columns' tops are farther apart than a posted word's rounding, and the farthest (mm).
fn apart(a: &DexelStock, b: &DexelStock) -> (usize, f64) {
    let top = |v: Option<f64>| v.unwrap_or(-IN);
    let gaps: Vec<f64> = a.heights().into_iter().zip(b.heights()).map(|(a, b)| (top(a) - top(b)).abs()).filter(|g| *g > 0.005).collect();
    (gaps.len(), gaps.iter().copied().fold(0.0, f64::max))
}

#[test]
fn the_program_cuts_the_stock_its_toolpaths_cut() {
    let shapes = path(
        "Shapes",
        "em",
        6000.0,
        vec![
            rapid(p(0.0, 0.0, 1.0)),
            line(p(0.0, 0.0, -0.1), 5.0),
            arc(p(1.0, 1.0, -0.1), p(1.0, 0.0, -0.1), UP, false, 20.0),
            line(p(2.0, 2.0, -0.1), 30.0),
            // A half turn about (2, 3), dropping 0.2.
            arc(p(2.0, 4.0, -0.3), p(2.0, 3.0, -0.3), UP, true, 15.0),
            line(p(3.0, 4.0, -0.3), 30.0),
            rapid(p(3.0, 4.0, 1.0)),
        ],
    );
    let hole = |x: f64, y: f64, c: DrillCycle| cycle(p(x, y, 0.0), c, 0.6, 0.1, 8.0);
    let holes = path(
        "Holes",
        "drill",
        3000.0,
        vec![
            rapid(p(3.0, 0.5, 1.0)),
            hole(3.0, 0.5, DrillCycle::Peck { peck: 0.2 * IN }),
            hole(3.0, 1.5, DrillCycle::Peck { peck: 0.2 * IN }),
            hole(0.0, 3.5, DrillCycle::Drill { dwell_s: 0.0 }),
            rapid(p(0.0, 3.5, 1.0)),
        ],
    );
    let read = program(&[shapes.clone(), holes.clone()]);
    let runs = played(&read);
    assert_eq!(runs.iter().map(|r| r.1).collect::<Vec<_>>(), [1, 2]);
    // Every peck is a stroke of its own in the program.
    assert!(runs[1].0.moves.len() > holes.moves.len() + 8, "{}", runs[1].0.moves.len());
    let (a, ea) = cut([(&shapes, 1), (&holes, 2)]);
    let (b, eb) = cut(runs.iter().map(|(t, n)| (t, *n)));
    assert!(ea.is_empty() && eb.is_empty(), "{ea:?} {eb:?}");
    assert!(a.volume() < block().volume() - 1000.0);
    // Only a column a wall passes within a word's rounding of can be cut in one and not the other.
    let (n, most) = apart(&a, &b);
    assert!(n <= 4, "{n} columns differ, by up to {most} mm");
}

#[test]
fn a_rapid_through_the_stock_is_a_hit_in_the_program_where_the_axes_really_run() {
    // In X and Y at once, 0.1 down in the block: the toolpath goes straight; the control runs X and
    // Y at one rate until Y is there, then X alone.
    let clear = [line(p(-0.2, -0.2, -0.1), 20.0), line(p(-0.2, 2.0, -0.1), 20.0), line(p(0.3, 2.0, -0.1), 20.0)];
    let mut moves = vec![rapid(p(-0.2, -0.2, 1.0))];
    moves.extend(clear);
    moves.extend([rapid(p(3.0, 0.0, -0.1)), rapid(p(3.0, 0.0, 1.0))]);
    let tp = path("Low", "em", 6000.0, moves);
    let read = program(std::slice::from_ref(&tp));
    let runs = played(&read);
    let hits = |e: Vec<SimEvent>| -> Vec<usize> {
        let mut at: Vec<usize> = e.iter().filter(|e| matches!(e.kind, EventKind::RapidIntoStock { .. })).map(|e| e.move_index).collect();
        at.dedup();
        at
    };
    let ends = |run: &Toolpath, hits: &[usize]| -> Vec<[f64; 2]> {
        hits.iter().map(|&i| [0, 1].map(|k| (run.moves[i].to[k] / IN * 1e3).round() / 1e3)).collect()
    };
    // The rapid itself, and the lift out of the block it left the tool in.
    let straight = hits(cut([(&tp, 1)]).1);
    assert_eq!(ends(&tp, &straight), [[3.0, 0.0], [3.0, 0.0]]);
    let run = hits(cut(runs.iter().map(|(t, n)| (t, *n))).1);
    assert_eq!(ends(&runs[0].0, &run), [[2.3, 0.0], [3.0, 0.0], [3.0, 0.0]]);
    // The rapid's two are on one program line.
    let lines = &program_moves(&read, RapidMode::PerAxis).runs[0].lines;
    assert_eq!(lines[run[0]], lines[run[1]]);
}

/// 4,000 short lines over a wavy floor.
#[test]
fn a_long_program_of_short_lines_cuts_like_its_toolpath() {
    let mut moves: Vec<Move> = vec![rapid(p(0.0, 0.0, 1.0))];
    for row in 0..40 {
        for k in 0..100 {
            let x = if row % 2 == 0 { f64::from(k) } else { f64::from(99 - k) } * 0.03;
            moves.push(line(p(x, f64::from(row) * 0.1, -0.2 + 0.1 * (x * 3.0).det_sin()), 100.0));
        }
    }
    moves.push(rapid(p(0.0, 3.9, 1.0)));
    let tp = path("Finish", "em", 8000.0, moves);
    let read = program(std::slice::from_ref(&tp));
    let runs = played(&read);
    let (a, _) = cut([(&tp, 1)]);
    let (b, _) = cut(runs.iter().map(|(t, n)| (t, *n)));
    let (n, most) = apart(&a, &b);
    assert!(n <= 40, "{n} columns differ, by up to {most} mm");
}

/// Hand-typed lines after which an axis is not where the program last wrote it: the cut after
/// each is listed, and no stretch has a move to the old place.
#[test]
fn a_cut_from_a_place_the_program_does_not_give_is_listed_and_never_cut_at_the_old_place() {
    let head = "G20\n(CUT)\nT1 M06\nG90 G54 G00 X0. Y0.\nG43 H1 Z.1\nG01 Z-.1 F10.\n";
    let moves = |typed: &str| {
        let read = read_back(&format!("{head}{typed}"), &vf2(), &["CUT"]);
        let m = program_moves(&read, RapidMode::PerAxis);
        let ends: Vec<[f64; 3]> = m.runs.iter().flat_map(|r| r.moves.iter().map(|m| m.to.map(|v| (v / IN * 1e3).round() / 1e3))).collect();
        (ends, m.not_followed.iter().flat_map(|n| n.from..=n.to).collect::<Vec<usize>>())
    };
    let before = [[0.0, 0.0, 0.1], [0.0, 0.0, -0.1]];
    // Followed, to see the rest are not.
    let (ends, list) = moves("G01 X3.\n");
    assert!(ends.len() == 3 && ends[2] == [3.0, 0.0, -0.1] && list.is_empty(), "{ends:?} {list:?}");
    for typed in [
        // An arc by R is not read, and Y is not known after it.
        "G02 X2. Y2. R1.\nG01 X3.\n",
        // By a variable, and in an expression.
        "G01 Y#101\nX3.\n",
        "G01 Y[1.+#101]\nX3.\n",
        // Another program.
        "M98 P1000\nG01 X3.\n",
        "G65 P9999\nG01 X3.\n",
        // Home, by a line that is not read.
        "G28\nG01 X3.\n",
        "G91 G30 Z0.\nG90 G01 X3.\n",
        // Another line of the program.
        "IF[#1EQ2] GOTO 100\nG01 X3.\n",
        "WHILE[#1LT2] DO1\nG01 X3.\n",
        // Another work offset, another tool length, none: where the tool is was written in the old.
        "G55\nG01 X3.\n",
        "G154 P2\nG01 X3.\n",
        "G43 H2\nG01 X3.\n",
        "G49\nG01 X3.\n",
    ] {
        let (ends, list) = moves(typed);
        assert_eq!(ends, before, "{typed}");
        assert!(list.contains(&8), "{typed}: {list:?}");
    }
    // Every axis written again is known again; the same offset and length written again lose
    // nothing.
    let (ends, _) = moves("G02 X2. Y2. R1.\nG00 X3. Y1.\nG01 X4.\n");
    assert_eq!(ends[2..], [[3.0, 1.0, -0.1], [4.0, 1.0, -0.1]]);
    // (A vertical has no B or C to write again.)
    let (ends, list) = moves("M98 P1000\nG00 X3. Y1. Z.1\nG01 Z-.1\n");
    assert_eq!(ends[2..], [[3.0, 1.0, 0.1], [3.0, 1.0, -0.1]]);
    assert_eq!(list, [7]);
    let (ends, list) = moves("G54 G43 H1\nG01 X3.\n");
    assert!(ends.len() == 3 && list.is_empty(), "{ends:?} {list:?}");
}

/// A line not read that moves the coordinates under the moves after it: full moves after it are
/// not known either, until it is taken off.
#[test]
fn moves_under_a_shift_that_is_not_read_are_listed_until_it_is_taken_off() {
    let head = "G20\n(CUT)\nT1 M06\nG90 G54 G00 X0. Y0.\nG43 H1 Z.1\n";
    let cut = "G00 X3. Y1. Z.1\nG01 Z-.1 F10.\n";
    let runs = |typed: &str| {
        let read = read_back(&format!("{head}{typed}"), &vf2(), &["CUT"]);
        let m = program_moves(&read, RapidMode::PerAxis);
        let left = m.not_followed.iter().flat_map(|n| n.from..=n.to).collect::<Vec<usize>>();
        (m.runs.iter().map(|r| r.moves.len()).sum::<usize>(), left)
    };
    for (on, off) in [("G52 X1.", "G52 X0. Y0. Z0."), ("G51 P2.", "G50"), ("G101 X0.", "G100 X0."), ("G16", "G15")] {
        let (moves, left) = runs(&format!("{on}\n{cut}"));
        assert!(moves == 1 && left.contains(&6) && left.contains(&8), "{on}: {moves} {left:?}");
        let (moves, left) = runs(&format!("{on}\n{off}\n{cut}"));
        assert!(moves == 3 && left == [6, 7], "{on} {off}: {moves} {left:?}");
    }
    // A shift in two axes is off only once both are back at zero.
    let (moves, left) = runs(&format!("G52 X1. Y1.\nG52 X0.\n{cut}"));
    assert!(moves == 1 && left.contains(&9), "{moves} {left:?}");
    let (moves, left) = runs(&format!("G52 X1. Y1.\nG52 X0.\nG52 Y0.\n{cut}"));
    assert!(moves == 3 && left == [6, 7, 8], "{moves} {left:?}");
    for on in ["G92 X1.", "G10 L2 P1 X1. Y1."] {
        let (moves, left) = runs(&format!("{on}\n{cut}"));
        assert!(moves == 1 && left.contains(&8), "{on}: {moves} {left:?}");
    }
}

/// In several vises each comment has the vise's work offset after the name: it is still that
/// toolpath's, also when the line had no room for all of it.
#[test]
fn a_name_with_the_vises_offset_after_it_is_that_toolpath() {
    let long = "A".repeat(57);
    let full = "B".repeat(60);
    let p = "C".repeat(51);
    let names = ["FACE", "FACE - G55", long.as_str(), full.as_str(), p.as_str()];
    let section = |comment: &str| {
        let read = read_back(&format!("G20\n({comment})\nT1 M06\n"), &vf2(), &names);
        read.sections.first().map(|s| s.name.clone())
    };
    for (comment, name) in [
        ("FACE", "FACE"),
        ("FACE - G54", "FACE"),
        ("FACE - G154 P12", "FACE"),
        ("FACE - G55 - G56", "FACE - G55"),
        (&format!("{long} -"), &long),
        (&full, &full),
        (&format!("{p} - G154 P"), &p),
    ] {
        assert_eq!(section(comment).as_deref(), Some(name), "{comment}");
    }
    for other in ["FACE - NO MOVES", "FACE 2", "FACE - GROOVE", "FACE - G54 AGAIN", "FACES - G54", "FACE - G154 P"] {
        assert_eq!(section(other), None, "{other}");
    }
}

/// Under `G254` the program is written square to the machine with the part turned under it: played
/// back, the tool is where its toolpath had it, however the table is turned, and the toolpath after
/// it at B0 C0 is followed too.
#[test]
fn a_program_with_the_table_turned_cuts_the_stock_its_toolpaths_cut() {
    let mut machine = solidcraft_cam_kinematics::umc_750();
    machine.post = "haas-ngc".into();
    let kin = solidcraft_cam_kinematics::TableTable::new(&machine, solidcraft_cam_kinematics::WorkOffset::default()).unwrap();
    // Leaned over `lean` from +Z towards `turn` about it, on the block's top at (1.5, 2).
    let leaned = |name: &str, lean: f64, turn: f64| {
        let ((sl, cl), (st, ct)) = (lean.to_radians().det_sin_cos(), turn.to_radians().det_sin_cos());
        let mut tp = path(
            name,
            "em",
            6000.0,
            vec![
                rapid(p(-0.6, -0.2, 1.0)),
                line(p(-0.6, -0.2, -0.3), 10.0),
                line(p(0.4, -0.2, -0.3), 30.0),
                arc(p(0.6, 0.0, -0.3), p(0.4, 0.0, -0.3), UP, true, 20.0),
                line(p(0.6, 0.5, -0.1), 30.0),
                rapid(p(0.6, 0.5, 1.0)),
            ],
        );
        tp.work_plane = Some((p(1.5, 2.0, 0.0), [cl * ct, cl * st, -sl], [sl * ct, sl * st, cl]));
        tp
    };
    let straight = |name: &str, y: f64| {
        path(name, "em", 6000.0, vec![rapid(p(0.0, y, 1.0)), line(p(0.0, y, -0.1), 5.0), line(p(3.0, y, -0.1), 30.0), rapid(p(3.0, y, 1.0))])
    };
    let paths =
        [straight("First", 0.5), leaned("Slope", 30.0, 0.0), leaned("Turned", 45.0, 130.0), leaned("Other way", 20.0, -70.0), straight("Last", 3.5)];
    let text = super::run_with(&machine, 54, &paths, PostOptions::default(), Some(&kin)).unwrap();
    assert_eq!(text.lines().filter(|l| l.split(' ').any(|w| w == "G254")).count(), 3, "{text}");
    let read = read_back(&text, &machine, &["First", "Slope", "Turned", "Other way", "Last"]);
    let m = program_moves_on(&read, &machine);
    assert!(m.not_followed.is_empty(), "{:?}\n{text}", m.not_followed);
    let runs: Vec<(Toolpath, u32)> = m
        .runs
        .into_iter()
        .map(|r| {
            let mut tp = path("played", "", 0.0, r.moves);
            tp.work_plane = r.plane;
            (tp, r.tool)
        })
        .collect();
    assert_eq!(runs.iter().filter(|(tp, _)| tp.work_plane.is_some()).count(), 3);
    let (own, _) = cut(paths.iter().map(|t| (t, 1)));
    let (played, _) = cut(runs.iter().map(|(t, n)| (t, *n)));
    // Each cut ends where its toolpath's does, in the setup, to the words' rounding.
    let ends = |tp: &Toolpath| -> Vec<[f64; 3]> {
        let (o, x, z) = tp.work_plane.unwrap_or(([0.0; 3], [1.0, 0.0, 0.0], UP));
        let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
        let feeds = tp.moves.iter().filter(|m| !matches!(m.kind, solidcraft_cam_model::MoveKind::Rapid));
        feeds.map(|m| std::array::from_fn(|i| o[i] + x[i] * m.to[0] + y[i] * m.to[1] + z[i] * m.to[2])).collect()
    };
    let (a, b): (Vec<_>, Vec<_>) = (paths.iter().flat_map(ends).collect(), runs.iter().flat_map(|(tp, _)| ends(tp)).collect());
    assert_eq!(a.len(), b.len(), "{text}");
    for (a, b) in a.iter().zip(&b) {
        assert!((0..3).all(|i| (a[i] - b[i]).abs() < 0.004), "{a:?} {b:?}");
    }
    let taken = block().volume() - own.volume();
    assert!(taken > 1.0 && (own.volume() - played.volume()).abs() < 0.002 * taken, "{taken} {} {}", own.volume(), played.volume());
}

/// Under `G234` the words are the tip in the part however the table turns as it cuts: played back,
/// the tool goes where its toolpath had it and leans as it did.
#[test]
fn a_program_that_turns_the_table_as_it_cuts_cuts_the_stock_its_toolpath_cuts() {
    let mut machine = solidcraft_cam_kinematics::umc_750();
    machine.post = "haas-ngc".into();
    let kin = solidcraft_cam_kinematics::TableTable::new(&machine, solidcraft_cam_kinematics::WorkOffset::default()).unwrap();
    let leaned = |lean: f64, turn: f64, m: Move| {
        let ((sl, cl), (st, ct)) = (lean.to_radians().det_sin_cos(), turn.to_radians().det_sin_cos());
        Move { axis: [sl * ct, sl * st, cl], ..m }
    };
    let own = path(
        "Swarf",
        "em",
        6000.0,
        vec![
            rapid(p(0.5, 1.0, 1.0)),
            leaned(20.0, 40.0, line(p(0.5, 1.0, 0.5), 30.0)),
            leaned(20.0, 40.0, line(p(0.5, 1.0, -0.2), 10.0)),
            leaned(20.0, 40.0, line(p(1.0, 1.0, -0.2), 30.0)),
            leaned(35.0, 60.0, line(p(1.5, 1.2, -0.25), 30.0)),
            leaned(30.0, 95.0, line(p(1.8, 1.6, -0.2), 30.0)),
            leaned(30.0, 95.0, line(p(1.8, 1.6, 1.0), 30.0)),
        ],
    );
    let text = super::run_with(&machine, 54, std::slice::from_ref(&own), PostOptions::default(), Some(&kin)).unwrap();
    assert!(text.contains("G234"), "{text}");
    let m = program_moves_on(&read_back(&text, &machine, &["Swarf"]), &machine);
    assert!(m.not_followed.is_empty(), "{:?}\n{text}", m.not_followed);
    let runs: Vec<(Toolpath, u32)> = m.runs.into_iter().map(|r| (path("played", "", 0.0, r.moves), r.tool)).collect();
    // The post breaks a turning move into shorter ones; each corner of the toolpath is still there.
    for a in own.moves.iter().skip(1) {
        let near = |v: [f64; 3], w: [f64; 3], by: f64| (0..3).all(|i| (v[i] - w[i]).abs() < by);
        let there = runs.iter().flat_map(|(tp, _)| &tp.moves).any(|b| near(a.to, b.to, 0.003) && near(a.axis, b.axis, 1e-4));
        assert!(there, "{a:?} is not in\n{text}");
    }
    let (stock, _) = cut([(&own, 1)]);
    let (played, _) = cut(runs.iter().map(|(t, n)| (t, *n)));
    let taken = block().volume() - stock.volume();
    assert!(taken > 1.0 && (stock.volume() - played.volume()).abs() < 0.01 * taken, "{taken} {} {}\n{text}", stock.volume(), played.volume());
}
