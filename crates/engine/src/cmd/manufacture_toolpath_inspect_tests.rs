//! Inspecting picked moves: the pass they belong to and the tool's clearance from the part.

use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{Move, MoveKind, OperationKind, Strategy, Toolpath};

use super::super::manufacture_toolpath_edit::tests::{generate, moves_of, passes_of, pocket, run};

fn index(moves: &[Move], z: f64) -> usize {
    (1..moves.len())
        .find(|&i| matches!(moves[i].kind, MoveKind::Linear) && moves[i].to[2] == z && moves[i - 1].to[2] == z && moves[i - 1].to != moves[i].to)
        .unwrap_or_else(|| panic!("a level cut at {z}"))
}

#[test]
fn a_picked_move_names_its_pass_and_the_tools_clearance_from_the_part() {
    let (mut s, op) = pocket();
    generate(&mut s, &op);
    let moves = moves_of(&mut s, &op);
    // A cut along the first level (17.5) inside the 40 x 20 pocket: the flat end mill's bottom is
    // 2.5 over the floor at 15, and its side clears the walls (the pocket is cut to them).
    let i = index(&moves, 17.5);
    let r = run(&mut s, "cam.toolpath.inspect", json!({"operation": op, "move": i}));
    assert_eq!(r["kind"], "feed");
    assert_eq!(r["feed"], json!(1000.0));
    assert_eq!(r["tool"], "T1");
    assert_eq!(r["tool_diameter"], json!(10.0));
    let c = r["part"]["clearance"].as_f64().unwrap();
    let res = r["part"]["resolution"].as_f64().unwrap();
    // A pass that runs along a wall touches it: about 0 (within the resolution), else 2.5 down.
    assert!((-0.01..=2.5 + res).contains(&c), "{r}");
    assert_eq!(r["part"]["at_least"], json!(false));
    let [a, b] = [r["pass_moves"][0].as_u64().unwrap() as usize, r["pass_moves"][1].as_u64().unwrap() as usize];
    assert!(a <= i && i < b, "{r}");
    assert_eq!(r["moves"], json!(moves.len()));
    // On the floor the tool touches the part: about 0, never into it.
    let floor = run(&mut s, "cam.toolpath.inspect", json!({"operation": op, "move": index(&moves, 15.0)}));
    let c = floor["part"]["clearance"].as_f64().unwrap();
    assert!((-0.01..=res).contains(&c), "{floor}");
    // A rapid is in no pass. Asked without the part (as the view asks), and the part measured as
    // the view does, beside the window: the same as asked with it.
    let k = moves.iter().position(|m| matches!(m.kind, MoveKind::Rapid)).unwrap();
    let rapid = run(&mut s, "cam.toolpath.inspect", json!({"operation": op, "move": k, "part": false}));
    assert_eq!((rapid["kind"].clone(), rapid["pass"].clone(), rapid["feed"].clone()), (json!("rapid"), json!(null), json!(0.0)));
    assert_eq!(rapid["part"], json!(null));
    let job = super::clearance_job(&s, &op, k, Default::default()).expect("a move to measure");
    let beside = std::thread::spawn(job).join().unwrap().expect("measured").expect("a part");
    let with = run(&mut s, "cam.toolpath.inspect", json!({"operation": op, "move": k}));
    assert_eq!(serde_json::to_value(&beside).unwrap(), with["part"]);
    assert!(super::clearance_job(&s, &op, moves.len(), Default::default()).is_none());
    // A measure stopped before it runs ends at once and says so.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let stopped = super::clearance_job(&s, &op, k, stop).expect("a move")().unwrap_err();
    assert!(stopped.contains("stopped"), "{stopped}");
    assert!(s.execute("cam.toolpath.inspect", &json!({"operation": op, "move": moves.len()})).is_err());
}

