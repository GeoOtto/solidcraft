use cad_geom::det::DetMath;
use egui::{Pos2, Rect, vec2};
use serde_json::json;

use super::*;
use crate::manufacture_toolpath_view::tests::generated;
use crate::scenario::Harness;

fn proj() -> Proj {
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
    let cam = solidcraft_viewport::Camera { target: Vec3::new(20.0, 15.0, 20.0), ..Default::default() };
    Proj { cam, vp: cam.view_proj(4.0 / 3.0, 200.0), rect, bounds: None }
}

/// The screen point halfway along the first drawn cut, and the move drawing it.
fn on_a_cut(h: &Harness, proj: &Proj) -> (Pos2, usize) {
    let tps = shown_toolpaths(&h.app.session);
    for path in tps[0].paths.iter().filter(|p| !p.rapid) {
        for j in 1..path.points.len() {
            if let (Some(a), Some(b)) = (proj.to_screen(path.points[j - 1]), proj.to_screen(path.points[j]))
                && (b - a).length() > 4.0 * PICK_RADIUS
            {
                return (a + (b - a) * 0.5, path.moves[j]);
            }
        }
    }
    panic!("no drawn cut long enough on screen");
}

#[test]
fn a_point_on_a_drawn_cut_picks_its_move_and_a_point_away_picks_nothing() {
    assert_eq!(segment_distance(Pos2::new(5.0, 3.0), Pos2::ZERO, Pos2::new(10.0, 0.0)), (3.0, 0.5));
    assert_eq!(segment_distance(Pos2::new(-4.0, 3.0), Pos2::ZERO, Pos2::new(10.0, 0.0)), (5.0, 0.0));
    let mut h = Harness::new();
    let op = generated(&mut h);
    let proj = proj();
    let (p, index) = on_a_cut(&h, &proj);
    let tps = shown_toolpaths(&h.app.session);
    let (got, m, _) = hit(&tps, &proj, p).expect("a hit on the cut");
    assert_eq!((got.as_str(), m), (op.as_str(), index));
    assert!(hit(&tps, &proj, Pos2::new(-100.0, -100.0)).is_none());
}

