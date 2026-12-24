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
    press(&mut st, T::Forward, 10.0, step);
    assert!(!st.playing && st.at == 4.0);
    press(&mut st, T::Back, 10.0, step);
    assert_eq!(st.at, 2.0);
    press(&mut st, T::Last, 10.0, step);
    assert_eq!(st.at, 10.0);
    // Play at the end starts over; pressed again it pauses where it is.
    press(&mut st, T::Play, 10.0, step);
    assert!(st.playing && st.at == 0.0);
    st.at = 5.0;
    press(&mut st, T::Play, 10.0, step);
    assert!(!st.playing && st.at == 5.0);
    st.playing = true;
    press(&mut st, T::First, 10.0, step);
    assert!(st.at == 0.0 && !st.playing);
}

#[test]
fn simulates_marks_lie_at_their_moments_and_unplayed_moves_have_no_place() {
    let places = mark_places(10.0, &[Some(2.5), None, Some(10.0), Some(-1.0), Some(f64::NAN), Some(40.0)]);
    assert_eq!(places, vec![Some(0.25), None, Some(1.0), Some(0.0), Some(0.0), Some(1.0)]);
    // A setup with no time puts every found mark at the start rather than dividing by nothing.
    assert_eq!(mark_places(0.0, &[Some(3.0), None]), vec![Some(0.0), None]);
}

#[test]
fn marks_hold_for_their_setup_until_the_design_changes() {
    let mark = PlayMark { operation: "op1".into(), move_index: 4, red: true, text: "Gouge".into() };
    let mut st = State { marks: Some(Marks { setup: "s1".into(), revision: (1, 7), list: vec![mark.clone()] }), ..State::default() };
    // Held for the design Simulate looked at, and only for their own setup.
    assert_eq!(marks_for(&mut st, "s1", (1, 7)), Some(&[mark.clone()][..]));
    assert_eq!(marks_for(&mut st, "s2", (1, 7)), None);
    assert!(st.marks.is_some());
    // Closing the playback keeps them; an edit to the design drops them as out of date.
    close(&mut st);
    assert_eq!(marks_for(&mut st, "s1", (1, 7)), Some(&[mark][..]));
    assert_eq!(marks_for(&mut st, "s1", (1, 8)), None);
    assert!(st.marks.is_none());
    // An empty list is "looked and found nothing", not "not looked".
    st.marks = Some(Marks { setup: "s1".into(), revision: (1, 8), list: Vec::new() });
    assert_eq!(marks_for(&mut st, "s1", (1, 8)), Some(&[][..]));
    // Marks found before an edit are out of date the moment the playback looks, even the first time.
    st.marks = Some(Marks {
        setup: "s1".into(),
        revision: (1, 8),
        list: vec![PlayMark { operation: "op1".into(), move_index: 0, red: false, text: "Old".into() }],
    });
    assert_eq!(marks_for(&mut st, "s1", (1, 9)), None);
}

/// George, 2026-12-24: the simulation's "tail" view, only the toolpath just behind the tool.
#[test]
fn the_tail_follows_the_tool_in_place_of_the_whole_toolpath_and_is_remembered() {
    use crate::manufacture_window::tests::{two_faces, wait_for};
    let (mut h, setup) = two_faces();
    let made = h.app.run(crate::manufacture_toolpath_view::GENERATE_COMMAND, serde_json::json!({ "setup": setup }));
    assert!(made.is_ok(), "{made:?}");
    open_for(&h.app, &h.ctx, &setup);
    wait_for(&mut h, "playing", &|h| phase(&h.ctx) == "playing");
    let drawn = |h: &Harness| crate::manufacture_toolpath_view::drawn(&h.app, &h.ctx);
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
    assert_eq!((drawn(&h), tail(&h, end / 2.0).0.len()), (true, 0));

    h.app.preferences.cam_play_lines = 1;
    assert!(!drawn(&h), "in place of the whole toolpaths");
    // A 10 mm tool: 40 mm at least, 400 at most, wherever the slider is put.
    for k in 1..=20 {
        let (lines, tip) = tail(&h, end * f64::from(k) / 20.0);
        let long: f64 = lines.iter().flat_map(|l| l.points.windows(2)).map(|w| (w[1] - w[0]).len()).sum();
        assert!(long <= 400.0 + 1e-6, "{k}: {long} mm");
        let last = *lines.last().unwrap().points.last().unwrap();
        assert!((last - tip).len() < 1e-9, "{k}: it ends at the tool");
    }
    // The toolpaths hidden, it is hidden too.
    crate::manufacture_toolpath_view::set_shown(&h.ctx, false);
    assert!(tail(&h, end / 2.0).0.is_empty());
    crate::manufacture_toolpath_view::set_shown(&h.ctx, true);
    assert!(!tail(&h, end / 2.0).0.is_empty());

    h.app.preferences.cam_play_lines = 2;
    assert_eq!((drawn(&h), tail(&h, end / 2.0).0.len()), (false, 0));
    // Closed, the toolpaths are back; opened again, the choice still holds.
    close(&mut state(&h.ctx).lock().unwrap());
    assert!(drawn(&h));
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
