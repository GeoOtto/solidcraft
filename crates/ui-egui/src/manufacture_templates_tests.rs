//! Setup templates in the form: From Template opens the form filled, a machine's first template
//! starts a plain New Setup on it, and Save as Template writes the setup's choices.

use serde_json::{Value, json};

use super::*;
use crate::manufacture_window::{Form, RowAction, setup_params};
use crate::scenario::Harness;

/// A library folder with two templates: UMC-500 A (a box 5 mm around the part, the part on its
/// side with the tool along the design's -Y, G55) and VF-2SS B (as set).
fn folder(name: &str) -> std::path::PathBuf {
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-templates-form-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("templates")).unwrap();
    let a = json!({
        "id": "umc-500-a", "name": "A", "machine": "umc-500",
        "stock": {"kind": "box", "min": [0, 0, 0], "max": [1, 1, 1]},
        "stock_rule": {"kind": "relative_box", "side": 5, "top": 1, "bottom": 0},
        "z_axis": [0, -1, 0], "x_axis": [1, 0, 0],
        "offset": {"kind": "standard", "number": 55},
    });
    std::fs::write(root.join("templates/umc-500-a.json"), a.to_string()).unwrap();
    let b = json!({"id": "vf-2ss-b", "name": "B", "machine": "vf-2ss"});
    std::fs::write(root.join("templates/vf-2ss-b.json"), b.to_string()).unwrap();
    root
}

fn harness(root: &std::path::Path) -> Harness {
    let mut h = Harness::new();
    h.app.home.open = false;
    // The form's numbers are checked in mm, which the shop's build doesn't start in.
    h.app.preferences.default_units = "mm".into();
    h.app.preferences.cam_fixture_library = root.to_string_lossy().into_owned();
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    h
}

fn setup_form(h: &Harness) -> SetupForm {
    match h.app.manufacture.as_ref().and_then(|w| w.form.clone()) {
        Some(Form::Setup(f)) => *f,
        other => panic!("a setup form: {other:?}"),
    }
}

#[test]
fn from_template_opens_the_setup_form_filled_in() {
    let root = folder("from");
    let mut h = harness(&root);
    h.app.start("cam.setup.from_template");
    h.frames(2);
    let f = setup_form(&h);
    assert_eq!(f.template.list.iter().map(|(id, _, _)| id.as_str()).collect::<Vec<_>>(), ["umc-500-a", "vf-2ss-b"]);
    assert_eq!(f.template.pick, 1, "the first template is picked");
    assert_eq!(f.offset, "G55");
    // Neither the program nor the shop has a "umc-500": said, and the form stays on No machine.
    assert!(f.template.notes.iter().any(|n| n.contains("umc-500")), "{:?}", f.template.notes);
    assert_eq!(f.machine.as_deref(), Some(""));
    assert_eq!(setup_params(&h.app.session.doc, &f).unwrap()["machine"], "", "no machine guessed");
    let f = crate::manufacture_window::SetupForm { machine: Some("haas-umc-750".into()), ..f };
    let p = setup_params(&h.app.session.doc, &f).unwrap();
    assert_eq!(p["stock_around"]["side"], 5.0, "{p}");
    assert_eq!(p["wcs"]["z_axis"], json!([0.0, -1.0, 0.0]), "{p}");
    assert_eq!(p["wcs"]["offset"], json!({"kind": "standard", "number": 55}), "{p}");
    assert_eq!(p["machine"], "haas-umc-750", "{p}");
    // Nor is the machine that was picked before kept: the template is not for that one.
    let mut picked = f.clone();
    crate::manufacture_templates::fill(&mut h.app, &mut picked, "umc-500-a").unwrap();
    assert_eq!(picked.machine.as_deref(), Some(""));
    // Nothing is made until Save.
    assert!(h.app.session.doc.manufacture.setups.is_empty());
    h.app.run("cam.setup.create", p).unwrap();
    assert_eq!(h.app.session.doc.manufacture.setups[0].wcs.z_axis, [0.0, -1.0, 0.0]);
}

#[test]
fn a_new_setup_on_a_machine_starts_from_its_first_template() {
    let root = folder("machine");
    let mut h = harness(&root);
    h.app.start("cam.setup.create");
    h.frames(1);
    // A plain New Setup with no machine starts blank.
    assert_eq!(setup_form(&h).template.pick, 0);
    let mut f = setup_form(&h);
    f.machine = Some("vf-2ss".into());
    f.template = TemplateChoice::starting(Start::MachineFirst);
    refresh(&mut h.app, &mut f);
    assert_eq!(f.template.pick, 2, "VF-2SS B");
    // Picking None again leaves the form as it is; picking another template fills it.
    f.template.pick = 1;
    apply(&mut h.app, &mut f);
    assert_eq!(f.offset, "G55");
}

