use super::*;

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
        edges: Arc::from([]),
        cell: 0.5,
        notes: Vec::new(),
    };
    stock_in(&mut st, 4.0, Ok(stock));
    assert!(st.stuck.is_none() && tried(&st));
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
