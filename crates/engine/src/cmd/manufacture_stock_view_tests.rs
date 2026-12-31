use std::sync::atomic::AtomicBool;

use serde_json::json;
use solidcraft_kernel::FaceSurface;

use super::{STOPPED, begin_stock_view, stock_toolpaths};
use crate::cmd::manufacture_toolpath::tests::{add_op, face_named, floor_face, front_bottom_edge, hole_face, passes, plate, probe_tool, run};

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
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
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

/// A setup with no toolpath yet has a stock to show too: its own blank, or what the setup its stock
/// comes from leaves, as soon as that is known.
#[test]
fn a_setup_with_no_toolpath_shows_the_stock_it_starts_from() {
    let (mut s, first) = plate();
    let shown = |s: &crate::Session, id: &str| begin_stock_view(s, id).unwrap().run(&AtomicBool::new(false)).unwrap();
    let blank = shown(&s, &first);
    let full = rounded_out(&blank, ([-2.0, -2.0, 0.0], [62.0, 42.0, 21.0]));
    assert!((volume(&blank) - full).abs() < 1e-6 && blank.notes.is_empty() && blank.operation == first, "{:?}", blank.notes);
    let uncut = stock_toolpaths(&s, &first);
    assert!(!uncut.missing && !uncut.is_cut());

    let from = json!({"op_number": 20, "part_bodies": ["Part"], "stock": {"kind": "from_setup", "setup": first}});
    let second = run(&mut s, "cam.setup.create", from)["setup"].as_str().unwrap().to_string();
    assert!((volume(&shown(&s, &second)) - full).abs() < 1e-6, "nothing is cut yet");
    let floor = floor_face(&s);
    let op = add_op(&mut s, &first, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let waiting = stock_toolpaths(&s, &second);
    assert!(waiting.missing && waiting.is_cut());
    assert!(shown(&s, &second).notes[0].contains("has no toolpath yet"));
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let made = stock_toolpaths(&s, &second);
    assert!(!made.missing && made.key != waiting.key);
    let left = shown(&s, &second);
    assert!(left.notes.is_empty() && volume(&left) < full - 1000.0, "{} of {full}, {:?}", volume(&left), left.notes);
    assert!((volume(&left) - volume(&shown(&s, &op))).abs() < 1e-6);

    // A toolpath turned off is as good as none.
    run(&mut s, "cam.operation.update", json!({"operation": op, "suppressed": true}));
    assert!((volume(&shown(&s, &first)) - full).abs() < 1e-6 && !stock_toolpaths(&s, &first).is_cut());
}

/// The stock display never makes a toolpath (Bill, 2026-12-23: a stopped Generate's toolpath came
/// out of it 30 seconds later): an operation whose Generate was stopped stays without one until
/// Generate, and the stock follows once it has one.
#[test]
fn the_stock_shown_never_makes_the_toolpath_a_stop_left_out() {
    use crate::cmd::manufacture_toolpath::{begin_generate, operations_without_toolpath, toolpaths_made};
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let stopped = begin_generate(&s, &json!({"operation": op})).unwrap().run(&AtomicBool::new(true), &|_, _| {});
    assert_eq!(stopped.stopped, [op.as_str()]);
    let before = stock_toolpaths(&s, &op);
    assert!(before.missing);
    let shown = begin_stock_view(&s, &op).unwrap().run(&AtomicBool::new(false)).unwrap();
    assert!(shown.notes[0].contains("has no toolpath yet"), "{:?}", shown.notes);
    let full = rounded_out(&shown, ([-2.0, -2.0, 0.0], [62.0, 42.0, 21.0]));
    assert!((volume(&shown) - full).abs() < 1e-6, "uncut: {} vs {full}", volume(&shown));
    assert_eq!(operations_without_toolpath(&s), [op.as_str()], "nothing was made");
    assert_eq!(stock_toolpaths(&s, &op), before);
    let made = toolpaths_made();
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let after = stock_toolpaths(&s, &op);
    assert!(toolpaths_made() > made && !after.missing && after.key != before.key);
    let shown = begin_stock_view(&s, &op).unwrap().run(&AtomicBool::new(false)).unwrap();
    assert!(shown.notes.is_empty() && volume(&shown) < full - 1000.0, "cut: {} of {full}, {:?}", volume(&shown), shown.notes);
}

/// A semi-finish contour, a probe, the finish contour and a size probe: the probes cut nothing, so
/// the stock is the one the two contours leave, nothing is said to be missing from it, and
/// Simulate names the probes once, in plain words, with no red line and the rest still checked.
#[test]
fn a_probe_between_two_contours_takes_nothing_from_the_stock_and_puts_no_red_line_in_simulate() {
    let build = |probed: bool| {
        let (mut s, setup) = plate();
        run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
        let edge = front_bottom_edge(&s);
        let east = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 60.0).abs() < 1e-9));
        let contour = |s: &mut crate::Session, leave: f64| {
            let mut p = passes(21.0, 0.0);
            p["radial_stock_to_leave"] = json!(leave);
            add_op(s, &setup, json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": p, "side": "outside"}))
        };
        let probe = |s: &mut crate::Session| {
            run(
                s,
                "cam.operation.create",
                json!({"setup": setup, "tool": "P", "kind": {"kind": "three_axis", "strategy": "probe", "probe": "surface_x", "target": [east]},
                       "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"}),
            )["operation"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let mut ops = vec![contour(&mut s, 0.5)];
        if probed {
            ops.push(probe(&mut s));
        }
        ops.push(contour(&mut s, 0.0));
        if probed {
            ops.push(probe(&mut s));
        }
        for op in &ops {
            run(&mut s, "cam.operation.generate", json!({"operation": op}));
        }
        (s, setup, ops)
    };
    let shown = |s: &crate::Session, op: &str| begin_stock_view(s, op).unwrap().run(&AtomicBool::new(false)).unwrap();
    let (mut bare, bare_setup, two) = build(false);
    let (semi, finished) = (shown(&bare, &two[0]), shown(&bare, &two[1]));
    // The finish takes the last .5 mm off all round, 20 deep.
    assert!(volume(&semi) - volume(&finished) > 0.4 * 200.0 * 20.0, "{} {}", volume(&semi), volume(&finished));

    let (mut s, setup, ops) = build(true);
    for (op, want) in [(&ops[1], &semi), (&ops[2], &finished), (&ops[3], &finished)] {
        let got = shown(&s, op);
        assert!(got.notes.is_empty(), "{:?}", got.notes);
        assert!((volume(&got) - volume(want)).abs() < 1e-6, "{} {}", volume(&got), volume(want));
    }

    let probes = [&ops[1], &ops[3]].map(|id| s.doc.manufacture.setups[0].operations.iter().find(|o| o.id == *id).unwrap().name.clone());
    let r = run(&mut s, "cam.simulate", json!({"setup": setup}));
    let plain = run(&mut bare, "cam.simulate", json!({"setup": bare_setup}));
    // Red as without the probes, line for line, and nothing else left unchecked for them.
    assert_eq!((&r["alerts"], &r["unchecked"], &r["unchecked_whole"]), (&plain["alerts"], &plain["unchecked"], &plain["unchecked_whole"]), "{r}");
    let said: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(|w| w.as_str()).filter(|w| w.contains("Probing (")).collect();
    assert!(said.len() == 1 && said[0].contains("not against the stock left") && probes.iter().all(|n| said[0].contains(n.as_str())), "{said:?}");
    // Not read as clear in the tree either.
    for op in [&ops[1], &ops[3]] {
        assert!(r["unchecked_operations"].as_array().unwrap().iter().any(|u| u["operation"] == json!(op)), "{r}");
    }

    // A probe with no toolpath was checked against nothing: its own red line says it has none, and
    // the line that says what the probes were checked against leaves it out.
    let kind = json!({"kind": "three_axis", "strategy": "probe", "probe": "surface_x", "target": []});
    let none = json!({"setup": setup, "tool": "P", "name": "Probe nothing", "kind": kind,
        "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"});
    run(&mut s, "cam.operation.create", none);
    let r = run(&mut s, "cam.simulate", json!({"setup": setup}));
    let says = |key: &str, what: &str| r[key].as_array().unwrap().iter().filter_map(|w| w.as_str()).filter(|w| w.contains(what)).count();
    assert_eq!((says("warnings", "Probing ("), says("warnings", "Probe nothing")), (1, 0), "{r}");
    assert!(says("alerts", "Probe nothing has no toolpath") == 1, "{r}");
}

#[test]
fn a_dovetail_blank_is_drawn_with_its_undercut() {
    let (mut s, setup) = plate();
    // The plate's stock with 5 mm added underneath as a dovetail tenon along X: 20 wide at its
    // top, flanks at 45°, so 30 wide at the bottom of the 44 wide blank.
    let stock = json!({"kind": "box", "min": [-2, -2, -5], "max": [62, 42, 21],
        "tenon": {"width": 20, "height": 5, "angle": std::f64::consts::FRAC_PI_4, "along": "x"}});
    run(&mut s, "cam.setup.update", json!({"setup": setup, "stock": stock}));
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let shown = begin_stock_view(&s, &op).unwrap().run(&AtomicBool::new(false)).unwrap();
    // Still the blank's whole box, rounded out to the grid across (the 0.106 mm auto cell
    // divides neither 64 nor 44, so the drawn box is up to half a cell wider each side, as for
    // the uncut stock above), exact in Z: the tenon's foot reaches the bottom.
    let full = rounded_out(&shown, ([-2.0, -2.0, -5.0], [62.0, 42.0, 21.0]));
    // The picture is that box less the pocket and less the two wedges beside the tenon: each a
    // 64 long prism, the 12 x 5 strip beside the tenon's top less the flank's 5 x 5 / 2.
    let pocket = (20.0 * 20.0 - (4.0 - std::f64::consts::PI) * 25.0) * 6.0;
    let wedges = 2.0 * 64.0 * (12.0 * 5.0 - 12.5);
    let slack = (2.0 * 80.0 * 6.0 + 2.0 * 64.0 * 5.0 + 2.0 * 64.0 * 12.0) * shown.cell;
    assert!((volume(&shown) - (full - pocket - wedges)).abs() < slack, "{} vs {}", volume(&shown), full - pocket - wedges);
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
    let done = process::run_ends(&[SetupRun { setup: su, operations: vec![OperationRun { toolpath: &bad, tool }] }], &[], &opts, &|| false).unwrap();
    let notes = super::run_notes(mfg, &done);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains(&format!("move {} could not be followed and is not cut", k + 1)) && notes[0].contains("arc"), "{notes:?}");
    // The good toolpath leaves nothing to say.
    let done = process::run_ends(&[SetupRun { setup: su, operations: vec![OperationRun { toolpath: &made, tool }] }], &[], &opts, &|| false).unwrap();
    assert!(super::run_notes(mfg, &done).is_empty());
    // A setup whose stock body is not given is named, and the run goes on.
    let mut gone = su.clone();
    gone.stock = Stock::Body { body: "Gone".into(), also: Vec::new(), tenon: None };
    let done = process::run_ends(&[SetupRun { setup: &gone, operations: vec![] }], &[], &opts, &|| false).unwrap();
    let notes = super::run_notes(mfg, &done);
    assert!(notes.len() == 1 && notes[0].contains("could not be simulated") && notes[0].contains(&su.name), "{notes:?}");
}

