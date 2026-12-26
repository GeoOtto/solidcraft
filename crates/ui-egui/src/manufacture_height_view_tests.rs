//! The operation form's heights in the view: which planes show, and how a drag sets a height.

use serde_json::json;

use super::*;
use crate::manufacture_operation_form::StrategyChoice;

fn app_with_form(strategy: StrategyChoice) -> SolveApp {
    let mut app = crate::SolveApp::new(solidcraft_engine::Session::default(), crate::Services::default());
    app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    let setup = app.run("cam.setup.create", json!({})).unwrap()["setup"].as_str().unwrap().to_string();
    let program = app.run("cam.program", json!({})).unwrap()["program"].clone();
    let form = OperationForm::new(&app.session.doc, &program, &setup, strategy);
    crate::manufacture_window::open(&mut app);
    if let Some(w) = app.manufacture.as_mut() {
        w.form = Some(Form::Operation(Box::new(form)));
    }
    app
}

#[test]
fn a_form_with_passes_shows_its_four_heights_and_a_drag_types_the_value() {
    let mut app = app_with_form(StrategyChoice::Pocket);
    {
        let f = form(&app).unwrap();
        let shown: Vec<Height> = heights(&app, f).into_iter().map(|(h, _)| h).collect();
        assert_eq!(shown, HEIGHTS.to_vec(), "every height that reads is drawn");
    }
    // A drag puts the value in the box as the person would type it, and the plane follows.
    move_height(&mut app, Height::Top, -2.5);
    move_height(&mut app, Height::Clearance, 30.0);
    let f = form(&app).unwrap();
    assert_eq!(f.top, crate::length_input::shown(&app.session.doc, -2.5));
    assert_eq!(f.clearance, crate::length_input::shown(&app.session.doc, 30.0));
    let top = heights(&app, f).into_iter().find(|(h, _)| *h == Height::Top).map(|(_, z)| z).unwrap();
    assert!((top + 2.5).abs() < 1e-6, "{top}");
    // A dragged height is the person's: it no longer matches what the form filled in, so a
    // refill from picks leaves it.
    assert_ne!(f.filled.top.as_deref(), Some(f.top.as_str()));
}

/// Top and Bottom at one height (a contour picked on the part's top) still read as two names.
#[test]
fn names_at_one_height_go_one_under_another() {
    assert_eq!(one_under_another(&[10.0, 30.0, 50.0], 12.0), [10.0, 30.0, 50.0]);
    assert_eq!(one_under_another(&[10.0, 22.0, 34.0, 34.0], 12.0), [10.0, 22.0, 34.0, 46.0]);
    assert_eq!(one_under_another(&[34.0, 40.0, 34.0, 10.0], 12.0), [34.0, 58.0, 46.0, 10.0]);
    assert_eq!(one_under_another(&[5.0; 4], 12.0), [5.0, 17.0, 29.0, 41.0], "looking straight down");
    assert!(one_under_another(&[], 12.0).is_empty());
}

#[test]
fn a_box_that_does_not_read_draws_no_plane() {
    let mut app = app_with_form(StrategyChoice::Contour);
    if let Some(Form::Operation(f)) = app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
        f.retract = "two inches".into();
    }
    let f = form(&app).unwrap();
    assert!(heights(&app, f).iter().all(|(h, _)| *h != Height::Retract));
}

#[test]
fn a_form_without_passes_draws_no_heights() {
    for strategy in [StrategyChoice::Drill, StrategyChoice::Engrave, StrategyChoice::Probe, StrategyChoice::ProbeGeometry] {
        let mut app = app_with_form(strategy);
        assert!(form(&app).is_none(), "{strategy:?}");
        // Nothing to move either.
        move_height(&mut app, Height::Top, 1.0);
    }
}

/// A drag lands on clean numbers: near a face's height it snaps there, otherwise it rounds to
/// the finest step of the design's unit that is a few points long on the screen.
#[test]
fn a_dragged_height_snaps_to_a_face_and_otherwise_rounds_to_a_step() {
    // 10 points per mm: a snap 0.5 mm away (5 points) takes it.
    let at = |zs: &[f64]| zs.iter().map(|z| Snap { z: *z, name: "face", from: None }).collect::<Vec<_>>();
    assert_eq!(settle(12.47, 10.0, &at(&[0.0, 12.97]), false), (12.97, Some(1)));
    // 1 mm away (10 points) is too far: it rounds to 0.5 mm, the first metric step >= 3 points.
    let (v, snapped) = settle(11.93, 10.0, &at(&[12.93]), false);
    assert!(snapped.is_none() && (v - 12.0).abs() < 1e-9, "{v}");
    // An inch design at 2 points per mm: 0.1 in (5.08 points) is the step.
    let (v, snapped) = settle(25.4 * 0.437, 2.0, &[], true);
    assert!(snapped.is_none() && (v - 25.4 * 0.4).abs() < 1e-9, "{v}");
    // Zoomed far in, the steps get finer: 0.0005 in at 400 points per mm.
    let (v, _) = settle(25.4 * 0.43712, 400.0, &[], true);
    assert!((v - 25.4 * 0.437).abs() < 1e-9, "{v}");
    // A view that can't measure the drag leaves the value as it came.
    assert_eq!(settle(3.3, 0.0, &at(&[3.0]), false), (3.3, None));
}

