use serde_json::json;

use super::*;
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

/// Ticks (the clock moving on `step` s each time) until `done` says so.
fn tick_until(h: &Harness, live: &mut Live, draft: &(String, Operation), now: &mut f64, step: f64, done: impl Fn(&Live) -> bool) {
    for _ in 0..60_000 {
        tick(&h.app, &h.ctx, live, Some(draft.clone()), *now, false);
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
    let revision = h.app.session.doc_revision();
    let mut live = Live::default();
    let mut draft = saved.clone();
    draft.cutting_feed = 1500.0;
    let draft = (setup.clone(), draft);
    // Within the pause nothing starts.
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), 0.0, false);
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), PAUSE_S / 2.0, false);
    assert!(live.job.is_none() && live.shown.is_none());
    // After it, the form's operation is made and shown, matching the form.
    let mut now = PAUSE_S;
    tick_until(&h, &mut live, &draft, &mut now, 0.0, |l| l.shown().is_some_and(|(_, current)| current));
    assert_eq!(live.shown().map(|(t, _)| t.operation.clone()), Some(saved.id.clone()));
    assert!(live.checks(&h.app.session.doc).is_none_or(|c| !c.bad));
    // Nothing was saved: the design is as it was and the saved operation has no toolpath.
    assert_eq!(h.app.session.doc_revision(), revision);
    assert!(solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths(&h.app.session).is_empty());
    // A change fades it until the new values are made; a second change before then drops the
    // work on the first.
    let mut changed = draft.clone();
    changed.1.cutting_feed = 1600.0;
    tick(&h.app, &h.ctx, &mut live, Some(changed.clone()), now, false);
    assert_eq!(live.shown().map(|(_, current)| current), Some(false));
    now += PAUSE_S + 0.01;
    tick(&h.app, &h.ctx, &mut live, Some(changed.clone()), now, false);
    let started = live.job.as_ref().map(|j| j.stop.clone());
    changed.1.cutting_feed = 1700.0;
    tick(&h.app, &h.ctx, &mut live, Some(changed.clone()), now, false);
    if let Some(stop) = started {
        assert!(stop.load(Ordering::Relaxed), "work on older values is stopped");
    }
    tick_until(&h, &mut live, &changed, &mut now, 0.05, |l| l.shown().is_some_and(|(_, current)| current));
    // Back to values made before: shown at once, not made again.
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), now, false);
    now += PAUSE_S + 0.01;
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), now, false);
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
    tick_until(&h, &mut live, &bad, &mut now, PAUSE_S, |l| l.job.is_none() && (l.failed.is_some() || l.shown().is_some()));
    // Generate never refuses: the toolpath is made empty and says why, or the form says why.
    let said = live.checks(&h.app.session.doc).expect("something to say");
    assert!(!said.items.is_empty() && !said.busy, "{said:?}");
    // Ticking on with nothing changed starts nothing.
    now += 10.0;
    tick(&h.app, &h.ctx, &mut live, Some(bad.clone()), now, false);
    assert!(live.job.is_none());
    // Live updates off (or the form closed): everything is forgotten.
    live.clear();
    assert!(live.shown().is_none() && live.checks(&h.app.session.doc).is_none());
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
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), 0.0, false);
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), now, false);
    assert!(live.checks(&h.app.session.doc).is_some_and(|c| c.busy), "started after the pause");
    live.stop();
    assert!(live.job.is_none());
    assert!(live.checks(&h.app.session.doc).is_some_and(|c| !c.bad && c.line == *tr!("ui.cam.draft_stopped")));
    // Not started again while nothing changes.
    now += 10.0;
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), now, false);
    assert!(live.job.is_none());
    // A change starts it again after the pause, and it is made.
    let mut changed = draft.clone();
    changed.1.cutting_feed = 1600.0;
    tick_until(&h, &mut live, &changed, &mut now, PAUSE_S, |l| l.shown().is_some_and(|(_, current)| current));
    let done = live.checks(&h.app.session.doc);
    assert!(done.as_ref().is_none_or(|c| !c.bad && !c.busy), "{done:?}");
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
    assert!(!saved.changed_since_tried(7));
    // An edit: work for the older revision is stopped, and made again after a new pause.
    assert!(saved.changed_since_tried(8));
    assert!(!saved_due(&ctx, &mut saved, 8, 10.0));
    assert!(!saved_due(&ctx, &mut saved, 9, 10.1), "typing on restarts the pause");
    assert!(saved_due(&ctx, &mut saved, 9, 10.1 + PAUSE_S + 0.01));
}

#[test]
fn a_form_opened_on_a_finished_toolpath_and_left_alone_asks_for_the_same_one() {
    use crate::manufacture_operation_form::OperationForm;
    let mut h = Harness::new();
    let (_, op) = faced(&mut h);
    h.app.run("document.units", json!({"units": "in"})).unwrap();
    // Values finer than a box shows, as an older design or a model's own heights have them
    // (George's part had 1.5 in as 38.099999999999994 mm, and a bottom at -92.1999934).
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
    let (id, p) = form.command(&doc).unwrap();
    let _ = h.app.run(id, p);
    assert_eq!((saved(&h).kind, saved(&h).cutting_feed), (before.kind.clone(), before.cutting_feed));
    // A value typed is taken, and the others stay as they were saved.
    form.stepover = "0.25 in".into();
    form.cutting_feed = "40".into();
    let typed = form.draft(&doc, &program).unwrap().1;
    let read = |o: &Operation| serde_json::to_value(o).unwrap()["kind"]["passes"].clone();
    assert!((read(&typed)["stepover"].as_f64().unwrap() - 6.35).abs() < 1e-9 && (typed.cutting_feed - 1016.0).abs() < 1e-9);
    assert_eq!((&read(&typed)["top"], typed.spindle_rpm), (&read(&before)["top"], before.spindle_rpm));
}

/// A form open and unchanged while a Generate is running waits for it on every repaint, for
/// minutes on a big job. A toolpath made already is looked for once, not on each repaint: a look
/// reads the vises' model files.
#[test]
fn an_unchanged_form_looks_for_its_toolpath_once_while_a_generate_makes_it() {
    let mut h = Harness::new();
    let (setup, saved) = faced(&mut h);
    let mut live = Live::default();
    let same = (setup.clone(), saved.clone());
    tick(&h.app, &h.ctx, &mut live, Some(same.clone()), 0.0, true);
    let looks = || LOOKS.with(std::cell::Cell::get);
    let before = looks();
    for k in 1..=200 {
        tick(&h.app, &h.ctx, &mut live, Some(same.clone()), PAUSE_S * f64::from(k), true);
    }
    // Another test's toolpath joining the store is a reason to look again, a repaint is not.
    assert!((1..100).contains(&(looks() - before)), "{} looks in 200 repaints", looks() - before);
    // Once it is made, it is found and shown.
    h.app.run("cam.operation.generate", json!({"operation": saved.id})).unwrap();
    tick(&h.app, &h.ctx, &mut live, Some(same), PAUSE_S * 300.0, true);
    assert_eq!(live.shown().map(|(_, current)| current), Some(true));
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
}
