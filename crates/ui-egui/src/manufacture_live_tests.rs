use serde_json::json;

use solidcraft_engine::doc::manufacture::model::{OperationKind, Strategy};

use super::*;

use crate::manufacture_making as making;
use crate::scenario::Harness;

/// A 40 x 30 box with a face operation, saved but not generated: its setup and the operation.
fn faced(h: &mut Harness) -> (String, Operation) {
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    let tool = json!({
        "id": "T1", "number": 1, "length_offset": 1, "diameter_offset": 1,
        "kind": "flat_end_mill", "description": "10 mm", "vendor": null, "product_id": null,
        "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0,
        "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null,
        "presets": []
    });
    h.app.run("cam.tools.add", json!({"tools": [tool]})).unwrap();
    let setup = h.app.run("cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0}})).unwrap()["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let passes = json!({"top": 21.0, "bottom": 20.0, "stepdown": 1.0, "stepover": 7.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
    let id = h
        .app
        .run(
            "cam.operation.create",
            json!({"setup": setup, "tool": "T1", "kind": {"kind": "three_axis", "strategy": "face", "passes": passes}, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
        )
        .unwrap()["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let mfg = &h.app.session.doc.manufacture;
    let op = mfg.find_operation(&id).map(|(si, oi)| mfg.setups[si].operations[oi].clone()).unwrap();
    (setup, op)
}

/// Another operation like `saved` in `setup`, with a feed of its own, not made.
fn another(h: &mut Harness, setup: &str, saved: &Operation) -> String {
    let made = json!({"setup": setup, "tool": saved.tool, "name": "Another", "kind": saved.kind, "spindle_rpm": saved.spindle_rpm,
        "cutting_feed": 777.0, "plunge_feed": saved.plunge_feed, "coolant": saved.coolant});
    h.app.run("cam.operation.create", made).unwrap()["operation"].as_str().unwrap().to_string()
}

/// What the form's bottom line says.
fn checks(live: &Live, h: &Harness) -> Option<Checks> {
    live.checks(&h.ctx, &live.lines(&h.app.session.doc), crate::length_input::unit(&h.app.session.doc))
}

/// Ticks (the clock moving on `step` s each time) until `done` says so.
fn tick_until(h: &Harness, live: &mut Live, draft: &(String, Operation), now: &mut f64, step: f64, done: impl Fn(&Live) -> bool) {
    for _ in 0..60_000 {
        tick(&h.app, &h.ctx, live, Some(draft.clone()), *now);
        if done(live) {
            return;
        }
        *now += step;
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("the open form's toolpath never settled");
}

#[test]
fn the_open_forms_toolpath_is_made_after_a_pause_and_drawn_without_saving() {
    let mut h = Harness::new();
    let (setup, saved) = faced(&mut h);
    let revision = h.app.session.work_revision();
    let mut live = Live::default();
    let mut draft = saved.clone();
    draft.cutting_feed = 1500.0;
    let draft = (setup.clone(), draft);
    // Its cut time says so while there is none, never blank: the line is there from the start.
    assert_eq!(live.cut_time(None).time, tr!("ui.cam.cut_time_none"));
    // Within the pause nothing starts.
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), 0.0);
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), PAUSE_S / 2.0);
    assert!(live.job.is_none() && live.shown.is_none());
    // After it, the form's operation is made and shown, matching the form.
    let mut now = PAUSE_S;
    tick_until(&h, &mut live, &draft, &mut now, 0.0, |l| l.shown().is_some_and(|(_, current)| current));
    assert_eq!(live.shown().map(|(t, _)| t.operation.clone()), Some(saved.id.clone()));
    assert!(checks(&live, &h).is_none_or(|c| c.tone != ui_kit::StatusTone::Error));
    // How long it cuts is there before Save (George, 2026-12-24).
    let time = live.shown().map(|(t, _)| t.cut_time).unwrap();
    assert!(time.total() > 0.5, "{time:?}");
    let said = live.cut_time(None);
    assert!(said.time == crate::manufacture_actions::cut_clock(time.total()) && !said.old, "{said:?}");
    // Nothing was saved: the design is as it was and the saved operation has no toolpath.
    assert_eq!(h.app.session.work_revision(), revision);
    assert!(solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths(&h.app.session).is_empty());
    // A change fades it until the new values are made; a second change before then drops the
    // work on the first.
    let mut changed = draft.clone();
    changed.1.cutting_feed = 1600.0;
    tick(&h.app, &h.ctx, &mut live, Some(changed.clone()), now);
    assert_eq!(live.shown().map(|(_, current)| current), Some(false));
    let greyed = live.cut_time(None);
    assert!(greyed.time == said.time && greyed.old, "the old values' time is greyed: {greyed:?}");
    now += PAUSE_S + 0.01;
    tick(&h.app, &h.ctx, &mut live, Some(changed.clone()), now);
    let started = live.job.as_ref().map(|j| j.work.stop_flag());
    changed.1.cutting_feed = 1700.0;
    tick(&h.app, &h.ctx, &mut live, Some(changed.clone()), now);
    if let Some(stop) = started {
        assert!(stop.load(std::sync::atomic::Ordering::Relaxed), "work on older values is stopped");
    }
    tick_until(&h, &mut live, &changed, &mut now, 0.05, |l| l.shown().is_some_and(|(_, current)| current));
    // Back to values made before: shown at once, not made again.
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), now);
    now += PAUSE_S + 0.01;
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), now);
    assert!(live.job.is_none());
    assert_eq!(live.shown().map(|(_, current)| current), Some(true));
    // OK saves those values: the operation's toolpath is already made.
    h.app.run("cam.operation.update", json!({"operation": saved.id, "cutting_feed": 1500.0})).unwrap();
    let g = h.app.run("cam.operation.generate", json!({"operation": saved.id})).unwrap();
    assert_eq!(g["generated"][0]["reused"], json!(true), "{g}");
}

#[test]
fn a_form_that_cannot_be_made_says_why_and_waits_for_a_change() {
    let mut h = Harness::new();
    let (setup, saved) = faced(&mut h);
    let mut live = Live::default();
    let mut bad = saved.clone();
    bad.tool = "T9".into();
    let bad = (setup, bad);
    let mut now = 0.0;
    tick_until(&h, &mut live, &bad, &mut now, PAUSE_S, |l| l.job.is_none() && (l.ended.is_some() || l.shown().is_some()));
    // Generate never refuses: the toolpath is made empty and says why, or the form says why.
    let said = checks(&live, &h).expect("something to say");
    assert!(said.then == Then::Show && !live.lines(&h.app.session.doc).is_empty(), "{said:?}");
    // Ticking on with nothing changed starts nothing.
    now += 10.0;
    tick(&h.app, &h.ctx, &mut live, Some(bad.clone()), now);
    assert!(live.job.is_none());
    // Live updates off (or the form closed): everything is forgotten.
    live.clear();
    assert!(live.shown().is_none() && checks(&live, &h).is_none());
}

