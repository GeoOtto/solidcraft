use serde_json::json;

use super::{placed, shown};
use crate::manufacture_window::Pick;
use crate::manufacture_window::tests::two_faces;

/// George, 2026-12-29: a picked toolpath's tool stands in the view where the toolpath starts, and
/// goes away with its eye, with the pick and in Simulate.
#[test]
fn a_picked_toolpaths_tool_is_shown_where_the_toolpath_starts() {
    let mut h = two_faces();
    let op = h.app.session.doc.manufacture.setups[0].operations[0].clone();
    h.app.run("cam.operation.generate", json!({"operation": op.id})).unwrap();
    h.app.manufacture.as_mut().unwrap().pick = None;
    h.frames(2);
    assert!(placed(&h.app, &h.ctx).is_none(), "nothing picked, no tool");
    h.app.manufacture.as_mut().unwrap().pick = Some(Pick::Operation(op.id.clone()));
    h.frames(3);
    let start = crate::manufacture_toolpath_view::start_of(&h.app, &h.ctx, Some(&op.id)).expect("a generated toolpath");
    let tool = placed(&h.app, &h.ctx).expect("its tool");
    assert_eq!((tool.tip, tool.axis), start);
    assert!(!tool.outline.flutes.is_empty());
    crate::manufacture_toolpath_view::hide_while_picking(&h.ctx);
    assert!(placed(&h.app, &h.ctx).is_none(), "out of the way of a click the form waits for");
    h.frames(3);
    assert!(placed(&h.app, &h.ctx).is_some(), "and back after it");
    // In the playback's layer: there it covers the toolpath's lines behind it.
    let layer = crate::manufacture_playback_view::layer(&mut h.app, &h.ctx).expect("drawn beside the model");
    assert!(layer.tool_slot.lock().unwrap().as_ref().is_some_and(|sc| !sc.tris.is_empty()), "a solid tool, at its own depth");
    assert!(layer.stock_slot.lock().unwrap().as_ref().is_some_and(|sc| sc.skin.is_empty() && sc.lines.is_empty()), "and no stock but the still one");
    crate::manufacture_toolpath_view::set_ops_shown(&h.ctx, &[&op.id], false);
    h.frames(2);
    assert!(shown(&h.app, &h.ctx).is_none(), "its eye is off");
    assert!(crate::manufacture_playback_view::layer(&mut h.app, &h.ctx).is_none());
}

/// Where the tool of a toolpath not made yet stands: over the middle of the stock, upright.
#[test]
fn a_tool_with_no_toolpath_stands_over_the_stock() {
    let mut h = two_faces();
    let setup = h.app.session.doc.manufacture.setups[0].clone();
    let (tip, axis) = solidcraft_engine::cmd::manufacture_playback::over_the_work(&h.app.session, &setup.id, 5.0).unwrap();
    let (lower, _) = solidcraft_engine::cmd::manufacture_playback::over_the_work(&h.app.session, &setup.id, 0.0).unwrap();
    let risen: f64 = (0..3).map(|i| (tip[i] - lower[i]) * axis[i]).sum();
    assert!((risen - 5.0).abs() < 1e-9);
    let made_later = setup.operations[0].id.clone();
    h.app.manufacture.as_mut().unwrap().pick = Some(Pick::Operation(made_later));
    h.frames(2);
    assert!(placed(&h.app, &h.ctx).is_some(), "picked in the list, not made yet");
    // A new form's faces and edges are still to be picked, and there it would stand over them.
    let program = h.app.run("cam.program", json!({})).unwrap()["program"].clone();
    let choice = crate::manufacture_operation_form::StrategyChoice::Pocket;
    let mut form = crate::manufacture_operation_form::OperationForm::new(&h.app.session.doc, &program, &setup.id, choice);
    form.tool = "em10".into();
    h.app.manufacture.as_mut().unwrap().form = Some(crate::manufacture_window::Form::Operation(Box::new(form)));
    assert!(super::asked(&h.app, &h.ctx).is_some() && placed(&h.app, &h.ctx).is_none());
}