#[test]
fn save_as_template_writes_the_setups_choices() {
    let root = folder("save");
    let mut h = harness(&root);
    let setup =
        h.app.run("cam.setup.create", json!({"stock_around": {"side": 2, "top": 1, "bottom": 0}})).unwrap()["setup"].as_str().unwrap().to_string();
    h.app.start("cam.program");
    h.frames(1);
    let program = h.app.session.execute("cam.program", &json!({})).unwrap()["program"].clone();
    let mut w = h.app.manufacture.take().unwrap();
    let mut run: Option<(&'static str, Value)> = None;
    crate::manufacture_window::row_action(&mut h.app, &program, &mut w, RowAction::SaveTemplate(setup.clone()), &mut run);
    let Some(Form::SaveTemplate(mut f)) = w.form.clone() else { panic!("Save as Template opens its form") };
    assert_eq!(f.name, h.app.session.doc.manufacture.setups[0].name, "it starts with the setup's name");
    f.name = "VF-2SS C".into();
    let p = save_params(&h.app, &f).unwrap();
    let answer = h.app.run("cam.setup.save_template", p).unwrap();
    assert_eq!(answer["template"], "vf-2ss-c");
    let written: Value = serde_json::from_str(&std::fs::read_to_string(root.join("templates/vf-2ss-c.json")).unwrap()).unwrap();
    assert_eq!(written["stock_rule"]["side"], 2.0);
    // A blank name or no folder says why.
    f.name.clear();
    assert!(save_params(&h.app, &f).is_err());
    h.app.preferences.cam_fixture_library.clear();
    f.name = "x".into();
    assert!(save_params(&h.app, &f).is_err());
}

/// A template keeps the library's fixture, so a plate changed in the design is named before saving.
#[test]
fn save_as_template_names_a_plate_that_was_changed_in_the_design() {
    let root = folder("changed-plate");
    let mut h = harness(&root);
    let made = h
        .app
        .run("cam.fixtures.new_plate", json!({"folder": root.to_string_lossy(), "name": "Ring plate", "length": 200, "width": 150, "thickness": 40}))
        .unwrap();
    let at = json!({"origin": [0, 0, -100], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]});
    let plate = json!({"id": "plate", "def": made["fixture"], "config": {"name": ""}, "at": at});
    let setup = h.app.run("cam.setup.create", json!({"workholding": [plate]})).unwrap()["setup"].as_str().unwrap().to_string();
    assert!(changed_in_design(&h.app, &setup).is_empty());
    let piece = h.app.session.doc.manufacture.setup(&setup).unwrap().workholding[0].piece.clone().unwrap();
    let body = piece_state(&h.app, &piece).1.remove(0);
    let low = h.app.session.world_state().unwrap().body(&body).unwrap().body.exact_bounds().unwrap().min;
    h.app.run("component.activate", json!({"component": piece.component})).unwrap();
    let corner = json!({"length": 20, "width": 20, "height": 20, "corner": [low.x, low.y, low.z], "operation": "cut", "targets": [body]});
    h.app.run("solid.box", corner).unwrap();
    assert_eq!(changed_in_design(&h.app, &setup), ["Ring plate"]);
    h.app.run("edit.undo", json!({})).unwrap();
    assert!(changed_in_design(&h.app, &setup).is_empty(), "undone, it is the library's again");
}