#[test]
fn a_move_into_the_part_reads_how_far_in_it_goes() {
    let (mut s, op) = pocket();
    generate(&mut s, &op);
    let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
    let setup = &s.doc.manufacture.setups[si];
    let operation = &setup.operations[oi];
    let tool = s.doc.manufacture.tool(&operation.tool).unwrap();
    let st = s.world_state().unwrap();
    let wcs = super::Frame::of_wcs(&setup.wcs).unwrap();
    let mut t = (*super::current_toolpath(&s, &op).unwrap()).clone();
    // A cut across the pocket's middle 2 mm under its floor (15): the tool's bottom is 2 into
    // the part, so the clearance is about -2.
    let line = |to: [f64; 3]| Move {
        role: solidcraft_doc::manufacture::model::MoveRole::Auto,
        kind: MoveKind::Linear,
        to,
        axis: [0.0, 0.0, 1.0],
        feed: 500.0,
    };
    t.moves = vec![line([25.0, 20.0, 13.0]), line([27.0, 20.0, 13.0])];
    let frame = super::toolpath_frame(&wcs, &t);
    let d = super::clearance(&st, &setup.part_bodies, frame, operation, tool, &t, 1).unwrap().unwrap();
    assert!((d.clearance + 2.0).abs() < 0.06, "{}", d.clearance);
    // Far above it: only "at least" the limit.
    t.moves = vec![line([25.0, 20.0, 80.0]), line([35.0, 20.0, 80.0])];
    let d = super::clearance(&st, &setup.part_bodies, frame, operation, tool, &t, 1).unwrap().unwrap();
    assert!(d.at_least && d.clearance >= super::CLEARANCE_LIMIT, "{}", d.clearance);
    assert_eq!((d.radial_stock, d.axial_stock), (0.0, 0.0));
    // With stock to leave the tool is grown by it and the answer says so (a rapid is not grown).
    let with_stock = |radial: f64, axial: f64| {
        let mut op = operation.clone();
        if let OperationKind::ThreeAxis(Strategy::Pocket2d { passes, .. }) = &mut op.kind {
            passes.radial_stock_to_leave = radial;
            passes.axial_stock_to_leave = axial;
        } else {
            panic!("a pocket: {:?}", op.kind);
        }
        op
    };
    let stocked = with_stock(0.5, 0.25);
    let d = super::clearance(&st, &setup.part_bodies, frame, &stocked, tool, &t, 1).unwrap().unwrap();
    assert_eq!((d.radial_stock, d.axial_stock), (0.5, 0.25));
    let mut fast = t.clone();
    fast.moves[1].kind = MoveKind::Rapid;
    let d = super::clearance(&st, &setup.part_bodies, frame, &stocked, tool, &fast, 1).unwrap().unwrap();
    assert_eq!((d.radial_stock, d.axial_stock), (0.0, 0.0));
    // No part body named: nothing to measure, which is not a failure.
    assert_eq!(super::clearance(&st, &[], frame, operation, tool, &t, 1).map(|d| d.is_none()), Ok(true));
    // A check that cannot run says why: a body gone from the design, a stock the tool can't take.
    let gone = super::clearance(&st, &["Gone".to_string()], frame, operation, tool, &t, 1).unwrap_err();
    assert!(gone.contains("Gone"), "{gone}");
    let why = super::clearance(&st, &setup.part_bodies, frame, &with_stock(-6.0, 0.0), tool, &t, 1).unwrap_err();
    assert!(why.contains("radial_stock_to_leave"), "{why}");
}