#[test]
fn a_click_picks_the_pass_a_double_click_the_whole_toolpath_and_delete_removes_it() {
    let mut h = Harness::new();
    let op = generated(&mut h);
    let proj = proj();
    let ctx = h.ctx.clone();
    let (p, index) = on_a_cut(&h, &proj);
    // Only a drawn toolpath can be picked: its operation is selected.
    crate::manufacture_toolpath_view::set_selected(&ctx, std::slice::from_ref(&op));
    assert!(pick_at(&mut h.app, &ctx, &proj, p, false));
    let one = picked(&ctx).expect("picked");
    assert_eq!(one.operation, op);
    assert!(one.moves.contains(&index) && !one.whole && one.pass.is_some(), "{one:?}");
    assert_eq!(crate::manufacture_toolpath_view::picked(&ctx), Some(op.clone()));
    // The note names the pass, the tool and the tool's clearance from the part, measured by the
    // engine beside the window; lengths in the design's units.
    let part = one.part.0.wait();
    assert!(part["clearance"].as_f64().is_some(), "{part}");
    let lines = note_lines(&one);
    assert!(lines.iter().any(|l| l.contains(&tr!("ui.cam.pick.pass", pass = &(one.pass.unwrap_or(0) + 1).to_string()).to_string())), "{lines:?}");
    assert!(!lines.contains(&tr!("ui.cam.pick.measuring").to_string()), "{lines:?}");
    let tool_mm = tr!("ui.cam.pick.tool", number = "1", diameter = &crate::prefs::show_mm(&h.app, 10.0, 1)).to_string();
    assert!(lines.contains(&tool_mm), "{lines:?}");
    // Until the measure answers the note says it is measuring.
    let waiting = Picked { part: PartSlot::default(), ..one.clone() };
    assert!(note_lines(&waiting).contains(&tr!("ui.cam.pick.measuring").to_string()));
    // Each answer reads apart: no part body, a check that failed (with why), and a clearance from
    // the part plus the stock the operation leaves.
    let answered = |v: Value| {
        let part = PartSlot::default();
        let _ = part.0.set(v);
        note_lines(&Picked { part, ..one.clone() })
    };
    assert!(answered(slot_value(Ok(None))).contains(&tr!("ui.cam.pick.no_part").to_string()));
    let failed = answered(slot_value(Err("the part body \"Gone\" is not in the design".into())));
    assert!(failed.iter().any(|l| l.contains("Gone")), "{failed:?}");
    assert!(!failed.contains(&tr!("ui.cam.pick.no_part").to_string()), "a failure is not \"no part\": {failed:?}");
    let stocked = answered(json!({"clearance": 1.0, "resolution": 0.175, "at_least": false, "radial_stock": 0.5, "axial_stock": 0.25}));
    let both =
        tr!("ui.cam.pick.stock_both", radial = &crate::prefs::show_mm(&h.app, 0.5, 1), axial = &crate::prefs::show_mm(&h.app, 0.25, 1)).to_string();
    assert!(stocked.contains(&tr!("ui.cam.pick.with_stock", stock = &both).to_string()), "{stocked:?}");
    let bare = answered(json!({"clearance": 1.0, "resolution": 0.175, "at_least": false, "radial_stock": 0.0, "axial_stock": 0.0}));
    assert_eq!(bare.len() + 1, stocked.len(), "no stock line without stock: {bare:?}");
    // The note is in the design's units as picked: an inch design reads inches.
    assert_eq!(one.units, h.app.session.doc.units);
    let inch = note_lines(&Picked { units: "in".into(), ..one.clone() });
    assert!(inch.iter().any(|l| l.contains("0.39") && l.contains("in")), "a 10 mm tool in inches: {inch:?}");
    // A feed to the tenth: 1000 mm/min is 39.4 in/min.
    assert!(inch.contains(&tr!("ui.cam.pick.feed", feed = "39.4 in").to_string()), "{inch:?}");
    // Delete: the pass becomes a hand edit and the toolpath is made again.
    assert!(delete(&mut h.app, &ctx));
    assert!(picked(&ctx).is_none());
    assert!(one.part.1.load(std::sync::atomic::Ordering::Relaxed), "a pick that is gone stops its measure");
    let program = h.app.session.execute("cam.program", &json!({})).unwrap();
    let edits = program.to_string().matches("delete_passes").count();
    assert_eq!(edits, 1, "{program}");
    for _ in 0..6000 {
        crate::manufacture_making::tick(&mut h.app, &ctx);
        if !crate::manufacture_making::busy(&h.app) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let shown = solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths(&h.app.session);
    assert!(shown.iter().any(|t| t.operation == op), "made again");
    // A double click picks every move, and Delete then deletes the operation.
    let (p, _) = on_a_cut(&h, &proj);
    assert!(pick_at(&mut h.app, &ctx, &proj, p, true));
    let all = picked(&ctx).expect("picked whole");
    assert!(all.whole && all.moves.start == 0 && all.moves.end == all.info["moves"].as_u64().unwrap_or(0) as usize, "{all:?}");
    assert!(delete(&mut h.app, &ctx));
    let has_op = |h: &Harness| h.app.session.doc.manufacture.find_operation(&op).is_some();
    assert!(!has_op(&h), "deleted");
    // Undo brings the operation back.
    h.app.run("edit.undo", json!({})).unwrap();
    assert!(has_op(&h), "undone");
    // Nothing picked: the key is the design's.
    assert!(!delete(&mut h.app, &ctx));
}

#[test]
fn a_link_picks_only_itself() {
    let info = json!({"moves": 12, "pass": null, "pass_moves": null});
    assert_eq!(picked_moves(&info, 4, false), (4..5, None));
    assert_eq!(picked_moves(&info, 4, true), (0..12, None));
    let info = json!({"moves": 12, "pass": 1, "pass_moves": [5, 9]});
    assert_eq!(picked_moves(&info, 6, false), (5..9, Some(1)));
}

#[test]
fn with_measure_open_a_toolpath_gives_its_move_or_the_end_of_one_to_measure() {
    use solidcraft_engine::Sel;
    let mut h = Harness::new();
    let op = generated(&mut h);
    let proj = proj();
    let (p, index) = on_a_cut(&h, &proj);
    let tps = shown_toolpaths(&h.app.session);
    // Mid-way along a cut: that move, from its start to its end as drawn.
    let Some(Sel::ToolpathMove { operation, index: m, points }) = measure_pick(&tps, &proj, p) else { panic!("a move") };
    assert_eq!((operation.as_str(), m), (op.as_str(), index));
    let path = tps[0].paths.iter().find(|q| q.moves.contains(&index)).expect("drawn");
    let last = path.moves.iter().rposition(|&x| x == index).expect("its points");
    assert!(points.len() >= 2);
    assert_eq!(points.last(), Some(&path.points[last]));
    // On the move's end: that point.
    let end = proj.to_screen(path.points[last]).expect("on screen");
    let Some(Sel::ToolpathPoint { index: e, point, .. }) = measure_pick(&tps, &proj, end) else { panic!("a point") };
    assert_eq!(point, path.points[last]);
    assert_eq!(path.points[last], path.points[path.moves.iter().rposition(|&x| x == e).expect("its end")]);
    // The Measure tool takes it, and lists it by the operation's name and the move's number.
    h.app.dialog = crate::dialogs::Dialog::for_command(&h.app, "inspect.measure");
    let sel = Sel::ToolpathPoint { operation: op.clone(), index: e, point };
    let d = h.app.dialog.as_mut().expect("Measure open");
    d.pick(&h.app.session, sel.clone());
    assert_eq!(d.inputs[0].items, vec![sel.clone()]);
    let label = item_label(&h.app.session, &sel);
    let m = &h.app.session.doc.manufacture;
    let (si, oi) = m.find_operation(&op).expect("the operation");
    let name = m.setups[si].operations[oi].name.clone();
    assert_eq!(label, tr!("ui.cam.pick.measure_point", operation = &name, number = &(e + 1).to_string()).to_string());
    // Kept while the toolpath is drawn as it was; dropped once it is gone (made again, deleted).
    let d = h.app.dialog.as_mut().expect("Measure open");
    drop_remade_picks(&h.app.session, d);
    assert_eq!(d.inputs[0].items, vec![sel.clone()]);
    h.app.session.execute("cam.operation.delete", &json!({"operation": op})).expect("deleted");
    let d = h.app.dialog.as_mut().expect("Measure open");
    drop_remade_picks(&h.app.session, d);
    assert!(d.inputs[0].items.is_empty());
}

/// George, 2026-12-23: "i should be able to select points on the toolpath for measuring".
#[test]
fn with_measure_open_the_point_under_the_pointer_shows_before_the_click_and_reads_from_setup_zero() {
    use solidcraft_engine::Sel;
    let mut h = Harness::new();
    let op = generated(&mut h);
    let proj = proj();
    let ctx = h.ctx.clone();
    crate::manufacture_toolpath_view::set_selected(&ctx, std::slice::from_ref(&op));
    let tps = shown_toolpaths(&h.app.session);
    // Every end of a drawn move on screen can be picked: a point there, where the pointer is.
    let mut seen = 0;
    for path in tps[0].paths.iter() {
        for i in (0..path.points.len()).filter(|&i| move_ending_at(path, i).is_some()) {
            let Some(at) = proj.to_screen(path.points[i]) else { continue };
            let Some(Sel::ToolpathPoint { point, .. }) = measure_pick(&tps, &proj, at) else { panic!("a point at {at:?}") };
            let got = proj.to_screen(point).expect("on screen");
            assert!((got - at).length() <= 2.0 * SAME_SPOT, "{got:?} for {at:?}");
            seen += 1;
        }
    }
    assert!(seen > 4, "{seen}");
    // Two levels over one another, seen from straight above: the upper one, in either order.
    let top = Proj { cam: solidcraft_viewport::Camera { pitch: std::f64::consts::FRAC_PI_2, ..proj.cam }, ..proj };
    let top = Proj { vp: top.cam.view_proj(4.0 / 3.0, 200.0), ..top };
    let first = &tps[0].paths[0];
    let level = |z: f64| DisplayPath { points: vec![Vec3::new(10.0, 15.0, z), Vec3::new(20.0, 15.0, z)], moves: vec![1, 1], ..first.clone() };
    for zs in [[0.0, 0.001], [0.001, 0.0]] {
        let stacked = ShownToolpath { paths: std::sync::Arc::new(zs.map(level).to_vec()), ..tps[0].clone() };
        let at = top.to_screen(Vec3::new(20.0, 15.0, 0.001)).expect("on screen");
        let Some(Sel::ToolpathPoint { point, .. }) = measure_pick(&[stacked], &top, at) else { panic!("a point") };
        assert_eq!(point.z, 0.001, "{zs:?}");
    }
    // Shown under the pointer only with Measure open, and only while the toolpath is drawn.
    let path = tps[0].paths.iter().find(|p| !p.rapid).expect("a cut");
    let at = proj.to_screen(path.points[0]).expect("on screen");
    assert!(!measure_hover(&h.app, &ctx, &proj, Some(at)), "Measure is closed");
    h.app.dialog = crate::dialogs::Dialog::for_command(&h.app, "inspect.measure");
    assert!(measure_hover(&h.app, &ctx, &proj, Some(at)));
    assert!(ctx.data(|d| d.get_temp::<Sel>(measure_hover_id())).is_some());
    assert!(!measure_hover(&h.app, &ctx, &proj, None));
    assert!(ctx.data(|d| d.get_temp::<Sel>(measure_hover_id())).is_none());
    crate::manufacture_toolpath_view::set_ops_shown(&ctx, &[op.as_str()], false);
    assert!(!measure_hover(&h.app, &ctx, &proj, Some(at)), "its eye is off");
    // The measurement reads from the setup's zero: move the zero, and the same point reads so.
    let sel = Sel::ToolpathPoint { operation: op.clone(), index: 0, point: Vec3::new(5.0, 6.0, 7.0) };
    std::sync::Arc::make_mut(&mut h.app.session.doc_mut().manufacture).setups[0].wcs.origin = [1.0, 2.0, 3.0];
    let r = h.app.session.measure_items(std::slice::from_ref(&sel));
    let p = &r["items"][0]["setup_position"];
    assert!((p[0].as_f64().unwrap() - 4.0).abs() < 1e-9 && (p[2].as_f64().unwrap() - 4.0).abs() < 1e-9, "{r}");
    let lines = crate::quick_measure::item_lines(&h.app, &r["items"][0]);
    let setup = h.app.session.doc.manufacture.setups[0].name.clone();
    assert!(lines[0].starts_with(&*tr!("ui.cam.pick.from_setup_zero", setup = &setup)), "{lines:?}");
}

/// In a setup turned from the design, the offsets between toolpath points go along the setup's
/// axes, and a second pick reads from the first one's setup, by name.
#[test]
fn offsets_between_toolpath_points_go_along_the_first_picks_setup() {
    use solidcraft_engine::Sel;
    let mut h = Harness::new();
    let op = generated(&mut h);
    {
        let m = std::sync::Arc::make_mut(&mut h.app.session.doc_mut().manufacture);
        // Setup Z is the design's Y, so setup Y is the design's -Z.
        (m.setups[0].wcs.x_axis, m.setups[0].wcs.z_axis) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let mut other = m.setups[0].clone();
        (other.id, other.name) = ("other".into(), "Side 2".into());
        other.operations.truncate(1);
        other.operations[0].id = "elsewhere".into();
        (other.wcs.origin, other.wcs.z_axis) = ([50.0, 50.0, 50.0], [0.0, 0.0, 1.0]);
        m.setups.push(other);
    }
    let first = h.app.session.doc.manufacture.setups[0].name.clone();
    let at = |operation: &str, point: Vec3| Sel::ToolpathPoint { operation: operation.into(), index: 0, point };
    let (a, b) = (Vec3::new(5.0, 6.0, 7.0), Vec3::new(5.0, 18.7, 7.0));
    let offsets = |r: &Value| {
        let (_, _, a, b) = crate::dialogs::shown_distance(r, None).expect("a distance");
        crate::dialogs::axis_offsets(r, a, b)
    };
    let near = |got: [f64; 3], want: [f64; 3]| got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-9);
    for second in [at(&op, b), at("elsewhere", b)] {
        let r = h.app.session.measure_items(&[at(&op, a), second]);
        assert!(near(offsets(&r), [0.0, 0.0, 12.7]), "half an inch apart in setup Z: {r}");
        assert_eq!((r["setup"]["name"].as_str(), r["setup"]["turned"].as_bool()), (Some(first.as_str()), Some(true)));
        for it in r["items"].as_array().expect("items") {
            assert_eq!(it["setup"], first.as_str(), "both read from the first pick's setup");
        }
    }
    // Picked the other way round, the other setup's: its axes are the design's.
    let r = h.app.session.measure_items(&[at("elsewhere", a), at(&op, b)]);
    assert!(near(offsets(&r), [0.0, 12.7, 0.0]), "{r}");
    assert_eq!((r["setup"]["name"].as_str(), r["setup"]["turned"].as_bool()), (Some("Side 2"), Some(false)));
    // With no toolpath picked nothing says a setup, and the offsets are the design's.
    let r = json!({"from": [0.0, 0.0, 0.0], "to": [1.0, -2.0, 3.0], "distance_mm": 14f64.sqrt()});
    assert!(near(offsets(&r), [1.0, 2.0, 3.0]));
}

