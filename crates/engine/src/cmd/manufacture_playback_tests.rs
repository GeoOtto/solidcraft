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

/// The plate in three vises (G54, G55 200 mm along X, G56 400 mm): played by tool, the pocket is
/// cut in each vise in turn, the tool 200 mm further along in each, each copy's stock cut as far
/// as its own program has come, and the vise the setup does not have never played. By part, two
/// operations finish each part before the next (plan #608).
#[test]
fn a_setup_cut_in_three_vises_plays_every_copy_in_the_posted_order() {
    use std::sync::Arc;

    use solidcraft_doc::manufacture::model::RunOrder;
    let library = crate::cmd::manufacture_fixture_solids::tests::folder();
    let (mut s, setup, op, _) = crate::cmd::manufacture_part_check::tests::plate_in_three_vises(library.path());
    let go = AtomicBool::new(false);
    let player = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    let names: Vec<&str> = player.operations().iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names.len(), 3, "{names:?}");
    assert!(names[0].ends_with("in vise (G54)") && names[1].ends_with("in vise-2 (G55)") && names[2].ends_with("in vise-3 (G56)"), "{names:?}");
    assert!(player.operations().iter().all(|o| o.id == op), "{names:?}");
    assert!(!format!("{:?}", player.operations()).contains("gone"));
    let ops = player.operations();
    assert!(ops.windows(2).all(|w| w[0].end <= w[1].start + 1e-9), "{ops:?}");
    // The same moment of the program in each vise: the tool 200 mm along X each time.
    let into = |k: usize| ops[k].start + (ops[k].end - ops[k].start) * 0.5;
    let at = |k: usize| player.pose(into(k)).unwrap();
    for (k, name) in names.iter().enumerate().skip(1) {
        let (a, b) = (at(0), at(k));
        assert!((b.pose.tip.x - a.pose.tip.x - 200.0 * k as f64).abs() < 1e-6 && (b.pose.tip.y - a.pose.tip.y).abs() < 1e-6, "{a:?} {b:?}");
        assert_eq!(b.operation, k);
        assert_eq!(player.operation(into(k)).map(|o| o.name.as_str()), Some(*name));
    }
    // Every copy uncut at the start and cut at the end: three times one copy.
    let start = player.stock(0.0, &go).unwrap();
    let end = player.stock(player.duration(), &go).unwrap();
    let i = s.doc.manufacture.setups.iter().position(|x| x.id == setup).unwrap();
    let kept = std::mem::take(&mut Arc::make_mut(&mut s.doc_mut().manufacture).setups[i].run_on);
    let alone = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    let still_one = begin_stock_view(&s, &op).unwrap().run(&go).unwrap();
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[i].run_on = kept;
    let (start1, end1) = (alone.stock(0.0, &go).unwrap(), alone.stock(alone.duration(), &go).unwrap());
    assert!((volume(&start) - 3.0 * volume(&start1)).abs() < 1e-6 * volume(&start), "{} vs 3 x {}", volume(&start), volume(&start1));
    assert!((volume(&end) - 3.0 * volume(&end1)).abs() < 1e-6 * volume(&end), "{} vs 3 x {}", volume(&end), volume(&end1));
    // One tool all through: the copies follow each other with no tool change between them
    // (Verify Vera on #636), each the operation's own length.
    let own = alone.operations()[0].end - alone.operations()[0].start;
    assert!(ops.iter().all(|o| (o.end - o.start - own).abs() < 1e-9), "{ops:?} vs {own}");
    // Between vises the tool goes up, across and down at the rapid rate (Verify Vera on #636):
    // half way it is over the next vise's side of the move, above every copy's stock (top 21).
    let links: f64 = ops.windows(2).map(|w| w[1].start - w[0].end).sum();
    assert!(ops.windows(2).all(|w| w[1].start - w[0].end > 0.0), "{ops:?}");
    for w in ops.windows(2) {
        let mid = player.pose((w[0].end + w[1].start) / 2.0).unwrap();
        assert!(mid.pose.rapid && mid.pose.tip.z > 21.0, "{mid:?}");
    }
    assert!((player.duration() - (alone.duration() + 2.0 * own + links)).abs() < 1e-6 * player.duration());
    // No offset place typed: played over the top, and said (Verify Vera on #640).
    assert!(
        player.notes().iter().any(|n| n.starts_with("The moves between vises are played going over at ") && n.contains("G53 Z0.")),
        "{:?}",
        player.notes()
    );
    // Half way through vise-2: the first copy cut, the second part cut, the third uncut.
    let mid = player.stock(into(1), &go).unwrap();
    let whole = 2.0 * volume(&start1) + volume(&end1);
    assert!(volume(&mid) < whole - 1.0 && volume(&mid) > volume(&start1) + 2.0 * volume(&end1) + 1.0, "{}", volume(&mid));
    // A problem found in the holding vise is marked in the holding vise's run.
    let t = player.time_of(&op, 0).unwrap();
    assert!(t >= ops[0].start - 1e-9 && t <= ops[0].end, "{t} {ops:?}");
    // Stepping walks from the start to the end and back through every vise.
    let (mut t, mut steps) = (0.0, 0);
    while t < player.duration() && steps < 100_000 {
        let next = player.step(t, true);
        assert!(next > t && next <= player.duration(), "{next} after {t}");
        (t, steps) = (next, steps + 1);
    }
    assert!(t == player.duration() && steps > 9, "{steps}");
    while t > 0.0 && steps < 200_000 {
        let back = player.step(t, false);
        assert!(back < t && back >= 0.0, "{back} before {t}");
        (t, steps) = (back, steps + 1);
    }
    // "Show in-process stock" shows every copy after the operation too.
    let still = begin_stock_view(&s, &op).unwrap().run(&go).unwrap();
    assert!((volume(&still) - 3.0 * volume(&still_one)).abs() < 1e-6 * volume(&still), "{} vs 3 x {}", volume(&still), volume(&still_one));
    // By part, with a second operation: each part finished before the next.
    // A Manual NC entry and an operation with nothing to cut between the two never change the
    // order: one rule with the post (Verify Vera on #636).
    let floor = crate::cmd::manufacture_toolpath::tests::floor_face(&s);
    let stop = json!({"kind": "three_axis", "strategy": "manual_nc", "action": "stop", "text": "flip part"});
    crate::cmd::manufacture_toolpath::tests::run(&mut s, "cam.operation.create", json!({"setup": setup, "kind": stop}));
    add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [], "passes": passes(20.0, 15.0)}));
    let second = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let by_tool = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    let order =
        |p: &super::Player| p.operations().iter().map(|o| (o.id.clone(), o.name.rsplit_once(" in ").unwrap().1.to_string())).collect::<Vec<_>>();
    let runs = ["vise (G54)", "vise-2 (G55)", "vise-3 (G56)"];
    let want = |seq: &[(&String, usize)]| seq.iter().map(|(id, r)| ((*id).clone(), runs[*r].to_string())).collect::<Vec<_>>();
    assert_eq!(order(&by_tool), want(&[(&op, 0), (&op, 1), (&op, 2), (&second, 2), (&second, 1), (&second, 0)]));
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[i].run_order = RunOrder::ByPart;
    let by_part = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    assert_eq!(order(&by_part), want(&[(&op, 0), (&second, 0), (&op, 1), (&second, 1), (&op, 2), (&second, 2)]));
    // The holding offset's place typed (Z -15 in): every move between vises is played at machine
    // Z home, as the post goes (G53 Z0.): the tip at -(place Z + tool length) on the work Z, and
    // nothing said (Verify Vera on #640).
    use solidcraft_doc::manufacture::model::{OffsetFrom, OffsetPlace};
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[i].offset_place = Some(OffsetPlace { at: [-400.0, -200.0, -381.0], from: OffsetFrom::Typed });
    let homed = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    assert!(!homed.notes().iter().any(|n| n.starts_with("The moves between vises")), "{:?}", homed.notes());
    let length = super::tool_length(&s.doc.manufacture, &op).unwrap();
    let wcs = crate::cmd::manufacture_toolpath::Frame::of_wcs(&s.doc.manufacture.setups[i].wcs).unwrap();
    let hops = homed.operations();
    let mut moves = 0;
    for w in hops.windows(2).filter(|w| w[0].name.rsplit_once(" in ").map(|x| x.1) != w[1].name.rsplit_once(" in ").map(|x| x.1)) {
        let mid = homed.pose((w[0].end + w[1].start) / 2.0).unwrap();
        let z = wcs.point_in([mid.pose.tip.x, mid.pose.tip.y, mid.pose.tip.z])[2];
        assert!(mid.pose.rapid && (z - (381.0 - length)).abs() < 1e-6, "{z} vs {} {mid:?}", 381.0 - length);
        moves += 1;
    }
    assert_eq!(moves, 2);
    // Higher than over the top, so longer.
    assert!(homed.duration() > by_part.duration(), "{} {}", homed.duration(), by_part.duration());
    // The rows' cut times count every vise that runs (the one left out doesn't), so the setup's
    // total is what plays, less the moves between (Verify Vera, #840 after #846).
    {
        let mfg = Arc::make_mut(&mut s.doc_mut().manufacture);
        mfg.machines.push(solidcraft_cam_kinematics::umc_750());
        mfg.setups[i].machine = Some("haas-umc-750".into());
    }
    s.execute("cam.operation.generate", &json!({"setup": setup})).unwrap();
    let rows: Vec<_> = crate::cmd::manufacture_toolpath::shown_toolpaths(&s).into_iter().map(|t| t.cut_time).filter(|t| t.total() > 0.0).collect();
    assert!(rows.len() == 2 && rows.iter().all(|t| t.vises == 3 && t.rapid_s.is_some_and(|r| r > 0.0)), "{rows:?}");
    let played = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    let hops = played.operations();
    let between: f64 = hops.windows(2).map(|w| w[1].start - w[0].end).sum();
    let total: f64 = rows.iter().map(|t| t.total()).sum();
    assert!(
        between > 0.0 && (total - (played.duration() - between)).abs() < 0.05,
        "{total} s, played in {} s, {between} s between",
        played.duration()
    );
}

