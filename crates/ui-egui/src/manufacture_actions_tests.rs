//! The Simulate and Post answers in words, and the clock a cycle time is read in.

use serde_json::json;

use super::*;

#[test]
fn a_cycle_time_reads_like_the_machines_clock() {
    assert_eq!(clock(0.0), "0:00");
    assert_eq!((cut_clock(0.3).as_str(), cut_clock(0.0).as_str(), cut_clock(4.4).as_str()), ("<0:01", "0:00", "0:04"));
    assert_eq!(clock(4.4), "0:04");
    assert_eq!(clock(754.0), "12:34");
    assert_eq!(clock(3_725.0), "1:02:05");
    assert_eq!(clock(f64::NAN), "–");
    assert_eq!(clock(-1.0), "–");
}

#[test]
fn a_checked_simulation_with_nothing_found_is_done() {
    crate::i18n::install();
    let o = simulated("setup-1", &json!({"cycle_time": 754.0, "checked": true, "issues": [], "warnings": []}));
    assert_eq!(o.tone, Tone::Done);
    assert!(o.text.contains("12:34"), "{}", o.text);
}

#[test]
fn an_unchecked_simulation_says_why_and_is_not_called_done() {
    crate::i18n::install();
    let o = simulated(
        "setup-1",
        &json!({"cycle_time": null, "feed_time": 4.0, "checked": false, "issues": [], "warnings": ["only times were worked out"]}),
    );
    assert_eq!(o.tone, Tone::Warning);
    assert!(o.text.contains("0:04") && o.text.contains("only times were worked out"), "{}", o.text);
}

#[test]
fn problems_found_make_an_error_line_and_the_button_beside_it_counts_them() {
    crate::i18n::install();
    let o = simulated("setup-1", &json!({"cycle_time": 60.0, "checked": true, "issues": [{"kind": "gouge"}, {"kind": "gouge"}], "warnings": []}));
    assert_eq!((o.tone, o.hits.len()), (Tone::Error, 2));
    // Said once, on the button: the line itself doesn't repeat it.
    assert!(o.text.contains("1:00") && !o.text.contains('2'), "{}", o.text);
}

#[test]
fn a_post_names_its_files_and_a_sheet_alone_is_a_warning() {
    crate::i18n::install();
    let o = posted("setup-1", &json!({"program": "K:/p/G-Code/OP20/OP20 A.nc", "sheet": "K:/p/G-Code/OP20/OP20 A.sheet.json", "warnings": []}));
    assert_eq!(o.tone, Tone::Done);
    assert!(o.text.contains("OP20 A.nc") && o.text.contains("OP20 A.sheet.json"), "{}", o.text);
    let o = posted("setup-1", &json!({"program": null, "sheet": "x.sheet.json", "warnings": ["no program yet"]}));
    assert_eq!(o.tone, Tone::Warning);
    assert!(o.text.contains("x.sheet.json"), "{}", o.text);
    assert_eq!(o.notes, vec!["no program yet".to_string()]);
}

#[test]
fn a_posts_time_reads_with_what_it_leaves_out_and_by_operation() {
    crate::i18n::install();
    let v = json!({"program": "OP50.nc", "sheet": "OP50.sheet.json", "warnings": [], "cycle_time": 754.0,
        "cycle_time_leaves_out": ["speeding up and slowing down", "2 spindle starts"],
        "operation_times": [
            {"operation": "op1", "feed": 600.0, "rapid": 30.0, "rotary": 0.0, "tool_change": 4.0, "dwell": 0.0},
            {"operation": "op2", "feed": 120.0, "rapid": 0.2, "rotary": 0.0, "tool_change": 0.0, "dwell": 0.0}]});
    let time = posted("s", &v).time.expect("a time");
    assert_eq!((time.total, time.leaves_out.len()), (754.0, 2));
    let lines: Vec<String> = time.operations.iter().map(|(id, t)| operation_time_line(id, t)).collect();
    assert_eq!(lines, ["op1: 10:34 (cutting 10:00, rapids 0:30, tool change 0:04)", "op2: 2:00"]);
    // Stopped, not posted, or no number: no time is made up.
    for (key, value) in [("held", json!(true)), ("cycle_time", json!(null)), ("cycle_time", json!("x")), ("cycle_time", json!(-1.0))] {
        let mut w = v.clone();
        w[key] = value;
        assert_eq!(posted("s", &w).time, None, "{key}");
    }
    // A control whose program is not read back: the total alone.
    let mut w = v.clone();
    w["operation_times"] = json!([]);
    assert_eq!(posted("s", &w).time.map(|t| t.operations.len()), Some(0));
    // Simulate's figure is the moves alone, and says so.
    assert!(simulated("s", &json!({"cycle_time": 60.0, "checked": true})).text.starts_with("Cutting and rapids only: 1:00"));
}

#[test]
fn hostile_answers_never_panic() {
    crate::i18n::install();
    for v in [json!(null), json!([]), json!({"issues": "x", "cycle_time": "y", "warnings": [1]}), json!({"program": 3})] {
        let _ = simulated("s", &v);
        let _ = posted("s", &v);
    }
}

#[test]
fn a_refused_post_shows_the_refusal_itself_as_an_error() {
    let why = "Haas VF-2SS has no rotary axes, so it cannot tilt the tool for Face 1 (3+2 or 5-axis): post this setup for a 5-axis machine";
    let o = failed("setup-1", why.to_string());
    assert_eq!((o.text.as_str(), o.tone), (why, Tone::Error));
}

fn gouge(depth: f64, at: [f64; 3], design_at: [f64; 3]) -> serde_json::Value {
    json!({
        "operation": "op-1",
        "kind": "gouge",
        "message": format!("Pocket 1, move 12: the tool cuts into the part, {depth:.3} mm deep"),
        "at": at,
        "depth": depth,
        "at_least": true,
        "design_at": design_at,
    })
}

#[test]
fn a_post_with_hits_is_written_red_and_lists_where_the_tool_meets_the_part() {
    crate::i18n::install();
    let v = json!({
        "held": false, "program": "a.nc", "sheet": "a.sheet.json", "warnings": [],
        "alerts": ["a tool meets the part or a fixture in 2 places (the first: Pocket 1, move 12)"],
        "part_hits": [gouge(2.54, [1.0, 2.0, -2.54], [11.0, 12.0, 3.0]), {"kind": "fixture", "message": "Contour 2, move 3: the holder hits a fixture", "operation": "op-2"}],
    });
    let o = posted("setup-1", &v);
    assert!(!o.held);
    assert_eq!(o.tone, Tone::Error);
    assert!(o.text.contains("a.nc"), "{}", o.text);
    assert_eq!(o.alerts.len(), 1);
    assert_eq!(o.hits.len(), 2);
    // The worst first: one whose depth is not known is never put behind a known one.
    assert_eq!(o.hits[0].what, "Contour 2, move 3: the holder hits a fixture");
    assert_eq!((o.hits[0].depth, o.hits[0].design_at), (None, None));
    assert_eq!(o.hits[1].what, "Pocket 1, move 12: the tool cuts into the part");
    assert_eq!((o.hits[1].depth, o.hits[1].design_at), (Some(2.54), Some([11.0, 12.0, 3.0])));
}

#[test]
fn a_hit_reads_in_the_designs_unit_with_its_depth_and_place() {
    crate::i18n::install();
    let o = posted("s", &json!({"held": true, "part_hits": [gouge(2.54, [25.4, -12.7, 0.0], [0.0, 0.0, 0.0])]}));
    let line = hit_line(&o.hits[0], "in");
    assert!(line.contains("Pocket 1, move 12"), "{line}");
    assert!(line.contains("at least 0.1000 in deep"), "to the nearest face, which may not be the one it came in by: {line}");
    assert!(line.contains("X1.0000 in") && line.contains("Y-0.5000 in"), "{line}");
    // One that says how far the tool went in is said plainly.
    let mut down = gouge(19.05, [25.4, -12.7, 0.0], [0.0, 0.0, 0.0]);
    down["at_least"] = json!(false);
    let line = hit_line(&posted("s", &json!({"held": true, "part_hits": [down]})).hits[0], "in");
    assert!(line.contains("0.7500 in deep") && !line.contains("at least"), "{line}");
    let mm = hit_line(&o.hits[0], "mm");
    assert!(mm.contains("2.5400 mm"), "{mm}");
    // Down to a vise's seat and no further: red, with no depth of nothing.
    let seat = json!({"kind": "fixture", "message": "RAPID into a fixture: Bore 1, move 2, the flutes, touching, maybe deeper", "operation": "op-1", "depth": 1e-5, "at_least": true, "rapid": true, "at": [25.4, 0.0, 0.0]});
    let line = hit_line(&posted("s", &json!({"held": true, "part_hits": [seat]})).hits[0], "in");
    assert!(line.starts_with("RAPID into a fixture: Bore 1, move 2, the flutes, touching, maybe deeper at X1.0000 in"), "{line}");
    // A may-touch in uncut stock carries no depth: said without "deep" (Bill, 2026-12-20).
    let mut touch = o.hits[0].clone();
    touch.depth = None;
    let line = hit_line(&touch, "in");
    assert!(!line.contains("deep") && line.contains("Pocket 1, move 12") && line.contains("X1.0000 in"), "{line}");
}