/// The search passes over stretches of a long path away from the pointer, and finds the same as
/// one that reads every point.
#[test]
fn a_long_toolpath_is_searched_near_the_pointer_only_and_finds_the_same_point() {
    use solidcraft_engine::Sel;
    let mut h = Harness::new();
    generated(&mut h);
    let proj = proj();
    let first = shown_toolpaths(&h.app.session)[0].clone();
    // A 3D pass of short moves winding over the part.
    let points: Vec<Vec3> = (0..5000)
        .map(|k| f64::from(k) * 0.02)
        .map(|t| Vec3::new(20.0 + 0.18 * t * t.det_cos(), 15.0 + 0.14 * t * t.det_sin(), 20.0 + 0.01 * t))
        .collect();
    let path = DisplayPath { moves: (0..points.len()).collect(), points: points.clone(), ..first.paths[0].clone() };
    let long = ShownToolpath { paths: Arc::new(vec![path]), ..first };
    let pieces = stretches(&long.paths);
    assert!(pieces.len() > 30);
    assert_eq!(pieces.iter().map(|s| s.points.len() - 1).sum::<usize>(), points.len() - 1, "every drawn piece in one stretch");
    assert!(std::rc::Rc::ptr_eq(&pieces, &stretches(&long.paths)), "worked out once");
    for k in (0..points.len()).step_by(97) {
        let at = proj.to_screen(points[k]).expect("on screen") + vec2(1.5, -1.0);
        assert!(pieces.iter().filter(|s| s.may_be_near(&proj, at, POINT_RADIUS)).count() < pieces.len(), "some passed over");
        let nearest = points.iter().filter_map(|q| proj.to_screen(*q)).map(|q| (q - at).length()).fold(f32::MAX, f32::min);
        let Some(Sel::ToolpathPoint { point, .. }) = measure_pick(std::slice::from_ref(&long), &proj, at) else { panic!("a point at {k}") };
        assert!((proj.to_screen(point).expect("on screen") - at).length() <= nearest + SAME_SPOT + 0.01, "{k}");
    }
}