/// A copy whose vise could not be placed is cut by the post but not played: the visit after it
/// gets no move drawn into it, since the program never goes straight past it (Verify Vera on
/// #641); a Manual NC entry or a left-out slot between two cuts changes nothing.
#[test]
fn no_move_is_played_straight_past_a_copy_that_could_not_be_placed() {
    use solidcraft_doc::manufacture::model::Visit;
    let slots = [(Visit::Cuts, Some(0)), (Visit::Typed, None), (Visit::Cuts, Some(1))];
    // By part over three runs, the middle one unplaced: 0 then (unplaced) then 2.
    let visits = [(0, Some(0)), (1, Some(0)), (2, Some(0)), (0, None), (1, None), (2, None), (0, Some(1)), (1, Some(1)), (2, Some(1))];
    let (order, gap) = super::played_order(&visits, &slots);
    assert_eq!(order, [(0, 0), (1, 0), (0, 1), (1, 1)]);
    assert_eq!(gap, [false, false, true, false]);
    // Every copy placed: no gap anywhere.
    let all = [(0, Some(0)), (2, Some(0)), (0, Some(1)), (2, Some(1))];
    assert_eq!(super::played_order(&all, &slots).1, [false; 4]);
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

/// Puts the VF-2 of the post's tests on `setup`.
fn on_the_vf2(s: &mut crate::Session, setup: &str) {
    let mfg = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    mfg.machines.push(crate::cmd::manufacture_output::tests::vf2());
    mfg.setup_mut(setup).unwrap().machine = Some("vf2ss".into());
}

#[test]
fn a_setup_played_from_its_program_cuts_the_same_stock_and_says_the_line() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let pocket = json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)});
    // Two of one name, told apart by their order.
    let ops: Vec<String> = (0..2).map(|_| add_op(&mut s, &setup, pocket.clone())).collect();
    for op in &ops {
        run(&mut s, "cam.operation.update", json!({"operation": op, "name": "Pocket"}));
    }
    let go = AtomicBool::new(false);
    // No machine: the toolpaths are played, and it says why.
    let bare = begin_playback(&s, &setup).unwrap().from_program().build(&go).unwrap();
    assert!(bare.programs().is_empty() && bare.line(1.0).is_none(), "{:?}", bare.programs());
    assert!(bare.notes().iter().any(|n| n.contains("toolpaths are played") && n.contains("no machine")), "{:?}", bare.notes());
    on_the_vf2(&mut s, &setup);
    let own = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    assert!(own.programs().is_empty() && own.line(1.0).is_none());
    let player = begin_playback(&s, &setup).unwrap().from_program().build(&go).unwrap();
    assert!(!player.notes().iter().any(|n| n.contains("played")), "{:?}", player.notes());
    assert_eq!(player.operations().iter().map(|o| &o.id).collect::<Vec<_>>(), ops.iter().collect::<Vec<_>>());
    let (a, b) = (own.stock(own.duration(), &go).unwrap(), player.stock(player.duration(), &go).unwrap());
    assert!((volume(&a) - volume(&b)).abs() < 1.0, "{} vs {}", volume(&a), volume(&b));
    // The line runs forward with the clock, and each says where the tool is then.
    let [program] = player.programs() else { panic!("{:?}", player.programs()) };
    let lines: Vec<&str> = program.text.lines().collect();
    let mut last = 0;
    for k in 0..=200 {
        let at = player.line(player.duration() * f64::from(k) / 200.0).unwrap();
        assert!(at.program == 0 && at.line >= last, "{at:?} after {last}");
        last = at.line;
        let text = lines[at.line - 1];
        assert!(text.contains(['X', 'Y', 'Z', 'I', 'J']), "{}: {text}", at.line);
    }
    // The first operation's lines come before the second's comment, the second's after it.
    let comments: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| **l == "(POCKET)").map(|(i, _)| i + 1).collect();
    assert_eq!(comments.len(), 2, "{}", program.text);
    let line_in = |k: usize| player.line((player.operations()[k].start + player.operations()[k].end) / 2.0).unwrap().line;
    assert!(comments[0] < line_in(0) && line_in(0) < comments[1] && comments[1] < line_in(1), "{comments:?} {} {}", line_in(0), line_in(1));
    // A place found on the toolpath is the same place on the program's clock.
    let st = s.world_state().unwrap();
    let (tp, _, _) = crate::cmd::manufacture_toolpath::toolpath_of(&s, &st, &ops[0]).unwrap();
    let middle = tp.moves.len() / 2;
    let (p, q) = (own.pose(own.time_of(&ops[0], middle).unwrap()).unwrap(), player.pose(player.time_of(&ops[0], middle).unwrap()).unwrap());
    let off = (p.pose.tip.x - q.pose.tip.x).abs().max((p.pose.tip.y - q.pose.tip.y).abs()).max((p.pose.tip.z - q.pose.tip.z).abs());
    assert!(off < 0.01, "{p:?} {q:?}");
}

