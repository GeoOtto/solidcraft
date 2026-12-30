use super::*;
use crate::scenario::Harness;

#[test]
fn the_first_speed_gets_through_the_setup_in_about_half_a_minute() {
    // 20 s plays as it is; 45 s needs 2x (22.5 s); an hour needs 200x (18 s); a week tops out.
    assert_eq!(SPEEDS[first_speed(20.0)], 1.0);
    assert_eq!(SPEEDS[first_speed(45.0)], 2.0);
    assert_eq!(SPEEDS[first_speed(3600.0)], 200.0);
    assert_eq!(SPEEDS[first_speed(7.0 * 86_400.0)], 500.0);
    assert_eq!(SPEEDS[first_speed(0.0)], 1.0);
    assert_eq!(SPEEDS[first_speed(f64::NAN)], 500.0);
}

#[test]
fn the_clock_reads_minutes_and_seconds() {
    assert_eq!(clock(0.0), "0:00");
    assert_eq!(clock(187.4), "3:07");
    assert_eq!(clock(3599.6), "60:00");
    assert_eq!(clock(-4.0), "0:00");
    assert_eq!(clock(f64::NAN), "0:00");
}

#[test]
fn the_tool_is_drawn_round_its_axis_whichever_way_it_points() {
    for axis in [Vec3::new(0.0, 0.0, 1.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, -1.0, 0.0), Vec3::new(0.6, 0.0, 0.8)] {
        let (u, w) = across(axis);
        assert!((u.len() - 1.0).abs() < 1e-12 && (w.len() - 1.0).abs() < 1e-12, "{axis:?}");
        assert!(u.dot(axis).abs() < 1e-12 && w.dot(axis).abs() < 1e-12 && u.dot(w).abs() < 1e-12, "{axis:?}");
    }
}

#[test]
fn the_playback_is_closed_until_opened_and_draws_nothing_then() {
    let ctx = egui::Context::default();
    assert!(!active(&ctx));
    let shared = state(&ctx);
    shared.lock().unwrap().on = true;
    assert!(active(&ctx));
    close(&mut shared.lock().unwrap());
    assert!(!active(&ctx));
}

#[test]
fn the_operations_bar_lays_each_operation_along_the_setups_time() {
    // 100 s: two operations and one skipped between them, one skipped before anything.
    let (blocks, marks) = lanes(100.0, &[(0.0, 25.0), (25.0, 100.0)], &[0.0, 25.0]);
    assert_eq!(blocks, [(0.0, 0.25), (0.25, 1.0)]);
    assert_eq!(marks, [0.0, 0.25]);
    // Times outside the setup or that are no number stay on the bar; an end before its start
    // makes an empty block, never a backwards one.
    let (blocks, marks) = lanes(100.0, &[(-5.0, 250.0), (60.0, 40.0), (f64::NAN, f64::INFINITY)], &[f64::NAN, 1e9]);
    assert_eq!(blocks, [(0.0, 1.0), (0.6, 0.6), (0.0, 0.0)]);
    assert_eq!(marks, [0.0, 1.0]);
    // A setup with no time puts everything at the start.
    for d in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(lanes(d, &[(1.0, 2.0)], &[3.0]), (vec![(0.0, 0.0)], vec![0.0]), "{d}");
    }
}

#[test]
fn the_step_controls_stop_the_playback_and_play_starts_over_at_the_end() {
    use ui_kit::HistoryTransport as T;
    // A playback 10 s long whose moves start every 2 s.
    let step = |at: f64, forward: bool| if forward { ((at / 2.0).floor() * 2.0 + 2.0).min(10.0) } else { ((at / 2.0).ceil() * 2.0 - 2.0).max(0.0) };
    let mut st = State { on: true, playing: true, at: 3.0, ..State::default() };
    press(&mut st, T::Forward, (0.0, 10.0), step);
    assert!(!st.playing && st.at == 4.0);
    press(&mut st, T::Back, (0.0, 10.0), step);
    assert_eq!(st.at, 2.0);
    press(&mut st, T::Last, (0.0, 10.0), step);
    assert_eq!(st.at, 10.0);
    // Play at the end starts over; pressed again it pauses where it is.
    press(&mut st, T::Play, (0.0, 10.0), step);
    assert!(st.playing && st.at == 0.0);
    st.at = 5.0;
    press(&mut st, T::Play, (0.0, 10.0), step);
    assert!(!st.playing && st.at == 5.0);
    st.playing = true;
    press(&mut st, T::First, (0.0, 10.0), step);
    assert!(st.at == 0.0 && !st.playing);
}

