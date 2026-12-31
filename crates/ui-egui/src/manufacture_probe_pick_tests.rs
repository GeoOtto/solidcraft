//! What a probing saves when it measures on the part, the stock or a fixture.

use solidcraft_engine::doc::manufacture::model::ProbeKind;

use super::*;

fn stock(side: &str) -> ZeroPick {
    ZeroPick::Stock { geometry: ZeroGeometry::Face { name: side.into() } }
}

fn probe(json: serde_json::Value) -> Probe {
    serde_json::from_value(json).unwrap()
}

#[test]
fn only_what_is_measured_is_saved_and_the_rest_comes_back() {
    let walls = || vec!["Part::wall".to_string()];
    let mut p = ProbePicks::default();
    assert_eq!(p.saved(walls()), (walls(), vec![]));
    assert!(p.needs(false).is_none() && p.needs(true).is_some());
    // The stock: all of it until a side is picked; the part's wall is left out either way.
    p.choose(STOCK);
    assert!(p.whole_stock() && p.needs(false).is_some(), "one side of it is a pick");
    assert_eq!(p.saved(walls()), (vec![], vec![]));
    p.toggle(stock("+x"));
    assert!(!p.whole_stock() && p.needs(true).is_none());
    assert_eq!(p.saved(walls()), (vec![], vec![stock("+x")]));
    // Clicked again it goes, and back on the part its wall is as it was.
    p.toggle(stock("-y"));
    p.toggle(stock("+x"));
    assert_eq!(p.saved(vec![]).1, vec![stock("-y")]);
    p.choose(PART);
    assert_eq!(p.saved(walls()), (walls(), vec![]));
    // A stock side is not measured with the fixture, and is there again on the stock.
    p.choose(FIXTURE);
    assert_eq!(p.saved(walls()), (vec![], vec![]));
    p.choose(STOCK);
    assert_eq!(p.saved(walls()), (vec![], vec![stock("-y")]));
    p.choose(FIXTURE);
    assert!(!p.whole_stock() && p.needs(false).is_some(), "a fixture has nothing to measure unpicked");
}

#[test]
fn a_saved_probing_opens_on_what_it_measures() {
    let base = |more: serde_json::Value| {
        let mut v = serde_json::json!({"probe": "surface_x", "target": []});
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        ProbePicks::read(&probe(v))
    };
    assert!(base(serde_json::json!({"target": ["Part::wall"]})).on_part());
    assert_eq!(base(serde_json::json!({"picks": [stock("+x")]})).on, STOCK);
    let jaw = serde_json::json!({"on": "fixture", "fixture": "vise", "body": "Jaw", "geometry": {"kind": "face", "name": "Jaw:face:1"}});
    assert_eq!(base(serde_json::json!({"picks": [jaw]})).on, FIXTURE);
    // Saved before the stock could be clicked: its side is the one the part's wall faces, kept so.
    let old = base(serde_json::json!({"target": ["Part::wall"], "from_stock": true}));
    assert!(old.on == STOCK && old.whole_stock() && old.needs(false).is_none());
    assert_eq!(old.saved(vec!["Part::wall".into()]), (vec!["Part::wall".to_string()], vec![]));
    assert!(ProbeKind::SurfaceZ.found_on_stock());
}