/// Its setup deleted while the form is open: the form says that no toolpath can be made, and why,
/// where it stayed empty with nothing said.
#[test]
fn a_form_whose_toolpath_cannot_start_says_why() {
    let mut h = Harness::new();
    let (_, saved) = faced(&mut h);
    let mut live = Live::default();
    let gone = ("gone".to_string(), saved);
    tick(&h.app, &h.ctx, &mut live, Some(gone.clone()), 0.0);
    tick(&h.app, &h.ctx, &mut live, Some(gone), PAUSE_S);
    let said = checks(&live, &h).expect("something to say");
    assert!(said.then == Then::Show && !live.lines(&h.app.session.doc).is_empty(), "{said:?}");
}

#[test]
fn an_empty_toolpath_says_why_in_the_form_and_on_its_row_and_never_looks_made() {
    // George, 2026-12-24: "i want toolpaths to be clear about why they are not generating when
    // they fail". His empty Drill read "Generated in 0.22 s" and "Problems: 1".
    let mut h = Harness::new();
    let (setup, saved) = faced(&mut h);
    let id = saved.id.clone();
    let mut live = Live::default();
    let mut draft = saved;
    if let OperationKind::ThreeAxis(Strategy::Face { passes, .. }) = &mut draft.kind {
        passes.stepover = 15.0;
    }
    let mut now = 0.0;
    tick_until(&h, &mut live, &(setup, draft.clone()), &mut now, PAUSE_S, |l| l.shown().is_some_and(|(_, current)| current));
    let said = checks(&live, &h).unwrap();
    assert!(said.line.starts_with("Nothing cut: ") && said.line.contains("stepover"), "{}", said.line);
    assert_eq!((said.tone, said.then), (ui_kit::StatusTone::Error, Then::Show));
    // Saved and made: the same on its row, with no time to generate.
    h.app.run("cam.operation.update", json!({"operation": id, "kind": draft.kind})).unwrap();
    h.app.run("cam.operation.generate", json!({"operation": id})).unwrap();
    let made = crate::manufacture_toolpath_view::Made::of(&h.app);
    assert!(made.cuts_nothing(&id));
    assert_eq!(made.generated_in(&[id.as_str()]), None);
}

#[test]
fn stop_ends_the_forms_toolpath_and_a_change_starts_it_again() {
    let mut h = Harness::new();
    let (setup, saved) = faced(&mut h);
    let mut live = Live::default();
    let mut draft = saved.clone();
    draft.cutting_feed = 1500.0;
    let draft = (setup, draft);
    let mut now = PAUSE_S;
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), 0.0);
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), now);
    assert!(checks(&live, &h).is_some_and(|c| c.then == Then::Stop && c.line.contains(" · 0 s")), "started after the pause");
    live.stop();
    assert!(!live.generating());
    assert!(checks(&live, &h).is_some_and(|c| c.then == Then::Nothing && c.line == *tr!("ui.cam.draft_stopped")));
    // Not started again while nothing changes.
    now += 10.0;
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), now);
    assert!(!live.generating());
    // A change starts it again after the pause, and it is made.
    let mut changed = draft.clone();
    changed.1.cutting_feed = 1600.0;
    tick_until(&h, &mut live, &changed, &mut now, PAUSE_S, |l| l.shown().is_some_and(|(_, current)| current));
    let done = checks(&live, &h).expect("how long it took, or what to check");
    assert!(done.tone != ui_kit::StatusTone::Error && done.then != Then::Stop, "{done:?}");
}

/// A new OP60's form started its long toolpath over 5 times while it was filled in, once as a sketch
/// was started (George, 2026-12-31): what cuts nothing leaves the work alone, and it ends as the
/// form's toolpath.
#[test]
fn a_change_that_cuts_nothing_leaves_the_forms_toolpath_being_made_alone() {
    let mut h = Harness::new();
    let (setup, mut draft) = faced(&mut h);
    draft.cutting_feed = 1500.0;
    let mut live = Live::default();
    tick(&h.app, &h.ctx, &mut live, Some((setup.clone(), draft.clone())), 0.0);
    let pretend = |live: &mut Live, h: &Harness, draft: &Operation| {
        let from = DraftFrom::of(&h.app.session, &setup, draft);
        let (held, work) = Generating::pretend(&["draft"], 0.0);
        live.job = Some(DraftJob { for_seen: live.seen.as_ref().unwrap().0.clone(), from, work });
        held
    };
    let _held = pretend(&mut live, &h, &draft);
    draft.name = "Rough the pocket".into();
    draft.note = "Check the chips".into();
    tick(&h.app, &h.ctx, &mut live, Some((setup.clone(), draft.clone())), 0.1);
    assert!(live.generating(), "a name and a note");
    let revision = h.app.session.work_revision();
    h.app.run("sketch.create", json!({"plane": "XY"})).unwrap();
    assert!(h.app.session.work_revision() != revision);
    tick(&h.app, &h.ctx, &mut live, Some((setup.clone(), draft.clone())), 0.2);
    assert!(live.generating(), "a sketch in the design");
    assert!(live.job.as_ref().map(|j| &j.for_seen) == live.seen.as_ref().map(|s| &s.0), "it is still the form's");
    // What does cut, in the form and in the design.
    draft.cutting_feed = 1600.0;
    tick(&h.app, &h.ctx, &mut live, Some((setup.clone(), draft.clone())), 0.3);
    assert!(!live.generating(), "a feed");
    let _held = pretend(&mut live, &h, &draft);
    h.app.run("cam.setup.update", json!({"setup": setup, "stock_around": {"side": 9.0, "top": 2.0, "bottom": 0.0}})).unwrap();
    tick(&h.app, &h.ctx, &mut live, Some((setup.clone(), draft.clone())), 0.4);
    assert!(!live.generating(), "a bigger blank");
    // Really made, and renamed on the way: shown, not made twice.
    let mut now = 1.0;
    tick_until(&h, &mut live, &(setup.clone(), draft.clone()), &mut now, PAUSE_S, |l| l.generating());
    draft.name = "Rough it".into();
    let made = (setup, draft);
    tick_until(&h, &mut live, &made, &mut now, PAUSE_S, |l| l.shown().is_some_and(|(_, current)| current));
}