#[test]
fn simulates_marks_lie_at_their_moments_and_unplayed_moves_have_no_place() {
    let places = mark_places(10.0, &[Some(2.5), None, Some(10.0), Some(-1.0), Some(f64::NAN), Some(40.0)]);
    assert_eq!(places, vec![Some(0.25), None, Some(1.0), Some(0.0), Some(0.0), Some(1.0)]);
    // A setup with no time puts every found mark at the start rather than dividing by nothing.
    assert_eq!(mark_places(0.0, &[Some(3.0), None]), vec![Some(0.0), None]);
}

/// Bill's plate on small-16: the row said "Problems: 1" and the playback "found no problems", for a
/// problem that is no one move's.
#[test]
fn the_playback_never_says_no_problems_when_there_is_one_or_when_some_was_not_checked() {
    let none = tr!("ui.cam.playback_found_none").to_string();
    let mark = |move_index, again, red| PlayMark { operation: "op1".into(), move_index, again, red, text: "m".into() };
    assert_eq!(found_lines(&[], &[], false, None), vec![(none.clone(), false)]);
    let entry = found_lines(&[mark(None, false, false)], &[], false, None);
    assert_eq!(entry, vec![(tr!("ui.cam.warnings.problems", count = "1").to_string(), false)]);
    // One problem at three moves is one, as in the toolpath's row.
    let at_moves = [mark(Some(1), false, true), mark(Some(5), true, true), mark(Some(9), true, true)];
    assert_eq!(found_lines(&at_moves, &[], true, None), vec![(tr!("ui.cam.playback_found", count = "1").to_string(), true)]);
    let left = found_lines(&[], &["stopped".to_string()], false, None);
    assert_eq!(left, vec![(tr!("ui.cam.check_left", why = "stopped").to_string(), true)]);
    assert_eq!(found_lines(&at_moves, &["stopped".to_string()], true, None).len(), 2);
}

fn listed(st: &mut State, setup: &str, revision: (u64, u64)) -> Option<Vec<PlayMark>> {
    marks_for(st, setup, revision).map(|m| m.list.clone())
}

/// A stock that can't be made says why, once for each moment, and the next one made takes it back.
#[test]
fn a_stock_that_cannot_be_drawn_says_why_and_is_not_asked_for_again() {
    let mut st = State { at: 3.0, ..State::default() };
    stock_in(&mut st, 3.0, Err("too much detail".into()));
    assert_eq!(st.stuck, Some((3.0, "too much detail".into())));
    assert!(tried(&st), "the same moment is not cut over and over while it stands still");
    st.at = 4.0;
    assert!(!tried(&st), "the next moment is");
    let stock = ShownStock {
        operation: "op1".into(),
        positions: Arc::from([]),
        triangles: Arc::from([]),
        normals: Arc::from([]),
        struck: Arc::from([]),
        edges: Arc::from([]),
        cell: 0.5,
        finer: None,
        notes: Vec::new(),
    };
    stock_in(&mut st, 4.0, Ok(stock));
    assert!(st.stuck.is_none() && tried(&st));
}