#[test]
fn a_post_with_red_lines_stays_red_and_a_clean_one_has_none() {
    crate::i18n::install();
    let o = posted("s", &json!({"held": false, "program": "a.nc", "sheet": "a.sheet.json", "warnings": [], "alerts": ["the zero is not confirmed"]}));
    assert!(!o.held);
    assert_eq!((o.tone, o.hits.len(), o.alerts.len()), (Tone::Error, 0, 1));
    let o = posted("s", &json!({"program": "a.nc", "sheet": "a.sheet.json", "warnings": []}));
    assert!(o.hits.is_empty() && o.alerts.is_empty() && !o.held);
    assert_eq!(o.tone, Tone::Done);
}

#[test]
fn simulate_lists_only_the_part_and_fixture_hits() {
    crate::i18n::install();
    let v = json!({"cycle_time": 60.0, "checked": true, "warnings": [], "issues": [
        {"kind": "travel", "message": "axis Z goes past its travel"},
        gouge(0.5, [0.0; 3], [1.0, 2.0, 3.0]),
    ]});
    let o = simulated("s", &v);
    assert_eq!(o.hits.len(), 1);
    assert!(!o.held);
}

#[test]
fn a_hit_is_framed_in_a_box_around_it() {
    let b = hit_view([10.0, 20.0, 30.0]);
    assert_eq!((b.min.x, b.max.x, b.min.z, b.max.z), (-5.0, 25.0, 15.0, 45.0));
}

#[test]
fn hostile_hits_never_panic() {
    crate::i18n::install();
    for hits in
        [json!("x"), json!([1, null, {"kind": "gouge"}, {"kind": "gouge", "at": [1, "y", 3], "design_at": [1.0], "depth": "deep", "message": 4}])]
    {
        let o = posted("s", &json!({"held": true, "part_hits": hits}));
        for h in &o.hits {
            let _ = hit_line(h, "in");
        }
    }
}

#[test]
fn a_written_program_lists_its_warnings_under_the_posted_line() {
    crate::i18n::install();
    let warnings = ["feed clamped to the machine's maximum", "spindle at 12000", "a", "b", "c"];
    let o = posted("s", &json!({"program": "a.nc", "sheet": "a.sheet.json", "warnings": warnings}));
    assert_eq!(o.tone, Tone::Warning);
    assert!(o.text.contains("a.nc"), "{}", o.text);
    assert_eq!(o.notes.len(), 5, "every warning kept");
    assert_eq!(o.notes[0], warnings[0]);
}

#[test]
fn a_post_whose_part_was_not_checked_is_written_with_why_in_red() {
    crate::i18n::install();
    let why = "Face 1 is not checked against the part: no part body to check against";
    let o = posted(
        "s",
        &json!({"held": false, "program": "a.nc", "sheet": "a.sheet.json", "part_hits": [], "warnings": ["w"], "unchecked": [why], "alerts": [why]}),
    );
    assert!(!o.held && o.hits.is_empty());
    assert_eq!(o.tone, Tone::Error);
    assert!(o.text.contains("a.nc"), "{}", o.text);
    assert_eq!(o.alerts, vec![why.to_string()]);
    assert_eq!(o.notes, vec!["w".to_string()]);
}

#[test]
fn a_stopped_post_says_nothing_was_written() {
    crate::i18n::install();
    let o = posted(
        "s",
        &json!({"held": true, "part_hits": [], "unchecked": ["stopped before the program was written"], "alerts": ["stopped before the program was written"]}),
    );
    assert!(o.held);
    assert_eq!((o.tone, o.text.as_str()), (Tone::Error, &*tr!("manufacture.output.post_stopped")));
}

#[test]
fn a_simulation_whose_part_check_could_not_run_lists_why_and_is_not_done() {
    crate::i18n::install();
    let why = "Face 1 is not checked against the part: no part body to check against";
    // An older answer without red lines: the reason is a note, in the warning tone.
    let o = simulated("s", &json!({"cycle_time": 60.0, "checked": true, "issues": [], "warnings": [], "unchecked": [why]}));
    assert_ne!(o.tone, Tone::Done);
    assert_eq!(o.tone, Tone::Warning);
    assert_eq!(o.notes, vec![why.to_string()]);
    // With it in the red lines: red, said once.
    let o = simulated("s", &json!({"cycle_time": 60.0, "checked": true, "issues": [], "warnings": [], "unchecked": [why], "alerts": [why]}));
    assert_eq!(o.tone, Tone::Error);
    assert_eq!(o.alerts, vec![why.to_string()]);
    assert!(o.notes.is_empty());
}

#[test]
fn stock_hits_are_listed_with_the_part_hits() {
    crate::i18n::install();
    let rapid = json!({"operation": "op-1", "kind": "rapid_into_stock", "rapid": true, "message": "RAPID through stock: Face 1, move 2, the flutes, 4.000 mm deep", "at": [0.0, 0.0, 10.0], "depth": 4.0, "design_at": [0.0, 0.0, 10.0]});
    let may = json!({"operation": "op-0", "kind": "rapid_into_stock", "rapid": true, "message": "Edge 1 may touch", "depth": 9.0, "may_touch": true});
    let o = posted(
        "s",
        &json!({"program": "a.nc", "sheet": "a.sheet.json", "part_hits": [gouge(6.0, [0.0; 3], [0.0; 3])], "stock_hits": [may, rapid], "unchecked": []}),
    );
    assert_eq!((o.tone, o.hits.len()), (Tone::Error, 3));
    // Only the first few are shown: a rapid before a deeper gouge at feed, and one that only may
    // touch last, whatever its figure (SurfCAM row 196, 2026-12-22; Fusion part 5, 2026-12-23).
    assert_eq!(o.hits[0].what, "RAPID through stock: Face 1, move 2, the flutes");
    assert!(o.hits[2].may_touch && o.hits[2].depth == Some(9.0), "{:?}", o.hits);
}

#[test]
fn a_finished_run_becomes_the_last_answer_and_a_lost_one_says_so() {
    crate::i18n::install();
    let running = |answer: Option<Result<Value, String>>| {
        let (tx, rx) = std::sync::mpsc::channel();
        if let Some(a) = answer {
            tx.send(a).unwrap();
        } else {
            drop(tx);
        }
        Running {
            setup: "s".into(),
            program: None,
            command: "cam.post".into(),
            stop: Arc::new(AtomicBool::new(false)),
            done: rx,
            step: Arc::default(),
            found: Arc::default(),
            writing: Arc::default(),
            writes_since: Arc::default(),
            hold: Arc::default(),
            work: Work::new("a test's".into()),
        }
    };
    let mut state =
        State { last: None, running: Some(running(Some(Ok(json!({"held": true, "part_hits": [], "unchecked": ["x"]}))))), ..State::default() };
    tick(&mut state);
    assert!(state.running.is_none());
    let last = state.last.unwrap();
    assert!(last.held, "a stopped post says nothing was written");
    let mut state = State { last: None, running: Some(running(None)), ..State::default() };
    tick(&mut state);
    assert_eq!(state.last.unwrap().tone, Tone::Error);
    // Still running: nothing changes.
    let (_tx, rx) = std::sync::mpsc::channel();
    let mut state = State {
        last: None,
        check_after: None,
        running: Some(Running {
            setup: "s".into(),
            program: None,
            command: "cam.simulate".into(),
            stop: Arc::new(AtomicBool::new(false)),
            done: rx,
            step: Arc::default(),
            found: Arc::default(),
            writing: Arc::default(),
            writes_since: Arc::default(),
            hold: Arc::default(),
            work: Work::new("a test's".into()),
        }),
        ..State::default()
    };
    tick(&mut state);
    assert!(state.running.is_some() && state.last.is_none());
    state.running.as_ref().unwrap().stop();
    assert!(state.running.as_ref().unwrap().stopping());
}

/// A run of `command` on setup "s" that has not answered, the worker's end kept.
fn waiting(command: &str) -> (Running, std::sync::mpsc::Sender<Result<Value, String>>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let work = Work::new("a test's".into());
    let (step, found, writing, writes_since) = (Arc::default(), Arc::default(), Arc::default(), Arc::default());
    (
        Running {
            setup: "s".into(),
            command: command.into(),
            program: None,
            stop,
            done: rx,
            step,
            found,
            writing,
            writes_since,
            hold: Arc::default(),
            work,
        },
        tx,
    )
}

#[test]
fn the_running_line_says_which_operation_the_part_check_is_on() {
    crate::i18n::install();
    let (r, _tx) = waiting("cam.simulate");
    assert_eq!(running_words(&r, "s"), tr!("manufacture.output.simulating"), "nothing said yet");
    *r.step.lock().unwrap() = Some(OutputStep::Stock);
    assert!(running_words(&r, "s").contains(&*tr!("manufacture.output.step_stock")));
    *r.step.lock().unwrap() = Some(OutputStep::Part { done: 1, of: 4, operation: "Contour 2".into() });
    let words = running_words(&r, "s");
    assert!(words.contains("Contour 2") && words.contains('2') && words.contains('4'), "{words}");
    // Another setup's buttons say only that one is busy.
    assert_eq!(running_words(&r, "other"), tr!("manufacture.output.busy_elsewhere"));
    // Hostile counts never panic.
    let odd = step_words(&OutputStep::Part { done: usize::MAX, of: 0, operation: String::new() });
    assert!(!odd.is_empty());
}

