use std::sync::atomic::AtomicBool;

use serde_json::json;

use super::{ToolOutline, begin_playback};
use crate::cmd::manufacture_stock_view::tests::rounded_out;
use crate::cmd::manufacture_stock_view::{STOPPED, ShownStock, begin_stock_view};
use crate::cmd::manufacture_toolpath::tests::{add_op, floor_face, passes, plate, run};

fn volume(s: &ShownStock) -> f64 {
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
fn a_played_pocket_starts_uncut_ends_as_the_stock_view_shows_and_moves_the_tool() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let go = AtomicBool::new(false);
    let player = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    assert!(player.notes().is_empty(), "{:?}", player.notes());
    assert_eq!(player.operations().len(), 1);
    let played = &player.operations()[0];
    assert!(played.id == op && played.start == 0.0 && played.end == player.duration() && player.duration() > 0.0, "{played:?}");
    assert!(played.tool.starts_with('T'), "{played:?}");
    // Before anything moves the whole 64 x 44 x 21 stock is there (rounded out to the grid); at
    // the end, the stock the stock view shows after the operation (same cutting; the grids may
    // differ, so within the pocket's wall area times a cell of each).
    let start = player.stock(0.0, &go).unwrap();
    let full = rounded_out(&start, ([-2.0, -2.0, 0.0], [62.0, 42.0, 21.0]));
    assert!((volume(&start) - full).abs() < 1e-6, "{} vs {full}", volume(&start));
    let end = player.stock(player.duration(), &go).unwrap();
    let still = begin_stock_view(&s, &op).unwrap().run(&go).unwrap();
    let slack = 2.0 * 80.0 * 6.0 * (end.cell + still.cell);
    assert!((volume(&end) - volume(&still)).abs() < slack, "{} vs {}", volume(&end), volume(&still));
    assert_eq!(end.operation, op);
    // Half way, some of the pocket is cut and some is not, and the stock never grows.
    let mid = player.stock(player.duration() / 2.0, &go).unwrap();
    assert!(volume(&mid) < volume(&start) - 1.0 && volume(&mid) > volume(&end) + 1.0, "{} {} {}", volume(&start), volume(&mid), volume(&end));
    // The tool is somewhere over the plate, pointing up, and it moves.
    let (a, b) = (player.pose(player.duration() * 0.4).unwrap(), player.pose(player.duration() * 0.6).unwrap());
    assert!(a.pose.axis.z > 0.999 && a.pose.tip != b.pose.tip, "{a:?} {b:?}");
    assert!((-10.0..=70.0).contains(&a.pose.tip.x) && (-10.0..=50.0).contains(&a.pose.tip.y), "{a:?}");
    assert_eq!(player.operation(1e99).map(|o| o.id.as_str()), Some(op.as_str()));
    // The tool's outline: a 10 mm flat end mill's flutes are a 5 mm radius from the tip up.
    let ToolOutline { flutes, shank, .. } = player.tool(0.0).unwrap();
    assert!(flutes.len() >= 2 && flutes[0][0] == 0.0 && flutes.iter().all(|p| (p[1] - 5.0).abs() < 1e-9), "{flutes:?}");
    assert!(shank.first().is_some_and(|p| p[0] >= flutes[flutes.len() - 1][0] - 1e-9), "{flutes:?} {shank:?}");
    // The tail ends at the tool, is no longer than asked, and is drawn as the toolpath is.
    let at = player.duration() * 0.6;
    let tail = player.tail(at, 0.0, 20.0, 20.0);
    let tip = player.pose(at).unwrap().pose.tip;
    let apart = |a: [f64; 3], b: [f64; 3]| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>().sqrt();
    assert!(apart(*tail.last().unwrap().points.last().unwrap(), tip.into()) < 1e-9);
    let long: f64 = tail.iter().flat_map(|p| p.points.windows(2)).map(|w| apart(w[0], w[1])).sum();
    assert!((long - 20.0).abs() < 1e-6, "{long}");
    let drawn = crate::cmd::manufacture_toolpath::shown_toolpaths(&s);
    let shown: Vec<_> = drawn[0].paths.iter().map(|p| p.role).collect();
    let whole = player.tail(player.duration(), 1e9, 0.0, 1e9);
    assert!(whole.iter().all(|p| shown.contains(&p.role)) && shown.iter().all(|r| whole.iter().any(|p| p.role == *r)), "{shown:?}");
    // A time that is no number is the start.
    assert_eq!(player.pose(f64::NAN), player.pose(0.0));
    // Stepping by move walks from the start to the end and back, never leaving the playback.
    let (mut t, mut steps) = (0.0, 0);
    while t < player.duration() && steps < 100_000 {
        let next = player.step(t, true);
        assert!(next > t && next <= player.duration(), "{next} after {t}");
        (t, steps) = (next, steps + 1);
    }
    assert!(steps > 3 && t == player.duration(), "{steps} steps to {t}");
    assert!(player.step(t, false) < t && player.step(0.0, false) == 0.0);
}