/// A face mill along the top of a long block touches it at every spot of the way: measured at each
/// in full, one move held the window for a minute and more. It answers within the work the command
/// waits for, and a measure that would take more says so instead of a distance.
#[test]
fn a_long_move_along_the_part_is_measured_in_the_work_the_window_waits_for() {
    let mut s = crate::Session::default();
    run(&mut s, "solid.box", json!({"length": 760, "width": 150, "height": 90, "corner": [0, 0, 0], "body_name": "Bar"}));
    run(&mut s, "solid.cylinder", json!({"radius": 14, "height": 90, "base": [60, 75, 0], "operation": "cut", "targets": ["Bar"]}));
    let mut tool = pocket().0.doc.manufacture.tools[0].clone();
    (tool.diameter, tool.corner_radius) = (76.0, 0.8);
    let bodies = || super::part_bodies(&s.world_state().unwrap(), &["Bar".to_string()]).unwrap();
    let along = |y: f64, z: f64| {
        let to = |x: f64| Move {
            role: solidcraft_doc::manufacture::model::MoveRole::Auto,
            kind: MoveKind::Linear,
            to: [x, y, z],
            axis: [0.0, 0.0, 1.0],
            feed: 500.0,
        };
        vec![to(-60.0), to(820.0)]
    };
    let (mut p, op) = pocket();
    generate(&mut p, &op);
    let mut t = (*super::current_toolpath(&p, &op).unwrap()).clone();
    let mut operation = p.doc.manufacture.setups[0].operations.iter().find(|o| o.id == op).unwrap().clone();
    if let OperationKind::ThreeAxis(Strategy::Pocket2d { passes, .. }) = &mut operation.kind {
        (passes.radial_stock_to_leave, passes.axial_stock_to_leave) = (0.0, 0.0);
    }
    let wcs = super::Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let measure =
        |t: &Toolpath, most: u64| super::clearance_of(bodies(), wcs, &operation, &tool, t, 1, most, &std::sync::atomic::AtomicBool::new(false));
    for (y, z, near) in [(75.0, 90.0, 0.0), (75.0, 92.0, 2.0), (-40.0, 60.0, 2.0)] {
        t.moves = along(y, z);
        let d = measure(&t, super::WORK_WAITED_FOR).unwrap().unwrap();
        assert!((d.clearance - near).abs() <= d.resolution, "{y} {z}: {}", d.clearance);
    }
    t.moves = along(75.0, 90.0);
    let why = measure(&t, 100).unwrap_err();
    assert!(why.contains("too long"), "{why}");
}

#[test]
fn the_picked_passes_are_the_passes_edits_name() {
    let (mut s, op) = pocket();
    generate(&mut s, &op);
    let moves = moves_of(&mut s, &op);
    let refs = passes_of(&mut s, &op);
    let t = super::current_toolpath(&s, &op).unwrap();
    let ranges = solidcraft_cam_edit::pass_moves(&t);
    assert!(!ranges.is_empty());
    assert_eq!(ranges.len(), refs.len());
    let near = |p: &serde_json::Value, q: [f64; 3]| (0..3).all(|k| (p[k].as_f64().unwrap() - q[k]).abs() < 1e-9);
    for (r, p) in ranges.iter().zip(&refs) {
        // A pass starts where the tool is before its first move and ends where its last ends.
        assert!(near(&p["start"], moves[r.start - 1].to), "{p} vs {:?}", moves[r.start - 1]);
        assert!(near(&p["end"], moves[r.end - 1].to), "{p} vs {:?}", moves[r.end - 1]);
    }
}