#[test]
fn what_the_program_cannot_be_followed_in_is_played_from_its_toolpath_and_a_probe_never_cuts() {
    use solidcraft_kernel::FaceSurface;

    use crate::cmd::manufacture_toolpath::tests::{face_named, front_bottom_edge, hole_face, probe_tool};
    let (mut s, setup) = plate();
    on_the_vf2(&mut s, &setup);
    run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
    let (floor, hole, edge) = (floor_face(&s), hole_face(&s), front_bottom_edge(&s));
    let east = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.x > 0.99 && (point.x - 60.0).abs() < 1e-9));
    let contour = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(20.0, 0.0), "side": "outside"});
    let mut named = |name: &str, comp: &str, kind| {
        let op = add_op(&mut s, &setup, kind);
        run(&mut s, "cam.operation.update", json!({"operation": op, "name": name, "compensation": comp}));
    };
    named("Pocket", "computer", json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    named("Holes", "computer", json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "peck", "peck": 2.0}}));
    named("Side by wear", "wear", contour.clone());
    named("Side by control", "control", contour);
    run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "P", "name": "Probe side", "kind": {"kind": "three_axis", "strategy": "probe", "probe": "surface_x", "target": [east]},
               "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"}),
    );
    let go = AtomicBool::new(false);
    let own = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    let player = begin_playback(&s, &setup).unwrap().from_program().build(&go).unwrap();
    let said: Vec<&String> = player.notes().iter().filter(|n| n.contains("from its toolpath")).collect();
    assert!(said.len() == 1 && said[0].starts_with("'Side by control'") && said[0].contains("line "), "{:?}", player.notes());
    // Each of the others says its line, half way through it.
    let lines: Vec<(&str, bool)> = player.operations().iter().map(|o| (o.name.as_str(), player.line((o.start + o.end) / 2.0).is_some())).collect();
    assert_eq!(lines, [("Pocket", true), ("Holes", true), ("Side by wear", true), ("Side by control", false)], "{:?}", player.notes());
    // The probe is played by neither, though its moves are in the program.
    assert!(player.programs()[0].text.contains("PROBE SIDE"), "{}", player.programs()[0].text);
    let (a, b) = (own.stock(own.duration(), &go).unwrap(), player.stock(player.duration(), &go).unwrap());
    assert!((volume(&a) - volume(&b)).abs() < 1.0, "{} vs {}", volume(&a), volume(&b));
}