#[test]
fn a_stopped_simulation_or_post_lets_go_at_once_but_for_a_post_already_writing() {
    crate::i18n::install();
    for (command, words) in [("cam.simulate", tr!("manufacture.output.stopped")), ("cam.post", tr!("manufacture.output.post_stopped"))] {
        let (r, _tx) = waiting(command);
        let stop = r.stop.clone();
        *r.step.lock().unwrap() = Some(OutputStep::Part { done: 0, of: 2, operation: "Pocket 1".into() });
        let mut state = State { last: None, running: Some(r), ..State::default() };
        stop_pressed(&mut state);
        assert!(stop.load(Ordering::SeqCst), "{command}: the worker is told to stop");
        assert!(state.running.is_none(), "{command}: the window is free at once, the worker still in a long step");
        assert_eq!(state.last.unwrap().text, *words);
    }
    // A post that says it is writing may have written: only its answer says what.
    let (r, tx) = waiting("cam.post");
    r.writing.store(true, Ordering::SeqCst);
    *r.step.lock().unwrap() = Some(OutputStep::Writing);
    assert_eq!(running_words(&r, "s"), tr!("manufacture.output.posting"));
    let mut state = State { last: None, running: Some(r), ..State::default() };
    stop_pressed(&mut state);
    let r = state.running.as_ref().unwrap();
    assert!(r.stopping() && running_words(r, "s") == tr!("manufacture.output.stopping"));
    // A folder that hangs is said, not left as a post that never ends.
    r.writes_since.set(web_time::Instant::now().checked_sub(WRITES_LONG * 2).unwrap()).unwrap();
    assert_eq!(running_words(r, "s"), tr!("ui.cam.nc.still_writing"));
    tx.send(Ok(json!({"program": "/tmp/p.nc", "sheet": "/tmp/s.json"}))).unwrap();
    tick(&mut state);
    let last = state.last.unwrap();
    assert!(state.running.is_none() && !last.held && last.text.contains("p.nc"), "{}", last.text);
}

/// The buttons' and Stop's state as assistive technology reports them: (label, enabled).
fn buttons(app: &mut SolveApp, setup: Option<&str>) -> Vec<(String, bool)> {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        super::buttons(app, ui, setup, None, None);
        show(app, ui, setup, None);
    });
    out.textures_delta.clear();
    let Some(update) = out.platform_output.accesskit_update else { return Vec::new() };
    update
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == egui::accesskit::Role::Button)
        .map(|(_, n)| (n.label().unwrap_or_default().to_string(), !n.is_disabled()))
        .collect()
}

#[test]
fn with_several_setups_and_none_picked_the_buttons_stay_greyed_and_a_run_keeps_its_stop() {
    crate::i18n::install();
    let mut h = crate::scenario::Harness::new();
    let simulate = tr!("manufacture.output.simulate").to_string();
    let post = tr!("manufacture.output.post").to_string();
    let stop = tr!("manufacture.output.stop").to_string();
    let seen = buttons(&mut h.app, None);
    assert!(seen.contains(&(simulate.clone(), false)) && seen.contains(&(post.clone(), false)), "shown greyed: {seen:?}");
    assert!(!seen.iter().any(|(l, _)| *l == stop), "{seen:?}");
    // A post started on a setup that is no longer picked still shows its line and Stop.
    let (r, _tx) = waiting("cam.post");
    h.app.manufacture_actions.running = Some(r);
    let seen = buttons(&mut h.app, None);
    assert!(seen.contains(&(stop, true)), "{seen:?}");
    assert!(seen.contains(&(simulate, false)), "{seen:?}");
}

#[test]
fn while_a_simulation_is_open_the_simulate_button_is_the_way_out_of_it() {
    crate::i18n::install();
    let mut h = crate::scenario::Harness::new();
    let ctx = egui::Context::default();
    let (simulate, exit) = (tr!("manufacture.output.simulate").to_string(), tr!("ui.cam.playback_exit").to_string());
    // One frame of the buttons, with `events`: the first two buttons' words and places.
    let frame = |app: &mut SolveApp, events: Vec<egui::Event>| -> Vec<(String, egui::Rect)> {
        ctx.enable_accesskit();
        let input =
            egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0))), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            super::buttons(app, ui, None, None, None);
        });
        out.textures_delta.clear();
        let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        let place = |r: egui::accesskit::Rect| egui::Rect::from_min_max(egui::pos2(r.x0 as f32, r.y0 as f32), egui::pos2(r.x1 as f32, r.y1 as f32));
        let buttons = nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::Button);
        let mut buttons: Vec<_> = buttons.filter_map(|(_, n)| Some((n.label()?.to_string(), place(n.bounds()?)))).collect();
        // As they stand, left to right: the nodes come in no order.
        buttons.sort_by(|a, b| a.1.min.x.total_cmp(&b.1.min.x));
        buttons
    };
    let shut = frame(&mut h.app, vec![]);
    assert_eq!(shut[0].0, simulate, "{shut:?}");
    crate::manufacture_playback_view::start(&ctx, "s", None);
    // With no setup picked any more it still leads out.
    let open = frame(&mut h.app, vec![]);
    assert_eq!(open[0].0, exit, "{open:?}");
    assert!(!open.iter().any(|(words, _)| *words == simulate), "{open:?}");
    assert_eq!((open[0].1, &open[1]), (shut[0].1, &shut[1]), "nothing moves");
    let at = open[0].1.center();
    let press =
        |pressed: bool| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    frame(&mut h.app, vec![egui::Event::PointerMoved(at)]);
    frame(&mut h.app, vec![press(true)]);
    frame(&mut h.app, vec![press(false)]);
    assert!(!crate::manufacture_playback_view::active(&ctx));
    assert_eq!(frame(&mut h.app, vec![]), shut);
}

#[test]
fn simulate_issues_become_playback_marks_red_for_what_is_hit_for_sure() {
    let v = json!({"issues": [
        {"operation": "op1", "kind": "gouge", "message": "Face, move 3: the tool cuts into the part", "move_index": 2},
        {"operation": "op1", "kind": "rapid_into_stock", "message": "Face, move 5: a rapid", "move_index": 4},
        {"operation": "op2", "kind": "fixture", "message": "Drill, move 1", "move_index": 0},
        {"operation": "op3", "kind": "not_generated", "message": "Pocket has no toolpath yet"},
        {"operation": "op2", "kind": "gouge", "message": "odd", "move_index": -1},
    ]});
    let marks = marks_of(&v);
    let seen: Vec<(&str, Option<usize>, bool)> = marks.iter().map(|m| (m.operation.as_str(), m.move_index, m.red)).collect();
    let all = [("op1", Some(2), true), ("op1", Some(4), true), ("op2", Some(0), true), ("op3", None, false), ("op2", None, true)];
    assert_eq!(seen, all, "one with no move is kept too");
    assert_eq!(marks[0].text, "Face, move 3: the tool cuts into the part");
    assert_eq!(problems_of(&v), vec![("op1".to_string(), 2), ("op2".to_string(), 2), ("op3".to_string(), 1)]);
    // A folded line (the stock check's "may touch" lines, one per operation) marks every move.
    let v = json!({"issues": [{"operation": "op1", "kind": "holder_hits_stock", "may_touch": true, "message": "S&S: may touch", "move_index": 9, "also_at": [12, 40]}]});
    let seen: Vec<(Option<usize>, bool)> = marks_of(&v).iter().map(|m| (m.move_index, m.again)).collect();
    assert_eq!(seen, vec![(Some(9), false), (Some(12), true), (Some(40), true)]);
    assert!(marks_of(&v).iter().all(|m| !m.red), "it only may");
    assert_eq!(problems_of(&v), vec![("op1".to_string(), 1)], "one line, one problem");
    // Hostile answers never panic.
    for v in [
        json!(null),
        json!({"issues": 3}),
        json!({"issues": [1, {"move_index": "x"}, {"operation": 4}, {"move_index": 1, "also_at": 7}, {"also_at": [-1, "y", 2]}]}),
    ] {
        let _ = (marks_of(&v), problems_of(&v));
    }
}

/// A toolpath stand-in: only its identity counts.
fn path() -> Paths {
    Arc::new(Vec::new())
}

fn quiet_outcome() -> Outcome {
    Outcome {
        setup: "s".into(),
        text: String::new(),
        tone: Tone::Done,
        hits: Vec::new(),
        held: false,
        alerts: Vec::new(),
        rubs: Vec::new(),
        notes: Vec::new(),
        details: Vec::new(),
        time: None,
    }
}