#[test]
fn saved_operations_are_made_again_once_per_edit_after_the_pause() {
    let ctx = egui::Context::default();
    let mut saved = Saved::default();
    // First seen: wait the pause.
    assert!(!saved_due(&ctx, &mut saved, 7, 0.0));
    assert!(!saved_due(&ctx, &mut saved, 7, PAUSE_S / 2.0));
    assert!(saved_due(&ctx, &mut saved, 7, PAUSE_S + 0.01));
    // Once for that revision only.
    assert!(!saved_due(&ctx, &mut saved, 7, 10.0));
    // An edit: made again after a new pause.
    assert!(!saved_due(&ctx, &mut saved, 8, 10.0));
    assert!(!saved_due(&ctx, &mut saved, 9, 10.1), "typing on restarts the pause");
    assert!(saved_due(&ctx, &mut saved, 9, 10.1 + PAUSE_S + 0.01));
}

/// The toolpath being edited is made beside a Generate of others, never after it, and that
/// Generate's own work on it, from the values before the edit, stops (George, 2026-12-23: the one
/// he wanted sat waiting). Opened and not changed, the one being made is left to finish.
#[test]
fn the_edited_toolpath_does_not_wait_for_a_generate_of_others() {
    let mut h = Harness::new();
    let (setup, saved) = faced(&mut h);
    let other = another(&mut h, &setup, &saved);
    // A Generate that has started on this operation and another one, and never ends.
    let _tx = making::pretend(&mut h.app, &[&saved.id, &other], 0.4);
    let ctx = h.ctx.clone();
    assert!(making::tick(&mut h.app, &ctx).is_none());
    let mut live = Live::default();
    let same = (setup.clone(), saved.clone());
    tick(&h.app, &h.ctx, &mut live, Some(same.clone()), 0.0);
    tick(&h.app, &h.ctx, &mut live, Some(same), PAUSE_S);
    assert!(live.job.is_none() && live.took_over.is_empty());
    assert_eq!(making::row(&h.app, &saved.id), Some(Some(0.4)), "still being made");
    let mut draft = saved.clone();
    draft.cutting_feed = 1500.0;
    let draft = (setup, draft);
    let mut now = 10.0;
    for _ in 0..60_000 {
        tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), now);
        if let Some(op) = live.took_over.first().cloned().filter(|op| making::making(&h.app, op)) {
            let ctx = h.ctx.clone();
            making::taken_over(&mut h.app, &ctx, &op);
        }
        if live.shown().is_some_and(|(_, current)| current) {
            break;
        }
        now += PAUSE_S;
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(live.shown().is_some_and(|(_, current)| current), "made while the Generate still runs");
    assert_eq!(making::row(&h.app, &saved.id), None, "its old values are no longer being made");
    assert_eq!(making::row(&h.app, &other), Some(Some(0.4)), "the other goes on");
}

/// A new operation saved while its form's toolpath is being made keeps that work, and saved after
/// it is made keeps the toolpath: neither is made again (George's laptop, 2026-12-23: Save started
/// a 30 second 3D Adaptive over).
#[test]
fn a_new_operation_saved_keeps_the_toolpath_its_form_made() {
    use solidcraft_engine::cmd::manufacture_toolpath as mt;
    let mut h = Harness::new();
    let (setup, saved) = faced(&mut h);
    // As the form holds a new one, and as Save makes it: a name, and an id of its own.
    let draft = Operation { id: mt::NEW_OPERATION.into(), name: String::new(), cutting_feed: 1200.0, ..saved.clone() };
    let mut live = Live::default();
    let mut now = 0.0;
    let held = (setup.clone(), draft.clone());
    // Being made while the form is open: here nothing is told or kept until it is run below.
    tick(&h.app, &h.ctx, &mut live, Some(held.clone()), now);
    let work = mt::begin_generate_draft(&h.app.session, &setup, &draft).unwrap();
    let (_held, pretend) = Generating::pretend(&[mt::NEW_OPERATION], 0.3);
    live.job = Some(DraftJob { for_seen: live.seen.as_ref().unwrap().0.clone(), from: None, work: pretend });
    let save = |h: &mut Harness, draft: &Operation| {
        let made = json!({"setup": setup, "tool": draft.tool, "name": "Face it", "kind": draft.kind, "spindle_rpm": draft.spindle_rpm,
            "cutting_feed": draft.cutting_feed, "plunge_feed": draft.plunge_feed, "coolant": draft.coolant});
        h.app.run("cam.operation.create", made).unwrap()["operation"].as_str().unwrap().to_string()
    };
    // Not saved: nothing to hand over.
    assert!(mt::saved_as(&h.app.session, &setup, &draft).is_none());
    let id = save(&mut h, &draft);
    assert_eq!(mt::saved_as(&h.app.session, &setup, &draft), Some(id.clone()));
    let job = live.hand_over(&h.app).expect("goes on as the saved operation");
    assert!(job.told_to_stop().is_empty() && job.operation() == Some(id.as_str()));
    assert_eq!(job.so_far(), vec![(id.clone(), 0.3)], "its row counts on");
    work.run(&std::sync::atomic::AtomicBool::new(false), &|_, _| {}).answer.unwrap();
    assert!(mt::adopt_draft(&h.app.session, &id));
    let g = h.app.run("cam.operation.generate", json!({"operation": id})).unwrap();
    assert_eq!(g["generated"][0]["reused"], json!(true), "{g}");
    assert!(mt::shown_toolpaths(&h.app.session).iter().any(|t| t.operation == id));

    // Made before Save.
    let mut live = Live::default();
    let held = (setup.clone(), Operation { cutting_feed: 1300.0, ..draft.clone() });
    tick_until(&h, &mut live, &held, &mut now, 0.05, |l| l.shown().is_some_and(|(_, current)| current));
    let id = save(&mut h, &held.1);
    assert!(live.hand_over(&h.app).is_none(), "nothing left to make");
    assert!(mt::shown_toolpaths(&h.app.session).iter().any(|t| t.operation == id), "and it has its toolpath");
    // Saved with another value: the form's toolpath is not its own.
    let id = save(&mut h, &Operation { cutting_feed: 1400.0, ..held.1.clone() });
    assert!(!mt::adopt_draft(&h.app.session, &id));
}

/// The same through the window: a new operation's form, its toolpath made while it is open, and
/// Enter to save it. Nothing is made again.
#[test]
fn save_in_a_new_operations_form_keeps_its_toolpath() {
    save_in_a_new_form_keeps_its_toolpath(crate::manufacture_operation_form::StrategyChoice::Face, |_, _| {});
}

/// The same for a 3D Adaptive in an inch design with the shop's table filling its speeds and
/// steps: the build PC made every new one twice (2026-12-24).
#[test]
fn save_keeps_a_3d_adaptive_the_shops_table_filled() {
    let dir = std::env::temp_dir().join(format!("solidcraft-live-shop-feeds-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let table = json!({"format": "solidcraft-shop-feeds", "version": 1, "rows": [
        {"group": "Aluminum", "band": "as supplied", "tool": "end mill", "cut": "adaptive", "size_in": 0.39370079, "sfm": 1010,
            "chip": 0.0037, "chip_is": "ipt", "woc_x_dia": 0.23, "doc_x_dia": 0.37, "parts": 12},
    ]});
    std::fs::write(dir.join("shop-feeds.json"), table.to_string()).unwrap();
    save_in_a_new_form_keeps_its_toolpath(crate::manufacture_operation_form::StrategyChoice::Adaptive3d, |h, setup| {
        h.app.run("document.units", json!({"units": "in"})).unwrap();
        h.app.run("cam.setup.update", json!({"setup": setup, "material_text": "Aluminum 6061-T6"})).unwrap();
        h.app.preferences.cam_tool_library = dir.to_string_lossy().into_owned();
    });
    let _ = std::fs::remove_dir_all(&dir);
}