/// A part with a block beside it used as its fixture, and a probing on the fixture open.
fn on_the_fixture() -> SolveApp {
    let mut app = SolveApp::new(solidcraft_engine::Session::default(), crate::Services::default());
    let mut go = |id: &str, p: serde_json::Value| app.run(id, p).unwrap_or_else(|e| panic!("{id}: {e}"));
    go("solid.box", serde_json::json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    go("solid.box", serde_json::json!({"length": 40, "width": 30, "height": 20, "corner": [50, 0, 0], "body_name": "Clamp"}));
    let setup = go("cam.setup.create", serde_json::json!({"fixture_bodies": ["Clamp"]}))["setup"].as_str().unwrap().to_string();
    let program = go("cam.program", serde_json::json!({}))["program"].clone();
    let mut form = OperationForm::new(&app.session.doc, &program, &setup, StrategyChoice::Probe);
    form.probe_on.choose(FIXTURE);
    crate::manufacture_window::open(&mut app);
    app.manufacture.as_mut().unwrap().form = Some(Form::Operation(Box::new(form)));
    app
}

const DOWN: [f64; 3] = [0.0, 0.0, -1.0];
const TOP: [f64; 3] = [70.0, 15.0, 100.0];

/// Draws frames until `done`, as the window does while a read is out.
fn frames(app: &mut SolveApp, ctx: &egui::Context, done: impl Fn(&ProbePicks) -> bool) {
    for _ in 0..10_000 {
        answer_clicks(app, Some(ctx));
        refresh(app, Some(ctx));
        if done(picks_mut(app).unwrap()) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("the read never ended");
}

#[test]
fn clicks_on_a_fixture_are_answered_beside_the_window_in_the_order_made() {
    let (mut app, ctx) = (on_the_fixture(), egui::Context::default());
    let o = picks_mut(&mut app).unwrap();
    // Its top, its side, then beside it.
    o.wait_for(TOP, DOWN);
    o.wait_for([200.0, 15.0, 10.0], [-1.0, 0.0, 0.0]);
    o.wait_for([200.0, 15.0, 100.0], DOWN);
    assert!(o.picks.is_empty(), "nothing is read on the window's thread");
    // Save waits for them, and says so.
    assert_eq!(o.needs(true), Some(tr!("ui.cam_op_probe_reading_fixture")));
    // And for what they say is measured: its top and its side together say nothing.
    frames(&mut app, &ctx, |o| o.clicks.is_empty() && !o.changed);
    let o = picks_mut(&mut app).unwrap();
    assert_eq!(o.picks.len(), 2, "{:?}", o.picks);
    assert!(o.picks.iter().all(|p| matches!(p, ZeroPick::DesignFixture { body, .. } if body == "Clamp")) && o.picks[0] != o.picks[1]);
    assert_eq!(o.note.as_deref(), Some(tr!("ui.cam_op_probe_missed_fixture")));
    assert!(o.needs(true).is_none());
    // A click still out is dropped when something else is measured.
    o.wait_for(TOP, DOWN);
    o.choose(STOCK);
    o.choose(FIXTURE);
    frames(&mut app, &ctx, |o| o.seen.faces.len() == 2);
    assert_eq!(picks_mut(&mut app).unwrap().picks.len(), 2);
}

#[test]
fn the_last_outlines_stay_until_the_new_ones_are_read() {
    let (mut app, ctx) = (on_the_fixture(), egui::Context::default());
    picks_mut(&mut app).unwrap().wait_for(TOP, DOWN);
    frames(&mut app, &ctx, |o| o.seen.faces.len() == 1);
    let first = picks_mut(&mut app).unwrap().picks[0].clone();
    // A second pick: the first keeps its outline while both are read again, the second has none yet.
    let side = probe_pick(&app.session, probe_form(&app).unwrap().1, ProbeOn::Fixture, [200.0, 15.0, 10.0], [-1.0, 0.0, 0.0]).unwrap().unwrap();
    picks_mut(&mut app).unwrap().toggle(side.clone());
    refresh(&mut app, Some(&ctx));
    let o = picks_mut(&mut app).unwrap();
    assert!(matches!(o.seen.face(&first), Some(Ok(lines)) if !lines.is_empty()));
    assert!(o.seen.face(&side).is_none(), "its read has only just begun");
    frames(&mut app, &ctx, |o| o.seen.faces.len() == 2);
    assert!(matches!(picks_mut(&mut app).unwrap().seen.face(&side), Some(Ok(lines)) if !lines.is_empty()));
}

/// Faces of the stock and of a fixture set what is measured, as the part's do.
#[test]
fn the_side_clicked_on_the_stock_or_a_fixture_sets_what_is_measured() {
    let (mut app, ctx) = (on_the_fixture(), egui::Context::default());
    let kind = |app: &SolveApp| {
        let (f, _) = probe_form(app).unwrap();
        crate::manufacture_operation_form::PROBE_KINDS[f.probe_kind]
    };
    assert_eq!(kind(&app), ProbeKind::SurfaceZ);
    picks_mut(&mut app).unwrap().wait_for([200.0, 15.0, 10.0], [-1.0, 0.0, 0.0]);
    frames(&mut app, &ctx, |o| o.clicks.is_empty() && !o.changed);
    assert_eq!(kind(&app), ProbeKind::SurfaceX);
    // The stock's two sides across Y: known in the frame they are clicked in.
    picks_mut(&mut app).unwrap().choose(STOCK);
    for side in ["-y", "+y"] {
        picks_mut(&mut app).unwrap().take(ProbeOn::Stock, Ok(Some(stock(side))));
        while picks_mut(&mut app).unwrap().changed {
            refresh(&mut app, Some(&ctx));
        }
    }
    assert_eq!(kind(&app), ProbeKind::WebY);
    // One taken out and put back before anything was read: still those two.
    picks_mut(&mut app).unwrap().take(ProbeOn::Stock, Ok(Some(stock("-y"))));
    picks_mut(&mut app).unwrap().take(ProbeOn::Stock, Ok(Some(stock("-y"))));
    refresh(&mut app, Some(&ctx));
    assert!(!picks_mut(&mut app).unwrap().changed);
    assert_eq!(kind(&app), ProbeKind::WebY);
    // Back on the fixture, its side is measured again.
    picks_mut(&mut app).unwrap().choose(FIXTURE);
    frames(&mut app, &ctx, |o| !o.changed);
    assert_eq!(kind(&app), ProbeKind::SurfaceX);
}

/// A stock that is a body of the design is read beside the window, and Save waits for it; another
/// tool axis asks again what the picks are (Verify Vera, 2026-12-26).
#[test]
fn a_body_as_stock_is_read_beside_the_window_and_a_new_tool_axis_asks_again() {
    let (mut app, ctx) = (on_the_fixture(), egui::Context::default());
    let kind = |app: &SolveApp| crate::manufacture_operation_form::PROBE_KINDS[probe_form(app).unwrap().0.probe_kind];
    let setup = probe_form(&app).unwrap().1.id.clone();
    app.run("cam.setup.update", serde_json::json!({"setup": setup, "stock": {"kind": "body", "body": "Part"}})).unwrap();
    picks_mut(&mut app).unwrap().choose(STOCK);
    let side = probe_pick(&app.session, probe_form(&app).unwrap().1, ProbeOn::Stock, [20.0, 200.0, 10.0], [0.0, -1.0, 0.0]);
    picks_mut(&mut app).unwrap().take(ProbeOn::Stock, side);
    refresh(&mut app, Some(&ctx));
    let o = picks_mut(&mut app).unwrap();
    assert!(o.changed, "nothing is read on the window's thread");
    assert_eq!(o.needs(true), Some(tr!("ui.cam_op_probe_reading_stock")));
    frames(&mut app, &ctx, |o| !o.changed);
    assert_eq!(kind(&app), ProbeKind::SurfaceY);
    assert!(picks_mut(&mut app).unwrap().needs(true).is_none());
    // The tool comes in along Y: the same side is its top.
    let doc = app.session.doc.clone();
    form_mut(&mut app).unwrap().take_plane(&doc, 1, Some(([0.0, 30.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0])));
    frames(&mut app, &ctx, |o| !o.changed);
    assert_eq!(kind(&app), ProbeKind::SurfaceZ);
}

/// With a side of the stock picked, Measure lists only what it can be measured as.
/// And the top and the center together, from the list or by picking the faces.
#[test]
fn measure_lists_what_the_stock_picked_can_be_and_the_top_with_the_center() {
    use crate::manufacture_operation_form::PROBE_KINDS;
    let (mut app, ctx) = (on_the_fixture(), egui::Context::default());
    let bar = probe_form(&app).unwrap().1.stock.clone();
    let kinds = |app: &SolveApp| -> Vec<ProbeKind> { probe_form(app).unwrap().0.kinds_offered(Some(&bar)).into_iter().map(|i| PROBE_KINDS[i]).collect() };
    let settle = |app: &mut SolveApp| {
        while picks_mut(app).unwrap().changed {
            refresh(app, Some(&ctx));
        }
    };
    picks_mut(&mut app).unwrap().choose(STOCK);
    let whole = kinds(&app);
    assert!(whole.contains(&ProbeKind::RectBoss) && whole.contains(&ProbeKind::SurfaceZ) && !whole.contains(&ProbeKind::Bore), "{whole:?}");
    picks_mut(&mut app).unwrap().take(ProbeOn::Stock, Ok(Some(stock("+y"))));
    settle(&mut app);
    assert_eq!(kinds(&app), [ProbeKind::SurfaceY, ProbeKind::AngleY]);
    assert!(probe_form(&app).unwrap().0.top_and_center(Some(&bar)).is_none(), "a side is picked");
    // The top beside it is no mistake: it is touched first.
    picks_mut(&mut app).unwrap().take(ProbeOn::Stock, Ok(Some(stock("+z"))));
    settle(&mut app);
    assert_eq!(kinds(&app), [ProbeKind::SurfaceY]);
    // The top alone: with the center too, all five sides are picked, and back is the whole stock's top.
    picks_mut(&mut app).unwrap().take(ProbeOn::Stock, Ok(Some(stock("+y"))));
    settle(&mut app);
    assert_eq!(kinds(&app), [ProbeKind::SurfaceZ]);
    let (picks, now) = probe_form(&app).unwrap().0.top_and_center(Some(&bar)).unwrap();
    assert!(!now);
    form_mut(&mut app).unwrap().pick_top_and_center(picks, None);
    settle(&mut app);
    assert_eq!(PROBE_KINDS[probe_form(&app).unwrap().0.probe_kind], ProbeKind::RectBoss);
    let (picks, now) = probe_form(&app).unwrap().0.top_and_center(Some(&bar)).unwrap();
    assert!(now && picks_mut(&mut app).unwrap().picks.len() == 5);
    form_mut(&mut app).unwrap().pick_top_and_center(picks, Some(0));
    let form = probe_form(&app).unwrap().0;
    assert!(form.stock_alone() && PROBE_KINDS[form.probe_kind] == ProbeKind::SurfaceZ);
}

/// A saved web on a round bar, one lying down, keeps its type when its form opens.
#[test]
fn a_web_saved_on_a_round_bar_stays_a_web() {
    use crate::manufacture_operation_form::PROBE_KINDS;
    let mut app = on_the_fixture();
    picks_mut(&mut app).unwrap().choose(STOCK);
    let round = solidcraft_engine::doc::manufacture::model::Stock::Cylinder { center: [0.0; 3], radius: 20.0, z_min: 0.0, z_max: 50.0 };
    let at = |k: ProbeKind| PROBE_KINDS.iter().position(|p| *p == k).unwrap();
    let form = form_mut(&mut app).unwrap();
    for (kind, stays) in [(ProbeKind::WebX, true), (ProbeKind::RectBoss, true), (ProbeKind::SurfaceX, false)] {
        form.probe_kind = at(kind);
        assert_eq!(form.kinds_offered(Some(&round)).contains(&at(kind)), stays, "{kind:?}");
    }
}
