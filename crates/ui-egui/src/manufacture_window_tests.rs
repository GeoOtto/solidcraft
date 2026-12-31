//! The Manufacture window: its forms build the `cam.*` commands' parameters in the design's unit,
//! and the ribbon opens it.

use serde_json::{Value, json};

use super::*;
use crate::scenario::Harness;

fn inch_doc() -> solidcraft_engine::doc::Document {
    solidcraft_engine::doc::Document { units: "in".into(), ..Default::default() }
}

#[test]
fn a_setup_form_sends_its_stock_growth_in_millimetres() {
    let f = SetupForm {
        name: "Vise".into(),
        op_number: "20".into(),
        offset: "55".into(),
        stock: crate::manufacture_stock::StockFields { side: "0.1".into(), top: "0.05".into(), bottom: "".into(), ..Default::default() },
        place: crate::manufacture_setup::Placement { part: vec!["Part".into()], ..Default::default() },
        workholding: Default::default(),
        refit: false,
        editing: None,
        material: Default::default(),
        ..Default::default()
    };
    let p = setup_params(&inch_doc(), &f).unwrap();
    assert_eq!(p["name"], "Vise");
    assert_eq!(p["op_number"], json!(20));
    assert_eq!(p["wcs"]["offset"], json!({"kind": "standard", "number": 55}));
    assert_eq!(parse_offset("G154 P3"), Some(json!({"kind": "extended", "p": 3})));
    assert_eq!(parse_offset("p12"), Some(json!({"kind": "extended", "p": 12})));
    assert_eq!(parse_offset("G59"), Some(json!({"kind": "standard", "number": 59})));
    assert_eq!(parse_offset("60"), None);
    assert_eq!(parse_offset("P0"), None);
    let close = |v: &Value, mm: f64| (v.as_f64().unwrap() - mm).abs() < 1e-9;
    assert!(close(&p["stock_around"]["side"], 2.54), "{p}");
    assert!(close(&p["stock_around"]["top"], 1.27), "{p}");
    assert!(close(&p["stock_around"]["bottom"], 0.0), "{p}");
    assert_eq!(p["stock_around"]["shape"], "box");
    let bad = SetupForm { offset: "G60".into(), ..f.clone() };
    assert!(setup_params(&inch_doc(), &bad).is_err());
    let bad = SetupForm { op_number: "twenty".into(), ..f };
    assert!(setup_params(&inch_doc(), &bad).is_err());
}

#[test]
fn the_ribbon_opens_the_window_and_its_forms_make_the_program() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    h.app.start("cam.setup.create");
    h.frames(2);
    let w = h.app.manufacture.as_ref().expect("New Setup opens the window");
    let Some(Form::Setup(f)) = w.form.clone() else { panic!("on a new setup's form") };
    // A new program's first setup asks for a machine (no silent default); the shop's are listed,
    // the UMC-750 first.
    assert_eq!(f.machine, None);
    assert!(f.machines.len() >= 2 && f.machines[0].1 == "Haas UMC-750", "{:?}", f.machines);
    assert!(setup_params(&h.app.session.doc, &f).is_err(), "Save refuses until a machine is picked");
    let f = SetupForm { machine: Some("haas-umc-750".into()), ..*f };
    let params = setup_params(&h.app.session.doc, &f).unwrap();
    h.app.run("cam.setup.create", params).unwrap();
    assert_eq!(h.app.session.doc.manufacture.setups.len(), 1);
    assert_eq!(h.app.session.doc.manufacture.setups[0].name, "OP50", "the main machining op");
    assert_eq!(h.app.session.doc.manufacture.setups[0].machine.as_deref(), Some("haas-umc-750"));
    // The next new setup starts on that machine.
    h.app.start("cam.setup.create");
    h.frames(2);
    let Some(Form::Setup(next)) = h.app.manufacture.as_ref().and_then(|w| w.form.clone()) else { panic!("a second setup form") };
    assert_eq!(next.machine.as_deref(), Some("haas-umc-750"));
    h.app.manufacture.as_mut().unwrap().form = None;
    // Its tree row names the machine.
    let prog = program(&mut h.app);
    assert!(setup_line(&prog, &prog["setups"][0]).ends_with(" · Haas UMC-750"), "{}", setup_line(&prog, &prog["setups"][0]));
    // A new setup's zero is on top of the stock at its front-left corner: the stock box runs
    // from 0 up in X and Y and down from 0 in Z.
    let setup = &h.app.session.doc.manufacture.setups[0];
    let solidcraft_engine::doc::manufacture::model::Stock::Box { min, max, .. } = &setup.stock else { panic!("{:?}", setup.stock) };
    assert!(min[0].abs() < 1e-9 && min[1].abs() < 1e-9 && max[2].abs() < 1e-9, "{min:?} {max:?}");
    assert!(setup.wcs.origin[2] >= 20.0, "{:?}", setup.wcs.origin);
    // Undo takes the setup away and the window lets go of it.
    h.app.manufacture.as_mut().unwrap().pick = Some(Pick::Setup(h.app.session.doc.manufacture.setups[0].id.clone()));
    h.app.run("edit.undo", json!({})).unwrap();
    h.frames(2);
    assert!(h.app.session.doc.manufacture.setups.is_empty());
    assert_eq!(h.app.manufacture.as_ref().unwrap().pick, None);
}

#[test]
fn the_manufacture_tab_docks_the_tree_and_its_rows_act_from_their_menus() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    assert!(!panel_available(&h.app));
    h.app.ui.tab = TAB.into();
    h.frames(2);
    assert!(panel_available(&h.app), "entering the tab docks the Manufacture panel");
    assert!(replaces_browser(&h.app), "the program tree stands in the Browser's place");
    // Neither the tree nor the form pops out to a window of its own: a pop-out lost them (George).
    let registry = h.app.panel_runtime().unwrap().layout().registry();
    for kind in ["solidcraft.manufacture", "solidcraft.manufacture_form", "solidcraft.print_callouts"] {
        let spec = registry.get(&solidcraft_engine::panels::PanelKind::new(kind).unwrap()).unwrap();
        assert!(!spec.features.popout && !spec.allowed_zones.contains(&solidcraft_engine::panels::Zone::Window), "{kind}");
    }
    // A form opens in its own docked panel, and closing that panel cancels it.
    h.app.start("cam.setup.create");
    h.frames(2);
    assert!(form_open(&h.app));
    assert_eq!(form_title(&h.app), tr!("cmd.cam.setup.create"));
    close_form(&mut h.app);
    assert!(!form_open(&h.app));
    // Back on the design tabs the Browser is back.
    h.app.ui.tab = "MODEL".into();
    h.frames(1);
    assert!(!replaces_browser(&h.app));
    h.app.ui.tab = TAB.into();
    h.frames(1);
    // Without a setup or a tool, New Operation says why instead of opening a form.
    h.app.start("cam.operation.create");
    h.frames(1);
    let w = h.app.manufacture.as_ref().unwrap();
    assert!(w.form.is_none() && w.error.as_deref() == Some(tr!("ui.cam.no_setup")), "{:?}", w.error);
    // A setup's menu edits it, starts an operation in it, saves it as a template, or deletes it.
    let s = h.app.run("cam.setup.create", json!({})).unwrap()["setup"].as_str().unwrap().to_string();
    let menu = setup_menu(&s);
    assert_eq!(
        menu.iter().map(|(i, _)| i.id.as_str()).collect::<Vec<_>>(),
        ["cam:edit", "cam:new_operation", "cam:new_manual", "cam:generate", "cam:simulate", "cam:save_template", "cam:delete"]
    );
    // Manual NC from a setup's menu lands at the end of the setup.
    assert_eq!(menu[2].1, RowAction::NewManual { setup: s.clone(), after: None });
    assert_eq!(menu[3].1, RowAction::Run(crate::manufacture_toolpath_view::GENERATE_COMMAND, json!({ "setup": s })));
    assert_eq!(menu[4].1, RowAction::Simulate { setup: s.clone(), operation: None });
    assert_eq!(menu[5].1, RowAction::SaveTemplate(s.clone()));
    assert_eq!(menu[6].1, RowAction::Run("cam.setup.delete", json!({ "setup": s })));
    // The menu's Delete runs as a command, so one undo brings the setup back (Bench Ben).
    let RowAction::Run(id, params) = menu[6].1.clone() else { panic!("Delete runs a command") };
    h.app.run(id, params).unwrap();
    assert!(h.app.session.doc.manufacture.setups.is_empty());
    h.app.run("edit.undo", json!({})).unwrap();
    assert_eq!(h.app.session.doc.manufacture.setups.len(), 1);
    assert_eq!(h.app.session.doc.manufacture.setups[0].id, s);
    // An operation's menu moves it only where it can go.
    let first = operation_menu("op-1", "s1", false, &["op-1", "op-2"]);
    let ids: Vec<&str> = first.iter().map(|(i, _)| i.id.as_str()).collect();
    assert_eq!(ids, ["cam:edit", "cam:generate", "cam:simulate", "cam:new_manual", "cam:suppress", "cam:move_down", "cam:delete"]);
    assert_eq!(first[1].1, RowAction::Run(crate::manufacture_toolpath_view::GENERATE_COMMAND, json!({ "operation": "op-1" })));
    // Simulate on an operation plays its setup from that operation (George: right click and simulate).
    assert_eq!(first[2].1, RowAction::Simulate { setup: "s1".into(), operation: Some("op-1".into()) });
    // Manual NC lands right after the operation it was asked from.
    assert_eq!(first[3].1, RowAction::NewManual { setup: "s1".into(), after: Some("op-1".into()) });
    assert_eq!(first[5].1, RowAction::Run("cam.operation.move", json!({ "operation": "op-1" })));
    let last = operation_menu("op-2", "s1", true, &["op-1", "op-2"]);
    assert_eq!(last[4].1, RowAction::Run("cam.operation.update", json!({ "operation": "op-2", "suppressed": false })));
    assert_eq!(last[5].1, RowAction::Run("cam.operation.move", json!({ "operation": "op-2", "before": "op-1" })));
    // Edit from the menu (or a double-click) opens the setup's form in the dialog card.
    let program = program(&mut h.app);
    let mut w = h.app.manufacture.take().unwrap();
    let mut run = None;
    row_action(&mut h.app, &program, &mut w, RowAction::EditSetup(s.clone()), &mut run);
    assert!(matches!(&w.form, Some(Form::Setup(f)) if f.editing.as_deref() == Some(s.as_str())));
    h.app.manufacture = Some(w);
    // Leaving the tab and closing the panel lets it go.
    set_panel_visible(&mut h.app, false);
    assert!(!panel_available(&h.app));
}