/// The hover is kept while nothing changes, and found again when the pointer, the view or the
/// toolpath does.
#[test]
fn a_kept_hover_follows_the_pointer_the_view_and_the_toolpath() {
    let mut h = Harness::new();
    generated(&mut h);
    let mut proj = proj();
    let shown = shown_toolpaths(&h.app.session)[0].clone();
    let points = &shown.paths[0].points;
    let (a, b) = (proj.to_screen(points[0]).expect("on screen"), proj.to_screen(points[points.len() - 1]).expect("on screen"));
    let one = std::slice::from_ref(&shown);
    for at in [a, a, b, b] {
        let over = hover_pick(one, &proj, at);
        assert!(over.is_some());
        assert_eq!(over, measure_pick(one, &proj, at));
    }
    // Taken off the view.
    assert!(hover_pick(&[], &proj, b).is_none());
    // Made anew somewhere else, under a still pointer.
    let moved = shown.paths.iter().map(|p| DisplayPath { points: p.points.iter().map(|q| *q + Vec3::new(1e4, 0.0, 0.0)).collect(), ..p.clone() });
    let moved = ShownToolpath { paths: Arc::new(moved.collect()), ..shown.clone() };
    assert!(hover_pick(one, &proj, b).is_some());
    assert!(hover_pick(std::slice::from_ref(&moved), &proj, b).is_none());
    // The view moved under a still pointer.
    assert!(hover_pick(one, &proj, b).is_some());
    proj.rect = proj.rect.translate(vec2(5000.0, 0.0));
    assert!(hover_pick(one, &proj, b).is_none());
}

