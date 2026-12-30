//! A 2D Contour round the outline of the part, of faces or of bodies.

use cad_geom::det::DetMath;
use serde_json::json;
use solidcraft_engine::Sel;

use super::*;
use crate::manufacture_operation_form::tests::{job, program, run};
use crate::manufacture_operation_form::{live_pick, refresh_shown};

/// A form on [`job`]'s part, 20 mm high from Z0.
fn contour() -> (SolveApp, OperationForm) {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    measure(&mut app, &mut form);
    (app, form)
}

/// Clicks the face of Part whose corners all pass `on`.
fn click_face(app: &mut SolveApp, form: &mut OperationForm, on: impl Fn([f64; 3]) -> bool) {
    let index = {
        let st = app.session.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let edges = b.body.edge_faces_and_points();
        (0..naming::face_names(b).len())
            .find(|face| {
                let mut points = edges.iter().filter(|(faces, _)| faces.iter().any(|f| *f as usize == *face)).flat_map(|(_, p)| p).peekable();
                points.peek().is_some() && points.all(|p| on([p.x, p.y, p.z]))
            })
            .expect("a face there")
    };
    run(app, "select.set", json!({"items": [{"type": "face", "body": "Part", "index": index, "point": [0.0, 0.0, 0.0]}]}));
    live_pick(app, form, false);
    follow(app, form);
}

#[test]
fn the_whole_part_is_followed_with_nothing_picked_down_to_its_bottom() {
    let (mut app, mut form) = contour();
    assert!(form.nothing_picked() && form.kind(&app.session.doc).is_err());
    choose(&mut form, 1);
    follow(&mut app, &mut form);
    assert!(!form.nothing_picked());
    let kind = form.kind(&app.session.doc).unwrap();
    assert_eq!((&kind["silhouette"], &kind["edges"], &kind["side"]), (&json!({"what": "part"}), &json!([]), &json!("outside")));
    assert_eq!((form.top.as_str(), form.bottom.as_str()), ("20 mm", "0 mm"));
    assert_eq!(words(&form), tr!("ui.cam_op_follow_part"));
}

#[test]
fn a_faces_outline_goes_down_to_the_lowest_point_of_what_is_picked() {
    let (mut app, mut form) = contour();
    choose(&mut form, 2);
    follow(&mut app, &mut form);
    assert_eq!(form.pick_into, PickInto::Limit, "the next click picks a face");
    assert_eq!(form.kind(&app.session.doc).unwrap_err(), tr!("ui.cam_op_need_outline_faces"));
    // The top alone: round it, down the walls under it.
    click_face(&mut app, &mut form, |p| (p[2] - 20.0).abs() < 1e-9);
    assert_eq!(form.limit.faces.len(), 1);
    assert!(form.geometry.is_empty(), "a face's edges are no picks here");
    assert_eq!(form.bottom, "0 mm");
    let kind = form.kind(&app.session.doc).unwrap();
    assert_eq!(kind["silhouette"], json!({"what": "faces", "faces": form.limit.faces}));
    // Clicked again it is out.
    click_face(&mut app, &mut form, |p| (p[2] - 20.0).abs() < 1e-9);
    assert!(form.limit.faces.is_empty() && form.nothing_picked());
}

