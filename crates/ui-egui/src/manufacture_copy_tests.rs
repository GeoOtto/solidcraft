use serde_json::json;

use super::*;
use crate::scenario::Harness;

/// Two setups, the first with two faces, in the Manufacture panel.
fn job() -> (Harness, [String; 2], Vec<String>) {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 100, "width": 80, "height": 25})).unwrap();
    let mill = json!({
        "id": "em", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill",
        "description": "", "vendor": null, "product_id": null, "diameter": 12.7, "corner_radius": 0.0,
        "tip_angle": null, "flute_length": 25.4, "shoulder_length": 30.0, "body_length": 40.0,
        "overall_length": 76.2, "shaft_diameter": 12.7, "flutes": 3, "thread_pitch": null, "material": "carbide",
        "coolant": "flood", "holder": null, "presets": []
    });
    h.app.run("cam.tools.add", json!({"tools": [mill]})).unwrap();
    let setups = [(); 2].map(|()| h.app.run("cam.setup.create", json!({})).unwrap()["setup"].as_str().unwrap().to_string());
    let ops = (0..2)
        .map(|_| {
            let passes = json!({"top": 25.4, "bottom": 24.4, "stepdown": 1.0, "stepover": 6.0, "radial_stock_to_leave": 0.0,
                "axial_stock_to_leave": 0.0, "clearance_height": 45.0, "retract_height": 35.0, "ramp_angle": null, "lead_radius": 0.0});
            let kind = json!({"kind": "three_axis", "strategy": "face", "passes": passes});
            let p = json!({"setup": setups[0], "tool": "em", "kind": kind, "spindle_rpm": 5000.0, "cutting_feed": 500.0, "plunge_feed": 200.0});
            h.app.run("cam.operation.create", p).unwrap()["operation"].as_str().unwrap().to_string()
        })
        .collect();
    crate::manufacture_window::open(&mut h.app);
    h.frames(2);
    h.app.run("select.clear", json!({})).ok();
    (h, setups, ops)
}

fn pick(h: &mut Harness, ops: &[&String]) {
    let w = h.app.manufacture.as_mut().unwrap();
    w.pick = ops.first().map(|o| Pick::Operation((*o).clone()));
    w.also = ops.iter().skip(1).map(|o| (*o).clone()).collect();
}

fn listed(h: &Harness, setup: usize) -> Vec<String> {
    h.app.session.doc.manufacture.setups[setup].operations.iter().map(|o| o.id.clone()).collect()
}

#[test]
fn ctrl_c_and_ctrl_v_copy_the_picked_toolpaths_under_the_last_of_them() {
    let (mut h, setups, ops) = job();
    assert!(!paste_item(&h.app, &setups[0], None).0.enabled, "nothing copied yet");
    pick(&mut h, &[&ops[1], &ops[0]]);
    assert!(crate::edit_clipboard::copy(&mut h.app));
    // Other programs get how many, not the part's sizes.
    assert!(h.app.clipboard_text.as_deref().is_some_and(|t| t.len() < 60 && t.contains('2')), "{:?}", h.app.clipboard_text);
    assert!(paste_item(&h.app, &setups[0], None).0.enabled);
    pick(&mut h, &[&ops[0]]);
    assert!(crate::edit_clipboard::paste(&mut h.app, None));
    let now = listed(&h, 0);
    assert_eq!((now.len(), &now[0], &now[3]), (4, &ops[0], &ops[1]));
    let w = h.app.manufacture.as_ref().unwrap();
    assert_eq!(picked_operations(w), now[1..3], "the new ones are picked");
    h.app.run("edit.undo", json!({})).unwrap();
    assert_eq!(listed(&h, 0), ops);
    // Onto the other setup, at its end.
    h.app.manufacture.as_mut().unwrap().pick = Some(Pick::Setup(setups[1].clone()));
    h.app.manufacture.as_mut().unwrap().also.clear();
    assert!(crate::edit_clipboard::paste(&mut h.app, None));
    assert_eq!(listed(&h, 1).len(), 2);
}

#[test]
fn with_two_setups_and_none_picked_paste_asks_which() {
    let (mut h, _, ops) = job();
    pick(&mut h, &[&ops[0]]);
    assert!(crate::edit_clipboard::copy(&mut h.app));
    let w = h.app.manufacture.as_mut().unwrap();
    (w.pick, w.also) = (None, Vec::new());
    assert!(!crate::edit_clipboard::paste(&mut h.app, None));
    assert_eq!(h.app.manufacture.as_ref().unwrap().error.as_deref(), Some(tr!("ui.cam.paste_where")));
    assert_eq!(listed(&h, 0), ops);
}

#[test]
fn a_body_copied_after_toolpaths_is_what_pastes() {
    let (mut h, _, ops) = job();
    pick(&mut h, &[&ops[0]]);
    assert!(crate::edit_clipboard::copy(&mut h.app));
    let body = h.app.session.world_state().unwrap().bodies[0].name.clone();
    h.app.run("select.set", json!({"items": [{"type": "body", "name": body}]})).unwrap();
    assert!(crate::edit_clipboard::copy(&mut h.app));
    assert!(h.app.copied_toolpaths.is_none());
}

#[test]
fn saving_a_pasted_toolpaths_form_says_it_was_looked_at() {
    let (mut h, setups, ops) = job();
    copy(&mut h.app, &ops[..1]).unwrap();
    let turned = json!({"setup": setups[1], "wcs": {"origin": [0.0, 0.0, 12.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, 1.0], "offset": {"kind": "standard", "number": 55}}});
    h.app.run("cam.setup.update", turned).unwrap();
    let mut w = h.app.manufacture.take().unwrap();
    paste(&mut h.app, &mut w, &setups[1], None);
    assert_eq!(w.error, None);
    let new = listed(&h, 1).remove(0);
    let red = |h: &Harness| h.app.session.doc.manufacture.setups[1].operations[0].pasted.is_some();
    assert!(red(&h));
    let program = crate::manufacture_window::program(&mut h.app);
    let form = crate::manufacture_operation_form::OperationForm::edit(&h.app.session.doc, &program, &new).unwrap();
    let (id, params) = form.command(&h.app.session.doc).unwrap();
    assert_eq!(params["looked_at"], json!(true));
    h.app.run(id, params).unwrap();
    assert!(!red(&h));
    // The others say nothing of it.
    let form = crate::manufacture_operation_form::OperationForm::edit(&h.app.session.doc, &program, &ops[0]).unwrap();
    assert!(form.command(&h.app.session.doc).unwrap().1.get("looked_at").is_none());
}

#[test]
fn toolpaths_dropped_with_ctrl_held_are_copied_there_and_the_clipboard_is_left() {
    let (mut h, setups, ops) = job();
    let mut w = h.app.manufacture.take().unwrap();
    let at = |operations: &[String], setup: usize, before: Option<&String>| Dropped {
        operations: operations.to_vec(),
        setup: setups[setup].clone(),
        before: before.cloned(),
    };
    drop_copies(&mut h.app, &mut w, &at(&ops, 1, None));
    assert_eq!((w.error.clone(), listed(&h, 1).len(), listed(&h, 0)), (None, 2, ops.clone()));
    drop_copies(&mut h.app, &mut w, &at(&ops[1..], 0, Some(&ops[0])));
    let now = listed(&h, 0);
    assert_eq!((now.len(), &now[1..]), (3, ops.as_slice()));
    assert!(h.app.copied_toolpaths.is_none());
}