/// An inch design with the plate (`plate`), an imported STEP blank around it in its own
/// component, and an outside contour round the plate and an engrave on its top.
fn plate_in_a_blank() -> (crate::Session, String, Vec<String>, String) {
    let path = std::env::temp_dir().join(format!("solidcraft-stock-blank-{}-{:?}.step", std::process::id(), std::thread::current().id()));
    let mut made = crate::Session::default();
    run(
        &mut made,
        "solid.box",
        json!({"length": "2.75 in", "width": "1.75 in", "height": "0.9 in", "corner": ["-0.125 in", "-0.0625 in", 0], "body_name": "Blank"}),
    );
    run(&mut made, "file.export", json!({"path": path.to_string_lossy()}));
    let (mut s, setup) = plate();
    run(&mut s, "document.units", json!({"units": "in"}));
    let before: Vec<String> = s.world_state().unwrap().bodies.iter().map(|b| b.name.clone()).collect();
    run(&mut s, "file.insert_step", json!({"path": path.to_string_lossy()}));
    let _ = std::fs::remove_file(&path);
    let blank = s.world_state().unwrap().bodies.iter().map(|b| b.name.clone()).find(|n| !before.contains(n)).unwrap();
    let edge = crate::cmd::manufacture_toolpath::tests::front_bottom_edge(&s);
    let contour = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(20.0, 0.0), "side": "outside"});
    let engrave = json!({"kind": "three_axis", "strategy": "engrave", "content": {"content": "text", "text": "I"}, "start": [5.0, 5.0], "top": 20.0,
        "face": null, "height": 4.0, "depth": 0.2, "angle": 0.0, "clearance": 2.0, "sharp_corners": false});
    let ops = [contour, engrave].map(|kind| add_op(&mut s, &setup, kind)).to_vec();
    (s, setup, ops, blank)
}

