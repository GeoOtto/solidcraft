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
fn a_machine_shape_is_drawn_as_closed_faces_where_its_body_is_placed() {
    let shift = |p: [f64; 3]| Vec3::new(p[0] + 10.0, p[1], p[2]);
    // A box is its six faces, moved with its body.
    let b = shape_quads(&Primitive::Box { min: [0.0; 3], max: [1.0, 2.0, 3.0] }, &shift);
    assert_eq!(b.len(), 6);
    assert!(b.iter().flatten().all(|p| (10.0..=11.0).contains(&p.x) && (0.0..=2.0).contains(&p.y) && (0.0..=3.0).contains(&p.z)));
    // A cylinder and a cone: a side and two caps a slice round, every point at its radius.
    let c = shape_quads(&Primitive::Cylinder { base: [0.0; 3], axis: [0.0, 0.0, 2.0], radius: 5.0, height: 4.0 }, &shift);
    assert_eq!(c.len(), 3 * BODY_SIDES);
    assert!(c.iter().flatten().all(|p| ((p.x - 10.0).hypot(p.y) - 5.0).abs() < 1e-9 || (p.x - 10.0).hypot(p.y) < 1e-9));
    assert!(c.iter().flatten().all(|p| (0.0..=4.0).contains(&p.z)));
    let f = shape_quads(&Primitive::Frustum { base: [0.0; 3], axis: [0.0, 0.0, 1.0], r0: 2.0, r1: 1.0, height: 3.0 }, &shift);
    assert!(f.iter().flatten().filter(|p| (p.z - 3.0).abs() < 1e-9).all(|p| (p.x - 10.0).hypot(p.y) <= 1.0 + 1e-9));
    // A shape with no direction draws nothing rather than a smear.
    assert!(shape_quads(&Primitive::Cylinder { base: [0.0; 3], axis: [0.0; 3], radius: 5.0, height: 4.0 }, &shift).is_empty());
}