/// George (2026-12-07): each VF-2SS vise has its own work offset and its zero is the fixed jaw
/// face, the vise bed and the center. A template that holds that fills the form's zero picks.
#[test]
fn a_template_fills_the_zero_on_its_vises_named_places() {
    let root = folder("zero");
    std::fs::write(root.join("vise.step"), b"vise model").unwrap();
    let mut h = harness(&root);
    let seat = [0.0, 0.0, 50.0];
    let frame = |z: [i32; 3], x: [i32; 3]| json!({"origin": seat, "x_axis": x, "z_axis": z});
    let vise = json!({
        "id": "vise", "name": "6 in vise", "kind": "vise", "source": "test",
        "model": {"path": "vise.step", "sha256": ""},
        "parts": [
            {"name": "body", "bodies": ["Body"], "role": "base"},
            {"name": "fixed", "bodies": ["Fixed"], "role": "fixed_jaw"},
            {"name": "moving", "bodies": ["Moving"], "role": "moving_jaw"},
        ],
        "slide": {"axis": [0, 1, 0], "model_opening": 50, "open_max": 200},
        "seat": {"frame": frame([0, 0, 1], [1, 0, 0]), "jaw_height": 40},
        "min_grip": 5,
        "datums": [
            {"id": "fixed-jaw", "name": "Fixed jaw face", "kind": "plane", "frame": frame([0, 1, 0], [1, 0, 0])},
            {"id": "bed", "name": "Vise bed (under the parallels)", "kind": "plane", "frame": frame([0, 0, 1], [1, 0, 0])},
            {"id": "center", "name": "Center of the jaws", "kind": "plane", "frame": frame([1, 0, 0], [0, 1, 0])},
        ],
    });
    h.app.run("cam.fixtures.add", json!({"folder": root.to_string_lossy(), "fixture": vise})).unwrap();
    let datum = |d: &str| json!({"on": "datum", "fixture": "vise", "datum": d});
    let picks = json!([datum("fixed-jaw"), datum("bed"), datum("center")]);
    let b = json!({
        "id": "vf-2ss-b", "name": "B", "machine": "vf-2ss",
        "offset": {"kind": "standard", "number": 56},
        "workholding": [{"fixture": "vise", "config": {}}],
        "zero_from": picks,
    });
    std::fs::write(root.join("templates/vf-2ss-b.json"), b.to_string()).unwrap();
    let any = json!({"id": "any", "name": "Any", "workholding": [{"fixture": "vise", "config": {}}]});
    std::fs::write(root.join("templates/any.json"), any.to_string()).unwrap();
    h.app.start("cam.setup.from_template");
    h.frames(2);
    let mut f = setup_form(&h);
    crate::manufacture_templates::fill(&mut h.app, &mut f, "vf-2ss-b").unwrap();
    assert_eq!(f.offset, "G56");
    assert_eq!(f.place.origin, crate::manufacture_setup::Origin::Picks(picks.as_array().unwrap().clone()));

    // The same as what usually stands on that machine: its fixtures, zero and offset alone.
    h.app.start("cam.setup.create");
    h.frames(2);
    let mut usual = setup_form(&h);
    let mut offered = usual.template.usual.clone();
    offered.sort();
    let row = |id: &str, name: &str, on: &str| (id.to_string(), name.to_string(), on.to_string());
    assert_eq!(offered, [row("any", "Any", ""), row("vf-2ss-b", "B", "vf-2ss")], "one with no fixture is not offered");
    let was = usual.clone();
    take_usual(&mut h.app, &mut usual, "vf-2ss-b").unwrap();
    assert_eq!((usual.workholding.uses.len(), usual.offset.as_str(), &usual.place.origin), (1, "G56", &f.place.origin));
    assert_eq!((&usual.stock, &usual.machine, &usual.place.z), (&was.stock, &was.machine, &was.place.z), "nothing else changes");
    // Pressed in the form on that machine; with a fixture in, it is not offered any more.
    if let Some(Form::Setup(open)) = h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
        open.machine = Some("vf-2ss".into());
    }
    // Tall enough for the whole form: a press on a button scrolled away goes nowhere.
    h.call("ui.resize", json!({"width": 1600, "height": 3000}));
    h.frames(5);
    assert!(crate::scenario::rect_of("cam:usual-fixtures:any").is_some(), "one that names no machine is offered on every one");
    h.step(&json!({"click": {"handle": "cam:usual-fixtures:vf-2ss-b"}})).unwrap();
    h.frames(3);
    assert_eq!(setup_form(&h).workholding.uses.len(), 1);
    assert!(crate::scenario::rect_of("cam:usual-fixtures:vf-2ss-b").is_none());

    // Picks that pin no point yet: the setup is drawn with its fixtures where it was, so nothing
    // says they are missing. Fixtures that can't be placed say why.
    let bad = crate::manufacture_setup::Origin::Picks(vec![datum("no-such-place")]);
    let mut shown = SetupForm { place: crate::manufacture_setup::Placement { origin: bad, ..f.place.clone() }, ..f.clone() };
    crate::manufacture_window::refresh_preview(&h.app, &mut shown, None);
    let drawn = |f: &SetupForm| f.preview.as_ref().is_some_and(|(_, made)| made.as_ref().is_some_and(|p| p.made.is_some()));
    assert!(drawn(&shown));
    assert_eq!(shown.workholding.build.not_drawn, None);
    shown.workholding.uses[0].on = Some("no-such-fixture".into());
    crate::manufacture_window::refresh_preview(&h.app, &mut shown, None);
    assert!(!drawn(&shown) && shown.workholding.build.not_drawn.is_some());
    let f = crate::manufacture_window::SetupForm { machine: Some("haas-umc-750".into()), ..f };
    let p = setup_params(&h.app.session.doc, &f).unwrap();
    assert_eq!(p["wcs"]["origin_at"], json!({"at": "picks", "picks": picks}), "{p}");
    h.app.run("cam.setup.create", p).unwrap();
    assert_eq!(h.app.session.doc.manufacture.setups[0].zero_from.as_ref().map(Vec::len), Some(3));
}