/// With a form open a click on a drawn toolpath is the part's: a line in front of a bore's rim took
/// the click meant for the setup's zero, which stayed on the corner without a word. Delete leaves a
/// pick made before the form opened alone.
#[test]
fn an_open_form_gets_the_click_a_drawn_toolpath_would_take() {
    let mut h = Harness::new();
    let op = generated(&mut h);
    let proj = proj();
    let ctx = h.ctx.clone();
    let (p, _) = on_a_cut(&h, &proj);
    crate::manufacture_toolpath_view::set_selected(&ctx, std::slice::from_ref(&op));
    let click = |ctx: &egui::Context| {
        let mut resp = None;
        let button = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        for events in [vec![egui::Event::PointerMoved(p)], vec![button(true)], vec![button(false)]] {
            let input = egui::RawInput { screen_rect: Some(proj.rect), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| resp = Some(ui.interact(proj.rect, egui::Id::unique("view"), egui::Sense::click())));
            out.textures_delta.clear();
        }
        resp.expect("a response")
    };
    crate::manufacture_window::open(&mut h.app);
    // No form: the toolpath takes it.
    let resp = click(&ctx);
    assert!(!take_click(&mut h.app, &proj, p, resp).flags.contains(egui::response::Flags::CLICKED));
    assert!(picked(&ctx).is_some());
    let program = h.app.session.execute("cam.program", &json!({})).unwrap()["program"].clone();
    let form = crate::manufacture_operation_form::OperationForm::edit(&h.app.session.doc, &program, &op).expect("the form");
    h.app.manufacture.as_mut().expect("window open").form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
    assert!(!delete(&mut h.app, &ctx), "the pick is not the form's");
    assert!(h.app.session.doc.manufacture.find_operation(&op).is_some());
    let resp = click(&ctx);
    assert!(take_click(&mut h.app, &proj, p, resp).flags.contains(egui::response::Flags::CLICKED), "left for the part");
    assert!(picked(&ctx).is_none(), "the old pick goes");
}
