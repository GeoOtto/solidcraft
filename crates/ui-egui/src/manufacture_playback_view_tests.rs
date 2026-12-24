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

/// Bill's plate on small-16: the row said "Problems: 1" and the playback "found no problems", for a
/// problem that is no one move's.
#[test]
fn the_playback_never_says_no_problems_when_there_is_one_or_when_some_was_not_checked() {
    let none = tr!("ui.cam.playback_found_none").to_string();
    let mark = |move_index, again, red| PlayMark { operation: "op1".into(), move_index, again, red, text: "m".into() };
    assert_eq!(found_lines(&[], &[], false), vec![(none.clone(), false)]);
    let entry = found_lines(&[mark(None, false, false)], &[], false);
    assert_eq!(entry, vec![(tr!("ui.cam.warnings.problems", count = "1").to_string(), false)]);
    // One problem at three moves is one, as in the toolpath's row.
    let at_moves = [mark(Some(1), false, true), mark(Some(5), true, true), mark(Some(9), true, true)];
    assert_eq!(found_lines(&at_moves, &[], true), vec![(tr!("ui.cam.playback_found", count = "1").to_string(), true)]);
    let left = found_lines(&[], &["stopped".to_string()], false);
    assert_eq!(left, vec![(tr!("ui.cam.check_left", why = "stopped").to_string(), true)]);
    assert_eq!(found_lines(&at_moves, &["stopped".to_string()], true).len(), 2);
}

fn listed(st: &mut State, setup: &str, revision: (u64, u64)) -> Option<Vec<PlayMark>> {
    marks_for(st, setup, revision).map(|m| m.list.clone())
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