#[test]
fn the_background_check_starts_after_a_quiet_moment_once_per_design_and_toolpaths() {
    let rev = (1, 7);
    let (a, b) = (path(), path());
    let now: Toolpaths = vec![("op1".into(), a.clone()), ("op2".into(), b.clone())];
    let mut c = Check { seen: Some(((rev, fingerprint(&now)), 10.0)), now: now.clone(), all_made: true, ..Check::default() };
    assert!(!should_start(&c, Some("s"), true, rev, 10.5), "still being edited");
    assert!(should_start(&c, Some("s"), true, rev, 10.0 + CHECK_AFTER), "quiet long enough");
    assert!(!should_start(&c, None, true, rev, 20.0), "no setup shown");
    assert!(!should_start(&c, Some("s"), false, rev, 20.0), "nothing to cut");
    assert!(!should_start(&c, Some("s"), true, (1, 8), 20.0), "a revision not seen yet starts its own quiet moment");
    c.all_made = false;
    assert!(!should_start(&c, Some("s"), true, rev, 20.0), "a toolpath still to be made: Generate makes it, not the check");
    c.all_made = true;
    c.done = Some(Checked {
        setup: "s".into(),
        revision: rev,
        toolpaths: now.clone(),
        outcome: quiet_outcome(),
        problems: vec![("op1".into(), 2)],
        stick_outs: Vec::new(),
        bites: Default::default(),
        marks: Vec::new(),
        marked_on: fingerprint(&now),
        left: LeftUnchecked::default(),
        every: false,
        finished: true,
        stopped: false,
        so_far: false,
    });
    assert!(!should_start(&c, Some("s"), true, rev, 20.0), "this design and these toolpaths are checked");
    assert!(should_start(&c, Some("other"), true, rev, 20.0), "another setup is not");
    // "Check every operation" turned on: a check that left some out does not cover it, and one
    // that checked them all still holds once it is off again.
    c.every = true;
    assert!(should_start(&c, Some("s"), true, rev, 20.0), "the short check does not stand for the full one");
    if let Some(d) = c.done.as_mut() {
        d.every = true;
    }
    assert!(!should_start(&c, Some("s"), true, rev, 20.0));
    c.every = false;
    assert!(!should_start(&c, Some("s"), true, rev, 20.0), "the full check covers the short one");
    // op2's toolpath made again with no edit to the design: checked again after a quiet moment.
    let again: Toolpaths = vec![("op1".into(), a.clone()), ("op2".into(), path())];
    c.now = again.clone();
    assert!(!should_start(&c, Some("s"), true, rev, 20.0), "the change starts its own quiet moment");
    c.seen = Some(((rev, fingerprint(&again)), 20.0));
    assert!(should_start(&c, Some("s"), true, rev, 20.0 + CHECK_AFTER));
    c.off = true;
    assert!(!should_start(&c, Some("s"), true, rev, 30.0), "the switch is off");
    c.off = false;
    let (run, _tx) = waiting("cam.simulate");
    c.running = Some(Started { run, revision: rev, toolpaths: Vec::new(), every: false, beside: false });
    assert!(!should_start(&c, Some("s"), true, rev, 30.0), "one at a time");
}

/// What a toolpath's own making found is in its row's count already: in the check's answer it is a
/// hit in the list and red on the playback, never a second problem of the row.
#[test]
fn a_drill_into_a_fixture_is_listed_as_a_hit_and_counted_once() {
    let v = json!({"issues": [{"operation": "op1", "kind": "drills_into_fixture", "depth": 0.4, "design_at": [1.0, 2.0, 3.0],
        "message": "Drill: the tool goes 0.0171\" into Vise: stop it higher or move the fixture"}]});
    let hits = hits_of(v.get("issues"));
    assert_eq!((hits.len(), hits[0].design_at), (1, Some([1.0, 2.0, 3.0])));
    assert!(marks_of(&v).iter().all(|m| m.red));
    assert!(problems_of(&v).is_empty());
}

#[test]
fn marks_hold_only_while_their_operations_toolpath_is_the_one_checked() {
    let (a, b) = (path(), path());
    let checked: Toolpaths = vec![("op1".into(), a.clone()), ("op2".into(), b.clone())];
    let mark = |op: &str| PlayMark { operation: op.into(), move_index: Some(3), again: false, red: true, text: "m".into() };
    let marks = vec![mark("op1"), mark("op2"), mark("gone")];
    assert_eq!(marks_holding(&[mark("")], &checked, &Vec::new()).len(), 1, "of the whole setup");
    assert_eq!(marks_holding(&marks, &checked, &checked).len(), 2, "an operation never checked has no marks");
    // op2 made again: its marks go, op1's stay.
    let now: Toolpaths = vec![("op1".into(), a.clone()), ("op2".into(), path())];
    let kept = marks_holding(&marks, &checked, &now);
    assert_eq!(kept.iter().map(|m| m.operation.as_str()).collect::<Vec<_>>(), vec!["op1"]);
    assert!(same_toolpath(&checked, &now, "op1") && !same_toolpath(&checked, &now, "op2"));
    assert!(!same_toolpaths(&checked, &now) && same_toolpaths(&checked, &checked.clone()));
    // Made again while the check ran: what it found there is not kept. Made by the check: kept.
    let start: Toolpaths = vec![("op1".into(), a.clone())];
    let end: Toolpaths = vec![("op1".into(), path()), ("op2".into(), b.clone())];
    let held = checked_toolpaths(&start, &end);
    assert_eq!(held.iter().map(|(o, _)| o.as_str()).collect::<Vec<_>>(), vec!["op2"]);
    assert_ne!(fingerprint(&checked), fingerprint(&now));
}

#[test]
fn each_operation_gets_the_background_checks_mark_for_its_toolpath_as_it_is_now() {
    crate::i18n::install();
    let mut h = crate::scenario::Harness::new();
    let at = (h.app.session.uid, h.app.session.work_revision());
    let (a, b) = (path(), path());
    assert_eq!(operation_check(&h.app, "op1"), OpCheck::NotChecked, "nothing checked yet");
    // Running on op1's toolpath: op1 is being checked; op2 (none yet) is not.
    let (run, _tx) = waiting("cam.simulate");
    let c = &mut h.app.manufacture_actions.check;
    c.now = vec![("op1".into(), a.clone())];
    c.running = Some(Started { run, revision: at, toolpaths: c.now.clone(), every: false, beside: false });
    assert_eq!(operation_check(&h.app, "op1"), OpCheck::Checking);
    assert_eq!(operation_check(&h.app, "op2"), OpCheck::NotChecked);
    // Finished: clear where it found nothing, problems where it found some.
    let c = &mut h.app.manufacture_actions.check;
    c.running = None;
    c.now = vec![("op1".into(), a.clone()), ("op2".into(), b.clone())];
    let outcome = Outcome { tone: Tone::Done, ..failed("s", String::new()) };
    c.done = Some(Checked {
        setup: "s".into(),
        revision: at,
        toolpaths: c.now.clone(),
        outcome,
        problems: vec![("op2".into(), 2)],
        stick_outs: Vec::new(),
        bites: Default::default(),
        marks: Vec::new(),
        marked_on: 0,
        left: LeftUnchecked::default(),
        every: false,
        finished: true,
        stopped: false,
        so_far: false,
    });
    assert_eq!(operation_check(&h.app, "op1"), OpCheck::Clear);
    assert_eq!(operation_check(&h.app, "op2"), OpCheck::Problems(2));
    // An operation the check could not wholly check (a fixture not modelled) is never green; a
    // line of no one operation's (the check stopped part way) leaves none green.
    let why = "Face 1 was made without fixture Vise (not modelled), so it is not checked against it".to_string();
    if let Some(d) = h.app.manufacture_actions.check.done.as_mut() {
        d.left.operations = vec![("op1".into(), why.clone())];
    }
    assert_eq!(operation_check(&h.app, "op1"), OpCheck::Unchecked(why));
    if let Some(d) = h.app.manufacture_actions.check.done.as_mut() {
        d.left = LeftUnchecked::default();
        d.problems.clear();
        d.left.all = Some("the part check was stopped before every toolpath was checked".into());
    }
    assert!(matches!(operation_check(&h.app, "op1"), OpCheck::Unchecked(_)));
    assert!(matches!(operation_check(&h.app, "op2"), OpCheck::Unchecked(_)));
    if let Some(d) = h.app.manufacture_actions.check.done.as_mut() {
        d.left.all = None;
        d.problems = vec![("op2".into(), 2)];
    }
    h.app.manufacture_actions.check.now = vec![("op1".into(), path()), ("op2".into(), b)];
    assert_eq!(operation_check(&h.app, "op1"), OpCheck::NotChecked, "made again since");
    assert_eq!(operation_check(&h.app, "op2"), OpCheck::Problems(2));
}

#[test]
fn what_simulate_left_unchecked_is_read_per_operation() {
    crate::i18n::install();
    let left = left_unchecked(&Ok(json!({
        "unchecked": ["F1 was made without fixture Vise (not modelled), so it is not checked against it"],
        "unchecked_operations": [
            {"operation": "op1", "why": "F1 was made without fixture Vise (not modelled), so it is not checked against it", "own": true},
            {"operation": "op1", "why": "F1 is not checked against the part: its model is missing"}
        ],
        "unchecked_whole": false
    })));
    assert_eq!(left.operations.len(), 2);
    // The one the toolpath says itself is known, so its setup's list has it once.
    assert_eq!(left.own, [left.operations[0].1.clone()]);
    assert!(left.all.is_none());
    // Stopped, failed, or an answer that does not say: nothing is clear.
    let stopped =
        left_unchecked(&Ok(json!({"unchecked": ["the part check was stopped before every toolpath was checked"], "unchecked_whole": true})));
    assert!(stopped.all.is_some_and(|w| w.contains("stopped")));
    assert!(left_unchecked(&Ok(json!({}))).all.is_some());
    assert!(left_unchecked(&Err("lost".into())).all.is_some());
}