#[test]
fn a_playback_names_an_operation_it_leaves_out_and_refuses_what_it_cannot_play() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    // A pocket on no faces makes no toolpath: alone, there is nothing to play, said by name.
    let empty = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [], "passes": passes(20.0, 15.0)}));
    let go = AtomicBool::new(false);
    let why = begin_playback(&s, &setup).unwrap().build(&go).err().unwrap();
    assert!(why.starts_with("nothing to play") && why.contains("has no toolpath yet") && !why.contains("cam."), "{why}");
    // With a real pocket beside it, that one plays and the empty one is a note.
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let player = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    assert_eq!(player.operations().iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), [op.as_str()]);
    assert!(player.notes().len() == 1 && player.notes()[0].contains("has no toolpath yet"), "{:?}", player.notes());
    // The empty one comes first in the setup, so it is marked at the very start; a second empty
    // one after the pocket is marked at the pocket's end.
    assert!(player.skipped().len() == 1 && player.skipped()[0].id == empty && player.skipped()[0].at == 0.0, "{:?}", player.skipped());
    let late = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [], "passes": passes(20.0, 15.0)}));
    let both = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    assert_eq!(both.skipped().iter().map(|k| (k.id.as_str(), k.at)).collect::<Vec<_>>(), [(empty.as_str(), 0.0), (late.as_str(), both.duration())]);
    run(&mut s, "cam.operation.update", json!({"operation": late, "suppressed": true}));
    // Stopped while reading and while cutting.
    let stop = AtomicBool::new(true);
    assert_eq!(begin_playback(&s, &setup).unwrap().build(&stop).err().unwrap(), STOPPED);
    assert_eq!(player.stock(player.duration(), &stop).unwrap_err(), STOPPED);
    // No such setup; a setup whose operations are all suppressed.
    assert!(begin_playback(&s, "no such setup").is_err());
    for id in [&empty, &op] {
        run(&mut s, "cam.operation.update", json!({"operation": id, "suppressed": true}));
    }
    assert!(begin_playback(&s, &setup).is_err());
}

/// Stop pressed while Simulate makes a toolpath it is missing ends that toolpath too, and
/// nothing half made is kept.
#[test]
fn stop_reaches_a_toolpath_the_playback_is_making() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    // A stepover this small takes far longer than the stop below.
    let mut fine = passes(20.0, 15.0);
    fine["stepover"] = json!(0.002);
    fine["stepdown"] = json!(0.05);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": fine}));
    let stop = AtomicBool::new(false);
    let job = begin_playback(&s, &setup).unwrap();
    let (ended, waited) = std::thread::scope(|scope| {
        let making = scope.spawn(|| job.build(&stop).err());
        std::thread::sleep(std::time::Duration::from_millis(50));
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let clock = std::time::Instant::now();
        (making.join().unwrap(), clock.elapsed())
    });
    assert_eq!(ended.as_deref(), Some(STOPPED));
    assert!(waited.as_secs() < 5, "{waited:?}");
    assert_eq!(crate::cmd::manufacture_toolpath::operations_without_toolpath(&s), [op]);
}