#[test]
fn marks_hold_for_their_setup_until_the_design_changes() {
    let mark = PlayMark { operation: "op1".into(), move_index: Some(4), again: false, red: true, text: "Gouge".into() };
    let marks = Marks { setup: "s1".into(), revision: (1, 7), list: vec![mark.clone()], left: Vec::new() };
    let mut st = State { marks: Some(marks), ..State::default() };
    // Held for the design Simulate looked at, and only for their own setup.
    assert_eq!(listed(&mut st, "s1", (1, 7)), Some(vec![mark.clone()]));
    assert_eq!(listed(&mut st, "s2", (1, 7)), None);
    assert!(st.marks.is_some());
    // Closing the playback keeps them; an edit to the design drops them as out of date.
    close(&mut st);
    assert_eq!(listed(&mut st, "s1", (1, 7)), Some(vec![mark]));
    assert_eq!(listed(&mut st, "s1", (1, 8)), None);
    assert!(st.marks.is_none());
    // An empty list is "looked and found nothing", not "not looked".
    st.marks = Some(Marks { setup: "s1".into(), revision: (1, 8), list: Vec::new(), left: Vec::new() });
    assert_eq!(listed(&mut st, "s1", (1, 8)), Some(Vec::new()));
    // Marks found before an edit are out of date the moment the playback looks, even the first time.
    st.marks = Some(Marks {
        setup: "s1".into(),
        revision: (1, 8),
        list: vec![PlayMark { operation: "op1".into(), move_index: Some(0), again: false, red: false, text: "Old".into() }],
        left: Vec::new(),
    });
    assert_eq!(listed(&mut st, "s1", (1, 9)), None);
}

#[test]
fn a_machine_shape_is_drawn_as_closed_faces_where_its_body_is_placed() {
    let shift = |p: [f64; 3]| Vec3::new(p[0] + 10.0, p[1], p[2]);
    // A box is its six faces, moved with its body.
    let b = shape_quads(&Primitive::Box { min: [0.0; 3], max: [1.0, 2.0, 3.0] }, &shift);
    assert_eq!(b.len(), 6);
    assert!(b.iter().flatten().all(|p| (10.0..=11.0).contains(&p.x) && (0.0..=2.0).contains(&p.y) && (0.0..=3.0).contains(&p.z)));
    // A cylinder and a cone: a side and two caps a slice round, every point at its radius.
    let c = shape_quads(&Primitive::Cylinder { base: [0.0; 3], axis: [0.0, 0.0, 2.0], radius: 5.0, height: 4.0 }, &shift);
    assert_eq!(c.len(), 3 * BODY_SIDES);
    assert!(c.iter().flatten().all(|p| ((p.x - 10.0).det_hypot(p.y) - 5.0).abs() < 1e-9 || (p.x - 10.0).det_hypot(p.y) < 1e-9));
    assert!(c.iter().flatten().all(|p| (0.0..=4.0).contains(&p.z)));
    let f = shape_quads(&Primitive::Frustum { base: [0.0; 3], axis: [0.0, 0.0, 1.0], r0: 2.0, r1: 1.0, height: 3.0 }, &shift);
    assert!(f.iter().flatten().filter(|p| (p.z - 3.0).abs() < 1e-9).all(|p| (p.x - 10.0).det_hypot(p.y) <= 1.0 + 1e-9));
    // A shape with no direction draws nothing rather than a smear.
    assert!(shape_quads(&Primitive::Cylinder { base: [0.0; 3], axis: [0.0; 3], radius: 5.0, height: 4.0 }, &shift).is_empty());
}

