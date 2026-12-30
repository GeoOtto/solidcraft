use super::*;
use serde_json::json;

use crate::Services;
use crate::manufacture_operation_form::tests::{end_mill, program};
use solidcraft_engine::Session;

fn names(of: &[&str]) -> Vec<String> {
    of.iter().map(|n| n.to_string()).collect()
}

fn holes(of: &[(&str, f64)]) -> Vec<(String, f64)> {
    of.iter().map(|(n, d)| (n.to_string(), *d)).collect()
}

/// Three 8 mm holes and two 5 mm: what one press of a person after another leaves.
#[test]
fn every_hole_of_a_picked_size_comes_in_and_one_taken_out_stays_out() {
    let all = holes(&[("a", 8.0), ("b", 8.0), ("c", 8.0), ("d", 5.0), ("e", 5.0)]);
    let mut kept = SameSize::default();
    let mut picks = names(&["b"]);
    assert_eq!(fill_up(&mut kept, &[], &mut picks, &all), 2);
    assert_eq!((picks.clone(), kept.sizes.clone()), (names(&["b", "a", "c"]), vec![8.0]));

    // One taken out: the others stay, and it doesn't come back by itself, on a changed design either.
    let before = picks.clone();
    picks.retain(|r| r != "a");
    assert_eq!(fill_up(&mut kept, &before, &mut picks, &all), 0);
    assert_eq!((picks.clone(), kept.left_out.clone()), (names(&["b", "c"]), names(&["a"])));
    let mut more = all.clone();
    more.push(("f".into(), 8.0));
    assert_eq!(fill_up(&mut kept, &picks.clone(), &mut picks, &more), 1);
    assert_eq!(picks, names(&["b", "c", "f"]));

    // A second size comes in whole beside the first, and goes with its last hole.
    let before = picks.clone();
    picks.push("e".into());
    assert_eq!(fill_up(&mut kept, &before, &mut picks, &more), 1);
    assert_eq!((picks.len(), kept.sizes.clone()), (5, vec![8.0, 5.0]));
    let before = picks.clone();
    picks.retain(|r| r != "d" && r != "e");
    assert_eq!(fill_up(&mut kept, &before, &mut picks, &more), 0);
    assert_eq!((picks.clone(), kept.sizes.clone(), kept.left_out.clone()), (names(&["b", "c", "f"]), vec![8.0], names(&["a"])));

    // Clicked again, the one left out is a pick like any other.
    let before = picks.clone();
    picks.push("a".into());
    fill_up(&mut kept, &before, &mut picks, &more);
    assert!(kept.left_out.is_empty() && picks.len() == 4);

    // A design whose holes are all gone keeps the size, for when they are back.
    assert_eq!(fill_up(&mut kept, &picks.clone(), &mut picks, &[]), 0);
    assert_eq!(kept.sizes, [8.0]);
}

/// A 40 x 40 x 10 part with 8 mm holes at `at`.
fn part(at: &[[f64; 2]]) -> (SolveApp, String) {
    let mut s = Session::default();
    s.execute("solid.box", &json!({"length": 40, "width": 40, "height": 10, "body_name": "Part"})).unwrap();
    for [x, y] in at {
        drill(&mut s, *x, *y);
    }
    let mut tool = end_mill();
    (tool["id"], tool["number"], tool["kind"], tool["tip_angle"]) = (json!("drill8"), json!(9), json!("drill"), json!(118f64.to_radians()));
    (tool["diameter"], tool["shaft_diameter"]) = (json!(8.0), json!(8.0));
    let tools = json!({"tools": [tool]});
    s.execute("cam.tools.add", &tools).unwrap();
    let setup = s.execute("cam.setup.create", &json!({"stock_around": {"side": 0.0, "top": 0.0, "bottom": 0.0}})).unwrap();
    (SolveApp::new(s, Services::default()), setup["setup"].as_str().unwrap().to_string())
}

fn drill(s: &mut Session, x: f64, y: f64) {
    s.execute("solid.cylinder", &json!({"diameter": 8, "height": 10, "base": [x, y, 0], "operation": "cut", "targets": ["Part"]})).unwrap();
}

/// The switch is saved with the toolpath: a hole added to the part since is in as soon as the form
/// opens, and one left out by hand is not, until it is taken back.
#[test]
fn the_switch_is_kept_with_the_toolpath_and_follows_the_part() {
    let (mut app, setup) = part(&[[10.0, 10.0], [30.0, 10.0], [10.0, 30.0]]);
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Drill);
    form.tool = "drill8".into();
    let first = all_holes(&mut app, &form).remove(0).0;
    form.geometry = vec![first.clone()];
    measure(&mut app, &mut form);
    act(&mut app, &mut form, Asked::Turn(true));
    assert_eq!(form.geometry.len(), 3);
    form.geometry.retain(|r| *r != first);
    measure(&mut app, &mut form);
    follow(&mut app, &mut form);
    assert_eq!((form.geometry.len(), form.all_of_size.kept.left_out.clone()), (2, vec![first.clone()]));

    let (command, params) = form.command(&app.session.doc).unwrap();
    app.run(command, params).unwrap();
    let op = app.session.doc.manufacture.setups[0].operations[0].clone();
    assert_eq!(op.same_size.as_ref().map(|s| (s.sizes.len(), s.left_out.len())), Some((1, 1)));

    drill(&mut app.session, 30.0, 30.0);
    let p = program(&mut app);
    let mut form = OperationForm::edit(&app.session.doc, &p, &op.id).unwrap();
    follow(&mut app, &mut form);
    assert_eq!(form.geometry.len(), 3, "the new hole is in: {:?}", form.geometry);
    assert!(!form.geometry.contains(&first));
    act(&mut app, &mut form, Asked::TakeBack);
    assert!(form.geometry.len() == 4 && form.geometry.contains(&first));

    // Off, the picks stay as they are and it is saved without a size.
    act(&mut app, &mut form, Asked::Turn(false));
    assert_eq!(form.geometry.len(), 4);
    let (command, params) = form.command(&app.session.doc).unwrap();
    app.run(command, params).unwrap();
    assert_eq!(app.session.doc.manufacture.setups[0].operations[0].same_size, None);
}

/// A chamfer picks edges: the top edge of every hole of the size.
#[test]
fn a_chamfer_takes_the_top_edge_of_every_hole_of_the_size() {
    let (mut app, setup) = part(&[[10.0, 10.0], [30.0, 10.0], [10.0, 30.0]]);
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Chamfer);
    form.geometry.clear();
    let edges = chamfer_holes::edges_by_size(&mut app, &form, &[]);
    assert_eq!(edges.len(), 3, "{edges:?}");
    form.geometry = vec![edges[1].0.clone()];
    measure(&mut app, &mut form);
    act(&mut app, &mut form, Asked::Turn(true));
    assert_eq!(form.geometry.len(), 3, "{:?}", form.geometry);
}