#[test]
fn each_stock_type_sends_its_own_parameter_in_millimetres() {
    use crate::manufacture_stock::{STOCK_TYPES, StockFields, StockType, edit_fields, stock_param};
    let doc = inch_doc();
    let at = |t: StockType| STOCK_TYPES.iter().position(|(x, _)| *x == t).unwrap();
    let close = |v: &Value, mm: f64| (v.as_f64().unwrap_or(f64::NAN) - mm).abs() < 1e-9;
    let f = |t: StockType| StockFields {
        kind: at(t),
        side: "0.1".into(),
        round_to: "0.5".into(),
        size: ["2".into(), "1".into(), "1".into()],
        diameter: "3".into(),
        length: "2".into(),
        inner_diameter: "1".into(),
        fixed_top: "0.05".into(),
        bodies: vec!["Part".into(), "Casting".into()],
        picked: vec!["Casting".into()],
        setups: vec![("setup-1".into(), "OP10".into())],
        ..Default::default()
    };
    let (k, p) = stock_param(&doc, &f(StockType::RelativeTube)).unwrap().unwrap();
    assert_eq!(k, "stock_around");
    assert_eq!(p["shape"], "tube");
    assert!(close(&p["side"], 2.54) && close(&p["round_to"], 12.7) && close(&p["inner_diameter"], 25.4), "{p}");
    let (k, p) = stock_param(&doc, &f(StockType::FixedBox)).unwrap().unwrap();
    assert_eq!(k, "stock_fixed");
    assert!(close(&p["size"][0], 50.8) && close(&p["top"], 1.27) && p.get("diameter").is_none(), "{p}");
    let (_, p) = stock_param(&doc, &f(StockType::FixedCylinder)).unwrap().unwrap();
    assert!(close(&p["diameter"], 76.2) && close(&p["length"], 50.8) && p.get("inner_diameter").is_none(), "{p}");
    assert_eq!(stock_param(&doc, &f(StockType::Body)).unwrap().unwrap(), ("stock".into(), json!({"kind": "body", "body": "Casting"})));
    assert_eq!(stock_param(&doc, &f(StockType::FromSetup)).unwrap().unwrap().1, json!({"kind": "from_setup", "setup": "setup-1"}));
    let no_inner = StockFields { inner_diameter: "".into(), ..f(StockType::FixedTube) };
    assert!(stock_param(&doc, &no_inner).is_err());
    let no_body = StockFields { picked: Vec::new(), ..f(StockType::Body) };
    assert!(stock_param(&doc, &no_body).is_err());
    // An edit shows the stock as it was made and sends nothing until it is changed.
    let setup = json!({
        "id": "setup-2",
        "stock": {"kind": "cylinder", "center": [0, 0, 0], "radius": 25.4, "z_min": -1.0, "z_max": 49.8},
        "stock_rule": {"kind": "relative_cylinder", "side": 2.54, "top": 0.0, "bottom": 0.0}
    });
    let mut e = edit_fields(&doc, &setup, vec![], vec![]);
    assert_eq!(e.stock_type(), StockType::RelativeCylinder);
    assert_eq!(stock_param(&doc, &e).unwrap(), None);
    e.side = "0.2".into();
    assert!(close(&stock_param(&doc, &e).unwrap().unwrap().1["side"], 5.08));
    let fixed = json!({"id": "s", "stock": {"kind": "box", "min": [0, 0, 0], "max": [50.8, 25.4, 25.4]}});
    let e = edit_fields(&doc, &fixed, vec![], vec![]);
    assert_eq!(e.stock_type(), StockType::FixedBox);
    assert_eq!(e.size[0], length_input::shown(&doc, 50.8));
    assert_eq!(stock_param(&doc, &e).unwrap(), None);
    // A dovetail blank is a box with a tenon: lengths in mm, the angle in radians, along X or Y.
    let dove =
        |t: StockType| StockFields { tenon_width: "0.5".into(), tenon_height: "0.25".into(), tenon_angle: "10 deg".into(), tenon_along: 1, ..f(t) };
    let (k, p) = stock_param(&doc, &dove(StockType::FixedDovetail)).unwrap().unwrap();
    assert_eq!(k, "stock_fixed");
    assert_eq!(p["shape"], "box");
    assert!(close(&p["size"][0], 50.8) && close(&p["tenon"]["width"], 12.7) && close(&p["tenon"]["height"], 6.35), "{p}");
    assert!(close(&p["tenon"]["angle"], 10f64.to_radians()) && p["tenon"]["along"] == "y", "{p}");
    let (k, p) = stock_param(&doc, &dove(StockType::RelativeDovetail)).unwrap().unwrap();
    assert_eq!(k, "stock_around");
    assert!(p["tenon"].is_object() && p["shape"] == "box", "{p}");
    assert!(stock_param(&doc, &f(StockType::FixedBox)).unwrap().unwrap().1.get("tenon").is_none());
    assert!(stock_param(&doc, &StockFields { tenon_width: "".into(), ..dove(StockType::FixedDovetail) }).is_err());
    let blank = json!({"id": "s", "stock": {"kind": "box", "min": [0, 0, 0], "max": [50.8, 25.4, 25.4],
        "tenon": {"width": 12.7, "height": 6.35, "angle": 10f64.to_radians(), "along": "y"}}});
    let e = edit_fields(&doc, &blank, vec![], vec![]);
    assert_eq!(e.stock_type(), StockType::FixedDovetail);
    assert_eq!((e.tenon_along, e.tenon_angle.as_str()), (1, "10 deg"));
    assert_eq!(stock_param(&doc, &e).unwrap(), None);
    // A new dovetail blank starts at the shop's tenon: 0.080" high, 45 degree flanks; only the
    // width is typed.
    let fresh = crate::manufacture_stock::new_fields(&doc, vec![], vec![]);
    let typed = StockFields { kind: at(StockType::FixedDovetail), size: ["2".into(), "1".into(), "1".into()], tenon_width: "0.5".into(), ..fresh };
    let (_, p) = stock_param(&doc, &typed).unwrap().unwrap();
    assert!(close(&p["tenon"]["height"], 2.032) && close(&p["tenon"]["angle"], 45f64.to_radians()) && p["tenon"]["along"] == "x", "{p}");
}

/// A saw cut typed in the earlier setup's WCS goes to the model as a plane in design
/// coordinates, comes back as the same words when the setup is edited, and a flip keeps the
/// other side; a face cut needs one flat face selected.
#[test]
fn saw_cuts_on_a_stock_from_an_earlier_setup() {
    use crate::manufacture_stock::{STOCK_TYPES, StockFields, StockType, add_cut, edit_fields, read_cuts, stock_param};
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    let made = h.app.run("cam.setup.create", json!({})).unwrap();
    let first = made["setup"].as_str().unwrap().to_string();
    let kind = STOCK_TYPES.iter().position(|(t, _)| *t == StockType::FromSetup).unwrap();
    let mut f = StockFields { kind, setups: vec![(first.clone(), "OP10".into())], cut_at: "12".into(), ..Default::default() };
    add_cut(&mut h.app, &mut f, false);
    assert_eq!(f.cut_error, None);
    assert_eq!(f.cuts.len(), 1);
    let read = f.cuts[0].read.unwrap();
    assert_eq!((read.0, read.2), (0, false));
    let at = read.1;
    f.cuts[0].note = "band saw, leave 0.050".into();
    let (_, p) = stock_param(&h.app.session.doc, &f).unwrap().unwrap();
    assert_eq!(p["kind"], "from_setup");
    let cut = &p["cuts"][0];
    assert_eq!(cut["note"], "band saw, leave 0.050");
    let normal: Vec<f64> = cut["normal"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    let wcs_x = h.app.session.doc.manufacture.setups[0].wcs.x_axis;
    assert!(normal.iter().zip(wcs_x).all(|(a, b)| (a - b).abs() < 1e-9), "the offcut is on the + side: {p}");
    // The engine takes it, and an edit shows the cut as it was typed.
    let second = h.app.run("cam.setup.create", json!({"stock": p})).unwrap();
    let id = second["setup"].as_str().unwrap();
    let stored = serde_json::to_value(h.app.session.doc.manufacture.setup(id).unwrap()).unwrap();
    let mut e = edit_fields(&h.app.session.doc, &stored, vec![], vec![(first.clone(), "OP10".into())]);
    assert_eq!(e.cuts.len(), 1);
    assert_eq!(e.cuts[0].read, None, "not read in the WCS until the form shows it");
    read_cuts(&mut h.app, &mut e, &first);
    let back = e.cuts[0].read.unwrap();
    assert_eq!((back.0, back.2), (0, false));
    assert!((back.1 - at).abs() < 1e-9);
    assert_eq!(stock_param(&h.app.session.doc, &e).unwrap(), None, "nothing changed");
    // Flipping keeps the other side; removing sends no cuts.
    e.cuts[0].normal = e.cuts[0].normal.map(|x| -x);
    assert!(stock_param(&h.app.session.doc, &e).unwrap().is_some());
    e.cuts.clear();
    assert!(stock_param(&h.app.session.doc, &e).unwrap().unwrap().1.get("cuts").is_none());
    // A face cut with nothing selected says what to do.
    add_cut(&mut h.app, &mut e, true);
    assert!(e.cuts.is_empty() && e.cut_error.is_some());
}

#[test]
fn each_operation_type_button_opens_its_own_form() {
    use crate::manufacture_operation_form::StrategyChoice;
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    let mill = json!({
        "id": "em10", "number": 3, "length_offset": 3, "diameter_offset": 3, "kind": "flat_end_mill",
        "description": "10 mm", "vendor": null, "product_id": null, "diameter": 10.0, "corner_radius": 0.0,
        "tip_angle": null, "flute_length": 22.0, "shoulder_length": 25.0, "body_length": 40.0,
        "overall_length": 75.0, "shaft_diameter": 10.0, "flutes": 3, "thread_pitch": null, "material": "carbide",
        "coolant": "flood", "holder": null, "presets": []
    });
    h.app.run("cam.tools.add", json!({"tools": [mill]})).unwrap();
    h.app.run("cam.setup.create", json!({})).unwrap();
    for (id, strategy) in [("cam.operation.pocket", StrategyChoice::Pocket), ("cam.operation.drill", StrategyChoice::Drill)] {
        assert_eq!(operation_type(id), Some(strategy));
        h.app.start(id);
        h.frames(1);
        let w = h.app.manufacture.as_ref().unwrap();
        assert!(matches!(&w.form, Some(Form::Operation(f)) if f.strategy == strategy), "{id}: {:?}", w.error);
        h.app.manufacture.as_mut().unwrap().form = None;
    }
    assert_eq!(operation_type("cam.operation.create"), None);
    // Each button is a command of its own, so it can be given a keyboard shortcut.
    // Manual NC has its own short form (plan "Manual NC finish").
    for (id, _, _) in solidcraft_engine::cmd::CAM_OPERATION_TYPES {
        assert!(operation_type(id).is_some() || id == "cam.operation.manual_nc", "{id} opens no form");
    }
}

#[test]
fn manufacture_works_in_the_shops_unit_on_a_metric_model() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    assert_eq!(h.app.session.doc.units, "mm");
    h.app.preferences.default_units = "in".into();
    h.app.start("cam.setup.create");
    h.frames(1);
    let Some(Form::Setup(f)) = h.app.manufacture.as_ref().unwrap().form.clone() else { panic!("a setup form") };
    let f = *f;
    assert_eq!(f.stock.side, "0 in", "a new setup's fields show inches");
    // Typed bare numbers are inches; a typed unit still counts.
    let f = SetupForm { stock: crate::manufacture_stock::StockFields { side: "0.1".into(), top: "6mm".into(), ..f.stock }, ..f };
    let p = in_shop_unit(&mut h.app, |app| setup_params(&app.session.doc, &f)).unwrap();
    assert!((p["stock_around"]["side"].as_f64().unwrap() - 2.54).abs() < 1e-9, "{p}");
    assert!((p["stock_around"]["top"].as_f64().unwrap() - 6.0).abs() < 1e-9, "{p}");
    // Outside Manufacture the design's own unit is back.
    assert_eq!(length_input::shown(&h.app.session.doc, 25.4), "25.4 mm");
}

#[test]
fn a_later_setup_starts_from_what_the_last_one_left() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    let prog = program(&mut h.app);
    let first = new_setup_form(&h.app, &prog);
    assert_eq!(first.stock.stock_type(), crate::manufacture_stock::StockType::RelativeBox);
    let a = h.app.run("cam.setup.create", json!({})).unwrap()["setup"].as_str().unwrap().to_string();
    let prog = program(&mut h.app);
    let second = new_setup_form(&h.app, &prog);
    assert_eq!(second.stock.stock_type(), crate::manufacture_stock::StockType::FromSetup);
    let p = setup_params(&h.app.session.doc, &second).unwrap();
    assert_eq!(p["stock"], json!({"kind": "from_setup", "setup": a}));
    // Zero goes on the part's box: what the first setup left has no box yet.
    assert_eq!(p["wcs"]["origin_at"]["at"], "model");
    h.app.run("cam.setup.create", p).unwrap();
}