#[test]
fn a_body_as_stock_generates_shows_its_stock_and_is_checked_and_stops() {
    let (mut s, setup, ops, blank) = plate_in_a_blank();
    // The imported blank, then the part itself.
    for (body, high) in [(blank.as_str(), 22.86), ("Part", 20.0)] {
        run(&mut s, "cam.setup.update", json!({"setup": setup, "stock": {"kind": "body", "body": body}}));
        let made = run(&mut s, "cam.operation.generate", json!({"setup": setup}));
        assert_eq!(made["generated"].as_array().map(Vec::len), Some(ops.len()), "{made}");
        for op in &ops {
            let shown = begin_stock_view(&s, op).unwrap().run(&AtomicBool::new(false)).unwrap();
            assert!(shown.notes.is_empty(), "{body} after {op}: {:?}", shown.notes);
            let (lo, hi) = bounds(&shown.positions);
            assert!((hi[2] - high).abs() < 0.05 && lo[2].abs() < 0.05, "{body}: {lo:?} {hi:?}");
        }
        let r = run(&mut s, "cam.simulate", json!({"setup": setup}));
        assert!(!r.to_string().contains("could not be measured"), "{r}");
        // Stop, pressed while the body is being read, ends it.
        let stop = AtomicBool::new(false);
        let job = begin_stock_view(&s, &ops[1]).unwrap();
        let late = std::thread::scope(|scope| {
            let running = scope.spawn(|| job.run(&stop).map(|_| ()));
            std::thread::sleep(std::time::Duration::from_millis(100));
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            let clock = std::time::Instant::now();
            let ended = running.join().unwrap();
            // A machine fast enough has it done before the Stop.
            assert!(ended.is_ok() || ended == Err(STOPPED.to_owned()), "{ended:?}");
            clock.elapsed()
        });
        assert!(late.as_secs() < 5, "{late:?}");
    }
}