/// A part 6 by 4 in, its left half 1 in tall and its right half 2 in. Only the flat top of the tall
/// half is picked: it goes down to the shelf beside it and not through it, whatever the outline was
/// of before.
#[test]
fn the_top_of_a_taller_half_is_cut_down_to_the_shelf_beside_it() {
    const IN: f64 = 25.4;
    let (mut app, setup) = job();
    let join = |app: &mut SolveApp, size: [f64; 3], x: f64| {
        let corner = [x * IN, 0.0, 0.0];
        let [length, width, height] = size.map(|v| v * IN);
        run(
            app,
            "solid.box",
            json!({"length": length, "width": width, "height": height, "corner": corner, "operation": "join", "targets": ["Part"]}),
        );
    };
    join(&mut app, [6.0, 4.0, 1.0], 0.0);
    join(&mut app, [3.0, 4.0, 2.0], 3.0);
    run(&mut app, "document.units", json!({"units": "in"}));
    let p = program(&mut app);
    let tall = |p: [f64; 3]| (p[2] - 2.0 * IN).abs() < 1e-6;
    let shelf = |p: [f64; 3]| (p[2] - IN).abs() < 1e-6;
    let heights = |form: &OperationForm| [form.top.clone(), form.bottom.clone()];

    let mut fresh = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    measure(&mut app, &mut fresh);
    choose(&mut fresh, 2);
    follow(&mut app, &mut fresh);
    click_face(&mut app, &mut fresh, tall);
    assert_eq!(heights(&fresh), ["2 in", "1 in"]);
    assert_eq!(fresh.no_depth(&app.session.doc), None);

    // The whole part and its body tried first: each has its own bottom.
    run(&mut app, "select.set", json!({"items": []}));
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Contour);
    measure(&mut app, &mut form);
    choose(&mut form, 1);
    follow(&mut app, &mut form);
    assert_eq!(heights(&form), ["2 in", "0 in"]);
    choose(&mut form, 3);
    follow(&mut app, &mut form);
    run(&mut app, "select.set", json!({"items": [Sel::Body { name: "Part".into() }]}));
    live_pick(&mut app, &mut form, false);
    follow(&mut app, &mut form);
    assert_eq!((form.limit.bodies.len(), heights(&form)), (1, ["2 in".into(), "0 in".into()]));
    choose(&mut form, 2);
    follow(&mut app, &mut form);
    click_face(&mut app, &mut form, tall);
    assert_eq!(heights(&form), ["2 in", "1 in"]);
    // The shelf with it: the lowest of the two, which is the shelf.
    click_face(&mut app, &mut form, shelf);
    assert_eq!((form.limit.faces.len(), form.bottom.as_str()), (2, "1 in"));
    // Back to the whole part and to the faces, and a bottom typed is kept through all of it.
    choose(&mut form, 1);
    follow(&mut app, &mut form);
    assert_eq!(form.bottom, "0 in");
    form.bottom = "1.5 in".into();
    choose(&mut form, 2);
    follow(&mut app, &mut form);
    assert_eq!(form.bottom, "1.5 in");
}

/// What lies inside the picked top is covered over, so its floor doesn't hold the bottom up. A top
/// with a chamfer round it has no wall under its edges: the bottom stays at the pick, and the form
/// says that it cuts no depth.
#[test]
fn a_pocket_inside_the_picked_top_does_not_count_and_a_chamfer_round_it_leaves_no_depth() {
    let (mut app, mut form) = contour();
    run(&mut app, "solid.box", json!({"length": 6, "width": 6, "height": 10, "corner": [30, 5, 10], "operation": "cut", "targets": ["Part"]}));
    choose(&mut form, 2);
    follow(&mut app, &mut form);
    let top = |p: [f64; 3]| (p[2] - 20.0).abs() < 1e-9;
    click_face(&mut app, &mut form, top);
    assert_eq!((form.bottom.as_str(), form.no_depth(&app.session.doc)), ("0 mm", None));

    let round = [[20, 0, 20], [20, 30, 20], [0, 15, 20], [40, 15, 20]];
    run(&mut app, "solid.chamfer", json!({"body": "Part", "edges": round, "distance": 1}));
    run(&mut app, "select.set", json!({"items": []}));
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &form.setup, StrategyChoice::Contour);
    choose(&mut form, 2);
    follow(&mut app, &mut form);
    click_face(&mut app, &mut form, top);
    assert_eq!(form.bottom, "20 mm");
    assert_eq!(form.no_depth(&app.session.doc), Some(tr!("ui.cam_op_no_depth")));
}