/// Dragging operations in the tree: where they land, and Ctrl+click picking several (George,
/// 2026-12-07: "moving an operation up in the setup should just be dragging").
#[test]
fn dragged_operations_land_between_rows_and_ctrl_click_picks_several() {
    use crate::manufacture_window::{drop_before, drop_slot};
    let ops = ["a", "b", "c", "d"];
    let moving = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(drop_before(&ops, 1, &moving(&["c"])), Some("b".into()));
    assert_eq!(drop_before(&ops, 1, &moving(&["b", "c"])), Some("d".into()), "a moved row is skipped");
    assert_eq!(drop_before(&ops, 4, &moving(&["a"])), None, "at the end");
    let row = |top: f32| egui::Rect::from_min_size(egui::pos2(0.0, top), egui::vec2(100.0, 20.0));
    // Setup 0 with two operations, then setup 1 with none.
    let rows = [(row(0.0), (0, 0), (0, 0)), (row(20.0), (0, 0), (0, 1)), (row(40.0), (0, 1), (0, 2)), (row(60.0), (0, 2), (1, 0))];
    let at = |y: f32| drop_slot(&rows, y).map(|(s, k, _)| (s, k));
    assert_eq!(at(5.0), Some((0, 0)), "above the first setup's row: its start");
    assert_eq!(at(25.0), Some((0, 0)), "upper half: before the row");
    assert_eq!(at(35.0), Some((0, 1)), "lower half: after it");
    assert_eq!(at(65.0), Some((0, 2)), "above the next setup's row: the end of the setup before");
    assert_eq!(at(75.0), Some((1, 0)), "below a setup's row: its start");
    assert_eq!(at(200.0), Some((1, 0)), "below the tree: after the last row");
    assert_eq!(drop_slot(&rows, 65.0).map(|(_, _, y)| y), Some(60.0), "the line is drawn where it lands");
    assert_eq!(drop_slot(&[], 5.0), None);
    let mut w = ManufactureWindow {
        document: String::new(),
        pick: None,
        form: None,
        error: None,
        note: None,
        feed_colours: false,
        sweep: None,
        opened: false,
        live: crate::manufacture_live::Live::default(),
        live_on: true,
        live_saved: crate::manufacture_live::Saved::default(),
        fixture_files: Default::default(),
        saved_toolpaths: Default::default(),
        posted_looks: Default::default(),
        nc: None,
        nc_pressed: None,
        also: Vec::new(),
        drag: None,
        folded: Vec::new(),
        asked: Vec::new(),
    };
    let order = ["a", "b", "c", "d", "e"];
    pick_operation(&mut w, "a", PickHow::One, &order);
    pick_operation(&mut w, "c", PickHow::Toggle, &order);
    pick_operation(&mut w, "b", PickHow::Toggle, &order);
    assert_eq!(picked_operations(&w), ["a", "c", "b"]);
    pick_operation(&mut w, "c", PickHow::Toggle, &order);
    assert_eq!(picked_operations(&w), ["a", "b"], "Ctrl+click again takes it out");
    pick_operation(&mut w, "a", PickHow::Toggle, &order);
    assert_eq!(picked_operations(&w), ["b"]);
    pick_operation(&mut w, "d", PickHow::Range, &order);
    assert_eq!(picked_operations(&w), ["b", "c", "d"], "Shift+click picks the run between");
    pick_operation(&mut w, "a", PickHow::Range, &order);
    assert_eq!(picked_operations(&w), ["b", "a"], "a range the other way, from the same first pick");
    pick_operation(&mut w, "d", PickHow::One, &order);
    assert_eq!(picked_operations(&w), ["d"], "a plain click picks one");
}

/// A drag that starts beside the names picks every operation it crosses, one that starts on a
/// name moves that operation, and what is picked is acted on together (George, 2026-12-23: "i
/// cant drag select toolpaths").
#[test]
fn a_drag_beside_the_names_picks_operations_and_their_menu_acts_on_all_of_them() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.preferences.default_units = "in".into();
    h.app.session.doc_mut().units = "in".into();
    h.app.run("solid.box", json!({"length": 4, "width": 3, "height": 1})).unwrap();
    h.app.ui.tab = TAB.into();
    let mill = json!({
        "id": "em", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill",
        "description": "", "vendor": null, "product_id": null, "diameter": 12.7, "corner_radius": 0.0,
        "tip_angle": null, "flute_length": 25.4, "shoulder_length": 30.0, "body_length": 40.0,
        "overall_length": 76.2, "shaft_diameter": 12.7, "flutes": 3, "thread_pitch": null, "material": "carbide",
        "coolant": "flood", "holder": null, "presets": []
    });
    h.app.run("cam.tools.add", json!({"tools": [mill]})).unwrap();
    let setup = h.app.run("cam.setup.create", json!({})).unwrap()["setup"].as_str().unwrap().to_string();
    let ops: Vec<String> = (0..4)
        .map(|_| {
            let passes = json!({"top": 25.4, "bottom": 24.4, "stepdown": 1.0, "stepover": 6.0, "radial_stock_to_leave": 0.0,
                "axial_stock_to_leave": 0.0, "clearance_height": 45.0, "retract_height": 35.0, "ramp_angle": null, "lead_radius": 0.0});
            let kind = json!({"kind": "three_axis", "strategy": "face", "passes": passes});
            let p = json!({"setup": setup, "tool": "em", "kind": kind, "spindle_rpm": 5000.0, "cutting_feed": 500.0, "plunge_feed": 200.0});
            h.app.run("cam.operation.create", p).unwrap()["operation"].as_str().unwrap().to_string()
        })
        .collect();
    h.frames(3);
    let at = |h: &mut Harness, name: String| h.at(&json!({"handle": name})).map(|[x, y]| egui::pos2(x as f32, y as f32)).unwrap();
    let button = |pos, pressed, modifiers| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
    let none = egui::Modifiers::NONE;
    let drag = |h: &mut Harness, from: egui::Pos2, to: egui::Pos2, held: egui::Modifiers, let_go: bool| {
        h.frame_with_modifiers(vec![egui::Event::PointerMoved(from)], held);
        h.frame_with_modifiers(vec![button(from, true, held)], held);
        for k in 1..=4 {
            h.frame_with_modifiers(vec![egui::Event::PointerMoved(from + (to - from) * (k as f32 / 4.0))], held);
        }
        h.frame_with_modifiers(vec![], held);
        if let_go {
            h.frame_with_modifiers(vec![button(to, false, held)], held);
            h.frame();
        }
    };
    let picks = |h: &Harness| picked_operations(h.app.manufacture.as_ref().unwrap());
    let order = |h: &Harness| h.app.session.doc.manufacture.setups[0].operations.iter().map(|o| o.id.clone()).collect::<Vec<_>>();

    // The rows are found again before each drag: they can move between two of them (an undo makes
    // them anew, the panel's other lines come and go).
    let beside_second_to_last = |h: &mut Harness| (at(h, format!("cam:{}:beside", ops[1])), at(h, format!("cam:{}", ops[3])));
    // Beside the second one's name down to the last: three picked, nothing moved.
    let (second, last) = beside_second_to_last(&mut h);
    drag(&mut h, second, last, none, true);
    assert_eq!(picks(&h), ops[1..]);
    assert_eq!(order(&h), ops, "a drag beside the names moves nothing");
    // From the setup's row, up or down, the operations crossed alone.
    let (top, first) = (at(&mut h, format!("cam:{setup}")), at(&mut h, format!("cam:{}", ops[1])));
    drag(&mut h, top, first, none, true);
    assert_eq!(picks(&h), ops[..2]);
    // Upwards, and back down off the rows again before letting go: only what is under it counts.
    let up = at(&mut h, format!("cam:{}", ops[2]));
    let low = at(&mut h, format!("cam:{}:beside", ops[3]));
    drag(&mut h, low, up, none, true);
    assert_eq!(picks(&h), ops[2..]);
    // With Ctrl held a drag adds, from a name too.
    let (a, b) = (at(&mut h, format!("cam:{}", ops[0])), at(&mut h, format!("cam:{}:beside", ops[0])));
    drag(&mut h, a, b, egui::Modifiers::COMMAND | egui::Modifiers::CTRL, true);
    assert_eq!(picks(&h), [ops[2].clone(), ops[3].clone(), ops[0].clone()]);
    assert_eq!(order(&h), ops);
    // Esc while dragging puts the picks back.
    let (second, last) = beside_second_to_last(&mut h);
    drag(&mut h, second, last, none, false);
    assert_eq!(picks(&h), ops[1..]);
    let esc = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: none };
    h.frame_with(vec![esc]);
    assert_eq!(picks(&h), [ops[2].clone(), ops[3].clone(), ops[0].clone()]);
    h.frame_with(vec![button(last, false, none)]);
    h.frame();
    assert_eq!(picks(&h), [ops[2].clone(), ops[3].clone(), ops[0].clone()], "letting go after Esc picks nothing");

    // On a picked one's name the drag moves all the picked ones, as before.
    let (second, last) = beside_second_to_last(&mut h);
    drag(&mut h, second, last, none, true);
    let (name, top) = (at(&mut h, format!("cam:{}", ops[2])), at(&mut h, format!("cam:{}", ops[0])));
    drag(&mut h, name, top - egui::vec2(0.0, 4.0), none, true);
    assert_eq!(order(&h), [&ops[1..], &ops[..1]].concat(), "the three moved above the first");
    h.app.run("edit.undo", json!({})).unwrap();
    h.frames(2);

    let (second, last) = beside_second_to_last(&mut h);
    drag(&mut h, second, last, none, true);
    // A right-click on a picked one keeps them all picked and offers what works on all of them.
    let name = at(&mut h, format!("cam:{}", ops[2]));
    let right = |pressed| egui::Event::PointerButton { pos: name, button: egui::PointerButton::Secondary, pressed, modifiers: none };
    h.frame_with(vec![egui::Event::PointerMoved(name)]);
    h.frame_with(vec![right(true)]);
    h.frame_with(vec![right(false)]);
    h.frame();
    assert_eq!(picks(&h), ops[1..]);
    let delete = format!("{} (3)", tr!("ui.cam.delete"));
    let [x, y] = h.widget(&delete).unwrap_or_else(|| panic!("no {delete} in the menu"));
    let on = egui::pos2(x as f32, y as f32);
    h.frame_with(vec![egui::Event::PointerMoved(on)]);
    h.frame_with(vec![button(on, true, none)]);
    h.frame_with(vec![button(on, false, none)]);
    h.frames(2);
    assert_eq!(order(&h), ops[..1], "all three deleted");
    assert!(picks(&h).is_empty(), "nothing gone stays picked");
    h.app.run("edit.undo", json!({})).unwrap();
    assert_eq!(order(&h), ops, "in one undo step");
    // One picked is deleted some other way: only those still there are picked, and a drag with
    // Ctrl adds to them.
    h.frames(2);
    let (second, last) = beside_second_to_last(&mut h);
    drag(&mut h, second, last, none, true);
    h.app.run("cam.operation.delete", json!({"operation": ops[1]})).unwrap();
    h.frames(2);
    assert_eq!(picks(&h), ops[2..]);
    let (a, b) = (at(&mut h, format!("cam:{}", ops[0])), at(&mut h, format!("cam:{}:beside", ops[0])));
    drag(&mut h, a, b, egui::Modifiers::COMMAND | egui::Modifiers::CTRL, true);
    assert_eq!(picks(&h), [ops[2].clone(), ops[3].clone(), ops[0].clone()]);
    h.app.run("edit.undo", json!({})).unwrap();
    h.frames(2);
    // From the space under the last row, up.
    let (under, name) = (at(&mut h, "cam:under".into()), at(&mut h, format!("cam:{}", ops[2])));
    drag(&mut h, under, name, none, false);
    assert_eq!(picks(&h), ops[2..]);
    // The button comes up unseen (another window took the pointer): the drag is over.
    h.frame_with(vec![egui::Event::PointerGone]);
    h.frame_with(vec![button(second, false, none)]);
    h.frame_with(vec![egui::Event::PointerMoved(second)]);
    assert!(h.app.manufacture.as_ref().unwrap().sweep.is_none());

    let menu = several_menu(&ops[1..], &setup, &ops[1], false);
    let also = json!([ops[2], ops[3]]);
    assert_eq!(
        menu.into_iter().map(|(_, a)| a).collect::<Vec<_>>(),
        [
            RowAction::Run(crate::manufacture_toolpath_view::GENERATE_COMMAND, json!({"operation": ops[1], "also": also})),
            RowAction::Simulate { setup, operation: Some(ops[1].clone()) },
            RowAction::Run("cam.operation.update", json!({"operation": ops[1], "also": also, "suppressed": true})),
            RowAction::Run("cam.operation.delete", json!({"operation": ops[1], "also": also})),
        ]
    );
}