#[test]
fn a_finished_background_check_counts_problems_under_its_operations_until_the_design_changes() {
    crate::i18n::install();
    let mut h = crate::scenario::Harness::new();
    let ctx = egui::Context::default();
    let at = (h.app.session.uid, h.app.session.work_revision());
    // The harness has no setup: a check on "s" ends with no toolpaths, so nothing it found holds
    // in the tree, and the outcome is still its words.
    let (run, tx) = waiting("cam.simulate");
    h.app.manufacture_actions.check.running = Some(Started { run, revision: at, toolpaths: Vec::new(), every: false, beside: false });
    tx.send(Ok(json!({"issues": [{"operation": "op1", "kind": "gouge", "message": "m", "move_index": 1}], "checked": true}))).unwrap();
    check_tick(&mut h.app, &ctx, Some("s"), true);
    let c = &h.app.manufacture_actions.check;
    assert!(c.running.is_none());
    let done = c.done.clone().unwrap();
    assert_eq!(done.outcome.tone, Tone::Error);
    assert!(done.problems.is_empty() && done.marks.is_empty(), "op1 has no toolpath now, so nothing is kept for it");
    assert_eq!(operation_problems(&h.app, "op1"), 0);
    // A problem kept for a toolpath that is still current is counted under its operation.
    let p = path();
    h.app.manufacture_actions.check.now = vec![("op1".into(), p.clone())];
    if let Some(d) = h.app.manufacture_actions.check.done.as_mut() {
        d.toolpaths = vec![("op1".into(), p.clone())];
        d.problems = vec![("op1".into(), 1)];
    }
    assert_eq!(operation_problems(&h.app, "op1"), 1);
    assert_eq!(operation_problems(&h.app, "op2"), 0);
    assert_eq!(problems_before(&h.app, "op1"), 0, "it is the count of now");
    h.app.manufacture_actions.check.now = vec![("op1".into(), path())];
    assert_eq!(operation_problems(&h.app, "op1"), 0, "made again: not counted");
    // Its last count keeps the line's place until a new check is in: not with the check off, not
    // in another design, and not once the new check found nothing.
    assert_eq!((problems_before(&h.app, "op1"), problems_before(&h.app, "op2")), (1, 0));
    h.app.manufacture_actions.check.off = true;
    assert_eq!(problems_before(&h.app, "op1"), 0);
    h.app.manufacture_actions.check.off = false;
    let kept = h.app.manufacture_actions.check.done.clone();
    if let Some(d) = h.app.manufacture_actions.check.done.as_mut() {
        d.revision.0 = d.revision.0.wrapping_add(1);
    }
    assert_eq!(problems_before(&h.app, "op1"), 0, "another design's");
    h.app.manufacture_actions.check.done = kept;
    if let Some(d) = h.app.manufacture_actions.check.done.as_mut() {
        (d.toolpaths, d.problems) = (h.app.manufacture_actions.check.now.clone(), Vec::new());
    }
    assert_eq!(problems_before(&h.app, "op1"), 0, "checked again and clear");
    // Stop: it ends and is not started again on the same design.
    let (run, _tx) = waiting("cam.simulate");
    h.app.manufacture_actions.check = Check { all_made: true, ..Check::default() };
    h.app.manufacture_actions.check.running = Some(Started { run, revision: at, toolpaths: Vec::new(), every: false, beside: false });
    check_stopped(&mut h.app, &ctx);
    let c = &h.app.manufacture_actions.check;
    assert!(c.running.is_none() && c.done.as_ref().is_some_and(|d| d.revision == at && d.outcome.tone == Tone::Warning));
    assert!(c.done.as_ref().is_some_and(|d| d.left.all.is_some()), "a stopped check leaves no operation green");
    assert!(!should_start(c, Some("s"), true, at, f64::MAX));
    // An answer for a design that has since changed is let go.
    let (run, tx) = waiting("cam.simulate");
    h.app.manufacture_actions.check = Check::default();
    h.app.manufacture_actions.check.running =
        Some(Started { run, revision: (at.0, at.1.wrapping_add(1)), toolpaths: Vec::new(), every: false, beside: false });
    tx.send(Ok(json!({"issues": []}))).unwrap();
    check_tick(&mut h.app, &ctx, Some("s"), true);
    assert!(h.app.manufacture_actions.check.done.is_none());
}

/// The holder's hits are said as soon as the stock check has them, ten minutes before the part check
/// ends (George, 2026-12-24), and never as a check that is done.
#[test]
fn the_stocks_hits_show_while_the_part_is_still_being_checked() {
    crate::i18n::install();
    let mut h = crate::scenario::Harness::new();
    let ctx = egui::Context::default();
    let at = revision(&h.app, "s");
    let line = "F1, move 3: the holder rubs material on a feed move, 0.5000 in deep";
    let hit = json!({"operation": "", "kind": "holder_hits_stock", "message": line, "move_index": 2});
    let (run, _tx) = waiting("cam.simulate");
    *run.found.lock().unwrap() = Some(json!({"issues": [hit], "alerts": [line], "unchecked_whole": true}));
    h.app.manufacture_actions.check.running = Some(Started { run, revision: at, toolpaths: Vec::new(), every: false, beside: false });
    check_tick(&mut h.app, &ctx, Some("s"), true);
    assert_eq!(found_counts(&h.app, "s").red, 1, "in the list while the check goes on");
    let c = &h.app.manufacture_actions.check;
    assert!(c.running.is_some() && c.done.as_ref().is_some_and(|d| d.so_far && !d.finished && d.marks.iter().all(|m| m.red)));
    assert!(found_for_post(&h.app, "s").is_none() && checked_now(&h.app, "s").is_none(), "not a check that is done");
    // Its row is red; a toolpath nothing was found in is still being checked, never clear.
    let p = path();
    let c = &mut h.app.manufacture_actions.check;
    c.now = vec![("op1".into(), p.clone()), ("op2".into(), p)];
    let kept = c.done.clone();
    if let Some(d) = c.done.as_mut() {
        (d.toolpaths, d.problems) = (c.now.clone(), vec![("op1".into(), 1)]);
    }
    assert_eq!((operation_check(&h.app, "op1"), operation_check(&h.app, "op2")), (OpCheck::Problems(1), OpCheck::Checking));
    let c = &mut h.app.manufacture_actions.check;
    (c.now, c.done) = (Vec::new(), kept.clone());
    // Stopped now: what it found stays, and it says it was stopped.
    check_stopped(&mut h.app, &ctx);
    assert_eq!(found_counts(&h.app, "s").red, 1);
    let c = &h.app.manufacture_actions.check;
    assert!(c.done.as_ref().is_some_and(|d| !d.so_far && !d.finished && d.left.all.is_some() && is_current(d, "s", at, &c.now, false)));
    // Let go without its answer (a toolpath was being made): it is due again.
    let c = &mut h.app.manufacture_actions.check;
    (c.done, c.all_made, c.seen) = (kept, true, Some(((at, fingerprint(&Vec::new())), 0.0)));
    assert!(should_start(c, Some("s"), true, at, CHECK_AFTER));
    // The whole answer takes its place.
    let (run, tx) = waiting("cam.simulate");
    c.running = Some(Started { run, revision: at, toolpaths: Vec::new(), every: false, beside: false });
    tx.send(Ok(json!({"issues": [], "checked": true, "unchecked_whole": false}))).unwrap();
    check_tick(&mut h.app, &ctx, Some("s"), true);
    assert!(h.app.manufacture_actions.check.done.as_ref().is_some_and(|d| d.finished && !d.so_far));
    assert_eq!(found_counts(&h.app, "s").red, 0);
}

/// A stopped check is not done: Simulate has it start again; one that finished is left as it is.
#[test]
fn simulate_checks_again_after_a_check_that_was_stopped() {
    crate::i18n::install();
    let mut h = crate::scenario::Harness::new();
    let ctx = egui::Context::default();
    let at = revision(&h.app, "s");
    let (run, tx) = waiting("cam.simulate");
    h.app.manufacture_actions.check.running = Some(Started { run, revision: at, toolpaths: Vec::new(), every: false, beside: false });
    tx.send(Ok(json!({"issues": [], "checked": true, "unchecked_whole": false}))).unwrap();
    check_tick(&mut h.app, &ctx, Some("s"), true);
    simulate_from(&mut h.app, &ctx, "s", None);
    assert_eq!(h.app.manufacture_actions.check_after, None, "checked already");
    let (run, _tx) = waiting("cam.simulate");
    h.app.manufacture_actions.check.running = Some(Started { run, revision: at, toolpaths: Vec::new(), every: false, beside: false });
    check_stopped(&mut h.app, &ctx);
    simulate_from(&mut h.app, &ctx, "s", None);
    assert_eq!(h.app.manufacture_actions.check_after.as_deref(), Some("s"), "checked again");
    let line = |h: &crate::scenario::Harness| h.app.manufacture_actions.check.done.as_ref().map(|d| d.outcome.text.clone()).unwrap_or_default();
    assert!(line(&h).contains("after the next change"), "{}", line(&h));
    // With the background check switched off, a change starts none, so the line doesn't say so.
    let (run, _tx) = waiting("cam.simulate");
    h.app.manufacture_actions.check.running = Some(Started { run, revision: at, toolpaths: Vec::new(), every: false, beside: false });
    h.app.manufacture_actions.check.off = true;
    check_stopped(&mut h.app, &ctx);
    assert!(line(&h).contains("Simulate") && !line(&h).contains("change"), "{}", line(&h));
}

/// A check of an edited design says nothing of the one undo puts back: the toolpaths are looked at
/// again, though the number of steps is what it was before the edit.
#[test]
fn undo_puts_the_design_out_of_date_for_a_finished_check() {
    crate::i18n::install();
    let mut h = crate::scenario::Harness::new();
    h.app.session.execute("solid.box", &json!({"length": 10, "width": 10, "height": 10})).unwrap();
    let ctx = egui::Context::default();
    let at = revision(&h.app, "s");
    let (run, tx) = waiting("cam.simulate");
    h.app.manufacture_actions.check.running = Some(Started { run, revision: at, toolpaths: Vec::new(), every: false, beside: false });
    tx.send(Ok(json!({"issues": [], "checked": true}))).unwrap();
    check_tick(&mut h.app, &ctx, Some("s"), true);
    assert_eq!(h.app.manufacture_actions.check.done.as_ref().map(|d| d.revision), Some(at));
    assert!(checked_now(&h.app, "s").is_some(), "it holds for the design it checked");
    h.app.session.execute("edit.undo", &json!({})).unwrap();
    assert_ne!(revision(&h.app, "s"), at);
    assert!(checked_now(&h.app, "s").is_none(), "and not for the one undo put back");
}