fn save_in_a_new_form_keeps_its_toolpath(choice: crate::manufacture_operation_form::StrategyChoice, prepare: impl FnOnce(&mut Harness, &str)) {
    use crate::manufacture_operation_form::OperationForm;
    use crate::manufacture_window::Form;
    let mut h = Harness::new();
    let (setup, _) = faced(&mut h);
    prepare(&mut h, &setup);
    crate::manufacture_window::open(&mut h.app);
    let program = h.app.run("cam.program", json!({})).unwrap()["program"].clone();
    let form = OperationForm::new(&h.app.session.doc, &program, &setup, choice);
    let w = h.app.manufacture.as_mut().unwrap();
    (w.live_on, w.form) = (true, Some(Form::Operation(Box::new(form))));
    let wait = |h: &mut Harness, what: &str, done: &dyn Fn(&Harness) -> bool| {
        for _ in 0..3000 {
            h.frame();
            if done(h) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("never: {what}");
    };
    wait(&mut h, "made while open", &|h| h.app.manufacture.as_ref().is_some_and(|w| w.live.shown().is_some_and(|(_, current)| current)));
    let enter = |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    // Enter with no box in hand saves the form the pointer is over.
    let area = match h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) {
        Some(Form::Operation(f)) => f.area.expect("drawn"),
        _ => panic!("the form is open"),
    };
    // Near its top: a long form goes on below the window.
    h.frame_with(vec![egui::Event::PointerMoved(egui::pos2(area.center().x, area.top() + 40.0))]);
    h.frame_with(vec![enter(true)]);
    h.frame_with(vec![enter(false)]);
    if let Some(why) = h.app.manufacture.as_ref().and_then(|w| w.error.clone()) {
        panic!("not saved: {why}");
    }
    wait(&mut h, "saved", &|h| h.app.manufacture.as_ref().is_some_and(|w| w.form.is_none()));
    let new = h.app.session.doc.manufacture.setups[0].operations.last().unwrap().id.clone();
    assert_eq!(h.app.session.doc.manufacture.setups[0].operations.len(), 2, "saved");
    h.frames(1);
    let shown = solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths(&h.app.session);
    assert!(shown.iter().any(|t| t.operation == new), "its toolpath is there at once");
    assert!(!making::busy(&h.app), "nothing made again");
}

/// The stock an earlier toolpath leaves is known only once that one is made, which making the open
/// form's does too: its retract stays as it was cut, and comes down with the next change.
#[test]
fn a_retract_that_could_come_down_does_not_make_a_good_toolpath_again() {
    use crate::manufacture_operation_form::{OperationForm, StrategyChoice};
    use crate::manufacture_window::Form;
    let mut h = Harness::new();
    let (setup, _) = faced(&mut h);
    crate::manufacture_window::open(&mut h.app);
    let program = h.app.run("cam.program", json!({})).unwrap()["program"].clone();
    let form = OperationForm::new(&h.app.session.doc, &program, &setup, StrategyChoice::Face);
    let w = h.app.manufacture.as_mut().unwrap();
    (w.live_on, w.form) = (true, Some(Form::Operation(Box::new(form))));
    fn retract(h: &Harness) -> f64 {
        match h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) {
            Some(Form::Operation(f)) => f.retract.trim_end_matches(|c: char| !c.is_ascii_digit()).parse().unwrap(),
            _ => panic!("the form is open"),
        }
    }
    let current = |h: &Harness| h.app.manufacture.as_ref().is_some_and(|w| w.live.shown().is_some_and(|(_, current)| current));
    let wait = |h: &mut Harness, what: &str, done: &dyn Fn(&Harness) -> bool| {
        for _ in 0..3000 {
            h.frame();
            if done(h) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("never: {what}");
    };
    // Whichever is made first, the Face before it or the form's own, the form's is made once.
    wait(&mut h, "made", &current);
    let made_at = retract(&h);
    for _ in 0..40 {
        h.frame();
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(current(&h), "made once");
    }
    assert_eq!(retract(&h), made_at);
    match h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
        Some(Form::Operation(f)) => f.cutting_feed = "1234".into(),
        _ => panic!("the form is open"),
    }
    wait(&mut h, "made again", &current);
    assert_eq!(retract(&h), 25.0, "over the part the Face before it left, before it was made again");
}