/// George, 2026-12-24: the simulation's "tail" view, only the toolpath just behind the tool.
#[test]
fn the_tail_follows_the_tool_in_place_of_the_whole_toolpath_and_is_remembered() {
    use crate::manufacture_window::tests::{two_faces, wait_for};
    let mut h = two_faces();
    let setup = h.app.session.doc.manufacture.setups[0].id.clone();
    let made = h.app.run(crate::manufacture_toolpath_view::GENERATE_COMMAND, serde_json::json!({ "setup": setup }));
    assert!(made.is_ok(), "{made:?}");
    let ids: Vec<String> = h.app.session.doc.manufacture.setups[0].operations.iter().map(|o| o.id.clone()).collect();
    crate::manufacture_toolpath_view::set_selected(&h.ctx, &ids);
    start(&h.ctx, &setup, None);
    wait_for(&mut h, "playing", &|h| phase(&h.ctx) == "playing");
    let drawn = |h: &Harness| crate::manufacture_toolpath_view::drawn_toolpaths(&h.app, &h.ctx).len();
    let tail = |h: &Harness, at: f64| -> (Vec<scene::Line>, Vec3) {
        {
            let shared = state(&h.ctx);
            let mut st = shared.lock().unwrap();
            (st.playing, st.at) = (false, at);
        }
        let shown = shown(&h.app, &h.ctx).unwrap();
        (shown.tail, shown.tool.unwrap().tip)
    };
    let end = state(&h.ctx).lock().unwrap().player.as_ref().unwrap().1.duration();
    // All, as it was: the toolpaths whole, and no tail.
    crate::manufacture_toolpath_view::set_selected(&h.ctx, &ids);
    assert_eq!((drawn(&h), tail(&h, end / 2.0).0.len()), (2, 0));

    h.app.preferences.cam_play_lines = 1;
    assert_eq!(drawn(&h), 0, "in place of the whole toolpaths");
    // A 10 mm tool: 40 mm at least, 400 at most, wherever the slider is put.
    for k in 1..=20 {
        let (lines, tip) = tail(&h, end * f64::from(k) / 20.0);
        let long: f64 = lines.iter().flat_map(|l| l.points.windows(2)).map(|w| (w[1] - w[0]).len()).sum();
        assert!(long <= 400.0 + 1e-6, "{k}: {long} mm");
        let last = *lines.last().unwrap().points.last().unwrap();
        assert!((last - tip).len() < 1e-9, "{k}: it ends at the tool");
    }
    // The key still names the tail's colours, of every toolpath played: it doesn't come and go.
    assert_eq!(tail_of(&h.app, &h.ctx).as_ref(), Some(&ids));
    // Its toolpath's eye off hides it, as it hides the toolpath.
    let ops: Vec<&str> = ids.iter().map(String::as_str).collect();
    crate::manufacture_toolpath_view::set_ops_shown(&h.ctx, &ops, false);
    assert_eq!(tail_of(&h.app, &h.ctx), Some(Vec::new()));
    assert!(tail(&h, end / 2.0).0.is_empty());
    crate::manufacture_toolpath_view::set_ops_shown(&h.ctx, &ops, true);
    assert!(!tail(&h, end / 2.0).0.is_empty());

    h.app.preferences.cam_play_lines = 2;
    assert_eq!((drawn(&h), tail(&h, end / 2.0).0.len()), (0, 0));
    assert_eq!(tail_of(&h.app, &h.ctx), None, "no lines, so no key");
    // Closed, the toolpaths are back; opened again, the choice still holds.
    exit(&h.ctx);
    assert_eq!(drawn(&h), 2);
    h.frames(1);
    assert_eq!(h.app.preferences.cam_play_lines, 2);
}

#[test]
fn the_tail_is_never_a_speck_nor_the_whole_job() {
    let tool = |r: f64| ToolOutline { flutes: vec![[0.0, 0.0], [0.0, r], [20.0, r]], ..Default::default() };
    assert_eq!(tail_length(&tool(6.35)), [50.8, 508.0]);
    assert_eq!(tail_length(&tool(0.5)), [25.4, 40.0]);
    assert_eq!(tail_length(&ToolOutline::default()), [25.4, 25.4]);
}

#[test]
fn the_lines_round_the_one_being_run_are_always_as_many() {
    let program = PlayedText::new(20, "%\nO00020\nG20\nG0 X1.\nG1 Z-.1\nX2.\nM30\n%".into());
    let rows = |line| lines_round(Some((&program, line)), 40).split('\n').map(str::to_string).collect::<Vec<_>>();
    assert_eq!(rows(5), ["  G20", "  G0 X1.", "> G1 Z-.1", "  X2.", "  M30"]);
    assert_eq!(rows(1), ["", "", "> %", "  O00020", "  G20"]);
    assert_eq!(rows(2), ["", "  %", "> O00020", "  G20", "  G0 X1."]);
    assert_eq!(rows(8), ["  X2.", "  M30", "> %", "", ""]);
    assert_eq!(rows(0), vec![""; LINES_SHOWN]);
    assert_eq!(rows(usize::MAX), vec![""; LINES_SHOWN]);
    assert_eq!(lines_round(Some((&program, 5)), 8), "  G20\n  G0 X1.\n> G1 Z-…\n  X2.\n  M30");
    assert_eq!(lines_round(None, 40).split('\n').count(), LINES_SHOWN);
}

/// Simulate pressed on `setup`, up to its first picture.
fn played(h: &mut Harness, setup: &str, what: &str) {
    start(&h.ctx, setup, None);
    crate::manufacture_window::tests::wait_for(h, what, &|h| phase(&h.ctx) == "playing");
    h.frames(2);
}