#[test]
fn a_toolpath_point_or_move_measures_against_the_part() {
    let mut s = crate::Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 10, "body_name": "Block"}));
    let top = json!({"type": "face", "body": "Block", "point": [20, 15, 10]});
    let measure = |s: &mut crate::Session, items: serde_json::Value| run(s, "inspect.measure", json!({ "items": items }));
    let distance = |r: &serde_json::Value| r["distance_mm"].as_f64().unwrap_or_else(|| panic!("{r}"));
    // A move's end 2 over the top face.
    let point = json!({"type": "toolpath_point", "operation": "op1", "index": 4, "point": [5, 5, 12]});
    let r = measure(&mut s, json!([point.clone(), top.clone()]));
    assert!((distance(&r) - 2.0).abs() < 1e-6, "{r}");
    assert_eq!(r["items"][0]["type"], "toolpath_point");
    assert_eq!(r["items"][0]["move"], 4);
    // A straight move sloping from 13 down to 11 over x -10..50: nearest the face's edge at
    // x = 40, z = 10, square to the move: (3 - 50 / 30) / sqrt(1 + 1 / 900), exactly.
    let slope = json!({"type": "toolpath_move", "operation": "op1", "index": 5, "points": [[-10, 15, 13], [50, 15, 11]]});
    let r = measure(&mut s, json!([slope.clone(), top]));
    assert!((distance(&r) - (3.0 - 50.0 / 30.0) / (1.0f64 + 1.0 / 900.0).sqrt()).abs() < 1e-6, "{r}");
    assert!((r["items"][0]["length_mm"].as_f64().unwrap() - (60.0f64 * 60.0 + 4.0).sqrt()).abs() < 1e-9, "{r}");
    // Toolpath to toolpath: a move's end and the move.
    let r = measure(&mut s, json!([point, slope]));
    assert!(distance(&r) > 0.0, "{r}");
    // Points on no one circle: the length along them.
    let bent = json!({"type": "toolpath_move", "operation": "op1", "index": 6, "points": [[0, 0, 20], [3, 4, 20], [3, 9, 20]]});
    let r = measure(&mut s, json!([bent]));
    assert!((r["items"][0]["length_mm"].as_f64().unwrap() - 10.0).abs() < 1e-9, "{r}");
    // A quarter arc of radius 5 about (20, 15, 20), drawn as 9 points: the circle through them,
    // its length 5 pi / 2 and radius exact.
    let quarter: Vec<[f64; 3]> = (0..=8)
        .map(|k| {
            let t = f64::from(k) * std::f64::consts::FRAC_PI_2 / 8.0;
            [20.0 + 5.0 * t.cos(), 15.0 + 5.0 * t.sin(), 20.0]
        })
        .collect();
    let arc = json!({"type": "toolpath_move", "operation": "op1", "index": 7, "points": quarter});
    let r = measure(&mut s, json!([arc.clone()]));
    assert!((r["items"][0]["length_mm"].as_f64().unwrap() - 5.0 * std::f64::consts::FRAC_PI_2).abs() < 1e-9, "{r}");
    assert!((r["radius"].as_f64().unwrap() - 5.0).abs() < 1e-9, "{r}");
    // Against the face no exact solve takes the arc: the distance (10 down) is marked approximate.
    let r = measure(&mut s, json!([arc, {"type": "face", "body": "Block", "point": [20, 15, 10]}]));
    assert!((distance(&r) - 10.0).abs() < 1e-6, "{r}");
    assert_eq!(r["closest_exact"], false, "{r}");
    // Hostile picks measure nothing: too many points, an operation id too long.
    let many = vec![[0.0, 0.0, 0.0]; super::super::measure_sel::MAX_TOOLPATH_MOVE_POINTS + 1];
    assert!(s.execute("inspect.measure", &json!({"items": [{"type": "toolpath_move", "operation": "op1", "index": 0, "points": many}]})).is_err());
    let long = "x".repeat(10_000);
    assert!(
        s.execute("inspect.measure", &json!({"items": [{"type": "toolpath_point", "operation": long, "index": 0, "point": [0, 0, 0]}]})).is_err()
    );
}

/// The part kept for the next pick is not held once the design it's of is closed.
#[test]
fn the_part_measured_last_goes_with_its_design() {
    let (s, _) = pocket();
    let bodies = super::part_bodies(&s.world_state().unwrap(), &s.doc.manufacture.setups[0].part_bodies).unwrap();
    let part = super::measured_part(bodies, 0.01).unwrap();
    assert!(std::sync::Arc::strong_count(&part) <= 2);
    // Another test may be measuring its own part just then, which takes this one's place.
    let gone = (0..1000).any(|_| {
        crate::cmd::manufacture_toolpath::design_closed(s.uid);
        std::thread::sleep(std::time::Duration::from_millis(10));
        std::sync::Arc::strong_count(&part) == 1
    });
    assert!(gone);
}