/// Verify Vera on #869: a toolpath is never played with another one's moves for having its name.
#[test]
fn toolpaths_of_one_name_are_never_played_with_each_others_moves() {
    use solidcraft_kernel::FaceSurface;

    use solidcraft_doc::manufacture::model::{NcTime, NcTimeParts, NcTimeSection};

    use crate::cmd::manufacture_toolpath::tests::{face_named, positional};
    let go = AtomicBool::new(false);
    // The first of two is refused by the post (a tilted plane on a vertical): the name in the
    // program is the second's.
    let (mut s, setup) = plate();
    on_the_vf2(&mut s, &setup);
    run(&mut s, "solid.cylinder", json!({"radius": 2, "height": 8, "base": [30, 0, 10], "axis": [0, 1, 0], "operation": "cut", "targets": ["Part"]}));
    let side = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 2.0).abs() < 1e-9));
    let floor = floor_face(&s);
    let pocket = json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)});
    let tilted = positional(json!({"strategy": "drill", "holes": [side], "cycle": {"cycle": "drill", "dwell_s": 0.0}}));
    for kind in [tilted, pocket.clone()] {
        let op = add_op(&mut s, &setup, kind);
        run(&mut s, "cam.operation.update", json!({"operation": op, "name": "One name"}));
    }
    let player = begin_playback(&s, &setup).unwrap().from_program().build(&go).unwrap();
    let middle = |k: usize| (player.operations()[k].start + player.operations()[k].end) / 2.0;
    assert!(player.line(middle(0)).is_none() && player.line(middle(1)).is_some(), "{:?}", player.notes());
    let said: Vec<&String> = player.notes().iter().filter(|n| n.contains("from its toolpath")).collect();
    assert!(said.len() == 1 && said[0].contains("left out of the program"), "{:?}", player.notes());

    // Three of one name in three vises, run back and forth between them: none can be told from the
    // others, so each is played from its own toolpath.
    let library = crate::cmd::manufacture_fixture_solids::tests::folder();
    let (mut s, setup, op, _) = crate::cmd::manufacture_part_check::tests::plate_in_three_vises(library.path());
    on_the_vf2(&mut s, &setup);
    let mut ops = vec![op];
    let kind = serde_json::to_value(&s.doc.manufacture.setup(&setup).unwrap().operations[0].kind).unwrap();
    ops.extend((0..2).map(|_| add_op(&mut s, &setup, kind.clone())));
    for op in &ops {
        run(&mut s, "cam.operation.update", json!({"operation": op, "name": "One name"}));
    }
    let player = begin_playback(&s, &setup).unwrap().from_program().build(&go).unwrap();
    assert!(player.programs().is_empty(), "{:?}", player.notes());
    assert_eq!(player.notes().iter().filter(|n| n.contains("3 toolpaths have this name")).count(), 3, "{:?}", player.notes());
    // With a name of its own the third is played from the program.
    run(&mut s, "cam.operation.update", json!({"operation": ops[2], "name": "Its own"}));
    let player = begin_playback(&s, &setup).unwrap().from_program().build(&go).unwrap();
    assert_eq!(player.notes().iter().filter(|n| n.contains("2 toolpaths have this name")).count(), 2, "{:?}", player.notes());
    let own = player.operations().iter().find(|o| o.id == ops[2]).unwrap();
    assert!(player.line((own.start + own.end) / 2.0).is_some(), "{:?}", player.notes());

    // Nor does one get the time of another that is written as it is in a vise.
    for (op, name) in [(&ops[0], "Face"), (&ops[1], "Face - G55")] {
        run(&mut s, "cam.operation.update", json!({"operation": op, "name": name}));
    }
    let section = |name: &&str| NcTimeSection { name: Some((*name).to_string()), operation: None, parts: NcTimeParts::default() };
    let mut time = NcTime { sections: ["FACE", "FACE - G55", "ITS OWN"].iter().map(section).collect(), ..NcTime::default() };
    crate::cmd::manufacture_machine_check::name_operations(&mut time, s.doc.manufacture.setup(&setup).unwrap(), &|_| true);
    let timed: Vec<Option<&str>> = time.sections.iter().map(|s| s.operation.as_deref()).collect();
    assert_eq!(timed, [None, None, Some(ops[2].as_str())]);
}