/// On a small laptop the check took from the view while it was turned, and from what was typed.
#[test]
fn a_background_check_stands_still_while_the_view_turns_or_something_is_typed() {
    crate::i18n::install();
    let mut h = crate::scenario::Harness::new();
    let ctx = egui::Context::default();
    let at = revision(&h.app, "s");
    let (run, _tx) = waiting("cam.simulate");
    h.app.manufacture_actions.check.running = Some(Started { run, revision: at, toolpaths: Vec::new(), every: false, beside: false });
    let held = |h: &mut crate::scenario::Harness| {
        let hold = h.app.manufacture_actions.check.running.as_ref().unwrap().run.hold.clone();
        *hold.lock().unwrap() = None;
        check_tick(&mut h.app, &ctx, Some("s"), true);
        ctx.input_mut(|i| i.events.clear());
        let until = *hold.lock().unwrap();
        until.is_some_and(|t| t > web_time::Instant::now())
    };
    held(&mut h);
    assert!(!held(&mut h), "nothing is touched: it goes on");
    h.app.cam.yaw += 0.1;
    assert!(held(&mut h));
    assert!(!held(&mut h), "the view is at rest");
    ctx.input_mut(|i| i.events.push(egui::Event::Text("5".into())));
    assert!(held(&mut h));
    // One a person asked for is waited for, so it goes on.
    h.app.manufacture_actions.check.asked = true;
    h.app.cam.yaw += 0.1;
    assert!(!held(&mut h));
}

/// The check of a setup that isn't shown ends when a person waits for something: Simulate reading
/// its playback, or a post. A check of the shown setup goes on, and then never stands still.
#[test]
fn another_setups_check_gives_way_to_simulate_and_post() {
    crate::i18n::install();
    let mut h = crate::scenario::Harness::new();
    let start = |h: &mut crate::scenario::Harness, setup: &str| {
        let (run, tx) = waiting("cam.simulate");
        let started = Started { run, revision: revision(&h.app, setup), toolpaths: Vec::new(), every: false, beside: setup != "s" };
        h.app.manufacture_actions.check.running = Some(started);
        tx
    };
    let runs = |h: &mut crate::scenario::Harness, ctx: &egui::Context, shown: Option<&str>| {
        check_tick(&mut h.app, ctx, shown, false);
        h.app.manufacture_actions.check.running.is_some()
    };
    let ctx = egui::Context::default();
    let _tx = start(&mut h, "other");
    assert!(runs(&mut h, &ctx, None), "nobody waits for anything");
    crate::manufacture_playback_view::start(&ctx, "s", None);
    assert!(!crate::manufacture_playback_view::check_may_start(&ctx));
    assert!(!runs(&mut h, &ctx, None), "the playback is being read");
    let ctx = egui::Context::default();
    let _tx = start(&mut h, "other");
    assert!(runs(&mut h, &ctx, None));
    let (post, _post) = waiting("cam.post");
    h.app.manufacture_actions.running = Some(post);
    assert!(!runs(&mut h, &ctx, None), "a post runs");
    let _tx = start(&mut h, "s");
    h.app.cam.yaw += 0.1;
    assert!(runs(&mut h, &ctx, Some("s")));
    let hold = h.app.manufacture_actions.check.running.as_ref().unwrap().run.hold.clone();
    assert!(hold.lock().unwrap().is_none(), "the view turned, but the post may wait for it");
}