/// On the MANUFACTURE tab the right-click ring and list offer setups and operations, not the
/// modelling commands (George, 2026-12-07), and Program shows and hides the program tree.
#[test]
fn the_manufacture_tab_right_click_offers_setups_and_operations_and_program_toggles_the_tree() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    let modelling = crate::context_menu::radial_items(&h.app);
    assert!(modelling.iter().any(|i| i.id == "solid.extrude"));
    h.app.ui.tab = TAB.into();
    h.frames(2);
    let ring: Vec<String> = crate::context_menu::radial_items(&h.app).into_iter().map(|i| i.id).collect();
    assert_eq!(ring.len(), 8);
    assert!(ring.iter().any(|i| i == "cam.setup.create") && ring.iter().any(|i| i == "cam.operation.face"), "{ring:?}");
    assert!(!ring.iter().any(|i| i.starts_with("solid.") || i.starts_with("sketch.")), "{ring:?}");
    assert!(!ring.iter().any(|i| i == "ui.delete"), "no Delete of the picked face or body on this tab: {ring:?}");
    // Labels are the commands' own, translated.
    let face = crate::context_menu::radial_items(&h.app).into_iter().find(|i| i.id == "cam.operation.face").unwrap();
    assert_eq!(face.label, solidcraft_ui_text::tr_command("cam.operation.face", "Face"));
    let list: Vec<String> = crate::context_menu::items(&h.app, &crate::context_menu::Target::Viewport).into_iter().map(|i| i.id).collect();
    let ops = menu_operations();
    assert_eq!(ops.len(), 7, "every operation button on the ribbon: {ops:?}");
    for id in ops.iter().chain(&["cam.setup.create", "cam.tools.import", "edit.undo"]) {
        assert!(list.iter().any(|i| i == id), "{id} in {list:?}");
    }
    assert!(!list.iter().any(|i| i.starts_with("solid.") || i.starts_with("sketch.")), "{list:?}");
    assert!(!list.iter().any(|i| i == "cam.operation.generate"), "nothing picked, nothing to generate");
    // With a setup picked the list generates its toolpaths.
    let s = h.app.run("cam.setup.create", json!({})).unwrap()["setup"].as_str().unwrap().to_string();
    h.app.manufacture.as_mut().unwrap().pick = Some(Pick::Setup(s.clone()));
    let list = crate::context_menu::items(&h.app, &crate::context_menu::Target::Viewport);
    let generate = list.iter().find(|i| i.id == "cam.operation.generate").expect("generate");
    assert_eq!(generate.params, Some(json!({ "setup": s })));
    // Program hides the open tree and shows it again.
    assert!(panel_available(&h.app));
    h.app.start("cam.program");
    assert!(!panel_available(&h.app), "Program hides the tree when it is showing");
    h.frames(1);
    assert!(!panel_available(&h.app), "and it stays hidden on the tab");
    h.app.start("cam.program");
    assert!(panel_available(&h.app));
    // Back on the design tabs the ring is the modelling one.
    h.app.ui.tab = "MODEL".into();
    assert!(crate::context_menu::radial_items(&h.app).iter().any(|i| i.id == "solid.extrude"));
}

#[test]
fn a_folded_setup_part_says_what_it_holds_in_one_line() {
    let stock = crate::manufacture_stock::StockFields { kind: 1, size: ["4.00".into(), "3.00".into(), "1.00".into()], ..Default::default() };
    let line = stock_summary(&stock);
    assert!(line.ends_with(": 4.00 x 3.00 x 1.00"), "{line}");
    let place = crate::manufacture_setup::Placement { part: vec!["Plate".into(), "Boss".into()], z: Some(4), x: Some(0), ..Default::default() };
    assert_eq!(part_summary(&place), "Plate, Boss");
    let o = orientation_summary(&place);
    assert!(o.starts_with("Z: ") && o.contains(" · X: "), "{o}");
    let unset = crate::manufacture_setup::Placement::default();
    assert_eq!(orientation_summary(&unset), tr!("ui.cam.as_set").to_string());
    let mut m = crate::manufacture_material::MaterialFields::default();
    m.text = " 6061-T6 ".into();
    assert_eq!(material_summary(&m), "6061-T6");
}