/// George, 2026-12-23: "when the setup stock is edited or a toolpath above it is edited it should
/// not show the old in process stock". A stock shown stops holding as soon as its blank or a
/// toolpath cut from it changes, and until the new toolpaths are made the stock is the one before
/// the changed toolpath. What changes after it leaves it standing.
#[test]
fn an_edit_above_puts_the_old_stock_away_and_shows_the_one_before_it() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let face = |s: &mut crate::Session, bottom: f64| add_op(s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, bottom)}));
    let first = face(&mut s, 20.5);
    let pocket = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let last = face(&mut s, 20.0);
    let generate = |s: &mut crate::Session| run(s, "cam.operation.generate", json!({"setup": setup}));
    let shown = |s: &crate::Session, op: &str| begin_stock_view(s, op).unwrap().run(&AtomicBool::new(false)).unwrap();
    generate(&mut s);
    let (at_first, at_pocket, at_last) = (stock_toolpaths(&s, &first), stock_toolpaths(&s, &pocket), stock_toolpaths(&s, &last));
    let (after_first, after_last) = (volume(&shown(&s, &first)), volume(&shown(&s, &last)));
    assert!(after_last < after_first - 1000.0, "{after_last} of {after_first}");
    assert!(!at_last.missing && at_last.still_holds(&at_last) && at_last.still_holds(&at_pocket) && !at_pocket.still_holds(&at_last));

    // The pocket is edited: the stock with its old cut is gone, the one the first face left stands
    // and is what is shown, with the pocket named.
    run(&mut s, "cam.operation.update", json!({"operation": pocket, "kind": {"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 17.0)}}));
    let now = stock_toolpaths(&s, &last);
    assert!(now.missing && !now.still_holds(&at_last) && !now.still_holds(&at_pocket) && now.still_holds(&at_first));
    assert_eq!(now.key, at_first.key);
    let held = shown(&s, &last);
    assert!((volume(&held) - after_first).abs() < 1e-6, "{} vs {after_first}", volume(&held));
    assert!(held.notes.iter().any(|n| n.contains("has no toolpath yet")) && held.notes.len() == 2, "{:?}", held.notes);
    // The stock after the first face never read the pocket: it stays.
    assert_eq!(stock_toolpaths(&s, &first), at_first);

    // Made again, the stock has the shallower pocket.
    generate(&mut s);
    let made = stock_toolpaths(&s, &last);
    assert!(!made.missing && made.key != at_last.key);
    let deeper = shown(&s, &last);
    assert!(deeper.notes.is_empty() && volume(&deeper) > after_last + 500.0, "{:?}", deeper.notes);

    // Moved, turned off and deleted: none of them leaves the stock it was cut from standing.
    let mut before = made;
    let changes = [
        ("cam.operation.move", json!({"operation": pocket, "before": first})),
        ("cam.operation.update", json!({"operation": pocket, "suppressed": true})),
        ("cam.operation.delete", json!({"operation": first})),
        // The blank itself: 3 mm to the sides instead of 2.
        ("cam.setup.update", json!({"setup": setup, "stock_around": {"side": 3.0, "top": 1.0, "bottom": 0.0}})),
    ];
    for (id, params) in changes {
        run(&mut s, id, params.clone());
        assert!(!stock_toolpaths(&s, &last).still_holds(&before), "{id} {params}");
        generate(&mut s);
        before = stock_toolpaths(&s, &last);
        assert!(!before.missing, "{id} {params}");
    }
    // Before anything is made for the new blank, it is the new blank that is shown.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "stock_around": {"side": 5.0, "top": 1.0, "bottom": 0.0}}));
    let blank = shown(&s, &last);
    let full = rounded_out(&blank, ([-5.0, -5.0, 0.0], [65.0, 45.0, 21.0]));
    assert!((volume(&blank) - full).abs() < 1e-6, "{} vs {full}", volume(&blank));
}

/// The stock a toolpath was cut from comes with the stock left after it, the same as it is worked out
/// on its own, and still holds once that toolpath, or the tool only it uses, is edited.
#[test]
fn the_stock_before_the_last_toolpath_comes_with_it_and_holds_when_that_is_edited() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let first = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.5)}));
    let pocket = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    // Its tool only it uses.
    let mill = |flute: f64| {
        let mut t = crate::cmd::manufacture_toolpath::tests::end_mill("T2");
        (t["number"], t["flute_length"]) = (json!(2), json!(flute));
        json!({"tools": [t]})
    };
    run(&mut s, "cam.tools.add", mill(22.0));
    run(&mut s, "cam.operation.update", json!({"operation": pocket, "tool": "T2"}));
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let none = AtomicBool::new(false);
    let with = |s: &crate::Session, op: &str| begin_stock_view(s, op).unwrap().run_with(true, &none).unwrap();
    // With nothing at hand from before.
    let alone = |s: &crate::Session, op: &str| {
        crate::cmd::manufacture_toolpath::let_go_of_kept(Some(s.uid), true);
        begin_stock_view(s, op).unwrap().run_with(false, &none).unwrap()
    };
    let from = stock_toolpaths(&s, &pocket);
    let both = with(&s, &pocket);
    let before = both.before.as_ref().unwrap();
    assert_eq!((both.cut, with(&s, &pocket).cut, with(&s, &first).cut), (2, 0, 0), "cut once");
    for (a, b) in [(&both.stock, alone(&s, &pocket).stock), (before, alone(&s, &first).stock)] {
        assert_eq!((&a.operation, &a.positions, &a.triangles, &a.edges), (&b.operation, &b.positions, &b.triangles, &b.edges));
        assert_eq!((&a.notes, a.finer), (&b.notes, b.finer));
    }
    let (after, left) = both.made_from(&from).unwrap();
    let left = left.unwrap();
    assert!(after == from && left == stock_toolpaths(&s, &first) && from.held_up_to(&left) == Some(1));
    // Before the first one it is the blank, which holds for every toolpath of the setup.
    let blank = with(&s, &first);
    let uncut = blank.made_from(&stock_toolpaths(&s, &first)).unwrap().1.unwrap();
    assert_eq!((from.held_up_to(&uncut), blank.before.unwrap().operation), (Some(0), setup.clone()));

    run(&mut s, "cam.tools.add", mill(20.0));
    let now = stock_toolpaths(&s, &pocket);
    assert!(now.missing && !now.still_holds(&after) && now.held_up_to(&left) == Some(now.count()));
    // Out of date it is not in the stock, so the one before it is what the first toolpath was cut from.
    let edited = with(&s, &pocket);
    assert_eq!(edited.cut, 0, "the toolpaths above it are not cut again");
    assert_eq!((&edited.stock.positions, edited.made_from(&now).unwrap().0.key), (&before.positions, left.key));

    // Made again, only its own cut is. A new feed, name or note cuts nothing again, and what a stock is
    // made from stays the same: not even the picture is worked out again.
    let generate = |s: &mut crate::Session| run(s, "cam.operation.generate", json!({"setup": setup}));
    generate(&mut s);
    let made = stock_toolpaths(&s, &pocket);
    assert!(made.held_up_to(&left) == Some(1) && !made.still_holds(&after) && with(&s, &pocket).cut == 1);
    for change in [json!({"cutting_feed": 700.0}), json!({"spindle_rpm": 6000.0}), json!({"name": "Top"}), json!({"note": "Check the jaws"})] {
        for op in [&first, &pocket] {
            let mut params = change.clone();
            params["operation"] = json!(op);
            run(&mut s, "cam.operation.update", params);
            generate(&mut s);
            assert!(stock_toolpaths(&s, &pocket) == made, "{change} on {op}");
            assert_eq!(with(&s, &pocket).cut, 0, "{change} on {op}");
        }
    }
    // The first one's depth: both.
    run(&mut s, "cam.operation.update", json!({"operation": first, "kind": {"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.2)}}));
    generate(&mut s);
    assert_eq!((with(&s, &pocket).cut, stock_toolpaths(&s, &pocket).held_up_to(&uncut)), (2, Some(0)));
    run(&mut s, "cam.operation.update", json!({"operation": first, "kind": {"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.5)}}));
    generate(&mut s);
    let left = stock_toolpaths(&s, &first);

    // One nothing can be made for leaves the stock as it was, and is no part of what it is made from.
    run(
        &mut s,
        "cam.operation.update",
        json!({"operation": pocket, "kind": {"kind": "three_axis", "strategy": "pocket2d", "faces": ["Part::nope"], "passes": passes(20.0, 15.0)}}),
    );
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    let now = stock_toolpaths(&s, &pocket);
    let unmade = with(&s, &pocket);
    assert_eq!(now.count(), 2);
    assert_eq!((&unmade.stock.positions, unmade.made_from(&now).unwrap().0.key), (&before.positions, left.key));
}

/// A setup cut from another's leftover stock: an edit in the first puts the second's stock away
/// too, and what is shown is the first's stock before the edited toolpath.
#[test]
fn an_edit_in_the_setup_a_stock_comes_from_puts_the_later_setups_stock_away() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let pocket = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let second = run(&mut s, "cam.setup.create", json!({"op_number": 20, "part_bodies": ["Part"], "stock": {"kind": "from_setup", "setup": setup}}))["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let face = add_op(&mut s, &second, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    run(&mut s, "cam.operation.generate", json!({"setup": setup}));
    run(&mut s, "cam.operation.generate", json!({"setup": second}));
    let before = stock_toolpaths(&s, &face);
    assert!(!before.missing);
    run(&mut s, "cam.operation.update", json!({"operation": pocket, "kind": {"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 17.0)}}));
    assert!(!stock_toolpaths(&s, &face).still_holds(&before));
    let shown = begin_stock_view(&s, &face).unwrap().run(&AtomicBool::new(false)).unwrap();
    let full = rounded_out(&shown, ([-2.0, -2.0, 0.0], [62.0, 42.0, 21.0]));
    assert!((volume(&shown) - full).abs() < 1e-6, "{} vs {full}, {:?}", volume(&shown), shown.notes);
}

/// A probe and a Manual NC line cut nothing: not generated, edited or moved, they leave the stock
/// after them standing and shown whole, with nothing said to be missing from it.
#[test]
fn a_probe_or_a_manual_line_out_of_date_leaves_the_stock_up() {
    let (mut s, setup) = plate();
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let east = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 60.0).abs() < 1e-9));
    let probe = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "P", "kind": {"kind": "three_axis", "strategy": "probe", "probe": "surface_x", "target": [east]},
               "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let stop = json!({"kind": "three_axis", "strategy": "manual_nc", "action": "stop", "text": "check the part"});
    let line = run(&mut s, "cam.operation.create", json!({"setup": setup, "kind": stop}))["operation"].as_str().unwrap().to_string();
    let face = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
    run(&mut s, "cam.operation.generate", json!({"operation": face}));
    let before = stock_toolpaths(&s, &face);
    assert!(!before.missing);
    let shown = begin_stock_view(&s, &face).unwrap().run(&AtomicBool::new(false)).unwrap();
    let faced = rounded_out(&shown, ([-2.0, -2.0, 0.0], [62.0, 42.0, 20.0]));
    assert!(shown.notes.is_empty() && (volume(&shown) - faced).abs() < 1.0, "{} vs {faced}, {:?}", volume(&shown), shown.notes);
    run(&mut s, "cam.operation.update", json!({"operation": probe, "cutting_feed": 900.0}));
    run(&mut s, "cam.operation.update", json!({"operation": line, "kind": {"kind": "three_axis", "strategy": "manual_nc", "action": "stop", "text": "flip the part"}}));
    run(&mut s, "cam.operation.move", json!({"operation": line, "before": probe}));
    let now = stock_toolpaths(&s, &face);
    assert!(!now.missing && now.still_holds(&before) && now.key == before.key);
}

/// George, 2026-12-30: "the level of detail on the in-process stock here is not fine enough", and
/// "It's also showing holes weird on big parts". A big plate is shown first on the grid it always
/// had, then on one three times as fine, its hole within that grid of round; so is a playback
/// standing still.
#[test]
fn a_big_plates_stock_is_drawn_again_much_finer() {
    use solidcraft_doc::manufacture::model::Stock;

    let (mut s, setup) = plate();
    let hole = hole_face(&s);
    let (lo, hi) = ([-400.0, -300.0, 0.0], [500.0, 400.0, 21.0]);
    let mfg = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    mfg.setup_mut(&setup).unwrap().stock = Stock::Box { min: lo, max: hi, tenon: None };
    let go = AtomicBool::new(false);
    let block = begin_stock_view(&s, &setup).unwrap().run(&go).unwrap();
    assert_eq!(block.finer, None, "a plain block has nothing to sharpen");
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "peck", "peck": 2.0}}));
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    // The rim of the 10 mm hole at (45, 20) as drawn: how far from its circle, and in how many lines.
    let rim = |shown: &super::ShownStock| {
        let ends = || shown.edges.iter().flatten();
        let top = ends().map(|p| p[2]).fold(f64::NEG_INFINITY, f64::max);
        let near = ends().filter(|p| p[2] > top - 0.1).map(|p| (p[0] - 45.0).hypot(p[1] - 20.0)).filter(|r| *r < 50.0);
        near.fold((0.0, 0), |(off, lines), r| (f64::max(off, (r - 5.0).abs()), lines + 1))
    };
    let first = begin_stock_view(&s, &op).unwrap().run(&go).unwrap();
    let finer = first.finer.expect("a big plate is worth it");
    let cell = finer.cell;
    assert!(cell < first.cell / 3.0, "{cell} {}", first.cell);
    let sharp = begin_stock_view(&s, &op).unwrap().run_finer(cell, &go).unwrap().stock;
    assert!(sharp.finer.is_none() && sharp.cell == cell && sharp.notes == first.notes);
    let ((coarse, few), (off, many)) = (rim(&first), rim(&sharp));
    assert!(coarse < 1e-6 && off < 1e-6 && few > 32 && many > 2 * few, "{coarse} {few}, {off} {many}");

    let player = crate::cmd::manufacture_playback::begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    let end = player.stock(player.duration(), &go).unwrap();
    assert_eq!(end.finer.map(|f| f.cell), Some(cell), "the grid the still stock gets");
    let still = player.finer_stock(player.duration(), cell, &go).unwrap();
    assert!(still.finer.is_none() && still.cell == cell && rim(&still).0 < 1e-6 && rim(&still).1 == many, "{} {:?}", still.cell, rim(&still));
    // Before it has moved nothing is cut, on the grid read for the end.
    let start = player.finer_stock(0.0, cell, &go).unwrap();
    assert_eq!(start.triangles.len(), block.triangles.len());
    let stopped = player.finer_stock(player.duration(), cell, &AtomicBool::new(true));
    assert_eq!(stopped.unwrap_err(), STOPPED);
}

/// What a finer grid takes counts every setup's stock on that grid, each from the grid it is on.
#[test]
fn a_finer_grid_knows_what_memory_it_takes() {
    let stock = solidcraft_cam_sim::DexelStock::boxed([0.0, 0.0, 0.0], [900.0, 700.0, 20.0], 1.6).unwrap();
    let own = |kept: Vec<(f64, usize)>| super::Finer::of(&stock, 5_000, kept).unwrap();
    let there = stock.bytes() as f64 * (1.6 / own(vec![]).cell).powi(2);
    let near = |f: super::Finer, times: f64| assert!((f.bytes as f64 / there - times).abs() < 1e-6, "{} {times}", f.bytes as f64 / there);
    near(own(vec![]), super::IN_HAND);
    let one = (stock.cell(), stock.bytes());
    near(own(vec![one; 5]), 5.0 + super::IN_HAND);
    // One on a grid twice as fine is a quarter of it there; one twice as large is what is worked on.
    near(own(vec![(0.8, stock.bytes())]), 0.25 + super::IN_HAND);
    near(own(vec![(1.6, 2 * stock.bytes())]), 2.0 + 2.0 * super::IN_HAND);
    assert!(there > 70.0e6, "{there}");
}

/// Finer only where it is much finer, and never past what is drawn.
#[test]
fn a_finer_grid_keeps_to_what_can_be_drawn() {
    let coarse = solidcraft_cam_sim::DexelStock::boxed([0.0, 0.0, 0.0], [900.0, 700.0, 20.0], 1.6).unwrap();
    let cell = super::finer_cell(&coarse, 5_000).unwrap();
    assert!((cell - (900.0_f64 * 700.0 / super::FINE_COLUMNS).sqrt()).abs() < 0.01, "{cell}");
    let busy = super::finer_cell(&coarse, 200_000).unwrap();
    assert!(busy > cell && 200_000.0 * (1.6 / busy).powi(2) < super::MAX_SHOWN_TRIANGLES as f64, "{busy}");
    assert_eq!(super::finer_cell(&coarse, super::MAX_SHOWN_TRIANGLES), None);
    let small = solidcraft_cam_sim::DexelStock::boxed([0.0, 0.0, 0.0], [60.0, 40.0, 20.0], 0.2).unwrap();
    assert_eq!(super::finer_cell(&small, 5_000), None);
}

/// George, 2026-12-31: "it'll show a little red divot where the holder was hitting it". On the moves
/// a check found, and only for the view: the stock itself stays as the flutes leave it.
#[test]
fn a_bite_of_the_holder_is_drawn_red_beside_the_stock_the_flutes_leave() {
    use solidcraft_doc::manufacture::model::{Holder, HolderSegment};
    let (mut s, setup) = plate();
    // A holder 40 wide, 4.5 over the tip, in a pocket 6 deep.
    let tool = &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).tools[0];
    (tool.flute_length, tool.shoulder_length, tool.body_length) = (4.0, 4.0, 4.5);
    let segments = vec![HolderSegment { height: 30.0, lower_diameter: 40.0, upper_diameter: 40.0 }];
    tool.holder = Some(Holder { description: "h".into(), product_id: None, segments });
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let moves: Vec<usize> = (0..run(&mut s, "cam.toolpath", json!({"operation": op}))["toolpath"]["moves"].as_array().unwrap().len()).collect();
    let go = AtomicBool::new(false);
    let with = |bites: &[(&str, Vec<usize>)], finer: Option<f64>| {
        let bites = bites.iter().map(|(o, m)| ((*o).to_string(), super::Met { moves: m.clone(), driven: Vec::new() })).collect::<super::Bites>();
        let job = begin_stock_view(&s, &op).unwrap().with_bites(bites.into());
        match finer {
            Some(cell) => job.run_finer(cell, &go),
            None => job.run_with(false, &go),
        }
        .unwrap()
    };
    let plain = with(&[], None);
    assert!(plain.bitten.is_none() && plain.stock.struck.is_empty());
    // Of another toolpath, or a move that met nothing.
    assert!(with(&[("elsewhere", moves.clone())], None).bitten.is_none() && with(&[(&op, vec![0])], None).bitten.is_none());
    for finer in [None, Some(plain.stock.cell * 0.6)] {
        let all = with(&[(&op, moves.clone())], finer);
        let bitten = all.bitten.unwrap();
        assert!(all.stock.struck.is_empty() && bitten.cell == all.stock.cell && bitten.finer == all.stock.finer);
        assert_eq!(bitten.struck.len(), bitten.triangles.len());
        assert!(bitten.struck.contains(&super::Struck::Hit) && !bitten.struck.contains(&super::Struck::Rubbed));
        // 1.5 deep over the 20 x 20 pocket and 15 more all round, less the pocket itself.
        let gone = volume(&all.stock) - volume(&bitten);
        assert!((800.0..3200.0).contains(&gone), "{gone}");
        if finer.is_none() {
            assert_eq!(all.stock.positions, plain.stock.positions, "the stock itself is as it was");
        }
    }
}