fn spot(id: &str) -> egui::Pos2 {
    crate::scenario::handle_at(id).unwrap_or_else(|| panic!("{id} is drawn"))
}

fn click(h: &mut Harness, id: &str) {
    h.step(&serde_json::json!({"click": {"handle": id}})).unwrap();
    h.frames(2);
}

/// The simulation plays along the bottom of the view, and the panel
/// keeps its toolpaths, the one being cut lit.
#[test]
fn the_simulation_is_worked_from_the_bar_along_the_bottom_of_the_view() {
    let mut h = crate::manufacture_window::tests::two_faces();
    let setup = h.app.session.doc.manufacture.setups[0].id.clone();
    let ids: Vec<String> = h.app.session.doc.manufacture.setups[0].operations.iter().map(|o| o.id.clone()).collect();
    assert_eq!((bar::card_rect(&h.ctx), cutting(&h.ctx)), (None, None));
    played(&mut h, &setup, "playing");
    let view = h.app.viewport.rect.unwrap();
    let card = bar::card_rect(&h.ctx).unwrap();
    assert!(view.contains_rect(card) && card.height() < 160.0, "{card:?} in {view:?}");
    let mut covered = crate::shell::covered_rects(&h.app);
    covered.extend(h.app.viewport.layout.as_ref().map(|l| l.navigation));
    assert!(covered.iter().all(|r| !r.shrink(1.0).intersects(card)), "{covered:?} over {card:?}");
    // As low as it goes: any lower it would leave the view or stand on another bar.
    let lower = card.translate(egui::vec2(0.0, 32.0));
    assert!(!view.contains_rect(lower) || covered.iter().any(|r| r.intersects(lower)), "{card:?} in {view:?} beside {covered:?}");
    // Play and pause, and the speed, which is kept.
    let on = |h: &Harness| state(&h.ctx).lock().map(|st| (st.playing, st.at)).unwrap();
    if on(&h).0 {
        click(&mut h, "cam:playback-play");
    }
    assert!(!on(&h).0);
    click(&mut h, "cam:playback-speed");
    click(&mut h, "dialog:list:cam_playback_speed:100x");
    assert_eq!(speed_picked(&h.ctx), 100.0);
    // A press on the strip goes to that moment, and the toolpath cut then is the one lit.
    let end = state(&h.ctx).lock().unwrap().player.as_ref().unwrap().1.duration();
    let strip = spot("cam:playback-slider");
    h.step(&serde_json::json!({"click": [strip.x, strip.y]})).unwrap();
    h.frames(2);
    assert!((on(&h).1 / end - 0.5).abs() < 0.02 && !on(&h).0, "{} of {end}", on(&h).1);
    click(&mut h, "cam:playback-first");
    assert_eq!((on(&h).1, cutting(&h.ctx)), (0.0, Some(ids[0].clone())));
    click(&mut h, "cam:playback-last");
    assert_eq!((on(&h).1, cutting(&h.ctx)), (end, Some(ids[1].clone())));
    // Which lines show, kept for the next time.
    click(&mut h, "cam:playback-lines:tail");
    assert_eq!(h.app.preferences.cam_play_lines, 1);
    click(&mut h, "cam:playback-lines:all");
    assert_eq!(h.app.preferences.cam_play_lines, 0);
    // Esc ends it, and the bar goes.
    h.step(&serde_json::json!({"key": "Escape"})).unwrap();
    h.frames(2);
    assert_eq!((phase(&h.ctx).as_str(), bar::card_rect(&h.ctx), cutting(&h.ctx)), ("closed", None, None));
    // With the panel its Exit goes, so the simulation ends too.
    played(&mut h, &setup, "playing again");
    crate::manufacture_window::set_panel_visible(&mut h.app, false);
    h.frames(2);
    assert_eq!((phase(&h.ctx).as_str(), bar::card_rect(&h.ctx)), ("closed", None));
}

