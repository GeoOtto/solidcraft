//! Picking a 2D chamfer's holes by their diameter and by their tap, and the size it then has.

use serde_json::json;

use super::*;
use crate::manufacture_operation_form::tests::{end_mill_picked, job, program, run};

const IN: f64 = 25.4;

/// A hole of `radius` down through the job's 40 x 30 x 20 mm block at `x`, `y`.
fn hole(app: &mut SolveApp, x: f64, y: f64, radius: f64) {
    run(app, "solid.cylinder", json!({"radius": radius, "height": 20, "base": [x, y, 0], "operation": "cut", "targets": ["Part"]}));
}

fn form(app: &mut SolveApp, setup: &str) -> OperationForm {
    let p = program(app);
    let mut form = OperationForm::new(&app.session.doc, &p, setup, StrategyChoice::Chamfer);
    end_mill_picked(app, &mut form);
    form
}

/// The radius of the hole each picked edge goes round.
fn radii(app: &SolveApp, form: &OperationForm) -> Vec<f64> {
    let mut r: Vec<f64> = picked_diameters(app, form).iter().map(|(_, d)| (d / 2.0 * 1e4).round() / 1e4).collect();
    r.sort_by(f64::total_cmp);
    r
}

#[test]
fn a_chamfer_takes_its_holes_by_diameter() {
    let (mut app, setup) = job();
    hole(&mut app, 6.0, 6.0, 2.0);
    hole(&mut app, 34.0, 6.0, 2.0);
    // A boss of that size, a pocket whose corners are, and a hole up from below that stops in the part.
    run(&mut app, "solid.cylinder", json!({"radius": 2, "height": 4, "base": [6, 24, 20], "axis": [0, 0, 1], "operation": "join"}));
    run(&mut app, "solid.cylinder", json!({"radius": 2, "height": 8, "base": [34, 24, 0], "operation": "cut", "targets": ["Part"]}));
    let mut form = form(&mut app, &setup);
    let size = |r: f64| move |d: f64| (d - 2.0 * r).abs() < 1e-3;
    add_by_diameter(&mut app, &mut form, size(2.0));
    assert_eq!(radii(&app, &form), [2.0, 2.0], "{:?} {:?}", form.geometry, form.note);
    assert!(form.note.as_deref().is_some_and(|n| n.starts_with("Holes added: 2.") && n.contains("Holes left out: 1.")), "{:?}", form.note);
    assert_eq!(form.note_tone(), crate::ui_kit::StatusTone::Warning);
    assert_eq!(form.diameters.len(), 2, "which offers the others of that diameter");
    add_by_diameter(&mut app, &mut form, |d| d > 7.0);
    assert_eq!(radii(&app, &form), [2.0, 2.0, 4.0]);
    assert_eq!((form.note.as_deref(), form.note_tone()), (Some("Holes added: 1."), crate::ui_kit::StatusTone::Dim), "nothing is wrong");
    add_by_diameter(&mut app, &mut form, |d| d > 7.0);
    assert_eq!((form.note.as_deref(), form.note_tone()), (Some("Holes added: 0."), crate::ui_kit::StatusTone::Warning));
    let kind = form.command(&app.session.doc).unwrap().1["kind"].clone();
    assert_eq!((kind["strategy"].as_str(), kind["edges"].as_array().map(Vec::len)), (Some("chamfer2d"), Some(form.geometry.len())));
}

/// A hole with its chamfer in the model is cut to that, never to a size on top of it.
#[test]
fn a_modelled_chamfer_keeps_its_own_size() {
    let (mut app, setup) = job();
    hole(&mut app, 6.0, 6.0, 2.0);
    run(&mut app, "solid.chamfer", json!({"edges": [[24, 15, 20]], "distance": 1.27, "body": "Part"}));
    let mut f = form(&mut app, &setup);
    // Both kinds asked for: the sharp ones, and the other is said.
    add_by_diameter(&mut app, &mut f, |_| true);
    assert_eq!(radii(&app, &f), [2.0], "{:?}", f.note);
    assert!(f.note.as_deref().is_some_and(|n| n.contains("Holes left out: 1. Some of the holes have a chamfer")), "{:?}", f.note);
    let mut f = form(&mut app, &setup);
    add_by_diameter(&mut app, &mut f, |d| d > 7.0);
    assert_eq!(radii(&app, &f), [4.0]);
    assert!(f.chamfer_width.starts_with('0') && f.modelled_chamfer_angle.is_some(), "nothing past the model: {}", f.chamfer_width);
}

#[test]
fn a_tap_size_picks_its_holes_and_fills_the_chamfer_in() {
    let (mut app, setup) = job();
    let drills = [("1/4-20 UNC", 0.201), ("#10-24 UNC", 0.1495)];
    for (i, (thread, drill)) in drills.iter().enumerate() {
        let y = 6.0 + 18.0 * i as f64;
        for x in [6.0, 34.0] {
            hole(&mut app, x, y, drill * IN / 2.0);
            let r = drill * IN / 2.0;
            run(&mut app, "solid.thread", json!({"face": [x + r, y, 10], "designation": thread}));
        }
    }
    run(&mut app, "document.units", json!({"units": "in"}));
    let mut form = form(&mut app, &setup);
    refresh(&app, &mut form);
    let list: Vec<(&str, usize)> = form.tap_sizes.list.iter().map(|t| (t.name.as_str(), t.holes.len())).collect();
    assert_eq!(list, [("#10-24", 2), ("1/4-20", 2)]);
    assert_eq!(picked_tap(&form), None);
    let width = |form: &OperationForm, app: &SolveApp| form.command(&app.session.doc).unwrap().1["kind"]["width"].as_f64().unwrap() / IN;
    take_tap(&mut app, &mut form, Some(1));
    assert_eq!((picked_tap(&form), radii(&app, &form).len()), (Some(1), 2), "{:?}", form.note);
    assert!((width(&form, &app) - 0.035).abs() < 1e-6, "half of .050 and .010: {}", form.chamfer_width);
    // Another size takes the place of the first.
    take_tap(&mut app, &mut form, Some(0));
    assert_eq!((picked_tap(&form), radii(&app, &form).len()), (Some(0), 2), "{:?}", form.note);
    assert!((width(&form, &app) - 0.0308).abs() < 1e-6, "half of .0417 and .010, to four places: {}", form.chamfer_width);
    // Typed over, it stays while other things change.
    form.chamfer_width = "0.02 in".into();
    refresh(&app, &mut form);
    assert!((width(&form, &app) - 0.02).abs() < 1e-6);
    take_tap(&mut app, &mut form, None);
    assert!(form.geometry.is_empty());
    // Both sizes picked by diameter: the one chosen takes the place of both.
    add_by_diameter(&mut app, &mut form, |d| d < 6.0);
    assert_eq!(radii(&app, &form).len(), 4, "{:?}", form.note);
    take_tap(&mut app, &mut form, Some(1));
    assert_eq!((picked_tap(&form), radii(&app, &form).len()), (Some(1), 2));
    let for_all = |form: &OperationForm| form.note.as_deref().is_some_and(|n| n.ends_with(tr!("ui.cam_op_tap_width_for_all")));
    assert!(!for_all(&form), "{:?}", form.note);
    // An edge of another hole stays, and the Width filled in is for it too.
    form.geometry.clear();
    add_by_diameter(&mut app, &mut form, |d| d > 7.0);
    take_tap(&mut app, &mut form, Some(0));
    assert_eq!(radii(&app, &form).len(), 3, "{:?}", form.note);
    assert!(for_all(&form), "{:?}", form.note);
}