/// The part's floors and tops, the stock's top and bottom and the zero are what a drag snaps to.
#[test]
fn a_drag_snaps_to_the_parts_top_the_stocks_box_and_the_zero() {
    let app = app_with_form(StrategyChoice::Pocket);
    let f = form(&app).unwrap();
    let snaps = snap_heights(&app, f);
    for want in [0.0, 20.0] {
        assert!(snaps.iter().any(|s| (s.z - want).abs() < 1e-6), "{want} in {snaps:?}");
    }
}

/// Dragged onto the stock's top and let go, the height is measured from it, and the view names it on
/// the way; with Alt held it goes past, and stays a plain number.
#[test]
fn a_height_let_go_on_the_stocks_top_is_measured_from_it() {
    for free in [false, true] {
        let mut h = crate::scenario::Harness::new();
        *h.app = app_with_form(StrategyChoice::Pocket);
        h.app.home.open = false;
        let mut levels = None;
        for _ in 0..200 {
            h.frames(1);
            levels = form(&h.app).and_then(|f| f.clear.levels().copied());
            if levels.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let stock = levels.and_then(|l| l.stock_top).unwrap();
        let spot = |h: &mut crate::scenario::Harness, z: f64| {
            move_height(&mut h.app, Height::Top, z);
            h.frames(2);
            let at = h.at(&json!({"handle": "cam-height-top"})).unwrap();
            egui::pos2(at[0] as f32, at[1] as f32)
        };
        let (to, from) = (spot(&mut h, stock), spot(&mut h, stock - 8.0));
        let held = egui::Modifiers { alt: free, ..Default::default() };
        let button = |pos, pressed, modifiers| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
        h.frame_with(vec![egui::Event::PointerMoved(from)]);
        h.frame_with(vec![button(from, true, Default::default())]);
        for k in 1..=4 {
            h.frame_with_modifiers(vec![egui::Event::PointerMoved(from + (to - from) * (k as f32 / 4.0))], held);
        }
        let on = DRAG.with(Cell::get).and_then(snapped_on);
        assert_eq!(on.map(|s| s.from), (!free).then_some(Some(HeightFrom::StockTop)), "free {free}");
        h.frame_with_modifiers(vec![button(to, false, held)], held);
        h.frames(2);
        let f = form(&h.app).unwrap();
        assert_eq!(f.heights_from.chosen(Height::Top), !free, "free {free}: {}", f.top);
    }
}

/// Letting a drag go is told once, for a live toolpath to be made again from the height let go.
#[test]
fn letting_a_drag_go_is_told_once() {
    DRAG.with(|d| d.set(Some(Drag { height: Height::Top, from: 0.0, press: [0.0, 0.0], moved: false, on: None })));
    assert!(dragging());
    DRAG.with(|d| d.set(None));
    SETTLED.with(|s| s.set(true));
    assert!(!dragging());
    assert!(drag_settled());
    assert!(!drag_settled(), "each end is told once");
}

/// A drag that starts on something of the open form moves that alone: no selection box is drawn
/// and nothing gets picked (George, 2026-12-23: dragging the engraving's box also drew one).
#[test]
fn a_drag_on_a_height_or_an_engraving_draws_no_selection_box() {
    for (strategy, handle) in [(StrategyChoice::Pocket, "cam-height-top"), (StrategyChoice::Engrave, "cam-engrave-box")] {
        let mut h = crate::scenario::Harness::new();
        *h.app = app_with_form(strategy);
        if let Some(Form::Operation(f)) = h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
            f.text = "7312-07".into();
        }
        h.app.home.open = false;
        h.frames(5);
        let at = h.at(&json!({"handle": handle})).unwrap_or_else(|e| panic!("{handle}: {e}"));
        let pos = |d: f32| egui::pos2(at[0] as f32 + 1.0 + d, at[1] as f32 - 1.0 - d);
        let button = |d: f32, pressed: bool| egui::Event::PointerButton {
            pos: pos(d),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        h.frame_with(vec![egui::Event::PointerMoved(pos(0.0))]);
        h.frame_with(vec![button(0.0, true)]);
        for k in 1..=6 {
            h.frame_with(vec![egui::Event::PointerMoved(pos(10.0 * k as f32))]);
            assert!(h.app.viewport.boxsel.is_none(), "{handle}: step {k} drew a selection box");
        }
        assert!(crate::manufacture_window::dragging_in_view(&h.app), "{handle} is being dragged");
        h.frame_with(vec![button(60.0, false)]);
        h.frames(2);
        assert!(!crate::manufacture_window::dragging_in_view(&h.app), "{handle} was let go");
        assert!(h.app.session.selection.is_empty(), "{handle}: nothing picked");
    }
}
