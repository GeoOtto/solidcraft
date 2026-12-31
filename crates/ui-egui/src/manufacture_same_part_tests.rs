//! "Same part in": the ticks follow the vises and are sent only when changed.

use serde_json::json;
use solidcraft_engine::doc::Document;

use super::{SamePartFields, params, settle};
use crate::manufacture_fixture_build::tests::vise;
use crate::manufacture_workholding::{WorkholdingFields, fresh_use};

fn two_vises() -> WorkholdingFields {
    let doc = Document { units: "in".into(), ..Default::default() };
    let mut f = WorkholdingFields::default();
    for _ in 0..2 {
        let u = fresh_use(&doc, &vise(), &f);
        f.uses.push(u);
    }
    settle(&mut f);
    f
}

#[test]
fn the_ticks_are_sent_once_changed_and_opened_as_saved() {
    let mut f = two_vises();
    assert_eq!(params(&f), (None, None), "none ticked: nothing to send");
    let second = f.uses[1].use_id().to_string();
    f.same_part.on.push(second.clone());
    f.same_part.by_part = true;
    settle(&mut f);
    assert_eq!(params(&f), (Some(json!([second])), Some(json!("by_part"))));
    f.same_part = SamePartFields::opened(&json!({"run_on": [{"use_id": second}], "run_order": "by_part"}));
    settle(&mut f);
    assert_eq!(params(&f), (None, None), "opened as saved");
    let template = json!({"run_on": [{"use_id": second}], "run_order": "by_part"});
    f.same_part = SamePartFields::started(&template);
    settle(&mut f);
    assert_eq!(params(&f), (Some(json!([second])), Some(json!("by_part"))), "a new setup from a template sends them");
    f.same_part.on.clear();
    assert_eq!(params(&f).0, None, "a new setup has none to clear");
    f.same_part = SamePartFields::opened(&template);
    f.same_part.on.clear();
    assert_eq!(params(&f).0, Some(json!([])), "unticked: cleared");
}

#[test]
fn a_tick_goes_with_its_vise_and_changes_places_with_the_stock() {
    let mut f = two_vises();
    let [first, second] = [0, 1].map(|i| f.uses[i].use_id().to_string());
    f.same_part.on.push(second.clone());
    settle(&mut f);
    // The stock moved into the ticked vise.
    f.uses[0].idle = true;
    f.uses[0].table = true;
    f.uses[1].idle = false;
    f.uses[1].table = false;
    f.uses[1].place_beside = None;
    settle(&mut f);
    assert_eq!(f.same_part.on, std::slice::from_ref(&first));
    f.uses.remove(0);
    settle(&mut f);
    assert!(f.same_part.on.is_empty(), "{first} is gone");
}

/// The form of a setup with three vises: "Same part in" lists them by their offsets, a tick brings
/// the order up, and Save's parameters have both. Kept as pictures on request.
#[test]
fn the_form_lists_the_vises_by_their_offsets_and_a_tick_brings_the_order_up() {
    use solidcraft_engine::doc::manufacture::model::{Frame, WorkOffset};
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-same-part-form-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    crate::manufacture_workholding::tests::library_with_a_vise(&root);
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.preferences.cam_fixture_library = root.to_string_lossy().into_owned();
    h.app.run("document.units", json!({"units": "in"})).unwrap();
    h.app.run("solid.box", json!({"length": 4.0, "width": 3.0, "height": 1.0, "body_name": "Part"})).unwrap();
    let mut f = WorkholdingFields::default();
    crate::manufacture_workholding::refresh(&mut h.app, &mut f);
    f.uses.push(fresh_use(&h.app.session.doc, &f.library[0].clone(), &f));
    let held = crate::manufacture_workholding::workholding_param(&h.app.session.doc, &f).unwrap().unwrap();
    h.app.run("cam.setup.create", json!({"workholding": held})).unwrap();
    let setup = &mut std::sync::Arc::make_mut(&mut h.app.session.doc_mut().manufacture).setups[0];
    setup.workholding[0].offset = Some(WorkOffset::G54);
    for (id, number, x) in [("vise-2", 55, 200.0), ("vise-3", 56, 400.0)] {
        let mut u = setup.workholding[0].clone();
        u.id = id.into();
        u.at = Some(Frame { origin: [x, 0.0, -80.0], ..Frame::IDENTITY });
        u.offset = Some(WorkOffset::Standard { number });
        setup.workholding.push(u);
    }
    let setup = setup.id.clone();
    let program = h.app.run("cam.program", json!({})).unwrap()["program"].clone();
    let form = crate::manufacture_window::edit_setup(&mut h.app, &program, &setup).expect("the setup's form");
    crate::manufacture_window::open(&mut h.app);
    h.app.manufacture.as_mut().unwrap().form = Some(form);
    let ctx = crate::fonts::test_context();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 3600.0));
    // Kept with `ctx`: a later frame brings only the part of the font's picture that is new.
    let mut textures = Default::default();
    let mut paint = |h: &mut crate::scenario::Harness, name: &str| {
        let mut words = Vec::new();
        for last in [false, false, false, false, true] {
            let mut frame = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                ui.painter().rect_filled(screen, 0.0, solidcraft_theme::Tokens::get().panel);
                crate::manufacture_window::form_content(&mut h.app, ui);
            });
            crate::ui_kit::test_textures_update(&mut textures, &frame.textures_delta);
            frame.textures_delta.clear();
            if !last {
                continue;
            }
            for s in &frame.shapes {
                crate::test_support::each_shape(&s.shape, &mut |s| {
                    if let egui::Shape::Text(t) = s {
                        words.push(t.galley.text().to_string());
                    }
                });
            }
            if let Some(dir) = std::env::var_os("SOLIDCRAFT_SAME_PART_EVIDENCE") {
                let path = std::path::Path::new(&dir).join(format!("{name}.png"));
                crate::ui_kit::test_raster(&ctx, frame.shapes, frame.pixels_per_point, screen, &textures).save(path).unwrap();
            }
        }
        words
    };
    let words = paint(&mut h, "none-ticked");
    let has = |words: &[String], w: &str| words.iter().any(|t| t == w);
    assert!(has(&words, tr!("ui.cam.fix_same_part")), "{words:?}");
    for offset in ["G54", "G55", "G56"] {
        assert!(has(&words, offset), "{offset}: {words:?}");
    }
    assert!(!has(&words, tr!("ui.cam.fix_run_order")), "one vise has no order: {words:?}");
    let Some(crate::manufacture_window::Form::Setup(form)) = h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) else { panic!("the form") };
    form.workholding.same_part.on = vec!["vise-2".into(), "vise-3".into()];
    let words = paint(&mut h, "all-ticked");
    assert!(has(&words, tr!("ui.cam.fix_run_order")) && has(&words, tr!("ui.cam.fix_by_part")), "{words:?}");
    let Some(crate::manufacture_window::Form::Setup(form)) = h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else { panic!("the form") };
    let sent = crate::manufacture_window::setup_params(&h.app.session.doc, form).unwrap();
    assert_eq!(sent["run_on"], json!(["vise-2", "vise-3"]));
    h.app.run("cam.setup.update", sent).unwrap();
    assert_eq!(h.app.session.doc.manufacture.setups[0].runs().len(), 3);
    let _ = std::fs::remove_dir_all(&root);
}