#[test]
fn a_saved_outline_opens_again_as_it_was_saved() {
    let (mut app, mut form) = contour();
    choose(&mut form, 3);
    follow(&mut app, &mut form);
    run(&mut app, "select.set", json!({"items": [Sel::Body { name: "Part".into() }]}));
    live_pick(&mut app, &mut form, false);
    follow(&mut app, &mut form);
    assert_eq!(form.limit.bodies, ["Part"]);
    form.bottom = "3 mm".into();
    let (id, params) = form.command(&app.session.doc).unwrap();
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let mut back = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    follow(&mut app, &mut back);
    assert!(on(&back) && back.limit.of_bodies());
    assert_eq!((back.limit.bodies.as_slice(), back.bottom.as_str()), (["Part".to_string()].as_slice(), "3 mm"));
}

#[test]
fn the_edges_picked_before_are_back_when_edges_are_followed_again() {
    let (mut app, mut form) = contour();
    form.geometry = vec!["Part::e1".into(), "Part::e2".into()];
    choose(&mut form, 1);
    assert!(form.geometry.is_empty());
    choose(&mut form, 0);
    assert_eq!(form.geometry, ["Part::e1", "Part::e2"]);
    // Nor does another type go round an outline.
    choose(&mut form, 1);
    form.switch_strategy(&app.session.doc.clone(), None, StrategyChoice::Slot);
    follow(&mut app, &mut form);
    assert!(!on(&form));
    assert_eq!(form.geometry.len(), 2);
}

/// A pocket's loop is cut on its inside; an outline only on its outside, and the loop's side is back
/// when edges are followed again. An open chain is one again too.
#[test]
fn an_outline_is_cut_outside_and_the_picked_edges_keep_their_own_side() {
    let (mut app, mut form) = contour();
    let top_of_the_hole = {
        let st = app.session.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let round = |p: &cad_values::Vec3| ((p.x - 20.0).det_hypot(p.y - 15.0) - 4.0).abs() < 1e-6 && (p.z - 20.0).abs() < 1e-9;
        b.edge_points().iter().position(|(_, points)| points.iter().all(round)).expect("the hole's rim")
    };
    run(&mut app, "select.set", json!({"items": [{"type": "edge", "body": "Part", "index": top_of_the_hole, "point": [24.0, 15.0, 20.0]}]}));
    live_pick(&mut app, &mut form, false);
    refresh_shown(&app, &mut form);
    let side = |form: &OperationForm, app: &SolveApp| form.kind(&app.session.doc).unwrap()["side"].clone();
    assert_eq!(side(&form, &app), json!("inside"));
    let edges = form.geometry.clone();

    choose(&mut form, 1);
    follow(&mut app, &mut form);
    refresh_shown(&app, &mut form);
    let kind = form.kind(&app.session.doc).unwrap();
    assert_eq!((&kind["side"], &kind["edges"]), (&json!("outside"), &json!([])));
    assert!(!kind["open_chain"].as_bool().unwrap_or(false));
    let (id, params) = form.command(&app.session.doc).unwrap();
    run(&mut app, id, params);

    choose(&mut form, 0);
    follow(&mut app, &mut form);
    refresh_shown(&app, &mut form);
    assert_eq!((side(&form, &app), &form.geometry), (json!("inside"), &edges));

    crate::manufacture_operation_form::choose_pick(&mut form, 2);
    let chain = side(&form, &app);
    choose(&mut form, 1);
    assert_eq!((side(&form, &app), form.contour_open_chain), (json!("outside"), false));
    choose(&mut form, 0);
    assert_eq!((side(&form, &app), form.contour_open_chain, form.open_chain_set), (chain, true, true));
    crate::manufacture_operation_form::choose_pick(&mut form, 0);
    assert_eq!(side(&form, &app), json!("inside"), "and closed again, the side it had closed");
}
