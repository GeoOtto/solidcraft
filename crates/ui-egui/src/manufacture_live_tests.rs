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

/// What the form's bottom line says.
fn checks(live: &Live, h: &Harness) -> Option<Checks> {
    live.checks(&h.ctx, &live.lines(&h.app.session.doc))
}

/// Ticks (the clock moving on `step` s each time) until `done` says so.
fn tick_until(h: &Harness, live: &mut Live, draft: &(String, Operation), now: &mut f64, step: f64, done: impl Fn(&Live) -> bool) {
    for _ in 0..60_000 {
        tick(&h.app, &h.ctx, live, Some(draft.clone()), *now, None);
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
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), 0.0, None);
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), PAUSE_S / 2.0, None);
    assert!(live.job.is_none() && live.shown.is_none());
    // After it, the form's operation is made and shown, matching the form.
    let mut now = PAUSE_S;
    tick_until(&h, &mut live, &draft, &mut now, 0.0, |l| l.shown().is_some_and(|(_, current)| current));
    assert_eq!(live.shown().map(|(t, _)| t.operation.clone()), Some(saved.id.clone()));
    assert!(checks(&live, &h).is_none_or(|c| c.tone != ui_kit::StatusTone::Error));
    // Nothing was saved: the design is as it was and the saved operation has no toolpath.
    assert_eq!(h.app.session.doc_revision(), revision);
    assert!(solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths(&h.app.session).is_empty());
    // A change fades it until the new values are made; a second change before then drops the
    // work on the first.
    let mut changed = draft.clone();
    changed.1.cutting_feed = 1600.0;
    tick(&h.app, &h.ctx, &mut live, Some(changed.clone()), now, None);
    assert_eq!(live.shown().map(|(_, current)| current), Some(false));
    now += PAUSE_S + 0.01;
    tick(&h.app, &h.ctx, &mut live, Some(changed.clone()), now, None);
    let started = live.job.as_ref().map(|j| j.stop.clone());
    changed.1.cutting_feed = 1700.0;
    tick(&h.app, &h.ctx, &mut live, Some(changed.clone()), now, None);
    if let Some(stop) = started {
        assert!(stop.load(Ordering::Relaxed), "work on older values is stopped");
    }
    tick_until(&h, &mut live, &changed, &mut now, 0.05, |l| l.shown().is_some_and(|(_, current)| current));
    // Back to values made before: shown at once, not made again.
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), now, None);
    now += PAUSE_S + 0.01;
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), now, None);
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
    let said = checks(&live, &h).expect("something to say");
    assert!(said.then == Then::Show && !live.lines(&h.app.session.doc).is_empty(), "{said:?}");
    // Ticking on with nothing changed starts nothing.
    now += 10.0;
    tick(&h.app, &h.ctx, &mut live, Some(bad.clone()), now, None);
    assert!(live.job.is_none());
    // Live updates off (or the form closed): everything is forgotten.
    live.clear();
    assert!(live.shown().is_none() && checks(&live, &h).is_none());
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
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), 0.0, None);
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), now, None);
    assert!(checks(&live, &h).is_some_and(|c| c.then == Then::Stop && c.line.contains(" · 0 s")), "started after the pause");
    live.stop();
    assert!(!live.generating());
    assert!(checks(&live, &h).is_some_and(|c| c.then == Then::Nothing && c.line == *tr!("ui.cam.draft_stopped")));
    // Not started again while nothing changes.
    now += 10.0;
    tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), now, None);
    assert!(!live.generating());
    // A change starts it again after the pause, and it is made.
    let mut changed = draft.clone();
    changed.1.cutting_feed = 1600.0;
    tick_until(&h, &mut live, &changed, &mut now, PAUSE_S, |l| l.shown().is_some_and(|(_, current)| current));
    let done = checks(&live, &h).expect("how long it took, or what to check");
    assert!(done.tone != ui_kit::StatusTone::Error && done.then != Then::Stop, "{done:?}");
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

/// The toolpath being edited is made beside a Generate of others, never after it, and that
/// Generate's own work on it, from the values before the edit, stops (George, 2026-12-23: the one
/// he wanted sat waiting). Opened and not changed, the one being made is left to finish.
#[test]
fn the_edited_toolpath_does_not_wait_for_a_generate_of_others() {
    let mut h = Harness::new();
    let (setup, saved) = faced(&mut h);
    // A Generate that has started on this operation and another one, and never ends.
    let (_tx, job) = Generating::pretend(&[&saved.id, "elsewhere"], 0.4);
    let mut live = Live::default();
    let same = (setup.clone(), saved.clone());
    tick(&h.app, &h.ctx, &mut live, Some(same.clone()), 0.0, Some(&job));
    tick(&h.app, &h.ctx, &mut live, Some(same), PAUSE_S, Some(&job));
    assert!(live.job.is_none() && live.took_over.is_none());
    assert_eq!(job.row(&saved.id), Some(Some(0.4)), "still being made");
    let mut draft = saved.clone();
    draft.cutting_feed = 1500.0;
    let draft = (setup, draft);
    let mut now = 10.0;
    for _ in 0..60_000 {
        tick(&h.app, &h.ctx, &mut live, Some(draft.clone()), now, Some(&job));
        if live.shown().is_some_and(|(_, current)| current) {
            break;
        }
        now += PAUSE_S;
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(live.shown().is_some_and(|(_, current)| current), "made while the Generate still runs");
    assert_eq!(job.row(&saved.id), None, "its old values are no longer being made");
    assert_eq!(job.row("elsewhere"), Some(Some(0.4)), "the others go on");
    assert!(live.took_over.as_deref() == Some(saved.id.as_str()) && !job.stopping());
}

/// A form open and unchanged on the operation a Generate is at waits for it on every repaint, for
/// minutes on a big job. A toolpath made already is looked for once, not on each repaint: a look
/// reads the vises' model files (2026-12-23: the window stood still).
#[test]
fn an_unchanged_form_looks_for_its_toolpath_once_while_a_generate_makes_it() {
    let mut h = Harness::new();
    let (setup, saved) = faced(&mut h);
    let (_tx, job) = Generating::pretend(&[&saved.id], 0.4);
    let mut live = Live::default();
    let same = (setup.clone(), saved.clone());
    tick(&h.app, &h.ctx, &mut live, Some(same.clone()), 0.0, Some(&job));
    let looks = || LOOKS.with(std::cell::Cell::get);
    let before = looks();
    for k in 1..=200 {
        tick(&h.app, &h.ctx, &mut live, Some(same.clone()), PAUSE_S * f64::from(k), Some(&job));
    }
    // Another test's toolpath joining the store is a reason to look again, a repaint is not.
    assert!((1..100).contains(&(looks() - before)), "{} looks in 200 repaints", looks() - before);
    // Once it is made, it is found and shown.
    h.app.run("cam.operation.generate", json!({"operation": saved.id})).unwrap();
    tick(&h.app, &h.ctx, &mut live, Some(same), PAUSE_S * 300.0, Some(&job));
    assert_eq!(live.shown().map(|(_, current)| current), Some(true));
}