/// Frames until `done`.
fn wait_for(h: &mut Harness, what: &str, done: &dyn Fn(&Harness) -> bool) {
    for _ in 0..3000 {
        h.frame();
        if done(h) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("never: {what}");
}

/// A saved Face, given back, and the form of a new one open with its toolpath made and shown.
fn open_form_at_rest(h: &mut Harness) -> Operation {
    use crate::manufacture_operation_form::{OperationForm, StrategyChoice};
    use crate::manufacture_window::Form;
    let (setup, saved) = faced(h);
    crate::manufacture_window::open(&mut h.app);
    let program = h.app.run("cam.program", json!({})).unwrap()["program"].clone();
    let mut form = OperationForm::new(&h.app.session.doc, &program, &setup, StrategyChoice::Face);
    // Typed heights: nothing in the form changes by itself.
    (form.cutting_feed, form.retract, form.clearance) = ("1234".into(), "30".into(), "40".into());
    let w = h.app.manufacture.as_mut().unwrap();
    (w.live_on, w.form) = (true, Some(Form::Operation(Box::new(form))));
    // Shown, and nothing else being made: work an edit stops ends on its own thread, in its own time.
    let at_rest = |h: &Harness| {
        let w = h.app.manufacture.as_ref().unwrap();
        w.live.shown().is_some_and(|(_, current)| current) && !making::busy(&h.app)
    };
    wait_for(h, "the form's toolpath", &at_rest);
    saved
}

/// The saved toolpaths wait while the open form's own is being made, then are made: both at once are both slower.
#[test]
fn the_saved_toolpaths_wait_while_the_open_forms_is_being_made() {
    use solidcraft_engine::cmd::manufacture_toolpath as mt;
    let mut h = Harness::new();
    let saved = open_form_at_rest(&mut h);
    let made = |h: &Harness| mt::shown_toolpaths(&h.app.session).iter().any(|t| t.operation == saved.id);
    // An edit makes the saved one out of date, and both are due after the pause.
    h.app.run("cam.operation.update", json!({"operation": saved.id, "cutting_feed": 900.0})).unwrap();
    h.frame();
    assert!(!made(&h));
    let (tx, work) = Generating::pretend(&[mt::NEW_OPERATION], 0.3);
    let w = h.app.manufacture.as_mut().unwrap();
    w.live.job = Some(DraftJob { for_seen: w.live.seen.as_ref().unwrap().0.clone(), from: None, work });
    h.frames_at_rest(4.0 * PAUSE_S, 0.05);
    let w = h.app.manufacture.as_ref().unwrap();
    assert!(w.live.generating() && !making::busy(&h.app), "one at a time");
    tx.send(mt::GenerateDone { answer: Ok(json!({})), stopped: Vec::new() }).unwrap();
    wait_for(&mut h, "the saved toolpath", &made);
}

/// The rule itself: over raw stock "for now", the retract is asked again only when the form's
/// toolpath is not a good one.
#[test]
fn a_retract_over_raw_stock_is_asked_again_only_when_its_toolpath_is_not_good() {
    use crate::manufacture_operation_form::{OperationForm, StrategyChoice, read_clear};
    let mut h = Harness::new();
    let (setup, before) = faced(&mut h);
    let program = h.app.run("cam.program", json!({})).unwrap()["program"].clone();
    let mut form = OperationForm::new(&h.app.session.doc, &program, &setup, StrategyChoice::Face);
    read_clear(&h.app, None, &mut form);
    let raw = form.retract.clone();
    h.app.run("cam.operation.generate", json!({"operation": before.id})).unwrap();
    form.clear.in_use = true;
    read_clear(&h.app, None, &mut form);
    assert_eq!(form.retract, raw, "made with it: left alone");
    form.clear.in_use = false;
    read_clear(&h.app, None, &mut form);
    assert_ne!(form.retract, raw, "over what the Face before it left");
}

/// A new operation saved while its form is making the toolpath, in the window: the setup, the
/// operation, and the form's work that goes on as its own.
fn saved_while_made(
    h: &mut Harness,
) -> (
    String,
    String,
    solidcraft_engine::cmd::manufacture_toolpath::GenerateJob,
    std::sync::mpsc::Sender<solidcraft_engine::cmd::manufacture_toolpath::GenerateDone>,
) {
    use solidcraft_engine::cmd::manufacture_toolpath as mt;
    let (setup, saved) = faced(h);
    h.app.run("cam.operation.generate", json!({"operation": saved.id})).unwrap();
    crate::manufacture_window::open(&mut h.app);
    let draft = Operation { id: mt::NEW_OPERATION.into(), name: String::new(), cutting_feed: 1200.0, ..saved };
    let mut live = Live::default();
    tick(&h.app, &h.ctx, &mut live, Some((setup.clone(), draft.clone())), 0.0);
    let work = mt::begin_generate_draft(&h.app.session, &setup, &draft).unwrap();
    let (tx, pretend) = Generating::pretend(&[mt::NEW_OPERATION], 0.3);
    live.job = Some(DraftJob { for_seen: live.seen.as_ref().unwrap().0.clone(), from: None, work: pretend });
    let made = json!({"setup": setup, "tool": draft.tool, "name": "Face it", "kind": draft.kind, "spindle_rpm": draft.spindle_rpm,
        "cutting_feed": draft.cutting_feed, "plunge_feed": draft.plunge_feed, "coolant": draft.coolant});
    let id = h.app.run("cam.operation.create", made).unwrap()["operation"].as_str().unwrap().to_string();
    let w = h.app.manufacture.as_mut().unwrap();
    (w.live_on, w.form, w.live) = (true, None, live);
    h.frame();
    assert!(making::row(&h.app, &id).is_some(), "goes on as the saved operation");
    (setup, id, work, tx)
}

/// Stop pressed on a toolpath carried on from its form holds: live updates don't start it again
/// until something changes. An edit to the design stops it by itself.
#[test]
fn stop_holds_on_a_toolpath_carried_on_from_its_form() {
    let mut h = Harness::new();
    let (_, id, _work, tx) = saved_while_made(&mut h);
    let stopped = solidcraft_engine::cmd::manufacture_toolpath::GenerateDone { answer: Ok(json!({})), stopped: vec![id.clone()] };
    let ctx = h.ctx.clone();
    making::stop(&mut h.app, &ctx);
    // Its worker, let go, may still answer: nobody listens.
    let _ = tx.send(stopped);
    h.frames_at_rest(4.0 * PAUSE_S, 0.05);
    assert!(!making::busy(&h.app) && making::stopped(&h.app, &id));
    assert!(!solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths(&h.app.session).iter().any(|t| t.operation == id), "not made");

    let mut h2 = Harness::new();
    let (setup2, _, _work, _tx) = saved_while_made(&mut h2);
    let flag = making::stop_flags(&h2.app).remove(0);
    h2.app.run("cam.setup.update", json!({"setup": setup2, "stock_around": {"side": 4.0, "top": 1.0}})).unwrap();
    h2.frame();
    assert!(flag.load(std::sync::atomic::Ordering::Relaxed), "an edit starts it over");
}

/// Stop pressed on a worker in a step that doesn't hear it: the window is done with it within a
/// second, with the Generate waiting behind it, and live updates start nothing again (George,
/// 2026-12-24: "Stop still doesn't work").
#[test]
fn stop_ends_a_deaf_generate_and_the_one_behind_it_within_a_second() {
    let mut h = Harness::new();
    let (setup, id, _work, _tx) = saved_while_made(&mut h);
    let saved = h.app.session.doc.manufacture.setups[0].operations[0].clone();
    let behind = another(&mut h, &setup, &saved);
    assert!(crate::manufacture_window::queue_generate(&mut h.app, &json!({"operation": behind})));
    h.frame();
    assert_eq!(making::row(&h.app, &behind), Some(None), "waits its turn");
    let ctx = h.ctx.clone();
    making::stop(&mut h.app, &ctx);
    assert!(!making::busy(&h.app), "at once, whatever its worker is at");
    let mut left = making::left_unmade(&h.app);
    left.sort();
    let mut both = [id.clone(), behind.clone()];
    both.sort();
    assert_eq!(left, both);
    h.frames_at_rest(4.0 * PAUSE_S, 0.05);
    // Nor when a fixture's file or folder is found changed: live updates look again from nothing.
    h.app.manufacture.as_mut().unwrap().live_saved = Saved::default();
    h.frames_at_rest(4.0 * PAUSE_S, 0.05);
    let has = |h: &Harness, op: &str| solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths(&h.app.session).iter().any(|t| t.operation == op);
    assert!(making::row(&h.app, &id).is_none() && making::row(&h.app, &behind).is_none(), "nothing starts again");
    assert!(!has(&h, &id) && !has(&h, &behind), "not made");
    // The next change does.
    h.app.run("cam.setup.update", json!({"setup": setup, "stock_around": {"side": 4.0, "top": 1.0}})).unwrap();
    for _ in 0..400 {
        h.frames_at_rest(0.1, 0.05);
        // Being made, or already made between two looks.
        let made = solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths(&h.app.session).iter().any(|t| t.operation == id);
        if made || making::making(&h.app, &id) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("an edit makes it again");
}

/// Saves the design's file as the window's Save does.
fn save_file(h: &mut Harness, name: &str) {
    let path = h.dir.join(name);
    crate::save_job::start(&mut h.app, "file.save_as", json!({"path": path.to_string_lossy()}));
    crate::save_job::tick(&mut h.app, true);
    assert!(h.app.saving.is_none() && h.app.session.path.as_deref() == path.to_str(), "saved: {:?}", h.app.status);
}

/// Saving the file starts nothing over (George, 2026-12-25: "saving resets the generation on
/// toolpaths"): not a toolpath being made, not the open form's, not one made already. The first
/// save gives the design the file's name, which is a change of the document and of no toolpath.
#[test]
fn saving_the_file_starts_no_toolpath_over() {
    use solidcraft_engine::cmd::manufacture_toolpath as mt;
    let going = std::sync::atomic::Ordering::Relaxed;
    let mut h = Harness::new();
    let (setup, id, _work, _tx) = saved_while_made(&mut h);
    let flag = making::stop_flags(&h.app).remove(0);
    let shown = |h: &Harness| mt::shown_toolpaths(&h.app.session).into_iter().map(|t| (t.operation, t.paths)).collect::<Vec<_>>();
    let before = shown(&h);
    assert_eq!(before.len(), 1, "the first toolpath is made, the second is being made");
    // Named after the file, the same file again, and Save As to another.
    for (name, called) in [("Plate.solidcraft", "Plate"), ("Plate.solidcraft", "Plate"), ("Plate 2.solidcraft", "Plate 2")] {
        let work = h.app.session.work_revision();
        save_file(&mut h, name);
        assert_eq!(h.app.session.doc.name, called);
        assert_eq!(h.app.session.work_revision(), work, "{name}");
        h.frames_at_rest(4.0 * PAUSE_S, 0.05);
        assert!(!flag.load(going) && making::row(&h.app, &id).is_some(), "{name}: still the same work");
        let now = shown(&h);
        assert!(now.len() == 1 && now[0].0 == before[0].0 && std::sync::Arc::ptr_eq(&now[0].1, &before[0].1), "{name}: kept");
    }
    // An edit still starts it over.
    h.app.run("cam.setup.update", json!({"setup": setup, "stock_around": {"side": 4.0, "top": 1.0}})).unwrap();
    h.frame();
    assert!(flag.load(going), "an edit starts it over");

    // The open form's own, being made.
    let mut h = Harness::new();
    let (setup, saved) = faced(&mut h);
    let draft = Operation { id: mt::NEW_OPERATION.into(), name: String::new(), cutting_feed: 1200.0, ..saved };
    let mut live = Live::default();
    let look = |h: &Harness, live: &mut Live, at: f64| tick(&h.app, &h.ctx, live, Some((setup.clone(), draft.clone())), at);
    look(&h, &mut live, 0.0);
    let (_tx, pretend) = Generating::pretend(&[mt::NEW_OPERATION], 0.3);
    live.job = Some(DraftJob { for_seen: live.seen.as_ref().unwrap().0.clone(), from: None, work: pretend });
    save_file(&mut h, "Form.solidcraft");
    look(&h, &mut live, 0.1);
    assert!(live.job.is_some(), "goes on");
}

/// Generate pressed while a saved form's toolpath is still being made waits for it and takes it.
#[test]
fn generate_after_save_takes_the_toolpath_being_made() {
    use solidcraft_engine::cmd::manufacture_toolpath as mt;
    let mut h = Harness::new();
    let (_, id, work, tx) = saved_while_made(&mut h);
    assert!(crate::manufacture_window::queue_generate(&mut h.app, &json!({"operation": id})));
    h.frame();
    let flag = making::stop_flags(&h.app).remove(0);
    assert!(!flag.load(std::sync::atomic::Ordering::Relaxed) && making::making(&h.app, &id), "not stopped");
    tx.send(work.run(&std::sync::atomic::AtomicBool::new(false), &|_, _| {})).unwrap();
    h.frame();
    let made = || mt::shown_toolpaths(&h.app.session).into_iter().find(|t| t.operation == id).map(|t| t.paths);
    let first = made().expect("its own as soon as it is done");
    for _ in 0..500 {
        h.frame();
        if !making::busy(&h.app) && h.app.manufacture.as_ref().is_some_and(|w| w.asked.is_empty()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let now = mt::shown_toolpaths(&h.app.session).into_iter().find(|t| t.operation == id).map(|t| t.paths).unwrap();
    assert!(std::sync::Arc::ptr_eq(&first, &now), "taken, not made again");
}

/// Save starts over when anything the form's toolpath was made from is no longer what is saved:
/// each value of the operation, its tool, its setup, and the part.
#[test]
fn a_new_operation_saved_with_anything_different_is_made_again() {
    use solidcraft_engine::cmd::manufacture_toolpath as mt;
    type Change = fn(&mut Harness, &str, &mut serde_json::Value);
    let changes: [(&str, Change); 9] = [
        ("nothing", |_, _, _| {}),
        ("the stepover", |_, _, made| made["kind"]["passes"]["stepover"] = json!(6.0)),
        ("the bottom", |_, _, made| made["kind"]["passes"]["bottom"] = json!(20.5)),
        ("the speed", |_, _, made| made["spindle_rpm"] = json!(7000.0)),
        ("the plunge feed", |_, _, made| made["plunge_feed"] = json!(250.0)),
        ("the coolant", |_, _, made| made["coolant"] = json!("off")),
        ("the tool's own size", |h, _, _| {
            let doc = std::sync::Arc::make_mut(&mut h.app.session.doc);
            for t in &mut std::sync::Arc::make_mut(&mut doc.manufacture).tools {
                t.diameter = 12.0;
            }
        }),
        ("the stock", |h, setup, _| {
            h.app.run("cam.setup.update", json!({"setup": setup, "stock_around": {"side": 4.0, "top": 1.0}})).unwrap();
        }),
        ("the part", |h, _, _| {
            h.app.run("solid.cylinder", json!({"diameter": 8, "height": 40, "base": [0, 0, 0], "operation": "cut", "targets": ["Part"]})).unwrap();
        }),
    ];
    for (what, change) in changes {
        let mut h = Harness::new();
        let (setup, saved) = faced(&mut h);
        let draft = Operation { id: mt::NEW_OPERATION.into(), name: String::new(), cutting_feed: 1200.0, ..saved.clone() };
        let mut live = Live::default();
        let held = (setup.clone(), draft.clone());
        tick_until(&h, &mut live, &held, &mut 0.0, 0.05, |l| l.shown().is_some_and(|(_, current)| current));
        let mut made = json!({"setup": setup, "tool": draft.tool, "name": "Face it", "kind": draft.kind, "spindle_rpm": draft.spindle_rpm,
            "cutting_feed": draft.cutting_feed, "plunge_feed": draft.plunge_feed, "coolant": draft.coolant});
        change(&mut h, &setup, &mut made);
        let id = h.app.run("cam.operation.create", made).unwrap()["operation"].as_str().unwrap().to_string();
        live.hand_over(&h.app);
        let has = mt::shown_toolpaths(&h.app.session).iter().any(|t| t.operation == id);
        assert_eq!(has, what == "nothing", "{what} changed");
        let g = h.app.run("cam.operation.generate", json!({"operation": id})).unwrap();
        assert_eq!(g["generated"][0]["reused"] == json!(true), what == "nothing", "{what}: {g}");
    }
}

/// Live updates switched off stays off for the next design and the next start.
#[test]
fn live_updates_are_remembered() {
    let mut h = Harness::new();
    faced(&mut h);
    let on = |app: &mut SolveApp| {
        app.manufacture = None;
        crate::manufacture_window::open(app);
        app.manufacture.as_ref().is_some_and(|w| w.live_on)
    };
    assert!(on(&mut h.app));
    h.app.preferences.cam_live_toolpaths = false;
    let mut next = Harness::new();
    next.app.load_prefs(&h.app.prefs());
    assert!(!on(&mut next.app));
}

/// A form open and unchanged on the operation a Generate is at waits for it on every repaint, for
/// minutes on a big job. A toolpath made already is looked for once, not on each repaint: a look
/// reads the vises' model files (2026-12-23: the window stood still).
#[test]
fn an_unchanged_form_looks_for_its_toolpath_once_while_a_generate_makes_it() {
    let mut h = Harness::new();
    let (setup, saved) = faced(&mut h);
    let _tx = making::pretend(&mut h.app, &[&saved.id], 0.4);
    let mut live = Live::default();
    let same = (setup.clone(), saved.clone());
    tick(&h.app, &h.ctx, &mut live, Some(same.clone()), 0.0);
    let looks = || LOOKS.with(std::cell::Cell::get);
    let before = looks();
    for k in 1..=200 {
        tick(&h.app, &h.ctx, &mut live, Some(same.clone()), PAUSE_S * f64::from(k));
    }
    // Another test's toolpath joining the store is a reason to look again, a repaint is not.
    assert!((1..100).contains(&(looks() - before)), "{} looks in 200 repaints", looks() - before);
    // Once it is made, it is found and shown.
    h.app.run("cam.operation.generate", json!({"operation": saved.id})).unwrap();
    tick(&h.app, &h.ctx, &mut live, Some(same), PAUSE_S * 300.0);
    assert_eq!(live.shown().map(|(_, current)| current), Some(true));
}

/// Bill, 2026-12-23: Face changed to 2D Adaptive or Drill in the form left the old Face path drawn.
#[test]
fn a_type_changed_in_the_form_takes_the_old_types_toolpath_away() {
    use crate::manufacture_operation_form::{OperationForm, StrategyChoice};
    use crate::manufacture_window::Form;
    let mut h = Harness::new();
    let (_, op) = faced(&mut h);
    h.app.run("cam.operation.generate", json!({"operation": op.id})).unwrap();
    crate::manufacture_window::open(&mut h.app);
    let program = h.app.run("cam.program", json!({})).unwrap()["program"].clone();
    let form = OperationForm::edit(&h.app.session.doc, &program, &op.id).unwrap();
    let w = h.app.manufacture.as_mut().unwrap();
    (w.live_on, w.form) = (true, Some(Form::Operation(Box::new(form))));
    let wait_shown = |h: &mut Harness| {
        for _ in 0..3000 {
            h.frame();
            if h.app.manufacture.as_ref().is_some_and(|w| w.live.shown().is_some_and(|(_, current)| current)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the Face's toolpath is never shown");
    };
    wait_shown(&mut h);
    let turn_to = |h: &mut Harness, choice| {
        let doc = h.app.session.doc.clone();
        match h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
            Some(Form::Operation(f)) => f.switch_strategy(&doc, doc.manufacture.tool("T1"), choice),
            _ => panic!("the form is open"),
        }
    };
    h.app.manufacture.as_mut().unwrap().pick = Some(crate::manufacture_window::Pick::Operation(op.id.clone()));
    for other in [StrategyChoice::Adaptive, StrategyChoice::Drill] {
        turn_to(&mut h, other);
        // Nothing is picked for the new type yet, so nothing can be made for it.
        h.frame();
        assert!(h.app.manufacture.as_ref().is_some_and(|w| w.live.shown().is_none() && !w.live.generating()), "{other:?}");
        let drawn = crate::manufacture_toolpath_view::drawn_toolpaths(&h.app, &h.ctx);
        assert!(drawn.iter().all(|t| t.operation != op.id), "{other:?}: the saved Face is not drawn in its place");
        // Back to a Face, its toolpath is there again.
        turn_to(&mut h, StrategyChoice::Face);
        wait_shown(&mut h);
    }

    // With live updates off the form makes none, and the saved one goes and comes back the same.
    h.app.manufacture.as_mut().unwrap().live_on = false;
    let saved_drawn = |h: &mut Harness| {
        h.frame();
        crate::manufacture_toolpath_view::drawn_toolpaths(&h.app, &h.ctx).iter().any(|t| t.operation == op.id)
    };
    assert!(saved_drawn(&mut h));
    turn_to(&mut h, StrategyChoice::Drill);
    assert!(!saved_drawn(&mut h), "the saved Face is not drawn for a Drill");
    turn_to(&mut h, StrategyChoice::Face);
    assert!(saved_drawn(&mut h));
}

#[test]
fn a_form_opened_on_a_finished_toolpath_and_left_alone_asks_for_the_same_one() {
    use crate::manufacture_operation_form::OperationForm;
    let mut h = Harness::new();
    let (_, op) = faced(&mut h);
    h.app.run("document.units", json!({"units": "in"})).unwrap();
    // Values finer than a box shows, as an older design or a model's own heights have them.
    let passes = json!({"top": 21.000_012_3, "bottom": 20.000_004_7, "stepdown": 1.000_003_3, "stepover": 7.000_007_1, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 35.000_009_9, "retract_height": 25.000_001_1, "ramp_angle": null, "lead_radius": 0.0});
    let kind = json!({"kind": "three_axis", "strategy": "face", "passes": passes});
    h.app
        .run("cam.operation.update", json!({"operation": op.id, "kind": kind, "spindle_rpm": 8000.4, "cutting_feed": 1000.21, "plunge_feed": 300.17}))
        .unwrap();
    let saved = |h: &Harness| h.app.session.doc.manufacture.setups[0].operations[0].clone();
    let before = saved(&h);
    let doc = h.app.session.doc.clone();
    let program = h.app.run("cam.program", json!({})).unwrap()["program"].clone();
    let mut form = OperationForm::edit(&doc, &program, &op.id).unwrap();
    // Another value shown as the same text doesn't turn this one into what the box says.
    let _ = crate::manufacture_operation_form::shown_rpm(8000.1);
    let _ = crate::manufacture_operation_form::mm_per_min(&doc, 1000.2);
    assert_eq!(form.draft(&doc, &program).unwrap().1, before);
    // Saved like that, it is still the same toolpath.
    let (id, p) = form.save_command(&doc).unwrap();
    let _ = h.app.run(id, p);
    assert_eq!((saved(&h).kind, saved(&h).cutting_feed), (before.kind.clone(), before.cutting_feed));
    // A value typed is taken, and the others stay as they were saved.
    form.stepover = "0.25 in".into();
    form.cutting_feed = "40".into();
    let typed = form.draft(&doc, &program).unwrap().1;
    let read = |o: &Operation| serde_json::to_value(o).unwrap()["kind"]["passes"].clone();
    assert!((read(&typed)["stepover"].as_f64().unwrap() - 6.35).abs() < 1e-9 && (typed.cutting_feed - 1016.0).abs() < 1e-9);
    assert_eq!((&read(&typed)["top"], typed.spindle_rpm), (&read(&before)["top"], before.spindle_rpm));
    // The three values that made a finished 3D Adaptive again each time its form was opened, and
    // what the form made of them (ShopPC-01, 2026-12-23).
    let tool = json!({
        "id": "T2", "number": 2, "length_offset": 2, "diameter_offset": 2,
        "kind": "flat_end_mill", "description": "2 in", "vendor": null, "product_id": null,
        "diameter": 50.8, "corner_radius": 0.0, "tip_angle": null, "flute_length": 50.8,
        "shoulder_length": 50.8, "body_length": 101.6, "overall_length": 127.0, "shaft_diameter": 38.1,
        "flutes": 5, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null, "presets": []
    });
    h.app.run("cam.tools.add", json!({"tools": [tool]})).unwrap();
    let passes = json!({"top": 21.0, "bottom": -92.199_993_4, "stepdown": 12.7, "stepover": 38.099_999_999_999_994, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
    let kind =
        json!({"kind": "three_axis", "strategy": "adaptive3d", "faces": [], "passes": passes, "optimal_load": 38.099_999_999_999_994, "rest": true});
    let rough = json!({"setup": h.app.session.doc.manufacture.setups[0].id, "tool": "T2", "kind": kind, "spindle_rpm": 3000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0});
    let id = h.app.run("cam.operation.create", rough).unwrap()["operation"].as_str().unwrap().to_string();
    let before = h.app.session.doc.manufacture.setups[0].operations[1].clone();
    let doc = h.app.session.doc.clone();
    let program = h.app.run("cam.program", json!({})).unwrap()["program"].clone();
    assert_eq!(OperationForm::edit(&doc, &program, &id).unwrap().draft(&doc, &program).unwrap().1, before);
    // One saved with rest machining off keeps it off, left alone or with another value changed; a
    // new one has it on (Verify Vera, 2026-12-23).
    let rest = |o: &Operation| serde_json::to_value(o).unwrap()["kind"]["rest"].clone();
    assert_eq!(rest(&before), json!(true));
    let mut off = serde_json::to_value(&before).unwrap()["kind"].clone();
    off["rest"] = json!(false);
    h.app.run("cam.operation.update", json!({"operation": id, "kind": off})).unwrap();
    let before = h.app.session.doc.manufacture.setups[0].operations[1].clone();
    let doc = h.app.session.doc.clone();
    let program = h.app.run("cam.program", json!({})).unwrap()["program"].clone();
    let mut form = OperationForm::edit(&doc, &program, &id).unwrap();
    assert_eq!((form.draft(&doc, &program).unwrap().1, rest(&before)), (before.clone(), json!(false)));
    form.stepdown = "0.25 in".into();
    let (command, p) = form.save_command(&doc).unwrap();
    h.app.run(command, p).unwrap();
    let after = h.app.session.doc.manufacture.setups[0].operations[1].clone();
    assert_eq!((rest(&after), &read(&after)["stepdown"]), (json!(false), &json!(6.35)));
    let new = crate::manufacture_operation_form::StrategyChoice::Adaptive3d;
    assert!(OperationForm::new(&doc, &program, &doc.manufacture.setups[0].id, new).rough_rest);
}

/// "Stopped: 1 not generated yet" stayed after that toolpath was deleted.
#[test]
fn what_a_stop_left_unmade_is_counted_while_it_is_in_the_design() {
    let mut h = Harness::new();
    let (setup, saved) = faced(&mut h);
    let other = another(&mut h, &setup, &saved);
    let ctx = h.ctx.clone();
    let _tx = making::pretend(&mut h.app, &[&saved.id, &other], 0.4);
    making::stop(&mut h.app, &ctx);
    assert_eq!(making::left_unmade(&h.app).len(), 2);
    h.app.run("cam.operation.delete", json!({"operation": other})).unwrap();
    assert_eq!(making::left_unmade(&h.app), [saved.id]);
}

/// With the panel hidden, what is being made still ends, and nothing is told for good that a
/// toolpath is on its way.
#[test]
fn work_begun_before_the_panel_was_hidden_still_ends() {
    use solidcraft_engine::cmd::manufacture_toolpath as mt;
    let mut h = Harness::new();
    let saved = open_form_at_rest(&mut h);
    let made = making::pretend(&mut h.app, &[&saved.id], 0.3);
    let (_tx, form) = Generating::pretend(&[mt::NEW_OPERATION], 0.3);
    let w = h.app.manufacture.as_mut().unwrap();
    w.live.job = Some(DraftJob { for_seen: w.live.seen.as_ref().unwrap().0.clone(), from: None, work: form });
    h.frame();
    assert!(making::making(&h.app, &saved.id) && making::making_any(&h.app));
    crate::manufacture_window::set_panel_visible(&mut h.app, false);
    h.frame();
    assert!(making::making(&h.app, &saved.id), "it goes on");
    made.send(mt::GenerateDone { answer: Ok(json!({})), stopped: Vec::new() }).unwrap();
    h.frames(2);
    assert!(h.app.manufacture.is_none() && !making::making(&h.app, &saved.id) && !making::making_any(&h.app));
}