/// George's PC, 2026-12-23: with no folder in Preferences the forms read the shop's own library, but
/// Generate was given none, so toolpaths were not kept off the vise. Every reader takes one folder.
#[test]
fn with_no_folder_set_everything_reads_the_shops_own_library() {
    use crate::manufacture_fixture_view::TEST_SHOP;
    let root = folder("shop");
    let shop = root.to_string_lossy().into_owned();
    let mut h = harness(&root);
    h.app.preferences.cam_fixture_library.clear();
    TEST_SHOP.with(|s| *s.borrow_mut() = Some(shop.clone()));
    h.app.start("cam.setup.from_template");
    h.frames(2);
    let mut f = setup_form(&h);
    assert_eq!((f.workholding.folder.as_str(), f.template.list.len()), (shop.as_str(), 2));
    fill(&mut h.app, &mut f, "umc-500-a").unwrap();
    assert_eq!(f.offset, "G55");
    let save = SaveTemplateForm { name: "C".into(), ..SaveTemplateForm::default() };
    assert_eq!(save_params(&h.app, &save).unwrap()["folder"], shop.as_str());
    // What Generate, Simulate and Post read.
    h.app.run("cam.program", json!({})).unwrap();
    assert_eq!(h.app.session.cam_fixture_folder.as_deref(), Some(shop.as_str()));
    // A folder in Preferences wins, and a shop without the drive has none.
    h.app.preferences.cam_fixture_library = "/another/library".into();
    h.app.run("cam.program", json!({})).unwrap();
    assert_eq!(h.app.session.cam_fixture_folder.as_deref(), Some("/another/library"));
    h.app.preferences.cam_fixture_library.clear();
    TEST_SHOP.with(|s| *s.borrow_mut() = None);
    h.app.run("cam.program", json!({})).unwrap();
    assert_eq!(h.app.session.cam_fixture_folder, None);
    // Live toolpaths copy the session with no command run: a frame of the window hands it over too.
    // Spaces alone are no folder.
    h.app.preferences.cam_fixture_library = "  ".into();
    TEST_SHOP.with(|s| *s.borrow_mut() = Some(shop.clone()));
    h.frames(1);
    assert_eq!(h.app.session.cam_fixture_folder.as_deref(), Some(shop.as_str()));
    TEST_SHOP.with(|s| *s.borrow_mut() = None);
}

/// A template's stock of fixed sizes stood somewhere on its own job. On this one the form says how
/// far off the middle of the part it goes, not where it stood there.
#[test]
fn a_templates_fixed_stock_is_placed_by_this_part() {
    let root = folder("fixed");
    let t = json!({
        "id": "a-fixed", "name": "Fixed",
        "stock": {"kind": "box", "min": [500, 500, -30], "max": [600, 560, 0]},
        "off_center": [6.0, 0.0],
    });
    std::fs::write(root.join("templates/a-fixed.json"), t.to_string()).unwrap();
    let mut h = harness(&root);
    h.app.start("cam.setup.create");
    h.frames(2);
    let mut f = setup_form(&h);
    fill(&mut h.app, &mut f, "a-fixed").unwrap();
    assert!(f.stock.stands.is_none());
    let p = setup_params(&h.app.session.doc, &f).unwrap();
    assert_eq!(p["stock_fixed"]["off_center"], json!([6.0, 0.0]), "{p}");
    assert_eq!(p["stock_fixed"]["top"].as_f64().unwrap_or(0.0), 0.0, "{p}");
}

#[test]
fn folders_that_cannot_be_reached_are_said_in_one_line_in_shop_words() {
    let root = folder("away");
    crate::i18n::install();
    let away = crate::manufacture_shop_folder::away();
    let gone = |name: &str| root.join(name).to_string_lossy().into_owned();
    // The tools and materials in one folder, the fixtures and templates in it too or in another.
    for (tools, fixtures) in [("gone", "gone"), ("gone", "gone too")] {
        let mut h = harness(&root);
        (h.app.preferences.cam_tool_library, h.app.preferences.cam_fixture_library) = (gone(tools), gone(fixtures));
        h.app.start("cam.setup.create");
        // The materials are read beside the window.
        for _ in 0..200 {
            h.frames(1);
            if setup_form(&h).material.note.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        h.frames(2);
        let f = setup_form(&h);
        let mut folders = vec![gone(tools), gone(fixtures)];
        folders.dedup();
        assert_eq!(crate::manufacture_shop_folder::out_of_reach(&f), folders);
        assert_eq!([&f.material.note, &f.template.notes.first().cloned(), &f.workholding.library_note], [&Some(away.clone()); 3]);
        // A line of text is there as itself and as its run of letters.
        let mut said = h.widgets(&away);
        said.dedup();
        assert_eq!(said.len(), 1, "said once: {said:?}");
    }
    // With the library there nothing is said.
    let mut h = harness(&root);
    h.app.start("cam.setup.create");
    h.frames(3);
    assert!(crate::manufacture_shop_folder::out_of_reach(&setup_form(&h)).is_empty() && h.widgets(&away).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}