/// George, 2026-12-29: with one toolpath picked, Simulate plays only that one.
#[test]
fn with_one_toolpath_picked_only_it_is_played_on_the_stock_left_for_it() {
    let mut h = crate::manufacture_window::tests::two_faces();
    let setup = h.app.session.doc.manufacture.setups[0].id.clone();
    let ids: Vec<String> = h.app.session.doc.manufacture.setups[0].operations.iter().map(|o| o.id.clone()).collect();
    for (k, id) in ids.iter().enumerate() {
        start(&h.ctx, &setup, Some(id));
        crate::manufacture_window::tests::wait_for(&mut h, "playing", &|h| phase(&h.ctx) == "playing");
        h.frames(2);
        let (from, to) = {
            let shared = state(&h.ctx);
            let mut st = shared.lock().unwrap();
            st.playing = false;
            let ops = st.player.as_ref().unwrap().1.operations();
            assert_eq!(ops.len(), 2);
            (ops[k].start, ops[k].end)
        };
        let at = |h: &Harness| state(&h.ctx).lock().unwrap().at;
        click(&mut h, "cam:playback-first");
        assert_eq!((at(&h), cutting(&h.ctx)), (from, Some(id.clone())));
        // A step back goes no further than its start.
        click(&mut h, "cam:playback-back");
        assert_eq!(at(&h), from);
        click(&mut h, "cam:playback-last");
        assert_eq!((at(&h), cutting(&h.ctx)), (to, Some(id.clone())));
        // At its end the tool is its own, where its last move leaves it, not the next toolpath's.
        let player = state(&h.ctx).lock().unwrap().player.clone().unwrap().1;
        let tool = shown(&h.app, &h.ctx).unwrap().tool.unwrap();
        let own = player.pose(to - 1e-6).unwrap().pose.tip;
        let off = [tool.tip.x - own.x, tool.tip.y - own.y, tool.tip.z - own.z];
        // The last toolpath's end is the setup's: it is shown there, a hair further on.
        assert!(off.iter().all(|d| d.abs() < 1e-3), "{id}: {off:?}");
        assert!(player.tool(to - 1e-6).is_some_and(|t| t == tool.outline));
        assert!(state(&h.ctx).lock().unwrap().shown_at(&player) < to || to >= player.duration());
        // The bar is that toolpath alone: its middle is the middle of it.
        let strip = spot("cam:playback-slider");
        h.step(&serde_json::json!({"click": [strip.x, strip.y]})).unwrap();
        h.frames(2);
        assert!((at(&h) - (from + to) / 2.0).abs() < 0.02 * (to - from), "{} in {from} to {to}", at(&h));
        // Played from there it stops at its end.
        state(&h.ctx).lock().unwrap().speed = SPEEDS.len() - 1;
        click(&mut h, "cam:playback-play");
        crate::manufacture_window::tests::wait_for(&mut h, "its end", &|h| state(&h.ctx).lock().is_ok_and(|st| !st.playing));
        assert_eq!(at(&h), to);
        exit(&h.ctx);
    }
}

/// With one toolpath played its own problems are listed, and what is said of the whole setup; the
/// others are counted, so it never reads as if the setup had none.
#[test]
fn one_toolpaths_problems_are_listed_and_the_others_counted() {
    let mark = |op: &str, again, red| PlayMark { operation: op.into(), move_index: Some(1), again, red, text: "m".into() };
    let all = [mark("op1", false, false), mark("op2", false, true), mark("op2", true, true), mark("op3", false, false), mark("", false, false)];
    assert_eq!(marks_of(&all, None), (all.to_vec(), None));
    let (own, others) = marks_of(&all, Some("op1"));
    assert_eq!((own.iter().map(|m| m.operation.as_str()).collect::<Vec<_>>(), others), (vec!["op1", ""], Some((2, true))));
    let (own, others) = marks_of(&all[1..4], Some("op1"));
    let said = found_lines(&own, &[], false, others);
    let none = tr!("ui.cam.playback_found_none_one").to_string();
    assert_eq!(said, [(none.clone(), false), (tr!("ui.cam.playback_found_others", count = "2").to_string(), true)]);
    assert_eq!(found_lines(&[], &[], false, Some((0, false))), [(none, false)]);
}