#[test]
fn a_setup_on_the_umc_draws_the_machine_around_the_part_and_says_where_the_offset_was_put() {
    use solidcraft_doc::manufacture::model::{OffsetFrom, OffsetPlace};
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let go = AtomicBool::new(false);
    // No machine on the setup: nothing to draw, and nothing said about it.
    let bare = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    assert!(bare.machine(0.0, None).is_none());
    assert!(!bare.notes().iter().any(|n| n.contains("not drawn")), "{:?}", bare.notes());
    // A machine the job does not have: not drawn, and said.
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setup_mut(&setup).unwrap().machine = Some("no-such-mill".into());
    let missing = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    assert!(missing.machine(0.0, None).is_none());
    assert!(missing.notes().iter().any(|n| n.contains("not drawn") && n.contains("no-such-mill")), "{:?}", missing.notes());
    {
        let mfg = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
        mfg.machines.push(solidcraft_cam_kinematics::umc_750());
        mfg.setup_mut(&setup).unwrap().machine = Some("haas-umc-750".into());
    }
    let player = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    assert!(player.notes().iter().any(|n| n.contains("made-up place")), "{:?}", player.notes());
    let t = player.duration() * 0.5;
    let at = player.machine(t, None).unwrap().unwrap();
    assert!(!at.bodies.is_empty(), "{at:?}");
    // An upright tool stands B at 0, and the next moment keeps the C it was handed.
    assert!(at.joints[3].abs() < 1e-9, "{:?}", at.joints);
    let mut prev = at.joints.clone();
    prev[4] = 0.7;
    let next = player.machine(t, Some(&prev)).unwrap().unwrap();
    assert!((next.joints[4] - 0.7).abs() < 1e-9, "{:?}", next.joints);
    // With the offset typed in the setup, the machine is drawn there and the note goes.
    {
        let mfg = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
        mfg.setup_mut(&setup).unwrap().offset_place = Some(OffsetPlace { at: [-400.0, -200.0, -500.0], from: OffsetFrom::Typed });
    }
    let typed = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    assert!(!typed.notes().iter().any(|n| n.contains("made-up place")), "{:?}", typed.notes());
    let pose = typed.pose(t).unwrap().pose;
    let placed = typed.machine(t, None).unwrap().unwrap();
    // Upright, the rotaries stay at 0 and X and Y are the offset plus the tip in the setup's WCS.
    let wcs = solidcraft_cam_sim::process::wcs_frame(&s.doc.manufacture.setup(&setup).unwrap().wcs).unwrap();
    let tip = wcs.inverse().point(pose.tip);
    let j = &placed.joints;
    assert!(j.len() == 5 && j[3].abs() < 1e-9 && j[4].abs() < 1e-9, "{j:?}");
    assert!((j[2] - (-400.0 + tip.x)).abs() < 1e-6 && (j[1] - (-200.0 + tip.y)).abs() < 1e-6, "{j:?} {tip:?}");
}

#[test]
fn a_toolpaths_cut_time_is_the_same_on_its_row_in_simulate_and_on_the_playback() {
    use crate::cmd::manufacture_toolpath::shown_toolpaths;
    // George, 2026-12-24: he wants the estimated cut time on every toolpath: one number everywhere.
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    s.execute("cam.operation.generate", &json!({"operation": op})).unwrap();
    let simulated = |s: &mut crate::Session| s.execute("cam.simulate", &json!({"setup": setup})).unwrap();
    // No machine picked: nothing says how fast a rapid goes, so only the cutting is counted.
    let time = shown_toolpaths(&s)[0].cut_time;
    let sim = simulated(&mut s);
    assert!(time.feed_s > 0.0 && time.rapid_s.is_none() && sim["cycle_time"].is_null(), "{time:?} {sim}");
    assert!((time.total() - sim["feed_time"].as_f64().unwrap()).abs() < 1e-9, "{time:?} {sim}");
    // On a machine its rapids are in it, with no need to make the toolpath again.
    {
        let mfg = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
        mfg.machines.push(solidcraft_cam_kinematics::umc_750());
        mfg.setup_mut(&setup).unwrap().machine = Some("haas-umc-750".into());
    }
    s.execute("cam.operation.generate", &json!({"operation": op})).unwrap();
    let on = shown_toolpaths(&s)[0].cut_time;
    assert!(on.feed_s == time.feed_s && on.rapid_s.is_some_and(|r| r > 0.0), "{on:?}");
    let sim = simulated(&mut s);
    assert!((on.total() - sim["cycle_time"].as_f64().unwrap()).abs() < 1e-9, "{on:?} {sim}");
    let player = begin_playback(&s, &setup).unwrap().build(&AtomicBool::new(false)).unwrap();
    assert!((player.duration() - on.total()).abs() < 0.05, "played in {} s, {on:?}", player.duration());
}