/// Picking another setup lets the running check end the toolpath it is on, whose answer is kept,
/// and no more: not the next one, not longer than it had taken by then, and not once a person
/// waits for something.
#[test]
fn picking_another_setup_lets_the_check_end_the_toolpath_it_is_on() {
    struct Picked {
        h: crate::scenario::Harness,
        ctx: egui::Context,
        _tx: std::sync::mpsc::Sender<Result<Value, String>>,
    }
    impl Picked {
        fn on(&self, done: usize) {
            let run = &self.h.app.manufacture_actions.check.running.as_ref().unwrap().run;
            *run.step.lock().unwrap() = Some(OutputStep::Part { done, of: 4, operation: "Contour 2".into() });
        }

        /// Whether the check of `s` still runs after a look at `time` with `shown` picked.
        fn runs(&mut self, time: f64, shown: &str) -> bool {
            self.ctx.run_ui(egui::RawInput { time: Some(time), ..Default::default() }, |_| {}).textures_delta.clear();
            check_tick(&mut self.h.app, &self.ctx, Some(shown), true);
            self.h.app.manufacture_actions.check.running.as_ref().is_some_and(|r| r.run.setup == "s")
        }
    }
    crate::i18n::install();
    // The check of `s` runs from 100 s on and gets to its second toolpath; then `other`, which has
    // no check yet, is picked 30 s later.
    let picked = || {
        let mut h = crate::scenario::Harness::new();
        for id in ["s", "other"] {
            let stock = json!({"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]});
            h.app.run("cam.setup.create", json!({"name": id, "stock": stock})).unwrap();
            let doc = Arc::make_mut(&mut h.app.session.doc);
            Arc::make_mut(&mut doc.manufacture).setups.last_mut().unwrap().id = id.into();
        }
        let (run, _tx) = waiting("cam.simulate");
        let revision = revision(&h.app, "s");
        h.app.manufacture_actions.check.running = Some(Started { run, revision, toolpaths: Vec::new(), every: false, beside: false });
        h.app.manufacture_actions.check.asked = true;
        let mut p = Picked { h, ctx: egui::Context::default(), _tx };
        p.on(1);
        assert!(p.runs(100.0, "s") && p.runs(130.0, "other"), "it ends the toolpath it is on");
        let c = &p.h.app.manufacture_actions.check;
        assert!(c.running.as_ref().is_some_and(|r| r.beside) && !c.asked);
        p
    };
    let mut p = picked();
    assert!(p.runs(155.0, "other"));
    p.on(2);
    assert!(!p.runs(156.0, "other"), "that toolpath is done: the picked setup's turn");
    // It had taken 30 s: it gets 30 more.
    assert!(!picked().runs(161.0, "other"), "too long");
    // Picked again, it goes on to the end.
    let mut p = picked();
    assert!(p.runs(140.0, "s"));
    p.on(2);
    assert!(p.runs(500.0, "s") && !p.h.app.manufacture_actions.check.running.as_ref().unwrap().beside);
    // A post waits for nothing.
    let mut p = picked();
    let (post, _post) = waiting("cam.post");
    p.h.app.manufacture_actions.running = Some(post);
    assert!(!p.runs(131.0, "other"));
}

/// A setup whose check failed leaves the computer to the others' checks; one it was stopped on
/// doesn't.
#[test]
fn the_other_setups_are_checked_after_a_check_that_failed_and_not_after_one_that_was_stopped() {
    crate::i18n::install();
    let mut h = crate::scenario::Harness::new();
    let ctx = egui::Context::default();
    let at = revision(&h.app, "s");
    let start = |h: &mut crate::scenario::Harness| {
        let (run, tx) = waiting("cam.simulate");
        h.app.manufacture_actions.check.running = Some(Started { run, revision: at, toolpaths: Vec::new(), every: false, beside: false });
        tx
    };
    let others_may = |h: &mut crate::scenario::Harness| {
        let c = &mut h.app.manufacture_actions.check;
        c.all_made = true;
        c.shown_is_done(Some("s"), true, at)
    };
    assert!(!others_may(&mut h), "the shown one is due");
    start(&mut h).send(Err("lost".into())).unwrap();
    check_tick(&mut h.app, &ctx, Some("s"), true);
    assert!(h.app.manufacture_actions.check.done.is_some() && others_may(&mut h));
    let _tx = start(&mut h);
    check_stopped(&mut h.app, &ctx);
    assert!(!others_may(&mut h));
}

/// A check running when a toolpath starts being made gives way to it, and starts again once it is
/// made (ShopPC-01, 2026-12-23: 92 s instead of 26 s beside the check of the old one).
#[test]
fn a_background_check_gives_way_to_a_toolpath_being_made() {
    crate::i18n::install();
    let mut h = crate::scenario::Harness::new();
    let (_, op) = crate::manufacture_generate::tests::faced(&mut h);
    let ctx = egui::Context::default();
    let at = (h.app.session.uid, h.app.session.work_revision());
    crate::manufacture_window::open(&mut h.app);
    let start = |h: &mut crate::scenario::Harness| {
        let (run, tx) = waiting("cam.simulate");
        h.app.manufacture_actions.check.running = Some(Started { run, revision: at, toolpaths: Vec::new(), every: false, beside: false });
        tx
    };
    let running = |h: &mut crate::scenario::Harness| {
        check_tick(&mut h.app, &ctx, Some("s"), true);
        h.app.manufacture_actions.check.running.is_some()
    };
    let _tx = start(&mut h);
    assert!(running(&mut h), "nothing is being made: it goes on");
    // The open form's toolpath.
    h.app.manufacture.as_mut().unwrap().live.pretend_generating(true);
    assert!(!running(&mut h));
    assert!(h.app.manufacture_actions.check.done.is_none(), "not checked: it is due again");
    h.app.manufacture.as_mut().unwrap().live.pretend_generating(false);
    // A Generate's.
    let _tx = start(&mut h);
    assert!(running(&mut h));
    let _made = crate::manufacture_making::pretend(&mut h.app, &[&op], 0.5);
    assert!(!running(&mut h));
    // One a person asked for goes on, with the switch off too (Check now is offered then).
    let _tx = start(&mut h);
    h.app.manufacture_actions.check.asked = true;
    h.app.manufacture_actions.check.off = true;
    assert!(running(&mut h));
}

/// A post that carried the background check's red lines says them once, under the check
/// (George, 2026-12-22: the same summary lines showed twice).
#[test]
fn a_post_after_a_check_says_the_checks_lines_once() {
    let line = "a tool meets the part or a fixture in 2 places (the first: BM .0625 Engrave, move 2)".to_string();
    let hit = Hit { what: "BM .0625 Engrave, move 2".into(), depth: Some(0.1), ..Hit::default() };
    let check = Outcome { alerts: vec![line.clone()], hits: vec![hit.clone()], ..quiet_outcome() };
    let post = Outcome {
        alerts: vec![line.clone(), "Chamfer is left out of the program: no edge".into()],
        hits: vec![hit],
        text: "Posted".into(),
        ..quiet_outcome()
    };
    let shown = Found::new(&post, Some(&check));
    assert_eq!(shown.alerts, [("Chamfer is left out of the program: no edge", None)]);
    assert!(shown.hits.is_empty());
    // No check shown: the post says all of its own, the red line standing in for its hit.
    let all = Found::new(&post, None);
    assert_eq!((all.alerts.len(), all.hits.len()), (2, 1));
}

/// The engine's words end with the depth in the design's unit; the line writes it, so it is said
/// once in an inch design too.
#[test]
fn a_hits_depth_is_said_once_in_inches_and_in_mm() {
    crate::i18n::install();
    for tail in ["0.0500 in deep", "1.270 mm deep"] {
        let issue = json!([{"kind": "gouge", "message": format!("Pocket 1, move 5: the tool cuts into the part, {tail}"), "at": [0.0, 0.0, 0.0], "depth": 1.27}]);
        let line = hit_line(&hits_of(Some(&issue))[0], "in");
        assert_eq!(line.matches("deep").count(), 1, "{line}");
        assert!(line.contains("0.0500 in"), "{line}");
    }
}

/// Two toolpaths' red lines never fold into one, which would read as moves of the first
/// (Verify Vera, 2026-12-23); the hits of one toolpath do, the deepest first.
#[test]
fn red_lines_of_two_toolpaths_stay_two_lines() {
    let hit = |what: &str, depth: f64| Hit { what: what.into(), depth: Some(depth), design_at: Some([depth, 0.0, 0.0]), ..Hit::default() };
    let o = Outcome {
        alerts: vec![
            "Pocket 1, move 5: the tool cuts into the part, 0.0100 in deep".into(),
            "Pocket 2, move 9: the tool cuts into the part, 0.0200 in deep".into(),
            "Slot 1: the tool may touch the stock on 3 moves".into(),
            "Slot 2: the tool may touch the stock on 4 moves".into(),
        ],
        hits: vec![
            hit("Pocket 1, move 5: the tool cuts into the part", 0.254),
            hit("EM .5 Face, move 3: the tool cuts into the part", 0.1),
            hit("EM .25 Face, move 3: the tool cuts into the part", 0.3),
            hit("EM .25 Face, move 8: the tool cuts into the part", 0.4),
        ],
        ..quiet_outcome()
    };
    let found = Found::new(&o, None);
    let lines = found.lines("in");
    assert_eq!(found.counts(), crate::manufacture_warnings::Counts { red: 7, other: 0, quiet: 0 });
    assert_eq!((lines.len(), lines[0].size, lines[0].at), (7, Some(0.254), Some([0.254, 0.0, 0.0])), "a red line has its hit's depth and place");
    let groups = crate::manufacture_warnings::fold(lines);
    assert_eq!(groups.iter().map(|g| g.lines.len()).collect::<Vec<_>>(), [1, 1, 1, 1, 1, 2], "{groups:?}");
    assert_eq!(groups[5].lines[0].size, Some(0.4), "the deepest first");
}

/// A toolpath's red line says its worst hit and counts the others: those open under it, not on a
/// second line that says the same (the 12-toolpath plate, 2026-12-23: "Slot, move 11 ... (the
/// worst of 6 ...)" with "Slot, move 12 ... (the worst of 5)" under it).
#[test]
fn a_red_line_and_the_hits_it_counts_are_one_line_that_opens() {
    crate::i18n::install();
    let hit = |mv: usize, kind: &str, depth: f64| json!({"operation": "op1", "kind": kind, "message": format!("Slot, move {mv}: {kind}, 0.1 in deep"), "depth": depth, "design_at": [mv, 0.0, 0.0]});
    // One that only may touch is no worse than the plain ones, however deep.
    let mut may = hit(20, "gouge", 9.0);
    may["may_touch"] = json!(true);
    let rapid = json!({"operation": "op1", "kind": "rapid_into_stock", "rapid": true, "message": "RAPID through stock: Slot, move 2", "depth": 1.0});
    let worst = "Slot, move 11: gouge, 0.1 in deep (one of 3 like it in this toolpath); other moves of it may touch";
    let o = simulated(
        "s",
        &json!({"issues": [rapid, hit(11, "gouge", 3.0), hit(12, "gouge", 2.0), hit(13, "gouge", 2.5), may, hit(14, "fixture", 1.0)],
            "alerts": ["RAPID through stock: Slot, move 2", worst, "Slot, move 14: fixture, 0.1 in deep"]}),
    );
    let found = Found::new(&o, None);
    assert_eq!(found.counts().red, 6, "each hit once in the count");
    let groups = crate::manufacture_warnings::fold(found.lines("in"));
    assert_eq!(groups.iter().map(|g| g.lines.len()).collect::<Vec<_>>(), [1, 4, 1], "{groups:?}");
    assert_eq!(groups[1].lines[0].text, worst);
    assert_eq!(crate::manufacture_warnings::head_text(&groups[1]), worst, "its count is not said twice");
    assert_eq!(groups[1].lines[0].at, Some([11.0, 0.0, 0.0]));
}

/// An answer that found nothing to list keeps its own color, as nothing under it says why.
#[test]
fn a_warning_answer_is_dim_only_when_the_list_says_why() {
    use ui_kit::StatusTone::{Dim, Error, Warning};
    let bare = Outcome { tone: Tone::Warning, ..quiet_outcome() };
    assert!(matches!(answer_tone(&bare), Warning));
    assert!(matches!(answer_tone(&Outcome { notes: vec!["odd".into()], ..bare.clone() }), Dim));
    assert!(matches!(answer_tone(&Outcome { tone: Tone::Error, ..bare.clone() }), Error));
    assert!(matches!(answer_tone(&Outcome { tone: Tone::Done, ..bare }), Dim));
}

/// A post takes the background check's lines only from one that ran to its end: stopped or failed
/// it found nothing either way, so the post must say the part was not checked, never look clean
/// (Verify Vera, 2026-12-22).
#[test]
fn a_post_takes_nothing_from_a_check_that_was_stopped_or_failed() {
    crate::i18n::install();
    let mut h = crate::scenario::Harness::new();
    let ctx = egui::Context::default();
    let at = (h.app.session.uid, h.app.session.work_revision());
    let start = |h: &mut crate::scenario::Harness| {
        let (run, tx) = waiting("cam.simulate");
        h.app.manufacture_actions.check = Check::default();
        h.app.manufacture_actions.check.running = Some(Started { run, revision: at, toolpaths: Vec::new(), every: false, beside: false });
        tx
    };
    assert_eq!(found_for_post(&h.app, "s"), None, "never checked");
    // Finished: what it found, and an empty list when it found nothing.
    let tx = start(&mut h);
    tx.send(Ok(json!({"issues": [], "checked": true, "alerts": ["a line"]}))).unwrap();
    check_tick(&mut h.app, &ctx, Some("s"), true);
    assert_eq!(found_for_post(&h.app, "s"), Some([vec!["a line".to_string()], Vec::new()]));
    let tx = start(&mut h);
    tx.send(Ok(json!({"issues": [], "checked": true, "alerts": []}))).unwrap();
    check_tick(&mut h.app, &ctx, Some("s"), true);
    assert_eq!(found_for_post(&h.app, "s"), Some([Vec::new(), Vec::new()]));
    // The full check asked for since: the short one is not taken for it.
    h.app.preferences.cam_check_every_operation = true;
    assert_eq!(found_for_post(&h.app, "s"), None);
    h.app.preferences.cam_check_every_operation = false;
    // Still running, stopped, failed, and lost without an answer.
    let _tx = start(&mut h);
    assert_eq!(found_for_post(&h.app, "s"), None);
    check_stopped(&mut h.app, &ctx);
    assert!(h.app.manufacture_actions.check.done.is_some());
    assert_eq!(found_for_post(&h.app, "s"), None);
    let tx = start(&mut h);
    tx.send(Err("it broke".into())).unwrap();
    check_tick(&mut h.app, &ctx, Some("s"), true);
    assert!(h.app.manufacture_actions.check.done.is_some());
    assert_eq!(found_for_post(&h.app, "s"), None);
    drop(start(&mut h));
    check_tick(&mut h.app, &ctx, Some("s"), true);
    assert!(h.app.manufacture_actions.check.done.is_some());
    assert_eq!(found_for_post(&h.app, "s"), None);
}

#[test]
fn a_post_with_many_problems_leaves_one_red_line_and_lists_each_hit_once() {
    crate::i18n::install();
    let hit = |mv: usize| json!({"kind": "gouge", "message": format!("Pocket 1, move {mv}: the tool cuts into the part"), "at": [1.0, 2.0, 3.0], "design_at": [mv, 2.0, 3.0]});
    let hits: Vec<Value> = (1..=30).map(hit).collect();
    let worst = "Pocket 1, move 1: the tool cuts into the part (the worst of 30 hits in this operation)";
    let warnings: Vec<String> = (0..20).map(|i| format!("odd thing {i}")).collect();
    let o = posted(
        "s",
        &json!({"program": "a.nc", "sheet": "a", "part_hits": hits, "alerts": [worst, "the zero is not confirmed"], "warnings": warnings}),
    );
    let lines = Found::new(&o, None).lines("in");
    assert_eq!((lines.iter().filter(|l| l.red).count(), lines.len()), (31, 51), "30 hits and the zero, each once");
    assert_eq!((lines[0].text.as_str(), lines[0].at), (worst, Some([1.0, 2.0, 3.0])), "the operation's line shows its worst hit's place");
    // Nothing of the list is drawn in the panel: only the count.
    let mut h = crate::scenario::Harness::new();
    (h.app.manufacture_actions.last, h.app.manufacture_actions.last_in) = (Some(o), h.app.session.uid);
    let found = found_lines(&h.app, "s");
    assert_eq!(found.len(), 51);
    // The design opened again from its file has the same setups, and nothing of that post.
    h.app.manufacture_actions.last_in += 1;
    assert!(found_lines(&h.app, "s").is_empty() && last_of(&h.app, "s").is_none());
    h.app.manufacture_actions.last_in -= 1;
    assert!(found_lines(&h.app, "other").is_empty());
    let (words, red) = crate::manufacture_warnings::summary(found_counts(&h.app, "s")).unwrap();
    assert!(red && words.contains("31") && words.contains("20"), "{words}");
}

/// The Tools list's Shortest is never blank for a tool in use: it says when the answer is still coming
/// and when there is none, and has the number once the check is done.
#[test]
fn the_tools_list_says_when_the_shortest_stick_out_is_still_coming() {
    use crate::manufacture_stick_out::{StickOut, of_tool, shortest_words};
    let (mut app, setup) = crate::manufacture_operation_form::tests::job();
    let program = app.run("cam.program", json!({})).unwrap()["program"].clone();
    let form = crate::manufacture_operation_form::OperationForm::new(
        &app.session.doc,
        &program,
        &setup,
        crate::manufacture_operation_form::StrategyChoice::Face,
    );
    let tool = form.tool.clone();
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = app.run(id, params).unwrap()["operation"].as_str().unwrap().to_owned();
    let says = |app: &SolveApp| shortest_words(&app.session.doc, &of_tool(app, &tool));
    let (checking, unknown) = (tr!("ui.cam_tools_shortest_checking"), tr!("ui.cam_tools_shortest_unknown"));
    assert_eq!(says(&app), unknown, "not checked yet");
    let at = revision(&app, &setup);
    let (mut run, tx) = waiting("cam.simulate");
    run.setup.clone_from(&setup);
    let c = &mut app.manufacture_actions.check;
    c.now = vec![(op.clone(), path())];
    c.running = Some(Started { run, revision: at, toolpaths: c.now.clone(), every: false, beside: false });
    assert_eq!(says(&app), checking);
    tx.send(Ok(json!({"issues": [], "checked": true, "unchecked_whole": false, "stick_outs": [{"operation": op, "shortest": 31.0}]}))).unwrap();
    // The check has ended, however the window hears of it: its answer is in the list.
    let ctx = egui::Context::default();
    let kept = app.manufacture_actions.check.now.clone();
    check_tick(&mut app, &ctx, Some(&setup), true);
    app.manufacture_actions.check.now = kept.clone();
    let done = app.manufacture_actions.check.done.as_mut().expect("ended");
    assert_eq!(done.stick_outs, [StickOut { operation: op.clone(), shortest: Some(31.0), too_short: false }]);
    done.toolpaths = kept;
    assert_eq!(says(&app), "31");
    app.manufacture_actions.check.done.as_mut().unwrap().stick_outs.clear();
    assert_eq!(says(&app), unknown, "checked, and it couldn't be told");
}

/// George, 2026-12-31: a holder's hit is red in the in-process stock, a shank's rub orange. Which of
/// the check's lines leave a mark, and which of the shank's are more than a rub.
#[test]
fn the_moves_marked_in_the_stock_are_those_that_surely_met_it_and_a_shank_driven_in_is_told_apart() {
    let line = |kind: &str, op: &str, at: usize, more: Value| {
        let mut v = json!({"kind": kind, "operation": op, "move_index": at, "message": ""});
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        v
    };
    let v = json!({"issues": [
        line("holder_hits_stock", "op1", 9, json!({"also_at": [4, 6]})),
        line("shank_rubs_stock", "op1", 2, json!({"also_at": [4]})),
        line("shank_hits_stock", "op1", 7, json!({"also_at": [3]})),
        line("shank_hits_stock", "op1", 8, json!({"may_touch": true})),
        line("spindle_hits_stock", "op2", 1, json!({})),
        line("cuts_into_part", "op3", 1, json!({})),
    ]});
    let of = bites_of(&v);
    assert_eq!(of.keys().collect::<Vec<_>>(), ["op1", "op2"]);
    assert_eq!((of["op1"].moves.as_slice(), of["op1"].driven.as_slice()), (&[2, 3, 4, 6, 7, 9][..], &[3, 7][..]));
    assert_eq!((of["op2"].moves.as_slice(), of["op2"].driven.len()), (&[1][..], 0));
}

/// George: a shank that rubs seldom ruins a part. Yellow in the list, and no number on the row.
#[test]
fn a_shank_that_rubs_stock_is_yellow_and_the_holder_red() {
    let rub = "F1, move 3: the shank rubs material on a feed move, 0.0500 in deep";
    let hit = "F1, move 9: the holder rubs material on a feed move, 0.5000 in deep";
    let issue = |kind: &str, line: &str, at: usize| json!({"operation": "op1", "kind": kind, "message": line, "move_index": at, "depth": 1.27, "design_at": [1.0, 2.0, 3.0]});
    let v = json!({"checked": true, "feed_time": 1.0, "issues": [issue("shank_rubs_stock", rub, 2)], "rubs": [rub]});
    let o = simulated("s1", &v);
    assert!(o.tone == Tone::Warning && o.hits[0].rub && problems_of(&v).is_empty() && !marks_of(&v)[0].red);
    let counts = Found::new(&o, None).counts();
    assert_eq!((counts.red, counts.other), (0, 1), "said once");
    let lines = Found::new(&o, None).lines("in");
    assert!(lines.len() == 1 && !lines[0].red && lines[0].at == Some([1.0, 2.0, 3.0]), "{lines:?}");

    let v = json!({"checked": true, "feed_time": 1.0, "issues": [issue("holder_hits_stock", hit, 8), issue("shank_rubs_stock", rub, 2)], "alerts": [hit], "rubs": [rub]});
    let o = simulated("s1", &v);
    assert!(o.tone == Tone::Error && problems_of(&v) == vec![("op1".to_string(), 1)]);
    let counts = Found::new(&o, None).counts();
    assert_eq!((counts.red, counts.other), (1, 1));
    // A post that was handed the same lines says them no second time.
    let posted = posted("s1", &json!({"program": "OP10.nc", "alerts": [hit], "rubs": [rub]}));
    let again = Found::new(&posted, Some(&o)).counts();
    assert_eq!((again.red, again.other), (0, 0));

    // One driven in is marked red at every move it stands for, unless it only may touch.
    let mut driven = issue("shank_hits_stock", "F1, move 5: the shank is driven into material on a feed move, 0.0500 in deep", 4);
    driven["also_at"] = json!([6]);
    let marks = marks_of(&json!({"issues": [driven.clone()]}));
    assert!(marks.len() == 2 && marks.iter().all(|m| m.red), "{marks:?}");
    driven["may_touch"] = json!(true);
    assert!(marks_of(&json!({"issues": [driven]})).iter().all(|m| !m.red));
}

/// The background check of `setup`, as it is now, ends with `answer`.
pub(crate) fn check_says(h: &mut crate::scenario::Harness, setup: &str, answer: Result<Value, String>) {
    let ctx = egui::Context::default();
    check_tick(&mut h.app, &ctx, Some(setup), true);
    let (mut run, tx) = waiting("cam.simulate");
    run.setup = setup.into();
    let (revision, toolpaths) = (revision(&h.app, setup), all_toolpaths(&h.app, Some(setup)).0);
    let every = h.app.preferences.cam_check_every_operation;
    h.app.manufacture_actions.check.running = Some(Started { run, revision, toolpaths, every, beside: false });
    tx.send(answer).unwrap();
}

/// The Preferences switch for dimensions in both units reaches the setup sheet through Post, on
/// from the start and off when it is turned off.
#[test]
fn post_is_told_the_both_units_switch() {
    let mut h = crate::scenario::Harness::new();
    assert_eq!(output_params(&h.app, "s"), json!({"setup": "s", "check_every_operation": false, "dual_units": true}));
    h.app.preferences.dimension_dual_units = false;
    assert_eq!(output_params(&h.app, "s")["dual_units"], json!(false));
}
