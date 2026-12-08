use std::sync::atomic::AtomicBool;

use serde_json::json;

use super::{RAPID_RATE, ToolOutline, begin_playback, rapid_rate};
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
    // Before anything moves the whole 64 x 44 x 21 stock is there; at the end, the stock the
    // stock view shows after the operation (same cutting; the grids may differ, so within the
    // pocket's wall area times a cell of each).
    let start = player.stock(0.0, &go).unwrap();
    assert!((volume(&start) - 64.0 * 44.0 * 21.0).abs() < 1e-6, "{}", volume(&start));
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
}

#[test]
fn a_playback_names_an_operation_it_leaves_out_and_opens_even_with_nothing_to_play() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    // A pocket on no faces makes no toolpath: alone, the playback still opens on the uncut stock
    // and says why nothing moves (things go through by default).
    let empty = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [], "passes": passes(20.0, 15.0)}));
    let go = AtomicBool::new(false);
    let idle = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    assert!(idle.duration() == 0.0 && idle.operations().is_empty() && idle.pose(0.0).is_none(), "{}", idle.duration());
    assert!(idle.notes().iter().any(|n| n.contains("has no toolpath yet") && !n.contains("cam.")), "{:?}", idle.notes());
    assert!((volume(&idle.stock(0.0, &go).unwrap()) - 64.0 * 44.0 * 21.0).abs() < 1e-6);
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
    // No such setup is refused; a setup whose operations are all suppressed opens uncut, noted.
    assert!(begin_playback(&s, "no such setup").is_err());
    for id in [&empty, &op] {
        run(&mut s, "cam.operation.update", json!({"operation": id, "suppressed": true}));
    }
    let none = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    assert!(none.duration() == 0.0 && none.notes().iter().any(|n| n.starts_with("nothing to play")), "{:?}", none.notes());
}

#[test]
fn rapids_play_at_the_setups_machine_speed_when_it_has_one() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let go = AtomicBool::new(false);
    // No machine: the stand-in rate.
    assert_eq!(rapid_rate(&s.doc.manufacture, None), RAPID_RATE);
    assert_eq!(rapid_rate(&s.doc.manufacture, Some("no such machine")), RAPID_RATE);
    let plain = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    // On the VF-2SS (1400 ipm rapids, 35,560 mm/min) the rapids take less time; the feed moves
    // take the same, so the setup is shorter but not by more than its rapids' share.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "machine": "haas-vf-2ss"}));
    let vf2 = rapid_rate(&s.doc.manufacture, Some("haas-vf-2ss"));
    assert!((vf2 - 1400.0 * 25.4).abs() < 1e-6, "{vf2}");
    let fast = begin_playback(&s, &setup).unwrap().build(&go).unwrap();
    assert!(fast.duration() < plain.duration(), "{} vs {}", fast.duration(), plain.duration());
    assert!(fast.duration() > plain.duration() * RAPID_RATE / vf2 - 1e-9);
    // A machine whose rapid feed is no speed falls back to the stand-in rate.
    for bad in [0.0, -5.0, f64::NAN, f64::INFINITY] {
        let mut mfg = (*s.doc.manufacture).clone();
        if let Some(m) = mfg.machines.iter_mut().find(|m| m.id == "haas-vf-2ss") {
            m.rapid_feed = bad;
        }
        assert_eq!(rapid_rate(&mfg, Some("haas-vf-2ss")), RAPID_RATE, "{bad}");
    }
}