/// The arrow before a setup in the tree folds its operations away and back (George, 2026-12-09:
/// "i should be able to fold the setup in the panel").
#[test]
fn a_setups_arrow_folds_its_operations_away_and_back() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    h.app.ui.tab = TAB.into();
    h.frames(2);
    let setup = h.app.run("cam.setup.create", json!({})).unwrap()["setup"].as_str().unwrap().to_string();
    let tool = json!({"id": "em10", "number": 3, "length_offset": 3, "diameter_offset": 3, "kind": "flat_end_mill", "description": "",
        "vendor": null, "product_id": null, "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0, "flutes": 3,
        "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null, "presets": []});
    h.app.run("cam.tools.add", json!({"tools": [tool]})).unwrap();
    let passes = json!({"top": 0.0, "bottom": -1.0, "stepdown": 1.0, "stepover": 5.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
                        "clearance_height": 15.0, "retract_height": 5.0, "ramp_angle": null, "lead_radius": 1.0});
    let op = h
        .app
        .run("cam.operation.create", json!({"setup": setup, "tool": "em10", "kind": {"kind": "three_axis", "strategy": "face", "passes": passes}}))
        .unwrap()["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let shown = |h: &mut Harness| {
        h.frames(2);
        solidcraft_ui_registry::handle_at(&format!("cam:{op}")).is_some()
    };
    assert!(shown(&mut h), "an open setup shows its operations");
    h.step(&json!({"click": {"handle": format!("cam:fold:{setup}")}})).unwrap();
    assert!(!shown(&mut h), "folded, they are hidden");
    assert_eq!(h.app.manufacture.as_ref().unwrap().folded, std::slice::from_ref(&setup));
    h.step(&json!({"click": {"handle": format!("cam:fold:{setup}")}})).unwrap();
    assert!(shown(&mut h), "unfolded, they are back");
}

/// The Offset on the machine row (#433): sent only when changed, in mm, blank clears it.
#[test]
fn the_offset_on_the_machine_row_sends_mm_only_when_changed_and_blank_clears_it() {
    let doc = inch_doc();
    let f = SetupForm {
        offset: "G54".into(),
        place: crate::manufacture_setup::Placement { part: vec!["Part".into()], ..Default::default() },
        machine: Some(String::new()),
        ..Default::default()
    };
    let mm = |p: Value| -> Vec<f64> { p["offset_place"]["at"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect() };
    let near = |a: Vec<f64>| a.len() == 3 && a.iter().zip([-381.0, -203.2, -444.5]).all(|(x, y)| (x - y).abs() < 1e-9);
    // A new setup with the row blank says nothing about it.
    assert!(setup_params(&doc, &f).unwrap().get("offset_place").is_none());
    let typed = SetupForm { offset_place: "-15, -8, -17.5".into(), ..f.clone() };
    assert!(near(mm(setup_params(&doc, &typed).unwrap())), "typed");
    let spaced = SetupForm { offset_place: "-15 -8 -17.5".into(), ..f.clone() };
    assert!(near(mm(setup_params(&doc, &spaced).unwrap())), "spaced");
    let with_units = SetupForm { offset_place: "-381mm, -8, -444.5 mm".into(), ..f.clone() };
    assert!(near(mm(setup_params(&doc, &with_units).unwrap())), "with_units");
    for spaced_units in ["-15 in -8 in -17.5 in", "-381 mm -203.2mm -444.5 mm", "-15in -8 -17.5 in"] {
        let f = SetupForm { offset_place: spaced_units.into(), ..f.clone() };
        assert!(near(mm(setup_params(&doc, &f).unwrap())), "{spaced_units}");
    }
    for bad in ["1, 2", "1, 2, 3, 4", "a, b, c", "a b c", "1 in 2 in"] {
        assert!(setup_params(&doc, &SetupForm { offset_place: bad.into(), ..f.clone() }).is_err(), "{bad}");
    }

    // Editing: the row shows the saved place; unchanged sends nothing, blanked sends null.
    let saved = json!({"at": [-381.0, -203.2, -444.5], "from": {"kind": "typed"}});
    let shown = offset_place_text(&doc, &saved);
    assert_eq!(shown, "-15, -8, -17.5");
    let edit = SetupForm { editing: Some("s1".into()), offset_place: shown.clone(), offset_place_was: shown, ..f.clone() };
    assert!(setup_params(&doc, &edit).unwrap().get("offset_place").is_none());
    let cleared = SetupForm { offset_place: String::new(), ..edit };
    assert_eq!(setup_params(&doc, &cleared).unwrap()["offset_place"], json!({"at": null}));
    assert_eq!(offset_place_text(&doc, &Value::Null), "");
}

/// A new setup starts from the shop's file (plan "Lean forms and shop defaults", PR 3): stock
/// round-to, dovetail tenon height, and the parallels height filled in when parallels are ticked.
/// The built-ins seed the same form as before, and an edited setup keeps its own stock.
#[test]
fn a_new_setup_starts_from_the_shops_stock_and_parallels_defaults() {
    let folder = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-setup-shop-defaults-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    h.app.run("document.units", json!({"units": "in"})).unwrap();
    let prog = program(&mut h.app);
    let plain = new_setup_form(&h.app, &prog);
    let built_in = plain.clone().seeded(&h.app.session.doc, Some(solidcraft_cam_library::shop_defaults::ShopDefaults::default()));
    assert_eq!(format!("{built_in:?}"), format!("{plain:?}"), "the built-ins are today's form");

    h.app.preferences.cam_tool_library = folder.to_string_lossy().into_owned();
    assert!(shop_defaults(&mut h.app).is_none(), "no file yet");
    let d = solidcraft_cam_library::shop_defaults::ShopDefaults {
        stock_round_to: 0.125 * 25.4,
        tenon_height: 0.1 * 25.4,
        parallels_height: 1.5 * 25.4,
        ..Default::default()
    };
    let folder_text = h.app.preferences.cam_tool_library.clone();
    h.app.run("cam.shop_defaults.save", json!({"folder": folder_text, "defaults": d, "base": null})).unwrap();
    assert!(shop_defaults(&mut h.app).is_none(), "read once a minute: the forms keep the last read");
    forget_shop_defaults();
    let shop = shop_defaults(&mut h.app);
    assert_eq!(shop.as_ref(), Some(&d));
    let mut f = new_setup_form(&h.app, &prog).seeded(&h.app.session.doc, shop.clone());
    assert_eq!((f.stock.round_to.as_str(), f.stock.tenon_height.as_str()), ("0.125 in", "0.1 in"));
    f.machine = Some(String::new());
    let p = setup_params(&h.app.session.doc, &f).unwrap();
    assert!((p["stock_around"]["round_to"].as_f64().unwrap() - 3.175).abs() < 1e-9, "{p}");

    assert_eq!(f.workholding.parallels_height, "1.5 in", "filled in when parallels are ticked");
    assert!(built_in.workholding.parallels_height.is_empty());

    // An edited setup keeps its own stock; only the parallels height is offered.
    let id = h.app.run("cam.setup.create", json!({})).unwrap()["setup"].as_str().unwrap().to_string();
    let prog = program(&mut h.app);
    let s = prog["setups"].as_array().unwrap().iter().find(|s| s["id"] == id.as_str()).unwrap().clone();
    let edit = edit_setup_form(&h.app, &prog, &s).seeded(&h.app.session.doc, shop);
    assert!(edit.stock.round_to.is_empty());
    assert_eq!(edit.workholding.parallels_height, "1.5 in");
    let _ = std::fs::remove_dir_all(&folder);
}

/// Simulate on a two-operation job with its toolpaths made reaches a playing playback, and the
/// check it starts finishes beside it, rather than
/// sitting on "Getting the simulation ready" for good.
#[test]
fn simulate_after_the_toolpaths_are_made_plays_the_setup() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    h.app.ui.tab = TAB.into();
    h.frames(2);
    let setup = h.app.run("cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0}})).unwrap()["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let tool = json!({"id": "em10", "number": 3, "length_offset": 3, "diameter_offset": 3, "kind": "flat_end_mill", "description": "",
        "vendor": null, "product_id": null, "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0, "flutes": 3,
        "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null, "presets": []});
    h.app.run("cam.tools.add", json!({"tools": [tool]})).unwrap();
    for bottom in [20.5, 20.0] {
        let passes = json!({"top": 21.0, "bottom": bottom, "stepdown": 0.5, "stepover": 7.0, "radial_stock_to_leave": 0.0,
            "axial_stock_to_leave": 0.0, "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
        h.app
            .run(
                "cam.operation.create",
                json!({"setup": setup, "tool": "em10", "kind": {"kind": "three_axis", "strategy": "face", "passes": passes},
                    "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
            )
            .unwrap();
    }
    let params = json!({ "setup": setup });
    let made = h.app.run(crate::manufacture_toolpath_view::GENERATE_COMMAND, params.clone());
    assert!(made.is_ok(), "{made:?}");
    let wait = |h: &mut Harness, what: &str, done: &dyn Fn(&Harness) -> bool| {
        for _ in 0..1200 {
            h.frames(1);
            if done(h) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("{what}: never, playback {}", crate::manufacture_playback_view::phase(&h.ctx));
    };
    h.frames(2);
    h.step(&json!({"click": {"handle": "cam:simulate"}})).unwrap();
    wait(&mut h, "playing", &|h| crate::manufacture_playback_view::phase(&h.ctx) == "playing");
    wait(&mut h, "the check done", &|h| {
        let c = &h.app.manufacture_actions.check;
        c.running.is_none() && c.done.as_ref().is_some_and(|d| d.setup == setup)
    });
    assert_eq!(crate::manufacture_playback_view::phase(&h.ctx), "playing", "the check's answer leaves the playback open");
    // With no machine the toolpaths are played; with one, its G-code (George, 2026-12-25).
    assert_eq!(crate::manufacture_playback_view::played_line(&h.ctx), None);
    h.app.run("cam.machine.add", json!({"machine": "haas-umc-750"})).unwrap();
    h.app.run("cam.setup.update", json!({"setup": setup, "machine": "haas-umc-750"})).unwrap();
    h.frames(2);
    h.step(&json!({"click": {"handle": "cam:simulate"}})).unwrap();
    wait(&mut h, "playing on the machine", &|h| crate::manufacture_playback_view::phase(&h.ctx) == "playing");
    h.frames(2);
    assert!(crate::manufacture_playback_view::played_line(&h.ctx).is_some(), "it starts on the G-code");
    // A Mazak's programs can't be read back yet: it opens on the toolpaths.
    for (made_by, from_program) in [("mazak-smooth", false), ("haas-ngc", true)] {
        std::sync::Arc::make_mut(&mut h.app.session.doc_mut().manufacture).machines[0].post = made_by.into();
        h.frames(2);
        h.step(&json!({"click": {"handle": "cam:simulate"}})).unwrap();
        wait(&mut h, made_by, &|h| crate::manufacture_playback_view::phase(&h.ctx) == "playing");
        h.frames(2);
        assert_eq!(crate::manufacture_playback_view::played_line(&h.ctx).is_some(), from_program, "{made_by}");
        assert_eq!(crate::manufacture_playback_view::plays_program(&h.ctx), from_program, "{made_by}");
    }
    // At a speed picked by hand, which is kept.
    assert_ne!(crate::manufacture_playback_view::speed_picked(&h.ctx), 100.0);
    h.step(&json!({"click": {"handle": "dialog:Speed"}})).unwrap();
    h.step(&json!({"click": {"handle": "dialog:Speed:100x"}})).unwrap();
    for (pick, from_program) in [("Toolpath", false), ("G-code", true), ("Toolpath", false)] {
        h.step(&json!({"click": {"handle": "dialog:Plays"}})).unwrap();
        h.step(&json!({"click": {"handle": format!("dialog:Plays:{pick}")}})).unwrap();
        wait(&mut h, pick, &|h| crate::manufacture_playback_view::phase(&h.ctx) == "playing");
        h.frames(2);
        let line = crate::manufacture_playback_view::played_line(&h.ctx);
        assert_eq!(line.is_some(), from_program, "{pick}: {line:?}");
        assert_eq!(crate::manufacture_playback_view::speed_picked(&h.ctx), 100.0, "{pick}");
    }
    // The pick holds for the next Simulate.
    h.step(&json!({"click": {"handle": "cam:simulate"}})).unwrap();
    wait(&mut h, "playing again", &|h| crate::manufacture_playback_view::phase(&h.ctx) == "playing");
    h.frames(2);
    assert_eq!(crate::manufacture_playback_view::played_line(&h.ctx), None);
}

/// Why Save was refused shows right over Save and Cancel, in view however long the form is and
/// wherever it is scrolled to (a hands-on try, 2026-12-22: it was only at the form's top).
#[test]
fn a_refused_save_says_why_beside_the_buttons() {
    crate::i18n::install();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 400.0));
    let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
    let why = tr!("ui.cam.machine_pick_first").to_string();
    let mut out = ctx.run_ui(input, |ui| {
        with_pinned_checks(ui, "test_form", false, Some(&why), None, |ui| {
            for _ in 0..80 {
                ui.label("a field");
            }
            form_buttons(ui, || Err("never pressed".into()), &mut None, &mut None);
        });
    });
    out.textures_delta.clear();
    let nodes = out.platform_output.accesskit_update.unwrap().nodes;
    let bounds = |text: &str| {
        let found = nodes.iter().find(|(_, n)| n.value() == Some(text) || n.label() == Some(text));
        found.unwrap_or_else(|| panic!("{text}")).1.bounds().unwrap()
    };
    let (reason, save) = (bounds(&why), bounds(tr!("ui.cam.save")));
    assert!(reason.y0 > 200.0 && reason.y1 <= save.y0 && save.y1 <= 400.0, "{reason:?} {save:?}");
}

/// George (2026-12-17, again 12-22 on Box, fixed size): nothing starts blank. Picking a fixed-size
/// stock starts its sizes at the stock around the part; a typed size stays; a tube's bore starts
/// at half its outside and a dovetail's tenon at two thirds of the blank across it.
#[test]
fn a_fixed_size_stock_starts_at_the_size_around_the_part_and_keeps_what_is_typed() {
    use crate::manufacture_stock::{StockType, index_of};
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("document.units", json!({"units": "in"})).unwrap();
    h.app.run("solid.box", json!({"length": 2.0, "width": 1.0, "height": 0.5})).unwrap();
    h.app.ui.tab = TAB.into();
    h.app.start("cam.setup.create");
    h.frames(2);
    let mut f = match h.app.manufacture.as_ref().and_then(|w| w.form.clone()) {
        Some(Form::Setup(f)) => *f,
        other => panic!("a setup form: {other:?}"),
    };
    let doc = h.app.session.doc.clone();
    let inch = |v: f64| length_input::shown(&doc, v * 25.4);
    f.stock.side = "0.1".into();
    f.stock.kind = index_of(StockType::FixedBox);
    // The form's own 0, in the shop's unit.
    let no_top = f.stock.fixed_top.clone();
    pick_again(&h.app, &mut f);
    assert_eq!(f.stock.size, [inch(2.2), inch(1.2), inch(0.5)]);
    // A typed size stays; only the blank ones are filled.
    f.stock.size = ["3".into(), String::new(), String::new()];
    pick_again(&h.app, &mut f);
    assert_eq!(f.stock.size, ["3".to_string(), inch(1.2), inch(0.5)]);
    // A dovetail blank: the tenon along X takes 2/3 of the 1.2" across it.
    f.stock.kind = index_of(StockType::FixedDovetail);
    f.stock.tenon_width.clear();
    pick_again(&h.app, &mut f);
    assert_eq!(f.stock.tenon_width, inch(0.8));
    // The tenon is under the part, so a dovetail blank's height has it too: 0.5 + 0.08.
    f.stock.size[2].clear();
    pick_again(&h.app, &mut f);
    assert_eq!(f.stock.size[2], inch(0.58));
    // Extra on top around the part stays on top, and the bottom's stays at the bottom.
    assert_eq!(f.stock.fixed_top, no_top);
    (f.stock.kind, f.stock.top, f.stock.bottom) = (index_of(StockType::FixedBox), "0.125".into(), "0.25".into());
    f.stock.size[2].clear();
    pick_again(&h.app, &mut f);
    assert_eq!((f.stock.size[2].as_str(), f.stock.fixed_top.as_str()), (inch(0.875).as_str(), "0.125"));
    // One typed stays.
    f.stock.size[2].clear();
    f.stock.fixed_top = "0.05".into();
    pick_again(&h.app, &mut f);
    assert_eq!((f.stock.size[2].as_str(), f.stock.fixed_top.as_str()), (inch(0.875).as_str(), "0.05"));
    // A tube: its outside around the part, its bore half of that; its top as the box's.
    f.stock.kind = index_of(StockType::FixedTube);
    f.stock.fixed_top = inch(0.0);
    pick_again(&h.app, &mut f);
    assert_eq!(f.stock.fixed_top, "0.125");
    assert!(!f.stock.diameter.is_empty() && !f.stock.length.is_empty(), "{:?}", f.stock);
    let d = length_input::eval(&doc, &f.stock.diameter, solidcraft_engine::doc::expr::Kind::Length).unwrap();
    assert_eq!(f.stock.inner_diameter, length_input::shown(&doc, d / 2.0));
    assert!(!f.stock.has_blank_size());
}

/// The stock type picked again: every blank size is filled.
fn pick_again(app: &crate::SolveApp, f: &mut SetupForm) {
    f.stock.forget_cleared();
    follow_stock_sizes(app, f);
}

/// George (2026-12-23): "the fixed size stock boxes have been blank". They fill whatever else in
/// the form is unfinished, follow the part until typed over, and one cleared stays clear.
#[test]
fn fixed_stock_sizes_fill_with_the_rest_unfinished_and_follow_the_part() {
    use crate::manufacture_setup::{DIRECTIONS, Origin};
    use crate::manufacture_stock::{StockType, index_of};
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("document.units", json!({"units": "in"})).unwrap();
    h.app.run("solid.box", json!({"length": 2.0, "width": 1.0, "height": 0.5, "body_name": "Part"})).unwrap();
    h.app.ui.tab = TAB.into();
    h.app.start("cam.setup.create");
    h.frames(2);
    let Some(Form::Setup(f)) = h.app.manufacture.as_ref().and_then(|w| w.form.clone()) else { panic!("a setup form") };
    let mut f = *f;
    let doc = h.app.session.doc.clone();
    let inch = |v: f64| length_input::shown(&doc, v * 25.4);
    // Zero set to picks with none picked, words for the offset and an op number that isn't one:
    // Save would refuse all of them.
    f.place.origin = Origin::Picks(Vec::new());
    (f.offset, f.op_number, f.offset_place) = ("nope".into(), "ten".into(), "left".into());
    assert!(setup_params(&doc, &f).is_err());
    let part = std::mem::take(&mut f.place.part);
    f.stock.kind = index_of(StockType::FixedBox);
    pick_again(&h.app, &mut f);
    assert!(f.stock.has_blank_size(), "no part ticked yet: nothing to go by");
    // The part ticked later fills them.
    f.place.part = part;
    follow_stock_sizes(&h.app, &mut f);
    assert_eq!(f.stock.size, [inch(2.0), inch(1.0), inch(0.5)]);
    // Turned so the part's X is up, the sizes turn with it, and the extra around it counts.
    let dir = |k: &str| DIRECTIONS.iter().position(|(key, _)| solidcraft_ui_text::tr_by_id(key) == k);
    (f.place.z, f.place.x) = (dir("+X"), dir("+Y"));
    assert!(f.place.z.is_some() && f.place.x.is_some());
    f.stock.side = "0.1".into();
    follow_stock_sizes(&h.app, &mut f);
    assert_eq!(f.stock.size, [inch(1.2), inch(0.7), inch(2.0)]);
    // One typed over stays, and so does one cleared to type again.
    f.stock.size = ["3".into(), String::new(), inch(2.0)];
    f.stock.side = "0.2".into();
    f.stock.top = "0.25".into();
    follow_stock_sizes(&h.app, &mut f);
    assert_eq!(f.stock.size, ["3".to_string(), String::new(), inch(2.25)]);
    assert_eq!(f.stock.fixed_top, "0.25", "the extra on top stays on top");
    f.stock.top = "0.5".into();
    follow_stock_sizes(&h.app, &mut f);
    assert_eq!((f.stock.size[2].as_str(), f.stock.fixed_top.as_str()), (inch(2.5).as_str(), "0.5"));
    // Another type picked fills the cleared one again.
    f.stock.kind = index_of(StockType::FixedDovetail);
    pick_again(&h.app, &mut f);
    assert_eq!(f.stock.size, ["3".to_string(), inch(0.9), inch(2.58)]);
    // Its tenon is two thirds of the blank across it, and follows a width typed over.
    assert_eq!(f.stock.tenon_width, inch(0.6));
    f.stock.size[1] = "1.5".into();
    follow_stock_sizes(&h.app, &mut f);
    assert_eq!((f.stock.size[1].as_str(), f.stock.tenon_width.as_str()), ("1.5", inch(1.0).as_str()));
}

/// A saved size cleared to type again stays clear, whatever else is changed meanwhile, though the
/// form never filled it itself (Vera's review, 2026-12-23).
#[test]
fn a_saved_stock_size_cleared_to_type_again_stays_clear() {
    use crate::manufacture_stock::edit_fields;
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("document.units", json!({"units": "in"})).unwrap();
    h.app.run("solid.box", json!({"length": 2.0, "width": 1.0, "height": 0.5, "body_name": "Part"})).unwrap();
    h.app.ui.tab = TAB.into();
    h.app.start("cam.setup.create");
    h.frames(2);
    let Some(Form::Setup(f)) = h.app.manufacture.as_ref().and_then(|w| w.form.clone()) else { panic!("a setup form") };
    let doc = h.app.session.doc.clone();
    let open = |stock: Value| {
        let mut f = (*f).clone();
        f.stock = edit_fields(&doc, &json!({"id": "s", "stock": stock}), vec![], vec![]);
        follow_stock_sizes(&h.app, &mut f);
        f
    };
    let mut round = open(json!({"kind": "cylinder", "radius": 50.8, "z_min": 0.0, "z_max": 25.4}));
    assert_eq!(round.stock.diameter, length_input::shown(&doc, 101.6));
    round.stock.diameter.clear();
    follow_stock_sizes(&h.app, &mut round);
    assert_eq!(round.stock.diameter, "");
    let mut block = open(json!({"kind": "box", "min": [0.0, 0.0, 0.0], "max": [76.2, 50.8, 25.4],
        "tenon": {"width": 12.7, "height": 2.032, "angle": 0.78, "along": "x"}}));
    block.stock.size[1].clear();
    follow_stock_sizes(&h.app, &mut block);
    block.stock.tenon_height = "0.1".into();
    follow_stock_sizes(&h.app, &mut block);
    assert_eq!(block.stock.size, [length_input::shown(&doc, 76.2), String::new(), length_input::shown(&doc, 25.4)]);
}

/// George (2026-12-22): "this from body should be from selection, and i should be able to select
/// bodys components or whatever". Bodies and components, clicked or selected first, make up the
/// stock; one clicked again comes out; the part gives up what became stock.
#[test]
fn a_stock_from_selection_takes_bodies_and_components() {
    use crate::manufacture_stock::{StockType, index_of};
    use solidcraft_engine::Sel;
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("document.units", json!({"units": "in"})).unwrap();
    h.app.run("solid.box", json!({"length": 50.8, "width": 25.4, "height": 12.7, "body_name": "Part"})).unwrap();
    h.app.run("solid.box", json!({"length": 63.5, "width": 38.1, "height": 25.4, "body_name": "Blank"})).unwrap();
    h.app.run("component.create", json!({"name": "Weldment"})).unwrap();
    h.app.run("solid.box", json!({"length": 25.4, "width": 25.4, "height": 25.4, "body_name": "Tab"})).unwrap();
    h.app.run("solid.box", json!({"length": 12.7, "width": 12.7, "height": 12.7, "body_name": "Lug"})).unwrap();
    h.app.run("component.activate", json!({"component": 0})).unwrap();
    let path = crate::dialogs::body_placement_path(&h.app.session, "Tab").unwrap();
    let component = Sel::Occurrence { path };
    h.app.ui.tab = TAB.into();
    h.app.start("cam.setup.create");
    h.frames(2);
    let mut f = match h.app.manufacture.as_ref().and_then(|w| w.form.clone()) {
        Some(Form::Setup(f)) => *f,
        other => panic!("a setup form: {other:?}"),
    };
    // Nothing selected: it starts on the first body that isn't the part, and waits for clicks.
    f.place.part = vec!["Part".into()];
    f.stock.kind = index_of(StockType::Body);
    start_stock_selection(&mut h.app, &mut f);
    assert_eq!((f.stock.picked.clone(), f.place.pick), (vec!["Blank".to_string()], Some(PickFor::Stock)));
    let mut error = None;
    let mut click = |h: &mut Harness, f: &mut SetupForm, items: &[Sel]| {
        h.app.run("select.set", json!({"items": items})).unwrap();
        take_setup_click(&mut h.app, f, &mut error);
        assert!(h.app.session.selection.is_empty() && error.is_none(), "{error:?}");
    };
    click(&mut h, &mut f, std::slice::from_ref(&component));
    let mut picked = f.stock.picked.clone();
    picked.sort();
    assert_eq!(picked, ["Blank", "Lug", "Tab"]);
    let (_, p) = crate::manufacture_stock::stock_param(&h.app.session.doc, &f.stock).unwrap().unwrap();
    assert_eq!((p["kind"].clone(), p["also"].as_array().map(Vec::len)), (json!("body"), Some(2)));
    // The component again takes both of its bodies out; a body clicked goes in or out alone.
    click(&mut h, &mut f, std::slice::from_ref(&component));
    assert_eq!(f.stock.picked, ["Blank"]);
    click(&mut h, &mut f, &[Sel::Body { name: "Blank".into() }]);
    assert!(f.stock.picked.is_empty());
    // Selected before the type is picked, they are the stock.
    h.app.run("select.set", json!({"items": [component]})).unwrap();
    start_stock_selection(&mut h.app, &mut f);
    assert_eq!(f.stock.picked.len(), 2);
    take_setup_click(&mut h.app, &mut f, &mut None);
    assert_eq!(f.stock.picked.len(), 2, "the selection it started from is not a click");
    // Saved and opened again, the same bodies are ticked and nothing is sent.
    let (_, stock) = crate::manufacture_stock::stock_param(&h.app.session.doc, &f.stock).unwrap().unwrap();
    let e = crate::manufacture_stock::edit_fields(&h.app.session.doc, &json!({"id": "s", "stock": stock}), f.stock.bodies.clone(), vec![]);
    assert_eq!((e.stock_type(), &e.picked), (StockType::Body, &f.stock.picked));
    assert_eq!(crate::manufacture_stock::stock_param(&h.app.session.doc, &e).unwrap(), None);
}

/// A picked stock body that is gone from the design shows in the list, ticked and marked as gone,
/// and once unticked the setup saves (Verify Vera on #683).
#[test]
fn a_stock_body_gone_from_the_design_can_be_unticked() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("document.units", json!({"units": "in"})).unwrap();
    let mut last = Value::Null;
    for (name, size) in [("Part", 1.0), ("Blank", 2.0), ("Tab", 0.5)] {
        last = h.app.run("solid.box", json!({"length": size, "width": size, "height": size, "body_name": name})).unwrap()["feature"].clone();
    }
    let stock = json!({"kind": "body", "body": "Blank", "also": ["Tab"]});
    h.app.run("cam.setup.create", json!({"part_bodies": ["Part"], "stock": stock})).unwrap();
    h.app.run("timeline.delete", json!({"feature": last.to_string()})).unwrap();
    let answer = h.app.run("cam.program", json!({})).unwrap();
    let setup = &answer["program"]["setups"][0];
    let bodies: Vec<String> = ["Part", "Blank"].map(String::from).to_vec();
    let mut f = crate::manufacture_stock::edit_fields(&h.app.session.doc, setup, bodies, vec![]);
    let rows = [("Part", false), ("Blank", false), ("Tab", true)].map(|(b, gone)| (b.to_string(), gone));
    assert_eq!(f.body_rows(), rows);
    assert_eq!(f.picked, ["Blank", "Tab"], "still ticked, so opening the form changes nothing");
    assert_eq!(crate::manufacture_stock::stock_param(&h.app.session.doc, &f).unwrap(), None);
    f.toggle_picked(&["Tab".to_string()]);
    assert_eq!(f.body_rows(), rows[..2]);
    let (key, stock) = crate::manufacture_stock::stock_param(&h.app.session.doc, &f).unwrap().unwrap();
    h.app.run("cam.setup.update", json!({"setup": setup["id"], key: stock})).unwrap();
    let saved = h.app.run("cam.program", json!({})).unwrap();
    assert_eq!(saved["program"]["setups"][0]["stock"], json!({"kind": "body", "body": "Blank"}));
}

/// A job opened while the MANUFACTURE tab is already up has its toolpaths generated on open, as
/// when the tab is entered (Bill's look at the Preview, 2026-12-19: none drawn until Generate).
#[test]
fn a_design_opened_on_the_manufacture_tab_generates_its_toolpaths() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.ui.tab = TAB.into();
    h.frames(2);
    let before = h.app.session.document_id.clone();
    assert!(h.app.manufacture.as_ref().is_some_and(|w| w.is_on(&before)));
    h.app.run("file.new", json!({})).unwrap();
    assert_ne!(h.app.session.document_id, before, "another design");
    h.app.ui.tab = TAB.into();
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    let setup = h.app.run("cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0}})).unwrap()["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let tool = json!({"id": "em10", "number": 3, "length_offset": 3, "diameter_offset": 3, "kind": "flat_end_mill", "description": "",
        "vendor": null, "product_id": null, "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0, "flutes": 3,
        "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null, "presets": []});
    h.app.run("cam.tools.add", json!({"tools": [tool]})).unwrap();
    let passes = json!({"top": 21.0, "bottom": 20.0, "stepdown": 0.5, "stepover": 7.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
    h.app
        .run(
            "cam.operation.create",
            json!({"setup": setup, "tool": "em10", "kind": {"kind": "three_axis", "strategy": "face", "passes": passes},
                "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
        )
        .unwrap();
    for _ in 0..1200 {
        h.frames(1);
        if solidcraft_engine::cmd::manufacture_toolpath::operations_without_toolpath(&h.app.session).is_empty() {
            assert!(h.app.manufacture.as_ref().is_some_and(|w| w.is_on(&h.app.session.document_id)));
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("the opened design's toolpaths were never generated");
}

#[test]
fn every_kind_of_operation_has_its_own_icon_in_the_tree() {
    let tags = [
        "face",
        "contour2d",
        "pocket2d",
        "adaptive2d",
        "slot",
        "chamfer2d",
        "drill",
        "thread_mill",
        "bore",
        "trace",
        "adaptive3d",
        "parallel3d",
        "flow3d",
        "blend3d",
        "scallop3d",
        "pencil3d",
        "contour3d",
        "steep_shallow3d",
        "engrave",
        "probe",
        "scribe",
        "dovetail_flanks",
        "locked",
        "manual_nc",
    ];
    // Every strategy the contract has, as serde names it (its "expected one of" list), is in the
    // table: a new strategy fails here instead of quietly showing the Generate picture (Vera).
    let unknown = serde_json::from_value::<solidcraft_engine::doc::manufacture::model::Strategy>(json!({"strategy": "not a strategy"}))
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    let listed: Vec<&str> = unknown.split('`').skip(3).step_by(2).collect();
    assert!(listed.len() >= tags.len(), "serde's list of strategies: {unknown}");
    for tag in &listed {
        assert!(tags.contains(tag), "strategy `{tag}` has no picture in strategy_icon");
    }
    let mut seen = std::collections::HashSet::new();
    for tag in tags {
        let icon = strategy_icon(tag);
        assert!(icon != "cam_generate" && seen.insert(icon), "{tag}: {icon}");
        assert!(!solidcraft_look::icons::SET.resolve(icon).placeholder, "{tag}: no artwork for {icon}");
    }
    for icon in ["cam_setup", "cam_tool", "cam_stock", "cam_fixture", "cam_simulate", "cam_post", "cam_generate", "cam_program", "cam_template"] {
        assert!(!solidcraft_look::icons::SET.resolve(icon).placeholder, "no artwork for {icon}");
    }
    // A 3-axis operation names its strategy beside its kind; a 3+2 one inside it.
    assert_eq!(operation_icon(&json!({"kind": {"kind": "three_axis", "strategy": "pocket2d"}})), "cam_pocket");
    assert_eq!(operation_icon(&json!({"kind": {"kind": "positional", "strategy": {"strategy": "drill"}}})), "cam_drill");
    assert_eq!(operation_icon(&json!({"kind": "garbled"})), "cam_generate");
}

/// A part that outgrows its typed stock puts a mark on its setup's row, at the end of the row so
/// the toolpaths under it keep their place; a click on it opens the list with the words
/// (George, 2026-12-23: warnings in a pop-up, never piled up in the panel).
#[test]
fn a_setup_whose_stock_is_off_has_a_mark_that_opens_the_list() {
    use crate::scenario::{clear_handles, handle_at};
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.preferences.default_units = "in".into();
    h.app.run("document.units", json!({"units": "in"})).unwrap();
    h.app.run("solid.box", json!({"length": 12, "width": 4, "height": 1, "body_name": "Part"})).unwrap();
    let feature = json!(h.app.session.doc.features.last().unwrap().id);
    let params = json!({"part_bodies": ["Part"], "stock_fixed": {"size": [317.5, 114.3, 31.75], "top": 1.27}});
    let setup = h.app.run("cam.setup.create", params).unwrap()["setup"].as_str().unwrap().to_string();
    let next = h.app.run("cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 3.175}})).unwrap();
    h.app.ui.tab = TAB.into();
    let (mark, below) = (format!("cam:setup-mark:{setup}"), format!("cam:{}", next["setup"].as_str().unwrap()));
    let drawn = |h: &mut Harness| {
        clear_handles();
        h.frames(2);
        (handle_at(&mark), handle_at(&below).expect("the next setup's row"))
    };
    let (none, was) = drawn(&mut h);
    assert_eq!(none, None, "nothing is off yet: {:?}", setup_warnings(&h.app, &h.ctx));
    h.app.run("timeline.edit", json!({"feature": feature, "set": {"length": 381.0}})).unwrap();
    let (at, now) = drawn(&mut h);
    let pos = at.expect("the setup's row has its mark");
    assert_eq!(now, was, "nothing under the row moved");
    let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.frame_with(vec![egui::Event::PointerMoved(pos)]);
    h.frame_with(vec![button(true)]);
    h.frame_with(vec![button(false)]);
    assert!(ui_kit::Menu::any_open(&h.ctx), "a click opens the list");
    let lines = setup_warnings(&h.app, &h.ctx);
    assert!(lines[0].len() == 1 && lines[0][0].1 && lines[0][0].0.contains("2.75"), "{lines:?}");
    // The part back inside its stock takes the mark away.
    h.app.run("edit.undo", json!({})).unwrap();
    assert_eq!(drawn(&mut h).0, None);
}

/// ProShop's size reaches the boxes of the form itself, once the drive answers.
#[test]
fn proshops_size_reaches_the_forms_boxes() {
    use crate::manufacture_stock::{StockType, index_of};
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("document.units", json!({"units": "in"})).unwrap();
    h.app.run("solid.box", json!({"length": 7.75, "width": 5.5, "height": 0.5, "body_name": "Part"})).unwrap();
    h.app.ui.tab = TAB.into();
    h.app.start("cam.setup.create");
    h.frames(2);
    let Some(Form::Setup(f)) = h.app.manufacture.as_ref().and_then(|w| w.form.clone()) else { panic!("a setup form") };
    let mut f = *f;
    let doc = h.app.session.doc.clone();
    let inch = |v: f64| length_input::shown(&doc, v * 25.4);
    f.stock.kind = index_of(StockType::FixedBox);
    pick_again(&h.app, &mut f);
    assert_eq!(f.stock.size, [inch(7.75), inch(5.5), inch(0.5)], "the part's until ProShop's is read");
    let row = json!({"shape": "box", "unit": "in", "height": 0.75, "width": 5.625, "length": 8.0, "sure": true, "typed": ".75 x 5.625 x 8"});
    let file = json!({"format": "millmold-part-stock", "version": 1, "read_at": "2026-12-23T09:40:00-05:00", "part": "TEST-1", "part_stock": [row]});
    let read = solidcraft_engine::cmd::manufacture_output::part_stock::parse(file.to_string().as_bytes());
    f.stock.proshop = crate::manufacture_part_stock::PartStockFields::as_read(read.map(Some));
    follow_stock_sizes(&h.app, &mut f);
    assert_eq!(f.stock.size, [inch(8.0), inch(5.625), inch(0.75)]);
}

/// A part with two faces to mill, their toolpaths not made yet.
pub(crate) fn two_listed_faces() -> Harness {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    h.app.ui.tab = TAB.into();
    h.frames(2);
    let setup = h.app.run("cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0}})).unwrap()["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let tool = json!({"id": "em10", "number": 3, "length_offset": 3, "diameter_offset": 3, "kind": "flat_end_mill", "description": "",
        "vendor": null, "product_id": null, "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0, "flutes": 3,
        "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null, "presets": []});
    h.app.run("cam.tools.add", json!({"tools": [tool]})).unwrap();
    for bottom in [20.5, 20.0] {
        add_face(&mut h, &setup, bottom);
    }
    h
}

/// A Face down to `bottom` on [`two_listed_faces`]' part, its tool the setup's only one.
pub(crate) fn add_face(h: &mut Harness, setup: &str, bottom: f64) {
    let passes = json!({"top": 21.0, "bottom": bottom, "stepdown": 0.5, "stepover": 7.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
    h.app
        .run(
            "cam.operation.create",
            json!({"setup": setup, "tool": "em10", "kind": {"kind": "three_axis", "strategy": "face", "passes": passes},
                "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
        )
        .unwrap();
}

/// Each setup keeps its own check while what that check read is as it was: saving a second setup
/// took the green off every toolpath of the first, and nothing checked them again while the second
/// was shown (George's first part, 2026-12-25).
#[test]
fn a_second_setup_leaves_the_first_ones_checks_standing() {
    let mut h = two_listed_faces();
    let first = h.app.session.doc.manufacture.setups[0].clone();
    let ops: Vec<String> = first.operations.iter().map(|o| o.id.clone()).collect();
    // What the last check of its setup says of a toolpath as it is now: `None`, nothing.
    let mark = |h: &Harness, o: &str| {
        let found = |d: &crate::manufacture_actions::Checked| (d.finished, d.left, d.problems.clone(), d.outcome.text.clone());
        h.app.manufacture_actions.check.holding(&h.app, o).map(found)
    };
    let checked = |h: &Harness, ids: &[String]| ids.iter().all(|o| mark(h, o).is_some_and(|m| m.0));
    let wait_for = |h: &mut Harness, what: &str, done: &dyn Fn(&Harness) -> bool| {
        for _ in 0..1200 {
            h.frames(1);
            if done(h) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("{what}: never");
    };
    wait_for(&mut h, "the first setup's check", &|h| checked(h, &ops));
    let marks = |h: &Harness| ops.iter().map(|o| mark(h, o)).collect::<Vec<_>>();
    let was = marks(&h);
    // The second setup is made, picked, given a tool of its own and a toolpath, and checked.
    let second = h.app.run("cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0}})).unwrap()["setup"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(marks(&h), was, "before the window has drawn the new setup");
    h.app.manufacture.as_mut().unwrap().pick = Some(Pick::Setup(second.clone()));
    h.frames(2);
    assert_eq!(marks(&h), was);
    let mut tool = serde_json::to_value(&h.app.session.doc.manufacture.tools[0]).unwrap();
    for (key, value) in [("id", json!("em12")), ("number", json!(12)), ("length_offset", json!(12)), ("diameter_offset", json!(12))] {
        tool[key] = value;
    }
    h.app.run("cam.tools.add", json!({"tools": [tool]})).unwrap();
    add_face(&mut h, &second, 20.5);
    let third = h.app.session.doc.manufacture.setups[1].operations[0].id.clone();
    wait_for(&mut h, "the second setup's check", &|h| {
        assert_eq!(marks(h), was, "while the second setup is made and checked");
        checked(h, std::slice::from_ref(&third))
    });
    // The first one picked again is not checked again.
    h.app.manufacture.as_mut().unwrap().pick = Some(Pick::Setup(first.id.clone()));
    h.frames_at_rest(3.0, 0.1);
    assert!(h.app.manufacture_actions.check.running.is_none() && checked(&h, std::slice::from_ref(&third)));
    assert_eq!(marks(&h), was);
    // A change to the first is a change for both: the second is cut after it.
    h.app.run("cam.operation.update", json!({"operation": ops[0], "cutting_feed": 1500.0})).unwrap();
    assert!(ops.iter().chain([&third]).all(|o| mark(&h, o).is_none()));
    wait_for(&mut h, "the first setup checked again", &|h| checked(h, &ops));
    assert_eq!(mark(&h, &third), None, "not shown, so not checked yet");
    // After Finish Sketch the design is drawn with the old model in until the new one is worked
    // out, and that one comes in with no edit: the checks go with it (Vera, 2026-12-26).
    let old = h.app.session.model.clone();
    h.app.run("solid.box", json!({"length": 5, "width": 5, "height": 5, "body_name": "Later"})).unwrap();
    let new = std::mem::replace(&mut h.app.session.model, old);
    h.app.manufacture_actions.check.reads.look(&h.app.session);
    let waiting = crate::manufacture_actions::revision(&h.app, &first.id);
    assert!(checked(&h, &ops), "the part checked is still the one shown");
    h.app.session.model = new;
    for _ in 0..2 {
        assert_ne!(crate::manufacture_actions::revision(&h.app, &first.id), waiting);
        assert!(ops.iter().all(|o| mark(&h, o).is_none()), "another part, not checked yet");
        h.app.manufacture_actions.check.reads.look(&h.app.session);
    }
    // And so is a tool that shares another's number, or the part itself.
    let before = crate::manufacture_actions::revision(&h.app, &first.id);
    let mut same_number = serde_json::to_value(&h.app.session.doc.manufacture.tools[0]).unwrap();
    same_number["id"] = json!("other");
    h.app.run("cam.tools.add", json!({"tools": [same_number]})).unwrap();
    let clash = crate::manufacture_actions::revision(&h.app, &first.id);
    assert_ne!(clash, before);
    h.app.run("solid.box", json!({"length": 5, "width": 5, "height": 5, "body_name": "Stop"})).unwrap();
    let mut last = crate::manufacture_actions::revision(&h.app, &first.id);
    assert_ne!(last, clash);
    // The first setup's stock, a fixture body, a vise and its opening: each takes its checks away,
    // and the second's with them (Vera, 2026-12-25). The second's own stock leaves the first's.
    let vise = |opening: f64| {
        let def = json!({"id": "vise", "name": "Vise", "kind": "vise", "source": "test", "model": {"path": "vise.step", "sha256": "0".repeat(64)},
            "parts": [{"name": "base", "bodies": ["Body"], "role": "base"}, {"name": "moving", "bodies": ["Moving"], "role": "moving_jaw"}],
            "slide": {"axis": [0.0, 1.0, 0.0], "model_opening": 50.0, "open_max": 200.0}, "jaw_sets": [],
            "seat": {"frame": {"origin": [0.0, 0.0, 50.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, 1.0]}, "jaw_height": 40.0},
            "mounts": [], "stations": [], "configs": []});
        json!({"workholding": [{"def": def, "config": {"opening": {"kind": "value", "mm": opening}}}]})
    };
    let stock = json!({"stock_around": {"side": 3.0, "top": 1.0}});
    for change in [&stock, &json!({"fixture_bodies": ["Stop"]}), &vise(30.0), &vise(31.0)] {
        let mut p = change.clone();
        p["setup"] = json!(first.id);
        let after = crate::manufacture_actions::revision(&h.app, &second);
        h.app.run("cam.setup.update", p).unwrap();
        let now = crate::manufacture_actions::revision(&h.app, &first.id);
        assert_ne!(now, last, "{change}");
        assert_ne!(crate::manufacture_actions::revision(&h.app, &second), after, "{change}");
        last = now;
    }
    let mut p = stock;
    p["setup"] = json!(second);
    let after = crate::manufacture_actions::revision(&h.app, &second);
    h.frames(1);
    h.app.run("cam.setup.update", p).unwrap();
    assert_eq!(crate::manufacture_actions::revision(&h.app, &first.id), last);
    assert_ne!(crate::manufacture_actions::revision(&h.app, &second), after);
}

/// Simulate and Post stand above the part of the panel that scrolls: a program longer than the
/// screen, a refusal's words and all that a check found never push them out of sight (George's
/// laptop, 2026-12-23).
#[test]
fn simulate_and_post_stay_in_sight_above_a_long_list() {
    let mut h = two_listed_faces();
    let at = |h: &mut Harness| {
        crate::scenario::clear_handles();
        h.frames(1);
        crate::scenario::handle_at("cam:simulate").expect("Simulate is drawn")
    };
    if let Some(w) = h.app.manufacture.as_mut() {
        w.live_on = false;
    }
    h.frames(2);
    let still = at(&mut h);
    let setup = h.app.session.doc.manufacture.setups[0].id.clone();
    for _ in 0..40 {
        add_face(&mut h, &setup, 20.0);
    }
    let window = h.app.manufacture.as_mut().unwrap();
    window.error = Some("it broke".into());
    window.live_on = false;
    let hit = |n: usize| json!({"kind": "gouge", "message": format!("Face, move {n}: the tool cuts into the part"), "at": [1.0, 2.0, 3.0]});
    let hits: Vec<Value> = (1..=200).map(hit).collect();
    h.app.manufacture_actions.last = Some(crate::manufacture_actions::posted(&setup, &json!({"program": "a.nc", "sheet": "a", "part_hits": hits})));
    h.frames(2);
    assert_eq!(at(&mut h), still);
    let last = h.app.session.doc.manufacture.setups[0].operations.last().unwrap().id.clone();
    let row = crate::scenario::handle_at(&format!("cam:{last}")).unwrap();
    assert!(row.y > still.y, "the toolpaths are under it");
}

/// What a check finds in a toolpath is counted in its own row, so the rows under it stay put when
/// the check ends; a click on the count opens the list.
#[test]
fn a_toolpaths_problems_are_counted_in_its_row_and_open_the_list() {
    use crate::manufacture_actions as actions;
    use crate::manufacture_warnings::{Of, opened};
    let mut h = two_listed_faces();
    let setup = h.app.session.doc.manufacture.setups[0].clone();
    let (first, second) = (setup.operations[0].id.clone(), setup.operations[1].id.clone());
    h.app.manufacture.as_mut().unwrap().live_on = false;
    h.app.manufacture_actions.check.off = true;
    h.app.run("cam.operation.generate", json!({"setup": setup.id})).unwrap();
    h.frames(2);
    let place = |h: &mut Harness| {
        crate::scenario::clear_handles();
        h.frames(1);
        [format!("cam:problems:{first}"), format!("cam:{first}"), format!("cam:{second}")].map(|id| crate::scenario::handle_at(&id))
    };
    let before = place(&mut h);
    assert_eq!(before[0], None, "nothing found yet");
    let done = actions::Checked {
        setup: setup.id.clone(),
        revision: (h.app.session.uid, h.app.session.work_revision()),
        toolpaths: h.app.manufacture_actions.check.now.clone(),
        outcome: actions::simulated(&setup.id, &json!({"issues": [], "checked": true, "alerts": ["Face 1, move 3: the tool cuts into the part"]})),
        problems: vec![(first.clone(), 1)],
        marks: Vec::new(),
        marked_on: (0, 0),
        every: h.app.manufacture_actions.check.every,
        files: h.app.manufacture_actions.check.files,
        finished: true,
        left: 0,
    };
    h.app.manufacture_actions.check.done = Some(done);
    let [count, row, under] = place(&mut h);
    let pos = count.expect("the count is drawn");
    assert!((pos.y - row.unwrap().y).abs() < 1.0, "in the toolpath's own row");
    assert_eq!(under, before[2], "nothing under it moved");
    let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.frame_with(vec![egui::Event::PointerMoved(pos)]);
    h.frame_with(vec![button(true)]);
    h.frame_with(vec![button(false)]);
    assert_eq!(opened(&h.ctx), Some(Of::Output(setup.id.clone())));
    assert_eq!(crate::manufacture_actions::found_lines(&h.app, &setup.id).len(), 1);
}

/// Problems are red and warnings yellow, each only when there are some, and a long name gives way
/// to them instead of running under them.
#[test]
fn a_row_counts_problems_and_warnings_apart_and_a_name_gets_the_room_they_leave() {
    use crate::manufacture_warnings::Counts;
    let marks = |found, red, other| Marks { found, own: Counts { red, other }, check: None };
    let drawn = |m: &Marks| {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(220.0, 200.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
            let room = m.room(ui);
            // One word: a cut falls between two words where it can, which hides a few points.
            let row = tree_row(ui, "op", "cam_setup", "Roughingtheoutsideoftheplatealltheway", false, false, 0.0, room);
            m.show(ui, row.rect, "op");
        });
        out.textures_delta.clear();
        let text = |c: &egui::epaint::ClippedShape| match &c.shape {
            egui::Shape::Text(t) => {
                let at = t.visual_bounding_rect();
                Some((at.left(), at.right(), t.galley.job.text.clone(), t.fallback_color))
            }
            _ => None,
        };
        let mut texts: Vec<(f32, f32, String, egui::Color32)> = out.shapes.iter().filter_map(text).collect();
        texts.sort_by(|a, b| a.0.total_cmp(&b.0));
        texts
    };
    let t = solidcraft_theme::Tokens::get();
    let some = drawn(&marks(0, 1, 8));
    assert_eq!(some.iter().skip(1).map(|x| (x.2.as_str(), x.3)).collect::<Vec<_>>(), [("8", t.warning), ("1", t.error)], "{some:?}");
    let most = drawn(&marks(200, 0, 200));
    assert_eq!(most.iter().skip(1).map(|x| x.2.as_str()).collect::<Vec<_>>(), ["99+", "99+"], "{most:?}");
    for texts in [&some, &most] {
        assert!(texts.windows(2).all(|w| w[0].1 <= w[1].0), "none runs under the next: {texts:?}");
    }
    let clear = drawn(&marks(0, 0, 0));
    assert!(clear.len() == 1 && clear[0].1 > some[0].1 && some[0].1 > most[0].1, "{clear:?} {some:?} {most:?}");
}

/// The green check has its own room, and gives way to any count.
#[test]
fn a_checked_row_gets_its_mark_and_never_beside_a_count() {
    use crate::manufacture_warnings::Counts;
    let mut rooms = Vec::new();
    let mut out = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
        let room = |found, red, other, clear: bool| Marks { found, own: Counts { red, other }, check: clear.then_some(RowCheck::Clear) }.room(ui);
        let [plain, checked] = [false, true].map(|clear| room(0, 0, 0, clear));
        assert_eq!(plain, 0.0);
        assert!(checked > 0.0);
        for (found, red, other) in [(1, 0, 0), (0, 1, 0), (0, 0, 1)] {
            assert_eq!(room(found, red, other, true), room(found, red, other, false));
        }
        rooms.push(checked);
    });
    out.textures_delta.clear();
    assert!(!rooms.is_empty(), "drawn");
}

/// A form open with something typed in it, and the list used on toolpaths meanwhile: the form and
/// what is typed stay. It goes only with what it is about.
#[test]
fn a_command_in_the_list_keeps_the_open_form_and_what_is_typed_in_it() {
    let mut h = Harness::new();
    h.frames(2);
    h.app.run("solid.box", json!({"length": 100, "width": 80, "height": 25})).unwrap();
    let mill = json!({
        "id": "em", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill",
        "description": "", "vendor": null, "product_id": null, "diameter": 12.7, "corner_radius": 0.0,
        "tip_angle": null, "flute_length": 25.4, "shoulder_length": 30.0, "body_length": 40.0,
        "overall_length": 76.2, "shaft_diameter": 12.7, "flutes": 3, "thread_pitch": null, "material": "carbide",
        "coolant": "flood", "holder": null, "presets": []
    });
    h.app.run("cam.tools.add", json!({"tools": [mill]})).unwrap();
    let new_setup = |h: &mut Harness| h.app.run("cam.setup.create", json!({})).unwrap()["setup"].as_str().unwrap().to_string();
    let (first, second) = (new_setup(&mut h), new_setup(&mut h));
    let ops: Vec<String> = (0..4)
        .map(|_| {
            let passes = json!({"top": 25.4, "bottom": 24.4, "stepdown": 1.0, "stepover": 6.0, "radial_stock_to_leave": 0.0,
                "axial_stock_to_leave": 0.0, "clearance_height": 45.0, "retract_height": 35.0, "ramp_angle": null, "lead_radius": 0.0});
            let kind = json!({"kind": "three_axis", "strategy": "face", "passes": passes});
            let p = json!({"setup": first, "tool": "em", "kind": kind, "spindle_rpm": 5000.0, "cutting_feed": 500.0, "plunge_feed": 200.0});
            h.app.run("cam.operation.create", p).unwrap()["operation"].as_str().unwrap().to_string()
        })
        .collect();
    open(&mut h.app);
    let mut w = h.app.manufacture.take().unwrap();
    let ctx = h.ctx.clone();
    let open_on = |h: &mut Harness, w: &mut ManufactureWindow, op: &str| {
        let program = program(&mut h.app);
        row_action(&mut h.app, &program, w, RowAction::EditOperation(op.to_string()), &mut None);
        let Some(Form::Operation(f)) = &mut w.form else { panic!("no form for {op}") };
        f.name = "Typed by hand".into();
    };
    // The form's typed name, and the setup it saves into.
    let typed = |w: &ManufactureWindow| match &w.form {
        Some(Form::Operation(f)) => Some((f.name.clone(), f.setup.clone())),
        _ => None,
    };
    let kept = Some(("Typed by hand".to_string(), first.clone()));

    open_on(&mut h, &mut w, &ops[0]);
    for (id, params) in [
        ("cam.operation.update", json!({"operation": ops[1], "suppressed": true})),
        ("cam.operation.move", json!({"operation": ops[1], "setup": first})),
        ("cam.operation.delete", json!({"operation": ops[1]})),
        // Its own row: Suppress is not one of the form's boxes, so it stays suppressed on Save.
        ("cam.operation.update", json!({"operation": ops[0], "suppressed": true})),
    ] {
        apply(&mut h.app, &ctx, &mut w, Some((id, params)), AskedBy::List);
        assert_eq!((w.error.clone(), typed(&w)), (None, kept.clone()), "after {id}");
    }
    // Dragged to the other setup, it is saved there.
    apply(&mut h.app, &ctx, &mut w, Some(("cam.operation.move", json!({"operation": ops[0], "setup": second}))), AskedBy::List);
    assert_eq!((w.error.clone(), typed(&w)), (None, Some(("Typed by hand".to_string(), second.clone()))));
    // Its own Save closes it, with what was typed and what the list did.
    let Some(Form::Operation(f)) = &mut w.form else { panic!("the form is open") };
    let save = f.command(&h.app.session.doc).unwrap();
    apply(&mut h.app, &ctx, &mut w, Some(save), AskedBy::Form);
    assert!(w.form.is_none() && w.error.is_none(), "{:?}", w.error);
    let saved = &h.app.session.doc.manufacture.setups[1].operations[0];
    assert_eq!((saved.id.as_str(), saved.name.as_str(), saved.suppressed), (ops[0].as_str(), "Typed by hand", true));

    // What it is about deleted, alone or with its setup: nothing is left to save it on.
    open_on(&mut h, &mut w, &ops[2]);
    apply(&mut h.app, &ctx, &mut w, Some(("cam.operation.delete", json!({"operation": ops[2]}))), AskedBy::List);
    assert!(w.form.is_none() && w.error.is_none(), "{:?}", w.error);
    open_on(&mut h, &mut w, &ops[0]);
    apply(&mut h.app, &ctx, &mut w, Some(("cam.setup.delete", json!({"setup": second}))), AskedBy::List);
    assert!(w.form.is_none() && w.error.is_none(), "{:?}", w.error);
}