/// Opens on the G-code when a Haas is picked, else the toolpaths. The lines of the program
/// show in the view and can be put away; what is picked by hand holds for the next Simulate.
#[test]
fn the_bar_switches_between_the_toolpaths_and_the_g_code() {
    let mut h = crate::manufacture_window::tests::two_faces();
    let setup = h.app.session.doc.manufacture.setups[0].id.clone();
    played(&mut h, &setup, "with no machine");
    assert_eq!((played_line(&h.ctx), plays_program(&h.ctx)), (None, false));
    crate::scenario::clear_handles();
    h.frames(1);
    assert!(crate::scenario::handle_at("cam:playback-program").is_none());
    exit(&h.ctx);
    h.app.run("cam.machine.add", serde_json::json!({"machine": "haas-umc-750"})).unwrap();
    h.app.run("cam.setup.update", serde_json::json!({"setup": setup, "machine": "haas-umc-750"})).unwrap();
    h.frames(2);
    played(&mut h, &setup, "on the machine");
    assert!(played_line(&h.ctx).is_some(), "it starts on the G-code");
    assert!(crate::scenario::handle_at("cam:playback-program").is_some());
    click(&mut h, "cam:playback-program-close");
    crate::scenario::clear_handles();
    h.frames(1);
    assert!(crate::scenario::handle_at("cam:playback-program").is_none(), "put away");
    click(&mut h, "cam:playback-view");
    click(&mut h, "menu:cam_playback_show_program");
    assert!(crate::scenario::handle_at("cam:playback-program").is_some(), "and back");
    h.step(&serde_json::json!({"key": "Escape"})).unwrap();
    h.frames(2);
    assert_eq!(phase(&h.ctx), "playing", "Esc closes the menu first");
    // A Mazak's programs can't be read back yet: it opens on the toolpaths.
    for (made_by, from_program) in [("mazak-smooth", false), ("haas-ngc", true)] {
        exit(&h.ctx);
        std::sync::Arc::make_mut(&mut h.app.session.doc_mut().manufacture).machines[0].post = made_by.into();
        h.frames(2);
        played(&mut h, &setup, made_by);
        assert_eq!((played_line(&h.ctx).is_some(), plays_program(&h.ctx)), (from_program, from_program), "{made_by}");
    }
    click(&mut h, "cam:playback-speed");
    click(&mut h, "dialog:list:cam_playback_speed:100x");
    for (pick, from_program) in [("toolpath", false), ("program", true), ("toolpath", false)] {
        click(&mut h, &format!("cam:playback-plays:{pick}"));
        crate::manufacture_window::tests::wait_for(&mut h, pick, &|h| phase(&h.ctx) == "playing");
        h.frames(2);
        assert_eq!((played_line(&h.ctx).is_some(), speed_picked(&h.ctx)), (from_program, 100.0), "{pick}");
    }
    exit(&h.ctx);
    played(&mut h, &setup, "again");
    assert_eq!(played_line(&h.ctx), None, "the pick holds for the next Simulate");
}

/// What the bar says without a press: how much was found, and that some of it was not looked at.
/// Never clear while anything was left out.
#[test]
fn the_bars_counts_are_the_rows_and_never_clear_with_something_unchecked() {
    let mark = |again, red| PlayMark { operation: "op1".into(), move_index: Some(1), again, red, text: "m".into() };
    let marks = [mark(false, true), mark(true, true), mark(false, false), mark(false, false)];
    assert_eq!(bar::summed(None), (0, 0, true));
    assert_eq!(bar::summed(Some((&marks, &[]))), (1, 2, false));
    assert_eq!(bar::summed(Some((&[], &["stopped".to_string()]))), (0, 0, true));
    assert_eq!(bar::summed(Some((&[], &[]))), (0, 0, false));
}

/// Where the G-code can't be followed the box of lines says so; it stood empty all through such a
/// toolpath (George, 2026-12-29: "Gcode simulation didn't work when tilted").
#[test]
fn a_toolpath_not_played_from_the_g_code_says_so_and_only_that_one() {
    let notes = ["'Slope' is played from its toolpath, not the program: line 40, a rotary is turned".to_string()];
    assert_eq!(bar::why_not_from_program(&notes, "Slope"), Some(notes[0].as_str()));
    assert_eq!(bar::why_not_from_program(&notes, "Slo"), None);
    assert_eq!(bar::why_not_from_program(&[], "Slope"), None);
}
