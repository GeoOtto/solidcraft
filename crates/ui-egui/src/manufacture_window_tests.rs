//! The Manufacture window: its forms build the `cam.*` commands' parameters in the design's unit,
//! and the ribbon opens it.

use serde_json::{Value, json};

use super::*;
use crate::manufacture_making as making;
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
    // A new program's first setup has no machine until one is picked; the shop's are listed, the
    // UMC-750 first.
    assert_eq!(f.machine.as_deref(), Some(""));
    assert!(f.machines.len() >= 2 && f.machines[0].1 == "Haas UMC-750", "{:?}", f.machines);
    assert_eq!(setup_params(&h.app.session.doc, &f).unwrap()["machine"], "", "and Save goes through without one");
    let f = SetupForm { machine: Some("haas-umc-750".into()), ..*f };
    let params = setup_params(&h.app.session.doc, &f).unwrap();
    h.app.run("cam.setup.create", params).unwrap();
    assert_eq!(h.app.session.doc.manufacture.setups.len(), 1);
    assert_eq!(h.app.session.doc.manufacture.setups[0].name, "OP50", "the shop's main machining op");
    assert_eq!(h.app.session.doc.manufacture.setups[0].machine.as_deref(), Some("haas-umc-750"));
    // The next new setup starts on that machine.
    h.app.start("cam.setup.create");
    h.frames(2);
    let Some(Form::Setup(next)) = h.app.manufacture.as_ref().and_then(|w| w.form.clone()) else { panic!("a second setup form") };
    assert_eq!(next.machine.as_deref(), Some("haas-umc-750"));
    h.app.manufacture.as_mut().unwrap().form = None;
    // Its tree row names the machine.
    let prog = program(&mut h.app);
    let (_, detail) = setup_words(&prog, &prog["setups"][0]);
    assert!(detail.ends_with(" · Haas UMC-750"), "{detail}");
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
    for kind in ["solidcraft.manufacture", "solidcraft.manufacture_form", "solidcraft.manufacture_tools", "solidcraft.print_callouts"] {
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
    // Show the Browser keeps the design tree beside the program tree, for the prints (George,
    // 2026-12-21); unticked, the tree stands in its place again.
    h.app.ui.manufacture_browser = true;
    h.frames(1);
    assert!(!replaces_browser(&h.app) && panel_available(&h.app), "both trees are shown");
    h.app.ui.manufacture_browser = false;
    h.frames(1);
    assert!(replaces_browser(&h.app));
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
    let menu = setup_menu(&s, &h.app.session.doc.manufacture, vec![("m".into(), "M".into())]);
    assert_eq!(
        menu.iter().map(|(i, _)| i.id.as_str()).collect::<Vec<_>>(),
        [
            "cam:edit",
            "cam:new_operation",
            "cam:new_manual",
            "cam:generate",
            "cam:simulate",
            "cam:next_part",
            "cam:copy_for_machine",
            "cam:save_template",
            "cam:delete",
            // In the submenu, with what it does here.
            "cam:copy_for:m",
        ]
    );
    // Manual NC from a setup's menu lands at the end of the setup.
    assert_eq!(menu[2].1, RowAction::NewManual { setup: s.clone(), after: None });
    assert_eq!(menu[3].1, RowAction::Run(crate::manufacture_toolpath_view::GENERATE_COMMAND, json!({ "setup": s })));
    assert_eq!(menu[4].1, RowAction::Simulate { setup: s.clone(), operation: None });
    assert_eq!(menu[5].1, RowAction::Run("cam.setup.next_part", json!({ "setup": s })));
    assert!(menu[5].0.label.contains("part 2") || menu[5].0.label.contains("-2"), "{}", menu[5].0.label);
    assert_eq!(menu[9].1, RowAction::Run("cam.setup.copy_for_machine", json!({ "setup": s, "machine": "m" })));
    assert_eq!(menu[7].1, RowAction::SaveTemplate(s.clone()));
    assert_eq!(menu[8].1, RowAction::Run("cam.setup.delete", json!({ "setup": s })));
    // The menu's Delete runs as a command, so one undo brings the setup back (Bench Ben).
    let RowAction::Run(id, params) = menu[8].1.clone() else { panic!("Delete runs a command") };
    h.app.run(id, params).unwrap();
    assert!(h.app.session.doc.manufacture.setups.is_empty());
    h.app.run("edit.undo", json!({})).unwrap();
    assert_eq!(h.app.session.doc.manufacture.setups.len(), 1);
    assert_eq!(h.app.session.doc.manufacture.setups[0].id, s);
    // An operation's menu moves it only where it can go.
    let first = operation_menu("op-1", "s1", false, &["op-1", "op-2"]);
    let ids: Vec<&str> = first.iter().map(|(i, _)| i.id.as_str()).collect();
    assert_eq!(ids, ["cam:edit", "cam:generate", "cam:simulate", "cam:new_manual", "cam:duplicate", "cam:suppress", "cam:move_down", "cam:delete"]);
    assert_eq!(first[1].1, RowAction::Run(crate::manufacture_toolpath_view::GENERATE_COMMAND, json!({ "operation": "op-1", "dependents": true })));
    // Simulate on an operation plays its setup from that operation (George: right click and simulate).
    assert_eq!(first[2].1, RowAction::Simulate { setup: "s1".into(), operation: Some("op-1".into()) });
    // Manual NC lands right after the operation it was asked from.
    assert_eq!(first[3].1, RowAction::NewManual { setup: "s1".into(), after: Some("op-1".into()) });
    assert_eq!(first[4].1, RowAction::Run("cam.operation.duplicate", json!({ "operation": "op-1" })));
    assert_eq!(first[6].1, RowAction::Run("cam.operation.move", json!({ "operation": "op-1" })));
    let last = operation_menu("op-2", "s1", true, &["op-1", "op-2"]);
    assert_eq!(last[5].1, RowAction::Run("cam.operation.update", json!({ "operation": "op-2", "suppressed": false })));
    assert_eq!(last[6].1, RowAction::Run("cam.operation.move", json!({ "operation": "op-2", "before": "op-1" })));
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

/// George (2026-12-29): "Place stock asymmetrically in the setup". A saved fixed stock says how it
/// stands over the part, so changing its size leaves it there.
#[test]
fn a_stock_to_one_side_of_the_part_is_sent_and_read_back() {
    use crate::manufacture_stock::{StockType, edit_fields, index_of, middle_and_top, new_fields, say_where_it_stands, stock_param};
    let doc = inch_doc();
    let close = |v: &Value, mm: f64| (v.as_f64().unwrap_or(f64::NAN) - mm).abs() < 1e-9;
    let mut around = new_fields(&doc, vec![], vec![]);
    around.extra = ["0.5".into(), "-0.25".into()];
    let (_, p) = stock_param(&doc, &around).unwrap().unwrap();
    assert!(close(&p["extra"][0], 12.7) && close(&p["extra"][1], -6.35), "{p}");
    around.kind = index_of(StockType::RelativeCylinder);
    assert!(stock_param(&doc, &around).unwrap().unwrap().1.get("extra").is_none(), "only a box has sides");
    let ruled = json!({"stock": {"kind": "box", "min": [0, 0, 0], "max": [50.8, 25.4, 25.4]},
        "stock_rule": {"kind": "relative_box", "side": 0.0, "top": 0.0, "bottom": 0.0, "extra": [12.7, 0.0]}});
    let e = edit_fields(&doc, &ruled, vec![], vec![]);
    assert_eq!(e.extra[0], length_input::shown(&doc, 12.7));
    assert_eq!(stock_param(&doc, &e).unwrap(), None);
    // A fixed box half an inch off the part's middle in X and .05 over it.
    let fixed = json!({"stock": {"kind": "box", "min": [0, 0, 0], "max": [50.8, 25.4, 25.4]}});
    let part = middle_and_top(&json!({"kind": "box", "min": [2.7, 2.7, 4.13], "max": [22.7, 22.7, 24.13]})).unwrap();
    let mut e = edit_fields(&doc, &fixed, vec![], vec![]);
    say_where_it_stands(&doc, &mut e, part);
    assert_eq!(e.off_center, [length_input::shown(&doc, 12.7), length_input::shown(&doc, 0.0)]);
    assert_eq!(e.fixed_top, length_input::shown(&doc, 1.27));
    assert_eq!(stock_param(&doc, &e).unwrap(), None, "saying it changes nothing");
    e.size[0] = "3".into();
    let (_, p) = stock_param(&doc, &e).unwrap().unwrap();
    assert!(close(&p["size"][0], 76.2) && close(&p["off_center"][0], 12.7) && close(&p["top"], 1.27), "{p}");
}

/// The stock drawn from the setup form: a component of its own to draw it in, and what was made in
/// it is the stock once the form is on screen again.
#[test]
fn a_stock_drawn_from_the_form_is_picked_when_the_form_is_back() {
    use crate::manufacture_stock::{draw_stock, new_fields, take_drawn};
    let mut app = SolveApp::new(solidcraft_engine::Session::default(), crate::Services::default());
    app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    app.ui.tab = TAB.into();
    let bodies = design_bodies(&app);
    let mut f = new_fields(&app.session.doc, bodies.clone(), vec![]);
    draw_stock(&mut app, &mut f);
    assert_eq!(app.ui.tab, "MODEL");
    assert_ne!(app.session.active_component, 0, "drawn in a component of its own");
    // Looked at with nothing drawn yet: it goes on waiting.
    app.ui.tab = TAB.into();
    take_drawn(&mut app, &mut f);
    assert!(f.drawing.is_some() && f.picked.is_empty());
    app.run("solid.box", json!({"length": 60, "width": 50, "height": 30, "body_name": "Bar"})).unwrap();
    take_drawn(&mut app, &mut f);
    assert_eq!(f.picked.len(), 1);
    assert!(!bodies.contains(&f.picked[0]) && f.bodies.len() == 2);
    assert!(f.drawing.is_none());
    assert_eq!(app.session.active_component, 0, "back in the whole design");
}

/// Drawing the stock while a component is worked in goes back to that one, not to the whole design.
#[test]
fn a_stock_drawn_from_a_component_goes_back_to_it() {
    use crate::manufacture_stock::{draw_stock, new_fields, take_drawn};
    let mut app = SolveApp::new(solidcraft_engine::Session::default(), crate::Services::default());
    app.run("component.create", json!({"name": "Bracket"})).unwrap();
    app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    let was = (app.session.active_component, app.session.active_occurrence_path.clone());
    assert_ne!(was.0, 0);
    app.ui.tab = TAB.into();
    let mut f = new_fields(&app.session.doc, design_bodies(&app), vec![]);
    draw_stock(&mut app, &mut f);
    let its = app.session.doc.occurrences.iter().find(|o| o.component == app.session.active_component).unwrap();
    assert_eq!(its.parent, 0, "the stock is no part of what was worked in, which may be a vise");
    app.run("solid.box", json!({"length": 60, "width": 50, "height": 30, "body_name": "Bar"})).unwrap();
    app.ui.tab = TAB.into();
    take_drawn(&mut app, &mut f);
    assert_eq!(f.picked.len(), 1);
    assert_eq!((app.session.active_component, app.session.active_occurrence_path.clone()), was);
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
    // A blank width is left out: the engine makes it 2/3 of the stock across the tenon.
    let (_, p) = stock_param(&doc, &StockFields { tenon_width: "".into(), ..dove(StockType::FixedDovetail) }).unwrap().unwrap();
    assert!(p["tenon"].get("width").is_none() && p["tenon"]["height"].is_number(), "{p}");
    assert!(stock_param(&doc, &StockFields { tenon_width: "x".into(), ..dove(StockType::FixedDovetail) }).is_err());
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
    // Picking a dovetail makes the blank taller by the tenon (George: "when dt the stock should
    // know that it needs to be .080 taller"): a box around the part grows at its bottom, a
    // fixed box in its height; going back to a plain box takes it off again.
    use crate::manufacture_stock::room_for_tenon;
    let mm = |v: &str| length_input::eval(&doc, v, solidcraft_engine::doc::expr::Kind::Length).unwrap();
    let mut g = crate::manufacture_stock::new_fields(&doc, vec![], vec![]);
    g.kind = at(StockType::RelativeDovetail);
    room_for_tenon(&doc, &mut g, StockType::RelativeBox);
    assert!((mm(&g.bottom) - 2.032).abs() < 1e-6, "{}", g.bottom);
    g.kind = at(StockType::RelativeBox);
    room_for_tenon(&doc, &mut g, StockType::RelativeDovetail);
    assert!(mm(&g.bottom).abs() < 1e-6, "{}", g.bottom);
    g.size[2] = "1".into();
    g.kind = at(StockType::FixedDovetail);
    room_for_tenon(&doc, &mut g, StockType::FixedBox);
    assert!((mm(&g.size[2]) - 27.432).abs() < 1e-6, "{}", g.size[2]);
    // A switch between two dovetails, or two plain boxes, leaves the sizes alone.
    room_for_tenon(&doc, &mut g, StockType::RelativeDovetail);
    assert!((mm(&g.size[2]) - 27.432).abs() < 1e-6, "{}", g.size[2]);
    // A fixed dovetail's tenon opens at 2/3 of the box across it and follows the box until typed
    // over (George, 2026-12-09 and 2026-12-17).
    use crate::manufacture_stock::drive_tenon_width;
    g.size[0] = "60 mm".into();
    g.size[1] = "30 mm".into();
    g.tenon_width.clear();
    drive_tenon_width(&doc, &mut g);
    assert!((mm(&g.tenon_width) - 20.0).abs() < 1e-3, "along X: 2/3 of Y, {}", g.tenon_width);
    g.tenon_along = 1;
    drive_tenon_width(&doc, &mut g);
    assert!((mm(&g.tenon_width) - 40.0).abs() < 1e-3, "along Y: 2/3 of X, {}", g.tenon_width);
    g.tenon_width = "25 mm".into();
    g.size[0] = "90 mm".into();
    drive_tenon_width(&doc, &mut g);
    assert!((mm(&g.tenon_width) - 25.0).abs() < 1e-3, "typed stays, {}", g.tenon_width);
    // The tenon's height typed over after picking: going back takes off what was added (.080),
    // not the new height (Vera on #391).
    g.tenon_height = "0.25".into();
    g.kind = at(StockType::FixedBox);
    room_for_tenon(&doc, &mut g, StockType::FixedDovetail);
    assert!((mm(&g.size[2]) - 25.4).abs() < 1e-6, "{}", g.size[2]);
    assert_eq!(g.tenon_added, None);
    // A dovetail opened as saved (nothing added here) gives back the tenon's height as it reads.
    g.size[2] = "1.25".into();
    g.kind = at(StockType::FixedBox);
    room_for_tenon(&doc, &mut g, StockType::FixedDovetail);
    assert!((mm(&g.size[2]) - 25.4).abs() < 1e-6, "{}", g.size[2]);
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
    for (id, strategy) in [
        ("cam.operation.pocket", StrategyChoice::Pocket),
        ("cam.operation.drill", StrategyChoice::Drill),
        ("cam.operation.adaptive3d", StrategyChoice::Adaptive3d),
        ("cam.operation.steep_shallow", StrategyChoice::SteepShallow),
        ("cam.operation.flow", StrategyChoice::Flow),
        ("cam.operation.blend", StrategyChoice::Blend),
    ] {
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
    for &(id, _, _) in solidcraft_engine::cmd::CAM_OPERATION_TYPES {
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

/// 2026-12-25: the second side opened on G54 with no material, whatever the first had.
#[test]
fn a_later_setup_starts_with_the_last_ones_offset_and_material() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    let prog = program(&mut h.app);
    let mut first = new_setup_form(&h.app, &prog);
    assert_eq!((first.offset.as_str(), first.material.text.as_str(), first.material.id()), ("G54", "", None));
    first.offset = "G154 P3".into();
    first.material.text = "1018 CRS".into();
    let p = setup_params(&h.app.session.doc, &first).unwrap();
    h.app.run("cam.setup.create", p).unwrap();
    let prog = program(&mut h.app);
    let second = new_setup_form(&h.app, &prog);
    assert_eq!((second.offset.as_str(), second.material.text.as_str()), ("G154 P3", "1018 CRS"));
    let p = setup_params(&h.app.session.doc, &second).unwrap();
    assert_eq!((&p["wcs"]["offset"], &p["material_text"]), (&json!({"kind": "extended", "p": 3}), &json!("1018 CRS")));
    // Typed over, the second keeps its own and the third follows it. The saved pick comes along.
    let mut p = p;
    p["wcs"]["offset"] = json!({"kind": "standard", "number": 56});
    p.as_object_mut().unwrap().remove("material_text");
    p["material"] = json!("steel-1018");
    h.app.run("cam.setup.create", p).unwrap();
    let prog = program(&mut h.app);
    let mut third = new_setup_form(&h.app, &prog);
    assert_eq!((third.offset.as_str(), third.material.id()), ("G56", Some("steel-1018")));
    // Cleared, a new setup sends no material at all.
    third.material.pick = 0;
    assert!(setup_params(&h.app.session.doc, &third).unwrap().get("material").is_none());
    // Another part of the design comes with its own material, and without one the last setup's.
    let last = program(&mut h.app)["setups"][1].clone();
    h.app.session.doc_mut().materials.insert("Other".into(), "6061-T6".into());
    let of = |part: &str| crate::manufacture_material::next_fields(&h.app.session.doc, &[part.to_string()], &last);
    assert_eq!((of("Other").text.as_str(), of("Other").id()), ("6061-T6", None));
    assert_eq!(of("Third").id(), Some("steel-1018"));
}

/// Verify Vera, 2026-12-25: a form that doesn't read said the last setup's sides were cut, and a
/// new vise closed on the part. Only an answer may say so, a bar as wide as the part among them.
#[test]
fn a_new_vise_stays_on_the_stock_until_the_part_s_sides_are_known_to_be_cut() {
    use crate::manufacture_workholding::{follow_stock, fresh_use};
    let vise = json!({"id": "vise", "name": "Vise", "kind": "vise", "source": "test", "model": {"path": "vise.step", "sha256": "0".repeat(64)},
        "parts": [{"name": "base", "bodies": ["Body"], "role": "base"}, {"name": "fixed", "bodies": ["Fixed"], "role": "fixed_jaw"},
                  {"name": "moving", "bodies": ["Moving"], "role": "moving_jaw"}],
        "slide": {"axis": [0.0, 1.0, 0.0], "model_opening": 50.0, "open_max": 200.0, "centering": false}, "jaw_sets": [],
        "seat": {"frame": {"origin": [0.0, 0.0, 50.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, 1.0]}, "jaw_height": 40.0},
        "mounts": [], "stations": [], "min_grip": null, "dovetail": null, "configs": []});
    let vise = serde_json::from_value(vise).unwrap();
    let ctx = egui::Context::default();
    // (how much wider than the part the bar was, whether its sides are cut: no toolpath cut them)
    for (side, cut) in [(5.0, false), (0.0, true)] {
        let mut h = Harness::new();
        h.app.home.open = false;
        h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
        h.app.run("cam.setup.create", json!({"stock_around": {"side": side, "top": 0.0, "bottom": 0.0}})).unwrap();
        let prog = program(&mut h.app);
        let mut f = new_setup_form(&h.app, &prog);
        f.workholding.last_stock = true;
        let mut u = fresh_use(&h.app.session.doc, &vise, &f.workholding);
        u.grip = "5 mm".into();
        f.workholding.uses.push(u);
        refresh_preview(&h.app, &mut f, None);
        let started = std::time::Instant::now();
        while f.workholding.sides_cut.is_none() && started.elapsed().as_secs() < 20 {
            refresh_left(&h.app, &ctx, &mut f);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(f.workholding.sides_cut, Some(cut), "bar {side} mm past the part");
        // A box half typed: the setup doesn't read, so nothing is known of the sides.
        f.workholding.uses[0].grip = "5 mm +".into();
        refresh_preview(&h.app, &mut f, None);
        refresh_left(&h.app, &ctx, &mut f);
        assert_eq!(f.workholding.sides_cut, None);
        let was = f.workholding.uses[0].opening;
        follow_stock(&h.app.session.doc, &mut f.workholding);
        assert_eq!((was, f.workholding.uses[0].opening), (0, 0), "still closed on the stock");
    }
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
    let at = |y: f32| drop_slot(&rows, egui::pos2(50.0, y)).map(|(s, k, _)| (s, k));
    assert_eq!(at(5.0), Some((0, 0)), "above the first setup's row: its start");
    assert_eq!(at(25.0), Some((0, 0)), "upper half: before the row");
    assert_eq!(at(35.0), Some((0, 1)), "lower half: after it");
    assert_eq!(at(65.0), Some((0, 2)), "above the next setup's row: the end of the setup before");
    assert_eq!(at(75.0), Some((1, 0)), "below a setup's row: its start");
    assert_eq!(at(200.0), Some((1, 0)), "below the tree: after the last row");
    let line = drop_slot(&rows, egui::pos2(50.0, 65.0)).map(|(_, _, line)| line.map(|p| (p.x, p.y)));
    assert_eq!(line, Some([(0.0, 60.0), (100.0, 60.0)]), "the line is drawn where it lands");
    assert_eq!(drop_slot(&[], egui::pos2(50.0, 5.0)), None);
    // Two versions of an op beside each other, the second with one operation more.
    let half = |left: f32, top: f32| egui::Rect::from_min_size(egui::pos2(left, top), egui::vec2(50.0, 20.0));
    let beside = [
        (row(0.0), (0, 0), (0, 0)),
        (half(0.0, 20.0), (0, 0), (0, 1)),
        (half(50.0, 20.0), (1, 0), (1, 1)),
        (half(50.0, 40.0), (1, 1), (1, 2)),
        (row(60.0), (0, 1), (2, 0)),
    ];
    let at = |x: f32, y: f32| drop_slot(&beside, egui::pos2(x, y)).map(|(s, k, _)| (s, k));
    assert_eq!([at(20.0, 35.0), at(70.0, 35.0), at(70.0, 55.0)], [Some((0, 1)), Some((1, 1)), Some((1, 2))]);
    assert_eq!([at(-9.0, 35.0), at(120.0, 55.0)], [Some((0, 1)), Some((1, 2))], "past the sides");
    let short = [beside[0], (half(49.99, 20.0), (1, 0), (1, 1))];
    let end = drop_slot(&short, egui::pos2(100.0, 35.0)).map(|(s, k, _)| (s, k));
    assert_eq!(end, Some((1, 1)), "the last column's side is a hair short of the list's");
    let mut w = ManufactureWindow {
        document: String::new(),
        pick: None,
        nc: None,
        nc_pressed: None,
        to_design: None,
        form: None,
        open_forms: Default::default(),
        lent: Vec::new(),
        resized: Vec::new(),
        error: None,
        note: None,
        feed_colours: false,
        also: Vec::new(),
        drag: None,
        looking: None,
        sweep: None,
        opened: false,
        live: crate::manufacture_live::Live::default(),
        live_on: true,
        live_saved: crate::manufacture_live::Saved::default(),
        fixture_files: Default::default(),
        posted_looks: Default::default(),
        saved_toolpaths: Default::default(),
        folded: Vec::new(),
        tabs: Vec::new(),
        aside: None,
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

    // The rows are found again before each drag: the check's count under a toolpath comes when the
    // check is done and pushes the rows below it down.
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

    // One's eye turns all the picked ones' off, and the others' stay.
    let (second, last) = beside_second_to_last(&mut h);
    drag(&mut h, second, last, none, true);
    let eye = at(&mut h, format!("cam:{}:eye", ops[3]));
    h.frame_with(vec![egui::Event::PointerMoved(eye)]);
    h.frame_with(vec![button(eye, true, none)]);
    h.frame_with(vec![button(eye, false, none)]);
    h.frame();
    let shown: Vec<bool> = ops.iter().map(|o| crate::manufacture_toolpath_view::op_shown(&h.ctx, o)).collect();
    assert_eq!(shown, [true, false, false, false]);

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
    // Ctrl adds to them. The rows are found again: the undo made them anew.
    h.frames(2);
    let (second, last) = beside_second_to_last(&mut h);
    drag(&mut h, second, last, none, true);
    let now = at(&mut h, format!("cam:{}:beside", ops[1]));
    let w = h.app.manufacture.as_ref().unwrap();
    let state = (&w.error, &w.note, making::busy(&h.app), w.drag.is_some());
    assert_eq!(picks(&h), ops[1..], "from {second:?} to {last:?}, the first one is at {now:?} after it, {state:?}");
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

    let menu = several_menu(&ops[1..], &setup, &ops[1], false, false);
    let also = json!([ops[2], ops[3]]);
    let row = |id, params| SeveralAction::Row(RowAction::Run(id, params));
    assert_eq!(
        menu.into_iter().map(|(_, a)| a).collect::<Vec<_>>(),
        [
            row(crate::manufacture_toolpath_view::GENERATE_COMMAND, json!({"operation": ops[1], "also": also, "dependents": true})),
            SeveralAction::Change,
            SeveralAction::Row(RowAction::Simulate { setup, operation: Some(ops[1].clone()) }),
            SeveralAction::Eyes(true),
            row("cam.operation.update", json!({"operation": ops[1], "also": also, "suppressed": true})),
            row("cam.operation.delete", json!({"operation": ops[1], "also": also})),
        ]
    );
}

#[test]
fn a_long_setup_line_is_cut_short_before_its_eye() {
    let end = 60.0;
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(220.0, 200.0));
    let detail = "G54 · a machine with a very long name indeed";
    let mut row = None;
    let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
        let band = rows::Band { key: "s1", title: "OP10", detail, open: Some(true), fold_help: "", picked: false, end, warns: false, tight: false };
        row = Some(rows::band(ui, &band).row.rect);
    });
    out.textures_delta.clear();
    let Some(row) = row else { panic!("the row was not drawn") };
    let texts: Vec<egui::Rect> = out
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Text(t) if t.galley.job.text.starts_with("OP10") || t.galley.job.text.starts_with("G54") => Some(t.visual_bounding_rect()),
            _ => None,
        })
        .collect();
    assert_eq!(texts.len(), 2, "the setup's name and its offset were painted");
    for t in texts {
        assert!(t.right() <= row.right() - end + 0.5, "the label {t:?} runs under the eye past {row:?}");
    }
}

/// A name with no room for all of it reads whole on hover; one that fits has no such tip.
#[test]
fn a_toolpath_name_cut_short_reads_whole_on_hover() {
    let label = "EM .375 R.02 Contour the outside of both feet finish 2";
    let tips = |width: f32| {
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| style.interaction.tooltip_delay = 0.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 200.0));
        let mut texts = 0;
        let mut over = egui::pos2(60.0, 10.0);
        for frame in 0..8 {
            let events = if frame < 3 { vec![egui::Event::PointerMoved(over)] } else { Vec::new() };
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(f64::from(frame)), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let mut shown = true;
                let row = crate::manufacture_tree_row::Row {
                    eye: true,
                    key: "op",
                    icon: "cam_setup",
                    name: label,
                    tool: "T3",
                    tool_wrong: false,
                    kind: "2D Contour",
                    time: "2:05",
                    note: false,
                    picked: false,
                    cutting: false,
                    dim: false,
                    marks: 0.0,
                    two_lines: false,
                };
                over = crate::manufacture_tree_row::toolpath(ui, &row, &mut shown).0.rect.center();
            });
            out.textures_delta.clear();
            texts = 0;
            for clipped in &out.shapes {
                crate::ui_kit::test_support::each_shape(&clipped.shape, &mut |shape| {
                    texts += usize::from(matches!(shape, egui::Shape::Text(t) if t.galley.job.text.starts_with("EM .375") && !t.galley.elided));
                });
            }
        }
        texts
    };
    assert_eq!(tips(180.0), 1, "cut short: the whole name is in the tip");
    assert_eq!(tips(900.0), 1, "it fits: the row alone, no tip");
}

/// Bill on small-52: in a narrow panel a setup's row ended in "Ha...". A machine's name is shown in full
/// or not at all, and the work offset stays when the name goes, whatever the setup is called.
#[test]
fn a_setups_row_never_cuts_the_machines_name() {
    let mut h = Harness::new();
    let stock = json!({"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]});
    let setup = h.app.run("cam.setup.create", json!({"name": "OP60", "machine": "haas-umc-750", "stock": stock})).unwrap()["setup"].clone();
    crate::manufacture_window::open(&mut h.app);
    let (mut whole, mut offset_alone) = (0, 0);
    for letters in 1..=24 {
        let name = "n".repeat(letters);
        h.app.run("cam.setup.update", json!({"setup": setup, "name": name})).unwrap();
        h.frames(3);
        for s in &h.shapes {
            crate::test_support::each_shape(&s.shape, &mut |s| {
                if let egui::Shape::Text(t) = s {
                    match t.galley.text() {
                        "G54" => offset_alone += 1,
                        words if words.starts_with("G54 · ") => {
                            assert!(!t.galley.elided, "{letters}: {words}");
                            whole += 1;
                        }
                        _ => {}
                    }
                }
            });
        }
    }
    assert!(whole > 0 && offset_alone > 0, "{whole} {offset_alone}");
}

/// Bill on small-52: a toolpath's second line said "pocket2d".
#[test]
fn a_toolpaths_kind_is_said_as_its_button_on_the_ribbon_says_it() {
    crate::i18n::install();
    for (tag, words) in [("pocket2d", "2D Pocket"), ("adaptive3d", "3D Adaptive"), ("steep_shallow3d", "Steep and Shallow"), ("manual_nc", "Manual NC")] {
        assert_eq!(kind_words(&json!({"kind": {"kind": "three_axis", "strategy": tag}})), words);
    }
}

/// Bill's 30 in plate on small-20: a red 9 stood for 1 problem and 8 warnings, and names were cut
/// to "Roug..." for numbers that were not there.
#[test]
fn a_row_counts_problems_and_warnings_apart_and_a_name_gets_the_room_they_leave() {
    use crate::manufacture_actions::OpCheck;
    use crate::manufacture_tree_row::Row;
    use crate::manufacture_warnings::Counts;
    let marks = |check, found, before, red, other| Marks { check: Some(check), found, before, own: Counts { red, other, quiet: 0 } };
    let drawn = |m: &Marks| {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(220.0, 200.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
            let mut shown = true;
            let room = m.room(ui);
            // One word: a cut falls between two words where it can, which hides a few points.
            let row = Row {
                eye: true,
                key: "op",
                icon: "cam_setup",
                name: "Roughingtheoutsideoftheplatealltheway",
                tool: "",
                tool_wrong: false,
                kind: "",
                time: "",
                note: false,
                picked: false,
                dim: false,
                marks: room,
                two_lines: false,
                cutting: false,
            };
            let (row, _) = crate::manufacture_tree_row::toolpath(ui, &row, &mut shown);
            m.show(ui, row.rect, "op", &Vec::new);
        });
        out.textures_delta.clear();
        // A count stands on a round spot of its colour.
        let spots: Vec<(egui::Rect, egui::Color32)> = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Rect(r) => Some((r.rect, r.fill)),
                _ => None,
            })
            .collect();
        let mut texts: Vec<(f32, f32, String, egui::Color32)> = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) if !t.galley.job.text.is_empty() => {
                    let at = t.visual_bounding_rect();
                    let on = spots.iter().rev().find(|(spot, _)| spot.contains(at.center())).map_or(egui::Color32::TRANSPARENT, |(_, fill)| *fill);
                    Some((at.left(), at.right(), t.galley.job.text.clone(), on))
                }
                _ => None,
            })
            .collect();
        texts.sort_by(|a, b| a.0.total_cmp(&b.0));
        texts
    };
    let t = solidcraft_theme::Tokens::get();
    let bill = drawn(&marks(OpCheck::NotChecked, 0, 0, 1, 8));
    assert_eq!(bill.iter().skip(1).map(|x| (x.2.as_str(), x.3)).collect::<Vec<_>>(), [("8", t.warning), ("1", t.error)], "{bill:?}");
    let most = drawn(&marks(OpCheck::Problems(200), 200, 0, 0, 200));
    assert_eq!(most.iter().skip(1).map(|x| x.2.as_str()).collect::<Vec<_>>(), ["99+", "99+"], "{most:?}");
    for texts in [&bill, &most] {
        assert!(texts.windows(2).all(|w| w[0].1 <= w[1].0), "none runs under the next: {texts:?}");
    }
    let clear = drawn(&marks(OpCheck::Clear, 0, 0, 0, 0));
    assert!(clear.len() == 1 && clear[0].1 > bill[0].1 && bill[0].1 > most[0].1, "{clear:?} {bill:?} {most:?}");
    // What the check found and what the making left undone are one red number; one of before stays
    // faded only while there is nothing of now.
    assert_eq!(marks(OpCheck::Problems(2), 2, 0, 1, 0).problems(), Some((3, true)));
    assert_eq!(marks(OpCheck::Checking, 0, 2, 0, 0).problems(), Some((2, false)));
    assert_eq!(marks(OpCheck::Checking, 0, 2, 1, 0).problems(), Some((1, true)));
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
    // Manual NC sits under MANAGE, beside the tools, not among the cutting operations.
    let mut every: Vec<&str> =
        solidcraft_engine::cmd::CAM_OPERATION_TYPES.iter().map(|&(id, _, _)| id).filter(|&id| id != "cam.operation.manual_nc").collect();
    let mut on_ribbon = ops.clone();
    every.sort();
    on_ribbon.sort();
    assert_eq!(on_ribbon, every, "every operation type has its button on the ribbon");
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

/// George, from the Preview: the tool list read "Ø0.318898 in" for an 8.1 mm drill.
#[test]
fn a_tool_size_reads_to_four_places_in_inch() {
    let inch = solidcraft_engine::doc::Document { units: "in".into(), ..Default::default() };
    assert_eq!(tool_size(&inch, 8.1), "0.3189 in");
    assert_eq!(tool_size(&inch, 16.0), "0.6299 in");
    assert_eq!(tool_size(&inch, 12.7), "0.5000 in");
    let metric = solidcraft_engine::doc::Document::default();
    assert_eq!(tool_size(&metric, 8.1), "8.1 mm");
    assert_eq!(tool_size(&metric, 10.0), "10 mm");
    assert_eq!(tool_size(&metric, 3.175), "3.175 mm");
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

/// A job just opened in the Manufacture tab, two facing operations with no toolpaths yet.
pub(crate) fn two_faces() -> Harness {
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

/// A Face down to `bottom` on [`two_faces`]' part, its tool the setup's only one.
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

/// Draws frames until `done`, a minute at most.
pub(crate) fn wait_for(h: &mut Harness, what: &str, done: &dyn Fn(&Harness) -> bool) {
    for _ in 0..1200 {
        h.frames(1);
        if done(h) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("{what}: never, playback {}", crate::manufacture_playback_view::phase(&h.ctx));
}

/// Simulate on a job opened with its toolpaths generated live reaches a playing playback, and its
/// check runs after (Bill's test of Preview 3d7bb0a4 on the big plate, 2026-12-10: it sat on "Getting the
/// simulation ready" for good).
fn simulate_plays_the_setup(wait_for_live: bool) {
    let mut h = two_faces();
    // Live updates make both toolpaths once the design has sat still for the pause.
    if wait_for_live {
        wait_for(&mut h, "toolpaths made on open", &|h| {
            solidcraft_engine::cmd::manufacture_toolpath::operations_without_toolpath(&h.app.session).is_empty()
                && !making::busy(&h.app)
        });
    } else {
        // Pressed while the live generate still runs: the playback waits for it.
        wait_for(&mut h, "a live generate running", &|h| making::busy(&h.app));
    }
    crate::scenario::clear_handles();
    h.frames(2);
    h.step(&json!({"click": {"handle": "cam:simulate"}})).unwrap();
    wait_for(&mut h, "playing", &|h| crate::manufacture_playback_view::phase(&h.ctx) == "playing");
    wait_for(&mut h, "the check run after it", &|h| {
        h.app.manufacture_actions.check_after.is_none()
            && h.app.manufacture_actions.check.running.is_none()
            && h.app.manufacture_actions.check.done.is_some()
    });
    assert_eq!(crate::manufacture_playback_view::phase(&h.ctx), "playing", "the check's answer leaves the playback open");
}

#[test]
fn simulate_after_the_live_toolpaths_are_made_plays_the_setup() {
    simulate_plays_the_setup(true);
}

#[test]
fn simulate_while_the_live_toolpaths_are_made_plays_the_setup_once_they_are_done() {
    simulate_plays_the_setup(false);
}

/// A generate that starts or ends while someone reaches for Simulate must not slide Stop under
/// the pointer: its lines go under the two buttons, and how far along each toolpath is goes on
/// its own row.
#[test]
fn simulate_post_and_the_stock_box_stay_put_while_toolpaths_are_made() {
    let mut h = two_faces();
    let first = h.app.session.doc.manufacture.setups[0].operations[0].id.clone();
    let row = format!("cam:{first}");
    let making = |h: &Harness| making::busy(&h.app);
    let at = |h: &mut Harness| {
        crate::scenario::clear_handles();
        h.frames(1);
        let shown = |id: &str| crate::scenario::handle_at(id).unwrap_or_else(|| panic!("{id} is drawn"));
        // The rows too: one that moves as the stock is worked out is clicked in the wrong place.
        (shown("cam:simulate"), shown("cam:show-stock"), shown(&row).y)
    };
    wait_for(&mut h, "the first generate", &making);
    wait_for(&mut h, "its toolpaths", &|h| {
        !making(h) && solidcraft_engine::cmd::manufacture_toolpath::operations_without_toolpath(&h.app.session).is_empty()
    });
    let still = at(&mut h);
    // Beside them, or on the next line of a panel too narrow for its word.
    let under = still.1.y - still.0.y;
    assert!((0.0..40.0).contains(&under) && (under > 2.0 || still.1.x > still.0.x), "the In-process stock box is by Simulate: {still:?}");
    // Picking a toolpath brings its color key and its time up under them.
    h.app.manufacture.as_mut().unwrap().pick = Some(Pick::Operation(first.clone()));
    for _ in 0..50 {
        assert_eq!(at(&mut h), still, "a picked toolpath or its stock moved them");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // A change to the first has it made again.
    h.app.run("cam.operation.update", json!({"operation": first, "cutting_feed": 1500.0})).unwrap();
    let mut seen = 0;
    for _ in 0..1200 {
        let now = at(&mut h);
        assert_eq!(now, still, "Simulate or the stock box moved, a generate running: {}", making(&h));
        if making(&h) {
            assert!(crate::scenario::handle_at("cam:generate-stop").is_none_or(|stop| stop.y > now.1.y), "Stop goes under them");
            seen += 1;
        } else if seen > 0 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("the change was never made: {seen} frames");
}

/// George, 2026-12-31: "I would like a see-through solid button, just like we have for the fixture":
/// beside the In-process stock box. It goes back to the see-through the stock was last at.
#[test]
fn the_button_by_the_stock_box_draws_the_stock_solid_and_back_see_through() {
    let mut h = two_faces();
    let at = |h: &mut Harness, id: &str| {
        crate::scenario::clear_handles();
        h.frames(2);
        crate::scenario::handle_at(id)
    };
    assert_eq!(h.app.preferences.cam_stock_opacity, crate::manufacture_stock_view::DEFAULT_OPACITY, "see-through to start with");
    h.app.preferences.cam_stock_opacity = 35;
    h.app.preferences.cam_stock_see_through = 35;
    let (tick, button) = (at(&mut h, "cam:show-stock").unwrap(), at(&mut h, "cam:stock-solid").unwrap());
    assert!(button.x > tick.x && (button.y - tick.y).abs() < 6.0, "beside its box: {tick:?} {button:?}");
    for want in [100, 35, 100] {
        h.step(&json!({"click": {"handle": "cam:stock-solid"}})).unwrap();
        h.frames(2);
        assert_eq!(h.app.preferences.cam_stock_opacity, want);
    }
    // No stock shown, nothing to draw solid; the box stays where it is.
    h.step(&json!({"click": {"handle": "cam:show-stock"}})).unwrap();
    assert_eq!(at(&mut h, "cam:stock-solid"), None);
    assert_eq!(at(&mut h, "cam:show-stock").unwrap(), tick);
}

/// The view button's list turns the toolpaths' second line on and off; it stays open for more than
/// one, and the choice is a preference, so the next start has it.
#[test]
fn the_view_button_switches_between_one_line_and_two_for_each_toolpath() {
    let mut h = two_faces();
    let ops: Vec<String> = h.app.session.doc.manufacture.setups[0].operations.iter().map(|o| o.id.clone()).collect();
    let apart = |h: &mut Harness| {
        crate::scenario::clear_handles();
        h.frames(2);
        let y = |op: &str| crate::scenario::handle_at(&format!("cam:{op}")).unwrap_or_else(|| panic!("{op} is drawn")).y;
        y(&ops[1]) - y(&ops[0])
    };
    assert!(!h.app.preferences.cam_two_lines, "one line each until it is asked for");
    let one = apart(&mut h);
    h.step(&json!({"click": {"handle": "cam:view"}})).unwrap();
    h.frames(2);
    h.step(&json!({"click": {"handle": "menu:cam_two_lines"}})).unwrap();
    assert!(h.app.preferences.cam_two_lines);
    let two = apart(&mut h);
    assert!(two > one * 1.4, "{one} {two}");
    let feed = h.app.manufacture.as_ref().unwrap().feed_colours;
    h.step(&json!({"click": {"handle": "menu:cam_color_by_feed"}})).unwrap();
    assert_eq!(h.app.manufacture.as_ref().unwrap().feed_colours, !feed, "the list stays open for the next");
    h.step(&json!({"click": {"handle": "menu:cam_two_lines"}})).unwrap();
    assert_eq!(apart(&mut h), one);
}

/// Simulate, Post and the In-process stock box stand above the part of the panel that scrolls: a
/// program longer than the screen, a refusal's words or the check's red rows never push them out of
/// sight (George's laptop, 2026-12-23).
#[test]
fn simulate_post_and_the_stock_box_stay_in_sight_above_a_long_list() {
    let mut h = two_faces();
    let at = |h: &mut Harness| {
        crate::scenario::clear_handles();
        h.frames(1);
        ["cam:simulate", "cam:show-stock"].map(|id| crate::scenario::handle_at(id).unwrap_or_else(|| panic!("{id} is drawn")))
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
    h.frames(2);
    assert_eq!(at(&mut h), still);
    let last = h.app.session.doc.manufacture.setups[0].operations.last().unwrap().id.clone();
    let row = crate::scenario::handle_at(&format!("cam:{last}")).unwrap();
    assert!(row.y > still[1].y, "the toolpaths are under them");
}

/// A toolpath's red count of problems is in its own row, so the rows under it don't move when the
/// check finishes (Wren, 2026-12-24), and it stays, faded, from a change until the new check is
/// in: as a line under the row it went away for a second on every Save (Bill's check of the
/// Preview, 2026-12-23).
#[test]
fn a_toolpaths_problems_never_move_the_rows_under_it() {
    use crate::manufacture_actions as actions;
    let mut h = two_faces();
    let setup = h.app.session.doc.manufacture.setups[0].clone();
    let (first, second) = (setup.operations[0].id.clone(), setup.operations[1].id.clone());
    let all_made = |h: &Harness| solidcraft_engine::cmd::manufacture_toolpath::operations_without_toolpath(&h.app.session).is_empty();
    wait_for(&mut h, "the toolpaths", &|h| all_made(h) && !making::busy(&h.app));
    let place = |h: &mut Harness| {
        crate::scenario::clear_handles();
        h.frames(1);
        let at = |id: &str| crate::scenario::handle_at(id).map(|p| p.y);
        (at(&format!("cam:problems:{first}")), at(&format!("cam:{second}")))
    };
    let before = place(&mut h);
    one_problem(&mut h, &first);
    let still = place(&mut h);
    assert!(still.0.is_some() && still.1.is_some(), "{still:?}");
    assert_eq!(still.1, before.1, "the check finished and nothing moved");
    let row = crate::scenario::handle_at(&format!("cam:{first}")).unwrap();
    assert!((still.0.unwrap() - row.y).abs() < 1.0, "the count is in the toolpath's own row");
    h.app.run("cam.operation.update", json!({"operation": first, "cutting_feed": 1500.0})).unwrap();
    let mut seen = 0;
    for _ in 0..1200 {
        let now = place(&mut h);
        if !matches!(actions::operation_check(&h.app, &first), actions::OpCheck::Checking | actions::OpCheck::NotChecked) {
            break;
        }
        assert_eq!(now, still, "after {seen} frames");
        seen += 1;
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(seen > 3, "the change was made and checked again: {seen}");
}

/// A finished check of the first setup as it is now that found one problem, in toolpath `op`.
fn one_problem(h: &mut Harness, op: &str) {
    use crate::manufacture_actions as actions;
    let setup = h.app.session.doc.manufacture.setups[0].id.clone();
    let done = actions::Checked {
        setup: setup.clone(),
        revision: (h.app.session.uid, h.app.session.work_revision()),
        toolpaths: h.app.manufacture_actions.check.now.clone(),
        outcome: actions::simulated(&setup, &json!({"issues": [], "checked": true})),
        problems: vec![(op.to_string(), 1)],
        stick_outs: Vec::new(),
        bites: Default::default(),
        marks: Vec::new(),
        marked_on: 0,
        left: Default::default(),
        every: true,
        finished: true,
        stopped: false,
        so_far: false,
    };
    let check = &mut h.app.manufacture_actions.check;
    (check.running, check.done) = (None, Some(done));
}

/// A setup's row counts the problems on its toolpaths too: folded, it showed nothing of them
/// (Bill's look at small-53, 2026-12-26). Unfolding it moves nothing in the row, and a click opens the list.
#[test]
fn a_folded_setups_row_counts_the_problems_on_its_toolpaths() {
    use crate::manufacture_warnings::{Of, opened};
    let mut h = two_faces();
    let setup = h.app.session.doc.manufacture.setups[0].clone();
    let all_made = |h: &Harness| solidcraft_engine::cmd::manufacture_toolpath::operations_without_toolpath(&h.app.session).is_empty();
    wait_for(&mut h, "the toolpaths", &|h| all_made(h) && !making::busy(&h.app));
    let mark = |h: &mut Harness| {
        crate::scenario::clear_handles();
        h.frames(2);
        crate::scenario::handle_at(&format!("cam:setup-mark:{}", setup.id))
    };
    assert_eq!(mark(&mut h), None);
    one_problem(&mut h, &setup.operations[1].id);
    let open = mark(&mut h).expect("counted");
    h.app.manufacture.as_mut().unwrap().folded.push(setup.id.clone());
    assert_eq!(mark(&mut h), Some(open), "folded");
    h.step(&json!({"click": {"handle": format!("cam:setup-mark:{}", setup.id)}})).unwrap();
    h.frames(2);
    assert_eq!(opened(&h.ctx), Some(Of::Setup(setup.id.clone())));
}

/// With two lines the kind of toolpath gives way to the time it cuts, which was cut to "3…" in the
/// narrowest panel (Bill's look at small-53, 2026-12-26).
#[test]
fn a_rows_second_line_shortens_the_kind_and_never_the_time() {
    let second_line = |width: f32| {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 200.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
            let row = crate::manufacture_tree_row::Row {
                eye: true,
                key: "op",
                icon: "cam_setup",
                name: "Rough",
                tool: "T3",
                tool_wrong: false,
                kind: "3D Adaptive",
                time: "3:21",
                note: false,
                picked: true,
                dim: false,
                marks: 24.0,
                two_lines: true,
                cutting: false,
            };
            crate::manufacture_tree_row::toolpath(ui, &row, &mut true);
        });
        out.textures_delta.clear();
        let mut texts = out.shapes.iter().filter_map(|c| match &c.shape {
            egui::Shape::Text(t) if t.galley.job.text.starts_with("T3") => Some((t.galley.job.text.clone(), t.galley.elided)),
            _ => None,
        });
        texts.next_back().expect("a second line")
    };
    assert_eq!(second_line(300.0), ("T3 · 3D Adaptive · 3:21".to_string(), false));
    let (narrow, cut) = second_line(170.0);
    assert!(narrow.contains('…') && narrow.ends_with(" · 3:21") && !cut, "{narrow}");
}

/// On one line a name keeps its row from the columns' spare room, then from the tool: it read
/// "Face sec…" beside two counts (Bill's look at small-54, 2026-12-26). The time always shows, and
/// what is left out is on hover.
#[test]
fn a_rows_tool_gives_way_to_its_name_and_the_time_never_does() {
    let drawn = |width: f32| {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 200.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
            let row = crate::manufacture_tree_row::Row {
                eye: true,
                key: "op",
                icon: "cam_setup",
                name: "Face the far side",
                tool: "T3",
                tool_wrong: false,
                kind: "Face",
                time: "3:21",
                note: false,
                picked: false,
                dim: false,
                marks: 48.0,
                two_lines: false,
                cutting: false,
            };
            crate::manufacture_tree_row::toolpath(ui, &row, &mut true);
        });
        out.textures_delta.clear();
        let mut texts: Vec<(String, bool, egui::Rect)> = Vec::new();
        for clipped in &out.shapes {
            crate::ui_kit::test_support::each_shape(&clipped.shape, &mut |shape| {
                if let egui::Shape::Text(t) = shape {
                    texts.push((t.galley.job.text.clone(), t.galley.elided, t.visual_bounding_rect()));
                }
            });
        }
        texts
    };
    let has = |texts: &[(String, bool, egui::Rect)], words: &str| texts.iter().any(|(t, cut, _)| t == words && !cut);
    // From wide to narrow: all of it, then no tool, then the name is cut.
    let looks: Vec<(bool, bool)> = (0..60)
        .map(|k| {
            let texts = drawn(330.0 - 4.0 * k as f32);
            assert!(has(&texts, "3:21"), "the time at {}", 330 - 4 * k);
            for (i, a) in texts.iter().enumerate() {
                assert!(texts.iter().skip(i + 1).all(|b| !a.2.intersects(b.2)), "{a:?} on another at {}", 330 - 4 * k);
            }
            (has(&texts, "Face the far side"), has(&texts, "T3"))
        })
        .collect();
    assert_eq!(looks.first(), Some(&(true, true)));
    assert!(looks.contains(&(true, false)), "the tool goes first: {looks:?}");
    let cut = looks.iter().position(|l| !l.0).expect("narrow enough to cut it");
    assert!(looks[cut..].iter().all(|l| !l.0));
    assert!(looks[..cut].iter().any(|l| !l.1) && looks[..cut].windows(2).all(|w| w[0].1 || !w[1].1), "{looks:?}");
}

/// Each setup keeps its own check while what that check read is as it was: saving a second setup
/// took the green off every toolpath of the first, and nothing checked them again while the second
/// was shown (George's first part, 2026-12-25).
#[test]
fn a_second_setup_leaves_the_first_ones_checks_standing() {
    use crate::manufacture_actions::{OpCheck, found_for_post, operation_check};
    let mut h = two_faces();
    let first = h.app.session.doc.manufacture.setups[0].clone();
    let ops: Vec<String> = first.operations.iter().map(|o| o.id.clone()).collect();
    let checked = |h: &Harness, ids: &[String]| ids.iter().all(|o| !matches!(operation_check(&h.app, o), OpCheck::NotChecked | OpCheck::Checking));
    wait_for(&mut h, "the first setup's check", &|h| checked(h, &ops));
    let marks = |h: &Harness| ops.iter().map(|o| operation_check(&h.app, o)).collect::<Vec<_>>();
    let was = marks(&h);
    let lines = found_for_post(&h.app, &first.id);
    assert!(lines.is_some());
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
    // What the first one's check said is listed and posted from while the second is shown.
    assert_eq!(found_for_post(&h.app, &first.id), lines);
    // The first one picked again is not checked again, and a post takes its lines.
    h.app.manufacture.as_mut().unwrap().pick = Some(Pick::Setup(first.id.clone()));
    h.frames_at_rest(3.0, 0.1);
    assert!(h.app.manufacture_actions.check.running.is_none() && checked(&h, std::slice::from_ref(&third)));
    assert_eq!((marks(&h), found_for_post(&h.app, &first.id)), (was.clone(), lines));
    // A change to the first is a change for both: the second is cut after it.
    h.app.run("cam.operation.update", json!({"operation": ops[0], "cutting_feed": 1500.0})).unwrap();
    let now: Vec<OpCheck> = ops.iter().chain([&third]).map(|o| operation_check(&h.app, o)).collect();
    assert!(now.iter().all(|c| *c == OpCheck::NotChecked), "{now:?}");
    wait_for(&mut h, "the first setup checked again", &|h| checked(h, &ops));
    // The second is then checked too, with the first still picked and its own check as it was.
    let shown = marks(&h);
    wait_for(&mut h, "the check of the setup not picked", &|h| {
        assert_eq!(marks(h), shown);
        checked(h, std::slice::from_ref(&third))
    });
    assert_eq!(h.app.manufacture_actions.check.done.as_ref().map(|d| d.setup.as_str()), Some(first.id.as_str()));
    h.frames_at_rest(3.0, 0.1);
    assert!(h.app.manufacture_actions.check.running.is_none(), "both are checked, and nothing starts again");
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
        assert!(ops.iter().all(|o| operation_check(&h.app, o) == OpCheck::NotChecked), "another part, not checked yet");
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

/// A toolpath's own warnings are counted in its row, so a Generate that ends with some moves
/// nothing (Vera, 2026-12-24); why a toolpath cuts nothing is said under its row, and keeps its
/// place while it is made again.
#[test]
fn a_generate_that_ends_with_warnings_moves_no_row() {
    let mut h = two_faces();
    let operations = &h.app.session.doc.manufacture.setups[0].operations;
    let (first, second) = (operations[0].id.clone(), operations[1].id.clone());
    let at = |h: &mut Harness, id: String| {
        crate::scenario::clear_handles();
        h.frames(1);
        crate::scenario::handle_at(&id).map(|p| p.y)
    };
    let row = at(&mut h, format!("cam:{second}")).unwrap();
    let all_made = |h: &Harness| solidcraft_engine::cmd::manufacture_toolpath::operations_without_toolpath(&h.app.session).is_empty();
    let quiet = |h: &Harness| all_made(h) && !making::busy(&h.app);
    // Its bottom on a face the part does not have: made at the height it had, and said.
    let setups = &mut std::sync::Arc::make_mut(&mut h.app.session.doc_mut().manufacture).setups;
    let kind = &mut setups[0].operations[0].kind;
    let mut edited = serde_json::to_value(&*kind).unwrap();
    let at_height = |z: f64| json!({"from": {"kind": "absolute"}, "offset": z});
    edited["passes"]["height_refs"] = json!({"top": at_height(21.0), "bottom": {"from": {"kind": "face", "face": "Part::gone"}, "offset": 0.0},
        "clearance": at_height(35.0), "retract": at_height(25.0)});
    *kind = serde_json::from_value(edited).unwrap();
    wait_for(&mut h, "the toolpaths", &quiet);
    let count = at(&mut h, format!("cam:problems:{first}")).expect("what it left undone is counted");
    let own = at(&mut h, format!("cam:{first}")).unwrap();
    assert!((count - own).abs() < 1.0, "in the toolpath's own row: {count}, {own}");
    assert_eq!(at(&mut h, format!("cam:{second}")), Some(row), "nothing moved");

    // One that cuts nothing says why under its row, also while it is made again: its stepover is
    // wider than the tool.
    let to = |h: &mut Harness, stepover: f64| {
        let passes = json!({"top": 21.0, "bottom": 20.5, "stepdown": 0.5, "stepover": stepover, "radial_stock_to_leave": 0.0,
            "axial_stock_to_leave": 0.0, "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
        let kind = json!({"kind": "three_axis", "strategy": "face", "passes": passes});
        h.app.run("cam.operation.update", json!({"operation": first, "kind": kind})).unwrap();
    };
    to(&mut h, 15.0);
    wait_for(&mut h, "the empty toolpath", &quiet);
    let under = at(&mut h, format!("cam:{second}")).unwrap();
    assert!(under > row, "why it cuts nothing is under it: {under}, {row}");
    to(&mut h, 16.0);
    assert!(!all_made(&h));
    for _ in 0..200 {
        assert_eq!(at(&mut h, format!("cam:{second}")), Some(under));
        if quiet(&h) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    to(&mut h, 7.0);
    wait_for(&mut h, "the toolpath again", &quiet);
    assert_eq!(at(&mut h, format!("cam:{second}")), Some(row), "it cuts again, and the line is gone");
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
        first_op: 40,
        ..Default::default()
    };
    let folder_text = h.app.preferences.cam_tool_library.clone();
    h.app.run("cam.shop_defaults.save", json!({"folder": folder_text, "defaults": d, "base": null})).unwrap();
    assert!(shop_defaults(&mut h.app).is_none(), "read once a minute: the forms keep the last read");
    forget_shop_defaults();
    let shop = shop_defaults(&mut h.app);
    assert_eq!(shop.as_ref(), Some(&d));
    assert_eq!([new_op_number(&h.app, None), new_op_number(&h.app, shop.as_ref())], ["50", "40"]);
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
    assert_eq!(edit.stock.round_to, "0 in", "not rounded shows 0, never a blank box");
    assert_eq!(edit.workholding.parallels_height, "1.5 in");
}

/// One clearance to fixtures for the whole setup, so a job in low jaws has it typed once.
#[test]
fn a_setup_has_its_clearance_to_fixtures_beside_and_over_them() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("document.units", json!({"units": "in"})).unwrap();
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    let id = h.app.run("cam.setup.create", json!({})).unwrap()["setup"].as_str().unwrap().to_string();
    let open = |h: &mut Harness| {
        let prog = program(&mut h.app);
        edit_setup_form(&h.app, &prog, &prog["setups"][0])
    };
    let sent = |h: &Harness, f: &SetupForm| setup_params(&h.app.session.doc, f).map(|p| p.get("fixture_avoid").cloned());
    let mut f = open(&mut h);
    assert_eq!(f.workholding.clearance, ["0.1 in", "0.1 in"], "never blank");
    assert_eq!(sent(&h, &f), Ok(None), "left alone, it says nothing");
    f.workholding.clearance = [".003".into(), ".25".into()];
    let set = sent(&h, &f).unwrap().unwrap();
    let near = |k: &str, mm: f64| (set["set"][k].as_f64().unwrap() - mm).abs() < 1e-9;
    assert!(near("radial", 0.0762) && near("axial", 6.35), "the wall's beside, the floor's over: {set}");
    h.app.run("cam.setup.update", json!({"setup": id, "fixture_avoid": set})).unwrap();
    let mut f = open(&mut h);
    assert_eq!(f.workholding.clearance, ["0.003 in", "0.25 in"]);
    assert_eq!(sent(&h, &f), Ok(None), "opened and saved as it is");
    f.workholding.clearance[1] = "0".into();
    assert_eq!(sent(&h, &f).unwrap().unwrap()["set"]["axial"], 0.0, "none at all is fine");
    f.workholding.clearance = [" ".into(), String::new()];
    assert_eq!(sent(&h, &f), Ok(Some(json!({"set": null}))), "emptied, it is the shop's own again");
    f.workholding.clearance = [".1".into(), String::new()];
    let set = sent(&h, &f).unwrap().unwrap();
    assert!((set["set"]["radial"].as_f64().unwrap() - 2.54).abs() < 1e-9, "typed, the shop's distance is the setup's own: {set}");
    f.workholding.clearance = [".1".into(), "-.01".into()];
    assert!(sent(&h, &f).unwrap_err().contains("Clearance to fixtures"));
}

/// The rows that make the next setup and the next toolpath are always the last of their list: with
/// nothing made, after each one made, and with a form open.
#[test]
fn the_rows_for_a_new_setup_and_toolpath_stay_under_what_is_made() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    h.app.ui.tab = TAB.into();
    open(&mut h.app);
    h.frames(4);
    let click = |h: &mut Harness, on: &str| {
        h.step(&json!({"click": {"handle": on}})).unwrap();
        h.frames(4);
    };
    let top = |of: &str| crate::scenario::rect_of(of).unwrap_or_else(|| panic!("{of} is shown")).top();
    let row = |of: &str| solidcraft_ui_registry::handle_at(&format!("cam:{of}")).unwrap_or_else(|| panic!("{of} is shown")).y;
    click(&mut h, "cam:create-setup");
    assert!(matches!(h.app.manufacture.as_ref().unwrap().form, Some(Form::Setup(_))), "the new setup's form");
    top("cam:create-setup");
    h.app.manufacture.as_mut().unwrap().form = None;
    let setups = [0, 1].map(|_| h.app.run("cam.setup.create", json!({})).unwrap()["setup"].as_str().unwrap().to_string());
    h.frames(4);
    let add = setups.each_ref().map(|id| format!("cam:create-toolpath:{id}"));
    assert!(top(&add[0]) < top(&add[1]) && top(&add[1]) < top("cam:create-setup"), "one under each setup, then the next setup");

    let tool = json!({"id": "fm2", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "face_mill", "description": "",
        "vendor": null, "product_id": null, "diameter": 50.8, "corner_radius": 0.0, "tip_angle": null, "flute_length": 10.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 20.0, "flutes": 5,
        "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null, "presets": []});
    h.app.run("cam.tools.add", json!({"tools": [tool]})).unwrap();
    let passes = json!({"top": 0.0, "bottom": -1.0, "stepdown": 1.0, "stepover": 5.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
                        "clearance_height": 15.0, "retract_height": 5.0, "ramp_angle": null, "lead_radius": 1.0});
    let kind = json!({"kind": "three_axis", "strategy": "face", "passes": passes});
    for _ in 0..2 {
        let made = face_made(&mut h.app, &setups[0], &kind);
        h.frames(4);
        assert!(row(&made) < top(&add[0]) && top(&add[0]) < top(&add[1]), "under the last toolpath");
        // Pressed, it makes the next one in its own setup, and it is still there under that one.
        click(&mut h, &format!("cam:{made}"));
        click(&mut h, &add[0]);
        let w = h.app.manufacture.as_ref().unwrap();
        assert!(matches!(&w.form, Some(Form::Operation(f)) if f.setup == setups[0]), "a new toolpath in it");
        assert!(top("cam:new-toolpath-row") < top(&add[0]));
        h.app.manufacture.as_mut().unwrap().form = None;
        h.frames(2);
        assert_eq!(h.app.manufacture.as_ref().unwrap().pick, Some(Pick::Operation(made)), "closed: what was picked is back");
    }
    // A folded setup has none.
    click(&mut h, &format!("cam:fold:{}", setups[0]));
    assert!(crate::scenario::rect_of(&add[0]).is_none());
    top(&add[1]);
}

/// The shop's starting values are read beside the window while the workspace is up, so a form that
/// opens has them without looking at the shared drive; a drive that drops out leaves them.
#[test]
fn the_shops_defaults_are_read_beside_the_window() {
    let folder = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-shop-defaults-beside-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.preferences.cam_tool_library = folder.to_string_lossy().into_owned();
    let text = h.app.preferences.cam_tool_library.clone();
    let d = solidcraft_cam_library::shop_defaults::ShopDefaults { stock_round_to: 0.125 * 25.4, ..Default::default() };
    h.app.run("cam.shop_defaults.save", json!({"folder": text, "defaults": d, "base": null})).unwrap();
    forget_shop_defaults();
    h.app.ui.tab = TAB.into();
    let kept = |h: &mut Harness| {
        for _ in 0..500 {
            h.frames(1);
            if SHOP_DEFAULTS.with(|c| c.borrow().settled()) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the shop's file was not read beside the window");
    };
    kept(&mut h);
    std::fs::remove_dir_all(&folder).unwrap();
    assert_eq!(shop_defaults(&mut h.app).as_ref(), Some(&d), "kept: the folder is gone and the form still has them");

    // A minute on, the read finds no folder: the values stay.
    let read_at = || SHOP_DEFAULTS.with(|c| c.borrow().read_at());
    SHOP_DEFAULTS.with(|c| c.borrow_mut().age(crate::manufacture_shop_file::FRESH));
    let before = read_at();
    h.frames(1);
    kept(&mut h);
    assert!(read_at() != before, "it was looked at again");
    assert_eq!(shop_defaults(&mut h.app).as_ref(), Some(&d));

    // A save on Preferences forgets them.
    forget_shop_defaults();
    assert!(shop_defaults(&mut h.app).is_none());
}

/// Simulate on a two-operation job with its toolpaths made reaches a playing playback, and the
/// check it starts finishes beside it (Bill's test of Preview 3d7bb0a4 on the big plate, 2026-12-10:
/// the playback sat on "Getting the simulation ready" for good). Ported from Gus's
/// cam-preview-sim-fix2, where the toolpaths come from live generation.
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

/// Every tool type has its own picture of its shape (George, 2026-12-20), and a tool row picks
/// it from the command's `kind` tag; a type the build doesn't know shows the plain tool.
#[test]
fn every_tool_type_has_its_own_shape_icon() {
    use solidcraft_engine::doc::manufacture::model::ToolKind as K;
    let kinds = [
        K::FlatEndMill,
        K::BallEndMill,
        K::BullNoseEndMill,
        K::ChamferMill,
        K::FaceMill,
        K::SlotMill,
        K::LollipopMill,
        K::TaperedMill,
        K::DovetailMill,
        K::ThreadMill,
        K::Drill,
        K::SpotDrill,
        K::CenterDrill,
        K::CounterSink,
        K::CounterBore,
        K::Reamer,
        K::BoringBar,
        K::Tap,
        K::Probe,
        K::Other,
    ];
    let mut seen = std::collections::HashSet::new();
    for kind in kinds {
        let icon = tool_kind_icon(kind);
        assert!(seen.insert(icon), "{kind:?}: {icon} twice");
        assert!(!solidcraft_look::icons::SET.resolve(icon).placeholder, "{kind:?}: no artwork for {icon}");
    }
}

#[test]
fn a_long_forms_scroll_bar_runs_in_the_side_room_not_over_its_fields() {
    // A form taller than the panel, drawn with its side room as the docked panel draws it.
    let ctx = egui::Context::default();
    let (mut field_right, mut room_right, mut panel_right) = (0.0, 0.0, 0.0);
    let mut out = ctx.run_ui(
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 200.0))), ..Default::default() },
        |ui| {
            panel_right = ui.max_rect().right();
            side_room(ui, |ui| {
                room_right = ui.max_rect().right();
                with_pinned_buttons(ui, "cam_test_form", None, |ui| {
                    for k in 0..40 {
                        let r = ui.add(egui::TextEdit::singleline(&mut format!("field {k}")).desired_width(f32::INFINITY));
                        field_right = f32::max(field_right, r.rect.right());
                    }
                });
            });
        },
    );
    out.textures_delta.clear();
    // The fields end where the side room starts, as before; the scroll bar has the side room.
    assert!((field_right - room_right).abs() < 0.5, "fields end at {field_right}, room at {room_right}");
    assert!(panel_right - field_right >= side_space() - 0.5, "panel {panel_right}, fields {field_right}");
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
    // Turned so the part's X is up, the sizes turn with it; an extra around it given then counts.
    let dir = |k: &str| DIRECTIONS.iter().position(|(key, _)| solidcraft_ui_text::tr_by_id(key) == k);
    (f.place.z, f.place.x) = (dir("+X"), dir("+Y"));
    assert!(f.place.z.is_some() && f.place.x.is_some());
    follow_stock_sizes(&h.app, &mut f);
    assert_eq!(f.stock.size, [inch(1.0), inch(0.5), inch(2.0)]);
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
    // Around the part the tenon goes in the extra under it: on to a fixed blank and back to a
    // plain fixed box, the height has it once and then not at all.
    let kind = |f: &mut SetupForm, to: StockType| {
        let before = f.stock.stock_type();
        f.stock.kind = index_of(to);
        crate::manufacture_stock::room_for_tenon(&doc, &mut f.stock, before);
        pick_again(&h.app, f);
    };
    kind(&mut f, StockType::RelativeBox);
    f.stock.bottom = inch(0.0);
    kind(&mut f, StockType::RelativeDovetail);
    assert_eq!(f.stock.bottom, inch(0.08));
    kind(&mut f, StockType::FixedDovetail);
    assert_eq!(f.stock.size[2], inch(2.58));
    kind(&mut f, StockType::FixedBox);
    assert_eq!((f.stock.size[2].as_str(), f.stock.bottom.as_str()), (inch(2.5).as_str(), inch(0.0).as_str()));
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

/// A line that comes or goes over a form's buttons between the press and the release, like what a
/// check found, doesn't lose the click.
#[test]
fn a_press_on_a_forms_buttons_holds_while_a_line_comes_over_them() {
    crate::i18n::install();
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 400.0));
    let mut time = 0.0;
    // Whether Post was pressed in a frame with `lines` lines over the buttons.
    let mut frame = |lines: usize, events: Vec<egui::Event>| {
        time += 0.05;
        let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() };
        let mut pressed = false;
        let mut out = ctx.run_ui(input, |ui| {
            with_pinned_checks(ui, "test_press", false, None, None, |ui| {
                for _ in 0..lines {
                    ui.label("a line");
                }
                let post = (tr!("manufacture.output.post"), "cam_post", true);
                pressed = form_buttons_first(ui, post, || Err("never saved".into()), &mut None, &mut None).1;
            });
        });
        out.textures_delta.clear();
        pressed
    };
    let button = |pos, pressed| {
        let modifiers = egui::Modifiers::NONE;
        vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers }]
    };
    frame(1, vec![]);
    let at = crate::scenario::handle_at("cam:form-first").expect("Post is drawn");
    for (before, after) in [(1, 1), (1, 2), (2, 1)] {
        frame(before, vec![]);
        assert!(!frame(before, button(at, true)));
        assert!(frame(after, button(at, false)), "{before} lines, then {after}");
    }
}

/// Two forms in view at once, like the tool form beside a toolpath's: a press on one's button
/// counts in that one alone.
#[test]
fn a_press_in_one_form_is_not_a_press_in_the_other() {
    crate::i18n::install();
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0));
    let mut time = 0.0;
    // Where each form's Post is, and whether it was pressed.
    let mut frame = |events: Vec<egui::Event>| {
        time += 0.05;
        let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() };
        let mut forms = Vec::new();
        let mut out = ctx.run_ui(input, |ui| {
            forms.clear();
            let (left, right) = ui.max_rect().split_left_right_at_fraction(0.5);
            for (salt, half) in [("test_left", left), ("test_right", right)] {
                let mut half = ui.new_child(egui::UiBuilder::new().max_rect(half));
                with_pinned_checks(&mut half, salt, false, None, None, |ui| {
                    let post = (tr!("manufacture.output.post"), "cam_post", true);
                    let pressed = form_buttons_first(ui, post, || Err("never saved".into()), &mut None, &mut None).1;
                    forms.push((crate::scenario::handle_at("cam:form-first").expect("Post is drawn"), pressed));
                });
            }
        });
        out.textures_delta.clear();
        forms
    };
    let button = |pos, pressed| {
        let modifiers = egui::Modifiers::NONE;
        vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers }]
    };
    frame(vec![]);
    let at: Vec<egui::Pos2> = frame(vec![]).iter().map(|form| form.0).collect();
    assert!(at[0].x < 300.0 && at[1].x > 300.0, "side by side: {at:?}");
    for (pressed, pos) in at.iter().enumerate() {
        frame(button(*pos, true));
        let counted: Vec<bool> = frame(button(*pos, false)).iter().map(|form| form.1).collect();
        assert_eq!(counted, [pressed == 0, pressed == 1]);
    }
}

/// Why Save was refused shows right over Save and Cancel, in view however long the form is and
/// wherever it is scrolled to (a hands-on try, 2026-12-22: it was only at the form's top).
#[test]
fn a_refused_save_says_why_beside_the_buttons() {
    crate::i18n::install();
    refused_save_says(tr!("ui.cam.bad_op_number"));
    // One that wraps to several lines shows its last line whole.
    refused_save_says(&"Diameter: this is a longer reason. ".repeat(4));
}

fn refused_save_says(why: &str) {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 400.0));
    let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
    let why = why.trim().to_string();
    let mut out = ctx.run_ui(input, |ui| {
        with_pinned_buttons(ui, "test_form", Some(&why), |ui| {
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
    let strip_bottom = f64::from(400.0 - ui_kit::row_height() * 1.6);
    assert!(reason.y1 + f64::from(solidcraft_theme::Tokens::get().space_6) <= strip_bottom + 0.5, "cut off: {reason:?} {strip_bottom}");
}

/// A block in inches with a new setup's form open, as from Manufacture > New Setup.
fn new_setup_open() -> (Harness, SetupForm) {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.preferences.default_units = "in".into();
    h.app.run("document.units", json!({"units": "in"})).unwrap();
    h.app.run("solid.box", json!({"length": 4.0, "width": 3.0, "height": 1.0, "body_name": "Part"})).unwrap();
    h.app.ui.tab = TAB.into();
    h.app.start("cam.setup.create");
    h.frames(2);
    let form = match h.app.manufacture.as_ref().and_then(|w| w.form.clone()) {
        Some(Form::Setup(f)) => *f,
        other => panic!("a setup form: {other:?}"),
    };
    (h, form)
}

/// The setup form alone in a panel this wide and tall enough for all of it.
struct Panel {
    ctx: egui::Context,
    size: egui::Vec2,
}

impl Panel {
    fn new(width: f32) -> Panel {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        Panel { ctx, size: egui::vec2(width, 2400.0) }
    }

    /// One frame; every control's place, by role.
    fn frame(&self, app: &mut SolveApp, f: &mut SetupForm, events: Vec<egui::Event>) -> Vec<(egui::accesskit::Role, egui::accesskit::Rect)> {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, self.size);
        let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
        let (mut run, mut error) = (None, None);
        let mut out = self.ctx.run_ui(input, |ui| {
            setup_form(app, ui, f, &mut run, &mut error);
        });
        out.textures_delta.clear();
        assert!(run.is_none(), "nothing runs until Save");
        let nodes = out.platform_output.accesskit_update.expect("a tree").nodes;
        nodes.iter().filter_map(|(_, n)| Some((n.role(), n.bounds()?))).collect()
    }

    fn press(&self, app: &mut SolveApp, f: &mut SetupForm, target: &str) {
        let pos = crate::scenario::handle_at(target).unwrap_or_else(|| panic!("{target} is shown"));
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        self.frame(app, f, vec![egui::Event::PointerMoved(pos), button(true)]);
        self.frame(app, f, vec![button(false)]);
        self.frame(app, f, Vec::new());
    }
}

/// Every kind of stock and of zero draws on the one-page setup form, narrow and wide, with every
/// box and tick inside the panel (George, 2026-12-23: "Yes, build it like this").
#[test]
fn the_setup_form_stays_inside_its_panel_for_every_stock_and_zero() {
    use crate::manufacture_setup::Origin;
    use crate::manufacture_stock::STOCK_TYPES;
    use egui::accesskit::Role;
    crate::i18n::install();
    let (mut h, form) = new_setup_open();
    for width in [280.0, 340.0, 520.0] {
        let zeros = [Origin::Stock([0, 0, 2]), Origin::Model([1, 1, 0]), Origin::Picks(Vec::new()), Origin::AsSet];
        for (kind, zero) in (0..STOCK_TYPES.len()).zip(zeros.iter().cycle()) {
            let panel = Panel::new(width);
            let mut f = form.clone();
            (f.stock.kind, f.place.origin) = (kind, zero.clone());
            let mut nodes = Vec::new();
            for _ in 0..3 {
                nodes = panel.frame(&mut h.app, &mut f, Vec::new());
            }
            assert_eq!(f.stock.kind, kind, "drawing the form changes nothing");
            let off: Vec<_> = nodes
                .iter()
                .filter(|(role, _)| matches!(role, Role::TextInput | Role::ComboBox | Role::CheckBox | Role::Button | Role::RadioButton))
                .filter(|(_, b)| b.x0 < -0.5 || b.x1 > f64::from(width) + 0.5)
                .collect();
            assert!(off.is_empty(), "{:?} at {width}: {off:?}", STOCK_TYPES[kind].0);
        }
    }
}

/// A picture of the stock sets its shape and keeps "Fixed size" as it was; a dot on the picture
/// from above sets zero's X and Y and leaves its Z.
#[test]
fn stock_pictures_and_zero_dots_set_what_they_show() {
    use crate::manufacture_setup::Origin;
    use crate::manufacture_stock::{StockType, index_of};
    crate::i18n::install();
    let (mut h, mut f) = new_setup_open();
    let panel = Panel::new(340.0);
    f.stock.kind = index_of(StockType::RelativeBox);
    f.place.origin = Origin::Stock([0, 0, 2]);
    for _ in 0..3 {
        panel.frame(&mut h.app, &mut f, Vec::new());
    }
    panel.press(&mut h.app, &mut f, "cam:stock-shape:tube");
    assert_eq!(f.stock.stock_type(), StockType::RelativeTube);
    f.stock.kind = index_of(StockType::FixedTube);
    panel.frame(&mut h.app, &mut f, Vec::new());
    panel.press(&mut h.app, &mut f, "cam:stock-shape:box");
    assert_eq!(f.stock.stock_type(), StockType::FixedBox, "a fixed size stays a fixed size");
    assert!(!f.stock.has_blank_size(), "and never starts blank: {:?}", f.stock.size);
    panel.press(&mut h.app, &mut f, "cam:zero-dot:21");
    assert_eq!(f.place.origin, Origin::Stock([2, 1, 2]));
    panel.press(&mut h.app, &mut f, "cam:zero-on:part");
    assert_eq!(f.place.origin, Origin::Model([2, 1, 2]), "the same place, on the part");
    panel.press(&mut h.app, &mut f, "cam:zero-dot:00");
    assert_eq!(f.place.origin, Origin::Model([0, 0, 2]));
}

/// The stock's shapes are on one line, and so are the fixtures' kinds, also in the panel as it
/// opens; a kind pressed shows its fixtures as pictures, three across, or one to a line, and the
/// one pressed goes in the setup (George, 2026-12-26: "Yes, build it").
#[test]
fn stock_shapes_and_fixture_kinds_are_on_one_line_and_fixtures_three_across() {
    use crate::manufacture_fixture_build::tests::vise;
    use solidcraft_engine::doc::manufacture::model::FixtureDef;
    crate::i18n::install();
    let (mut h, mut f) = new_setup_open();
    h.app.preferences.cam_fixture_library = "/none".into();
    let panel = Panel::new(236.0);
    panel.frame(&mut h.app, &mut f, Vec::new());
    f.workholding.library_note = None;
    f.workholding.library = (0..4).map(|k| FixtureDef { id: format!("v{k}"), name: format!("PN-{k}00"), ..vise() }).collect();
    f.workholding.library[3].nickname = Some("Big blue".into());
    for _ in 0..3 {
        panel.frame(&mut h.app, &mut f, Vec::new());
    }
    let rect = |target: &str| crate::scenario::rect_of(target).unwrap_or_else(|| panic!("{target} is shown"));
    for line in [["cam:stock-shape:box", "cam:stock-shape:tube", "cam:stock-shape:other"], ["cam:fix-add:0", "cam:fix-add:2", "cam:fix-add:4"]] {
        let [a, b, c] = line.map(rect);
        assert!(a.top() == b.top() && b.top() == c.top() && a.right() < b.left() && b.right() < c.left(), "{line:?}: {a} {b} {c}");
        assert!(a.height() < 62.0 && c.right() <= 236.0, "{line:?}: {a} {c}");
    }
    panel.press(&mut h.app, &mut f, "cam:fix-add:0");
    // The one with a nickname first, then three across.
    let [first, second, third, fourth] = ["v3", "v0", "v1", "v2"].map(|k| rect(&format!("cam:fix-piece:{k}")));
    assert!(first.top() == third.top() && first.right() < second.left() && second.right() < third.left(), "{first} {second} {third}");
    assert!(fourth.top() >= first.bottom(), "{fourth}");
    // The one with the star goes before them all.
    f.workholding.default_fixture = Some("v2".into());
    panel.frame(&mut h.app, &mut f, Vec::new());
    assert_eq!(rect("cam:fix-piece:v2"), first);
    f.workholding.default_fixture = None;
    h.app.preferences.cam_fixture_pictures = false;
    panel.frame(&mut h.app, &mut f, Vec::new());
    assert!(rect("cam:fix-piece:v0").top() >= rect("cam:fix-piece:v3").bottom(), "one to a line");
    let top = rect("cam:fix-piece:v3").top();
    f.workholding.build.find = "pn-2".into();
    panel.frame(&mut h.app, &mut f, Vec::new());
    assert_eq!(rect("cam:fix-piece:v2").top(), top, "the one found is the first line");
    panel.press(&mut h.app, &mut f, "cam:fix-piece:v2");
    assert_eq!(f.workholding.uses.iter().map(|u| u.def.id.as_str()).collect::<Vec<_>>(), ["v2"]);
}

/// With no fixture the form says so where the fixture goes and again over Save; a fixture picked
/// clears both (George, 2026-12-23).
#[test]
fn a_setup_with_nothing_holding_the_stock_says_so_twice() {
    crate::i18n::install();
    let (mut h, mut f) = new_setup_open();
    let panel = Panel::new(340.0);
    for _ in 0..2 {
        panel.frame(&mut h.app, &mut f, Vec::new());
    }
    assert!(crate::scenario::handle_at("cam:fix-asked").is_some());
    let (checks, lines) = setup_checks(&h.app.session.doc, &f);
    assert_eq!(checks.line, tr!("ui.cam.fix_nothing_holds"));
    assert!(checks.tone == ui_kit::StatusTone::Warning && lines.iter().all(|l| !l.red), "said, never in the way of Save");
    assert_eq!(checks.then == Then::Show, lines.iter().any(|l| l.text != checks.line), "Show only where the list says more");
    assert!(setup_params(&h.app.session.doc, &f).is_ok());
    f.workholding.design.push("Clamp".into());
    let (checks, lines) = setup_checks(&h.app.session.doc, &f);
    assert_eq!((checks.line.as_str(), checks.then, lines.len()), (tr!("ui.cam.setup_ready"), Then::Nothing, 0));
}

/// Bill, 2026-12-23: a Kurt on 1.5 in stock stood above it and the form said "Ready to save". The
/// grip starts under the stock's top and follows it; one typed too deep is said over Save.
#[test]
fn a_vise_starts_under_the_stocks_top_and_jaws_above_it_are_said() {
    crate::i18n::install();
    let (mut h, mut f) = new_setup_open();
    crate::manufacture_fixture_build::add(&h.app.session.doc, &mut f.workholding, &crate::manufacture_fixture_build::tests::vise());
    let panel = Panel::new(340.0);
    let draw = |h: &mut Harness, f: &mut SetupForm| {
        for _ in 0..3 {
            panel.frame(&mut h.app, f, Vec::new());
        }
        let grip = length_input::eval(&h.app.session.doc, &f.workholding.uses[0].grip, solidcraft_engine::doc::expr::Kind::Length).unwrap();
        (f.workholding.stock_height.unwrap(), grip, setup_checks(&h.app.session.doc, f))
    };
    let (height, grip, (checks, _)) = draw(&mut h, &mut f);
    assert!(grip < height && grip >= height / 2.0 - 1e-3, "{grip} in {height}");
    assert_eq!(checks.line, tr!("ui.cam.setup_ready"));
    f.stock.top = "10 mm".into();
    let (taller, deeper, _) = draw(&mut h, &mut f);
    assert!(taller > height && deeper > grip && deeper < taller, "{deeper} in {taller}");
    // The whole jaw, 40 mm, typed on stock that is not as tall.
    f.workholding.uses[0].grip = "40 mm".into();
    let (height, _, (checks, lines)) = draw(&mut h, &mut f);
    assert!(height < 39.0, "{height}");
    assert_eq!(checks.line, tr!("ui.cam.fix_jaws_above_stock", name = "VISE", by = &tenths(&h.app.session.doc, 40.0 - height)));
    assert!(checks.tone == ui_kit::StatusTone::Warning && lines.iter().all(|l| !l.red), "said, never in the way of Save");
    // Between the part's top and the stock's.
    f.workholding.uses[0].grip = format!("{} mm", height - 5.0);
    let (_, _, (checks, _)) = draw(&mut h, &mut f);
    assert_eq!(checks.line, tr!("ui.cam.fix_jaws_above_part", name = "VISE", by = &tenths(&h.app.session.doc, 5.0)));
}

/// A dovetail the vise can't hold is said on its card and over Save, never "Ready to save"; a way
/// round its jaws don't have can't be picked.
#[test]
fn a_dovetail_that_doesnt_fit_is_said_and_jaws_with_no_way_round_stay_as_made() {
    crate::i18n::install();
    let (mut h, mut f) = new_setup_open();
    let doc = h.app.session.doc.clone();
    let mut def = crate::manufacture_fixture_build::tests::vise();
    let rule = solidcraft_engine::doc::manufacture::model::DovetailRule {
        angle: std::f64::consts::FRAC_PI_4,
        height: 0.08 * 25.4,
        width_min: 0.5 * 25.4,
        width_max: 2.0 * 25.4,
    };
    def.jaw_sets.push(crate::manufacture_jaw_pick::tests::set(
        "DT",
        solidcraft_engine::doc::manufacture::model::JawGrip::Dovetail { rule },
        0.095 * 25.4,
    ));
    crate::manufacture_fixture_build::add(&doc, &mut f.workholding, &def);
    f.stock.kind = crate::manufacture_stock::index_of(crate::manufacture_stock::StockType::RelativeDovetail);
    let panel = Panel::new(340.0);
    let mut line = |h: &mut Harness, f: &mut SetupForm, width: &str| {
        f.stock.tenon_width = width.into();
        for _ in 0..4 {
            panel.frame(&mut h.app, f, Vec::new());
        }
        (f.workholding.uses[0].dovetail_wrong, setup_checks(&h.app.session.doc, f).0.line)
    };
    let (wrong, said) = line(&mut h, &mut f, "1.5");
    assert!(!wrong && !said.contains("dovetail"), "{said}");
    let (wrong, said) = line(&mut h, &mut f, "2.01");
    assert!(wrong && said.contains("doesn't hold the dovetail") && said.contains("2.0"), "{said}");
    // The model isn't there to read, so what can be reversed isn't known, and nothing is gray.
    assert_eq!(f.workholding.uses[0].can_reverse, None);
}

/// George, 2026-12-24: with bar left under the part to hold it by, the vise starts on that
/// bar, and a deeper grip says the jaws are where the sides get cut.
#[test]
fn a_vise_starts_on_the_bar_under_the_part_and_a_deeper_grip_is_said() {
    crate::i18n::install();
    let (mut h, mut f) = new_setup_open();
    crate::manufacture_fixture_build::add(&h.app.session.doc, &mut f.workholding, &crate::manufacture_fixture_build::tests::vise());
    (f.stock.side, f.stock.bottom) = ("2 mm".into(), "5 mm".into());
    let panel = Panel::new(340.0);
    let draw = |h: &mut Harness, f: &mut SetupForm| {
        for _ in 0..3 {
            panel.frame(&mut h.app, f, Vec::new());
        }
        length_input::eval(&h.app.session.doc, &f.workholding.uses[0].grip, solidcraft_engine::doc::expr::Kind::Length).unwrap()
    };
    let grip = draw(&mut h, &mut f);
    assert!(f.workholding.bar_under.is_some_and(|bar| (bar - 5.0).abs() < 1e-6), "{:?}", f.workholding.bar_under);
    assert!((grip - (5.0 - 0.254)).abs() < 1e-2, "{grip}");
    assert_eq!(setup_checks(&h.app.session.doc, &f).0.line, tr!("ui.cam.setup_ready"));
    f.workholding.uses[0].grip = "8 mm".into();
    draw(&mut h, &mut f);
    let (checks, _) = setup_checks(&h.app.session.doc, &f);
    assert_eq!(checks.line, tr!("ui.cam.fix_jaws_above_bottom", name = "VISE", by = &tenths(&h.app.session.doc, 3.0)));
    // With nothing to cut off the sides the jaws hold the part itself.
    f.stock.side = "0".into();
    draw(&mut h, &mut f);
    assert_eq!(f.workholding.bar_under, None);
    assert_eq!(setup_checks(&h.app.session.doc, &f).0.line, tr!("ui.cam.setup_ready"));
}

/// A new setup reads "No machine" until one is picked, saves that way, and the next setup starts on
/// the last one's (George, 2026-12-23: nothing blank, and never one picked for him).
#[test]
fn a_new_setup_has_no_machine_until_one_is_picked() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    // A machine already in the program is not picked either.
    let shop = h.app.run("cam.machines.shop", json!({})).unwrap();
    h.app.run("cam.machine.add", json!({"machine": shop["machines"][0]["id"]})).unwrap();
    let new_form = |h: &mut Harness| {
        h.app.start("cam.setup.create");
        h.frames(2);
        match h.app.manufacture.as_ref().and_then(|w| w.form.clone()) {
            Some(Form::Setup(f)) => *f,
            other => panic!("a setup form: {other:?}"),
        }
    };
    let f = new_form(&mut h);
    assert_eq!(f.machine.as_deref(), Some(""));
    let p = setup_params(&h.app.session.doc, &f).unwrap();
    assert_eq!(p["machine"], "");
    h.app.run("cam.setup.create", p).unwrap();
    assert_eq!(h.app.session.doc.manufacture.setups[0].machine, None);
    // The last setup's machine carries over once one was picked.
    let picked = shop["machines"][1]["id"].as_str().unwrap().to_string();
    h.app.run("cam.setup.create", json!({"machine": picked})).unwrap();
    assert_eq!(new_form(&mut h).machine, Some(picked));
}

/// Stock longer than the picked machine travels is said under the Machine row, once for each axis,
/// and not on a machine with room or with none picked.
#[test]
fn a_setup_says_when_its_stock_is_longer_than_the_machine_travels() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.preferences.default_units = "in".into();
    h.app.run("document.units", json!({"units": "in"})).unwrap();
    h.app.run("solid.box", json!({"length": 34, "width": 10, "height": 2})).unwrap();
    h.app.start("cam.setup.create");
    h.frames(2);
    let Some(Form::Setup(mut f)) = h.app.manufacture.as_ref().and_then(|w| w.form.clone()) else { panic!("a new setup's form") };
    let mut on = |machine: &str, size: [f64; 3]| {
        f.machine = Some(machine.into());
        long_stock_lines(&h.app.session.doc, &f, Some(size.map(|inch| inch * 25.4)))
    };
    assert!(on("", [34.0, 10.0, 2.0]).is_empty());
    let said = on("haas-vf-2ss", [34.0, 10.0, 2.0]);
    assert!(said.len() == 1 && said[0].contains("34 in along X") && said[0].contains("travels 30 in"), "{said:?}");
    assert_eq!(on("haas-vf-2ss", [34.0, 20.0, 2.0]).len(), 2);
    assert!(on("haas-vm-3-2017", [34.0, 10.0, 2.0]).is_empty());
    assert!(on("haas-vf-2ss", [30.0, 16.0, 2.0]).is_empty(), "as long as the travel fits");
}

/// A new setup's stock and fixtures stay in the view while a number is half typed, and follow the
/// next good one; what is drawn is then marked old, so nothing is saved from it (George,
/// 2026-12-23: the fixture shows before the setup is saved).
#[test]
fn a_half_typed_number_leaves_the_setup_drawn() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    h.app.start("cam.setup.create");
    h.frames(2);
    let Some(Form::Setup(mut f)) = h.app.manufacture.as_ref().and_then(|w| w.form.clone()) else { panic!("a new setup's form") };
    let drawn = |f: &SetupForm| f.preview.as_ref().and_then(|(_, p)| p.as_ref()?.made.as_ref().map(|m| m.0.stock.clone()));
    refresh_preview(&h.app, &mut f, None);
    let first = drawn(&f).expect("an unsaved setup is drawn");
    let side = f.stock.side.clone();
    f.stock.side = "1 +".into();
    assert!(setup_params(&h.app.session.doc, &f).is_err());
    for _ in 0..2 {
        refresh_preview(&h.app, &mut f, None);
        assert_eq!(drawn(&f).as_ref(), Some(&first), "still drawn as it was");
        assert!(f.preview.as_ref().is_some_and(|(p, _)| p.is_null()), "marked old");
    }
    f.stock.side = "7 mm".into();
    refresh_preview(&h.app, &mut f, None);
    assert_ne!(drawn(&f).unwrap(), first, "follows the number once it reads");
    f.stock.side = side;
    refresh_preview(&h.app, &mut f, None);
    assert_eq!(drawn(&f).unwrap(), first);
    // No part: nothing to draw round.
    f.place.part.clear();
    refresh_preview(&h.app, &mut f, None);
    assert!(f.preview.is_none());
}

/// A part that outgrows its typed stock puts a mark on its setup's row, at the end of the row so
/// the toolpaths under it keep their place; a click on it opens the list with the words
/// (George, 2026-12-23: warnings in a pop-up, never piled up in the panel).
#[test]
fn a_setup_whose_stock_is_off_has_a_mark_that_opens_the_list() {
    use crate::manufacture_warnings::{Of, opened};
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
    assert_eq!(opened(&h.ctx), Some(Of::Setup(setup)));
    let lines = setup_warnings(&h.app, &h.ctx);
    assert!(lines[0].len() == 1 && lines[0][0].red && lines[0][0].text.contains("2.75"), "{lines:?}");
    // The part back inside its stock takes the mark away.
    h.app.run("edit.undo", json!({})).unwrap();
    assert_eq!(drawn(&mut h).0, None);
}

/// New Setup stays inside its panel on a small screen, with a setup already there and whatever
/// stock and kind of fixture piece is picked (Bill's hands-on, 2026-12-24, at 1366x768: "Clamp or
/// other" and the Name box ran off the right edge). 234 points is what the panel gets there.
#[test]
fn a_new_setup_form_stays_inside_a_narrow_panel() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.preferences.cam_fixture_library = solidcraft_engine::io::vfs::temp_dir().to_string_lossy().into_owned();
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    h.app.run("cam.setup.create", json!({"name": "OP50 first side in the big vise"})).unwrap();
    let prog = program(&mut h.app);
    let mut wide = Vec::new();
    for panel in [234.0_f32, 280.0, 380.0] {
        for (stock, (what, _)) in crate::manufacture_stock::STOCK_TYPES.iter().enumerate() {
            for kind in 0..=5 {
                let mut f = new_setup_form(&h.app, &prog);
                f.stock.kind = stock;
                f.workholding.build.kind = kind;
                let ctx = egui::Context::default();
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(panel, 4000.0));
                let mut right = 0.0;
                for _ in 0..3 {
                    let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                    let mut out = ctx.run_ui(input, |ui| {
                        side_room(ui, |ui| {
                            setup_form(&mut h.app, ui, &mut f, &mut None, &mut None);
                        });
                        right = ui.min_rect().right();
                    });
                    out.textures_delta.clear();
                }
                if right > panel + 0.5 {
                    wide.push(format!("panel {panel}, {what:?}, piece {kind}: {right}"));
                }
            }
        }
    }
    assert!(wide.is_empty(), "{}", wide.join("\n"));
}

/// A number typed key by key in each of a fixed stock's boxes goes in whole: neither the box no
/// longer holding what the form filled in, nor a line that comes over the form or under the boxes,
/// ends the typing. That a size is too small is said once its box is left.
#[test]
fn a_number_typed_in_a_stock_box_goes_in_whole() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    h.app.session.doc_mut().units = "in".into();
    let prog = program(&mut h.app);
    let mut f = new_setup_form(&h.app, &prog);
    f.stock.kind = crate::manufacture_stock::index_of(crate::manufacture_stock::StockType::FixedBox);
    f.machine = Some("haas-vf-2ss".into());
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 4000.0));
    let mut time = 0.0;
    let mut frame = |f: &mut SetupForm, events: Vec<egui::Event>| {
        time += 0.05;
        let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            side_room(ui, |ui| {
                setup_form(&mut h.app, ui, f, &mut None, &mut None);
            });
        });
        out.textures_delta.clear();
    };
    for _ in 0..3 {
        frame(&mut f, vec![]);
    }
    let doc = solidcraft_engine::doc::Document { units: "in".into(), ..Default::default() };
    let typed = |f: &SetupForm, i: usize| {
        let boxes = [&f.stock.size[0], &f.stock.size[1], &f.stock.size[2], &f.stock.fixed_top, &f.stock.off_center[0], &f.stock.off_center[1]];
        boxes[i].clone()
    };
    let off = tr!("ui.cam.stock_off_center");
    let (off_x, off_y) = (format!("{off} X"), format!("{off} Y"));
    let [x, y, z] = [tr!("ui.cam.stock_size_x"), tr!("ui.cam.stock_size_y"), tr!("ui.cam.stock_size_z")];
    let long = |f: &SetupForm| long_stock_lines(&doc, f, f.drawn().and_then(stock_size)).len();
    assert_eq!(long(&f), 0);
    // Too small, longer than the machine goes, then the others.
    let rows = [
        (0, x, "1.25"),
        (1, y, "1.05"),
        (0, x, "99.5"),
        (2, z, "2.75"),
        (3, tr!("ui.cam.stock_fixed_top"), "0.15"),
        (4, &off_x, "-0.25"),
        (5, &off_y, "0.35"),
    ];
    for (i, label, number) in rows {
        let at = solidcraft_ui_registry::rect_of(&format!("dialog:control:{label}")).unwrap_or_else(|| panic!("{label}'s box")).center();
        let button =
            |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        frame(&mut f, vec![egui::Event::PointerMoved(at)]);
        frame(&mut f, vec![button(true)]);
        frame(&mut f, vec![button(false)]);
        let all = egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND };
        frame(&mut f, vec![all]);
        let said = f.stock.said_smaller;
        for key in number.chars() {
            frame(&mut f, vec![egui::Event::Text(key.to_string())]);
            frame(&mut f, vec![]);
            assert!(said || !f.stock.said_smaller, "{label}: nothing new is said at {}", typed(&f, i));
        }
        assert_eq!(typed(&f, i), number, "{label}");
        if i == 1 {
            let away = egui::pos2(200.0, 3990.0);
            let button = |pressed| egui::Event::PointerButton { pos: away, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            for event in [egui::Event::PointerMoved(away), button(true), button(false)] {
                frame(&mut f, vec![event]);
            }
            frame(&mut f, vec![]);
            assert!(f.stock.said_smaller, "too small, said once the size boxes are left");
        }
    }
    assert_eq!(long(&f), 1, "longer than the machine goes");
}

/// A new setup's form on a 6 x 4 x 2 in part, with a fixed block typed 7 x 4.5 x 2.5 in, .15 over
/// the part and .1 and -.2 off its middle.
fn typed_block() -> (Harness, SetupForm) {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 152.4, "width": 101.6, "height": 50.8})).unwrap();
    h.app.session.doc_mut().units = "in".into();
    let prog = program(&mut h.app);
    let mut f = new_setup_form(&h.app, &prog);
    f.stock.kind = crate::manufacture_stock::index_of(crate::manufacture_stock::StockType::FixedBox);
    follow_stock_sizes(&h.app, &mut f);
    f.stock.size = ["7", "4.5", "2.5"].map(String::from);
    f.stock.fixed_top = "0.15".into();
    f.stock.off_center = ["0.1", "-0.2"].map(String::from);
    (h, f)
}

/// The corners of the drawn stock's box in design coordinates, to .0001 in.
fn stock_corners(app: &SolveApp, f: &mut SetupForm) -> [[i64; 3]; 2] {
    follow_stock_sizes(app, f);
    refresh_preview(app, f, None);
    let points: Vec<[f64; 3]> = f.drawn().unwrap().stock_edges.iter().flatten().copied().collect();
    let whole = |v: f64| (v / 0.00254).round() as i64;
    let side = |pick: fn(f64, f64) -> f64, from: f64| [0, 1, 2].map(|i| whole(points.iter().map(|p| p[i]).fold(from, pick)));
    [side(f64::min, f64::INFINITY), side(f64::max, f64::NEG_INFINITY)]
}

/// Whichever way the setup is turned, a typed block stays where it is around the part, and its
/// sizes move to the boxes of the axes they lie along. Turned back, every box
/// reads as it was typed.
#[test]
fn a_typed_block_stays_on_the_part_when_the_setup_turns() {
    let (h, mut f) = typed_block();
    let stands = stock_corners(&h.app, &mut f);
    let typed = f.stock.clone();
    for z in 0..6 {
        for x in crate::manufacture_setup::x_choices(z) {
            (f.place.z, f.place.x) = (Some(z), Some(x));
            assert_eq!(stock_corners(&h.app, &mut f), stands, "Z {z} X {x}");
            let along = [x / 2, 3 - x / 2 - z / 2, z / 2].map(|axis| ["7", "4.5", "2.5"][axis]);
            assert_eq!(f.stock.size, along, "Z {z} X {x}");
        }
    }
    (f.place.z, f.place.x) = (Some(4), Some(0));
    assert_eq!(stock_corners(&h.app, &mut f), stands);
    assert_eq!((&f.stock.size, &f.stock.fixed_top), (&typed.size, &"0.15 in".to_string()));
    let mm = |v: &String| crate::length_input::eval(&h.app.session.doc, v, solidcraft_engine::doc::expr::Kind::Length).unwrap();
    assert!((mm(&f.stock.off_center[0]) - 2.54).abs() < 1e-4 && (mm(&f.stock.off_center[1]) + 5.08).abs() < 1e-4);
}

/// What is behind a vise's handle, or under the pointer while the vise is dragged, never turns the
/// setup: the vise looked as if it jumped.
#[test]
fn a_vise_being_dragged_leaves_the_setup_as_it_stands() {
    let mut h = crate::manufacture_fixture_build::tests::setup_open(false);
    let Some(Form::Setup(mut f)) = h.app.manufacture.as_mut().and_then(|w| w.form.take()) else { panic!("the setup form") };
    f.place.pick = Some(PickFor::X);
    let body = h.app.session.world_state().unwrap().bodies[0].name.clone();
    let turns = (0..6).any(|index| {
        h.app.viewport.hover = Some(crate::viewport::Hit::Face { body: body.clone(), index, point: cad_values::Vec3::ZERO });
        hovered_placement(&h.app, &f).is_some()
    });
    assert!(turns, "a face under the pointer shows what a click would do");
    f.workholding.build.on_handle = true;
    assert!(hovered_placement(&h.app, &f).is_none());
    f.workholding.build.on_handle = false;
    assert!(hovered_placement(&h.app, &f).is_some());
}

/// Save on a setup with nothing changed closes the form and says nothing.
#[test]
fn a_setup_saved_as_it_was_leaves_no_pop_up() {
    let mut h = crate::manufacture_fixture_build::tests::setup_open(true);
    let mut w = h.app.manufacture.take().expect("the Manufacture window");
    let Some(Form::Setup(f)) = &w.form else { panic!("the setup form") };
    let params = setup_params(&h.app.session.doc, f).unwrap();
    assert!(h.app.run("cam.setup.update", params.clone()).unwrap_err().contains("nothing to change"));
    assert!(h.app.status.is_some(), "a refused command says so");
    apply(&mut h.app, &egui::Context::default(), &mut w, Some(("cam.setup.update", params)), AskedBy::Form);
    assert!(w.form.is_none() && w.error.is_none());
    assert!(h.app.status.is_none(), "{:?}", h.app.status);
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
        ("cam.operation.duplicate", json!({"operation": ops[2]})),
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

/// A vise picked and then zero put on it make the same setup whatever order the sections are in, and
/// the vise is over zero until a person moves it.
#[test]
fn zero_on_the_vise_is_the_same_in_every_order_of_the_sections() {
    crate::i18n::install();
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-setup-order-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    crate::manufacture_workholding::tests::library_with_a_vise(&root);
    let (mut h, form) = new_setup_open();
    h.app.preferences.cam_fixture_library = root.to_string_lossy().into_owned();
    let orders: [&[&str]; 4] = [
        &[],
        &["stock", "orientation", "origin", "fixture"],
        &["fixture", "stock", "orientation", "origin"],
        &["origin", "fixture", "orientation", "stock"],
    ];
    let mut made = Vec::new();
    for order in orders {
        solidcraft_ui_registry::clear_handles();
        h.app.preferences.cam_setup_order = order.iter().map(|part| (*part).to_string()).collect();
        let (panel, mut f) = (Panel::new(340.0), form.clone());
        for _ in 0..3 {
            panel.frame(&mut h.app, &mut f, Vec::new());
        }
        let top = |target: &str| crate::scenario::rect_of(target).unwrap_or_else(|| panic!("{target} is shown")).top();
        let [stock, fixture, zero] = ["cam:stock-shape:box", "cam:fix-add:0", "cam:zero-on:stock"].map(top);
        if order.is_empty() {
            assert!(stock < fixture && fixture < zero, "{stock} {fixture} {zero}");
        }
        assert!(crate::manufacture_window::zero_fixtures(&f.workholding).is_empty(), "nothing to put zero on yet");
        assert!(crate::scenario::rect_of("cam:zero-on:fixture").is_none(), "so it is not a choice");
        panel.press(&mut h.app, &mut f, "cam:fix-add:0");
        panel.press(&mut h.app, &mut f, "cam:fix-piece:kurt6");
        assert_eq!(f.workholding.uses.len(), 1, "{order:?}");
        panel.press(&mut h.app, &mut f, "cam:zero-on:fixture");
        for _ in 0..3 {
            panel.frame(&mut h.app, &mut f, Vec::new());
        }
        let sent = setup_params(&h.app.session.doc, &f).unwrap();
        assert!(sent["wcs"].to_string().contains("vise:fixed_jaw"), "{order:?}: {sent}");
        // The vise taken out again: zero has nothing to sit on, which is said and not guessed.
        let mut bare = f.clone();
        panel.press(&mut h.app, &mut bare, &format!("cam:fix-remove:{}", f.workholding.uses[0].use_id()));
        assert!(bare.workholding.uses.is_empty(), "{order:?}");
        let refused = setup_params(&h.app.session.doc, &bare).and_then(|p| h.app.run("cam.setup.create", p).map_err(|e| e.to_string()));
        h.app.run("cam.setup.create", sent.clone()).unwrap();
        let setup = h.app.session.doc.manufacture.setups.last().unwrap();
        let mut held = serde_json::to_value(&setup.workholding).unwrap();
        // Which component of the design it is differs: each setup made here adds its own.
        held[0].as_object_mut().unwrap().remove("piece");
        made.push((sent, serde_json::to_value((&setup.wcs, &setup.stock)).unwrap(), held, refused.is_err()));
        let id = setup.id.clone();
        h.app.run("cam.setup.delete", json!({ "setup": id })).unwrap();
    }
    for (order, one) in orders.iter().zip(&made) {
        assert_eq!(one, &made[0], "{order:?}");
    }
    assert!(made[0].3, "a zero on a vise that is gone isn't saved");
    let _ = std::fs::remove_dir_all(&root);
}

/// "Change in Design" on a fixture's card saves what is typed in the setup, then stands on the Design
/// tabs with that fixture's component shown and the one to work in.
#[test]
fn change_in_design_saves_the_setup_and_opens_the_fixtures_component() {
    crate::i18n::install();
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-change-in-design-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut h = crate::scenario::Harness::new();
    let folder = root.to_string_lossy().into_owned();
    h.app.preferences.cam_fixture_library.clone_from(&folder);
    h.app.run("solid.box", json!({"length": 60, "width": 50, "height": 30, "body_name": "Part"})).unwrap();
    let plate = json!({"folder": folder, "name": "Ring plate", "length": 200, "width": 150, "thickness": 40});
    let made = h.app.run("cam.fixtures.new_plate", plate).unwrap();
    let at = json!({"origin": [0, 0, -100], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]});
    let uses = json!([{"id": "plate", "def": made["fixture"], "config": {"name": ""}, "at": at}]);
    let setup = h.app.run("cam.setup.create", json!({"part_bodies": ["Part"], "workholding": uses})).unwrap()["setup"].as_str().unwrap().to_string();
    let component = h.app.session.doc.manufacture.setup(&setup).unwrap().workholding[0].piece.as_ref().unwrap().component;
    h.app.ui.tab = TAB.into();
    h.app.start("cam.program");
    let program = program(&mut h.app);
    let mut w = h.app.manufacture.take().unwrap();
    row_action(&mut h.app, &program, &mut w, RowAction::EditSetup(setup.clone()), &mut None);
    match &mut w.form {
        Some(Form::Setup(f)) => f.offset = "G57".into(),
        other => panic!("a setup form: {other:?}"),
    }
    h.app.manufacture = Some(w);
    let ctx = egui::Context::default();
    let frame = |app: &mut SolveApp, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(340.0, 2400.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| form_content_in_unit(app, ui));
        out.textures_delta.clear();
    };
    for _ in 0..3 {
        frame(&mut h.app, Vec::new());
    }
    let pos = crate::scenario::handle_at("cam:fix-design:plate").expect("the button is on the card");
    let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    frame(&mut h.app, vec![egui::Event::PointerMoved(pos), button(true)]);
    frame(&mut h.app, vec![button(false)]);
    let w = h.app.manufacture.as_ref().unwrap();
    assert!(w.form.is_none() && w.error.is_none(), "{:?}", w.error);
    assert_eq!(h.app.session.doc.manufacture.setup(&setup).unwrap().wcs.offset, solidcraft_engine::doc::manufacture::model::WorkOffset::Standard { number: 57 });
    assert_eq!((h.app.session.active_component, h.app.ui.tab.as_str()), (component, "MODEL"));
    let _ = std::fs::remove_dir_all(&root);
}

/// "Save to the library" on a fixture changed in the design: as a new one, and in place of the
/// library's own once that is asked again. The setup has the changed one until it is saved.
#[test]
fn a_fixture_changed_in_design_is_saved_to_the_library_from_its_card() {
    crate::i18n::install();
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-changed-to-library-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let folder = root.to_string_lossy().into_owned();
    let mut h = crate::scenario::Harness::new();
    h.app.preferences.cam_fixture_library.clone_from(&folder);
    h.app.session.cam_fixture_folder = Some(folder.clone());
    h.app.run("solid.box", json!({"length": 43, "width": 33, "height": 23, "body_name": "Bed"})).unwrap();
    h.app.run("file.export", json!({"path": root.join("bed.step")})).unwrap();
    h.app.run("body.rename", json!({"body": "Bed", "name": "Part"})).unwrap();
    let sha = solidcraft_engine::cmd::manufacture_fixture_solids::sha256_hex(&std::fs::read(root.join("bed.step")).unwrap());
    let def = json!({"id": "bed", "name": "Bed plate", "kind": "custom", "source": "test", "model": {"path": "bed.step", "sha256": sha},
        "parts": [{"name": "Bed", "bodies": ["Bed"], "role": "base"}], "slide": null, "jaw_sets": [], "seat": null, "mounts": [],
        "stations": [], "min_grip": null, "dovetail": null, "configs": [], "datums": []});
    h.app.run("cam.fixtures.add", json!({"folder": folder, "fixture": def})).unwrap();
    let bed = json!({"id": "b", "def": def, "config": {"name": ""}, "at": {"origin": [0, 0, -100], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]}});
    let setup = h.app.run("cam.setup.create", json!({"part_bodies": ["Part"], "workholding": [bed]})).unwrap()["setup"].as_str().unwrap().to_string();
    let component = h.app.session.doc.manufacture.setup(&setup).unwrap().workholding[0].piece.as_ref().unwrap().component;
    h.app.run("component.activate", json!({"component": component})).unwrap();
    // Its component stands where the setup has it; a corner of it is cut off there.
    let at = h.app.session.world_state().unwrap().body("Bed").unwrap().body.exact_bounds().unwrap().max;
    let corner = [at.x - 5.0, at.y - 5.0, at.z - 5.0];
    h.app.run("solid.box", json!({"length": 10, "width": 10, "height": 10, "corner": corner, "operation": "cut", "targets": ["Bed"]})).unwrap();
    h.app.run("component.activate", json!({"component": 0})).unwrap();
    h.app.ui.tab = TAB.into();
    h.app.start("cam.program");
    let program = program(&mut h.app);
    let mut w = h.app.manufacture.take().unwrap();
    row_action(&mut h.app, &program, &mut w, RowAction::EditSetup(setup.clone()), &mut None);
    h.app.manufacture = Some(w);
    h.app.session.cam_fixture_files_beside = true;
    let ctx = egui::Context::default();
    let frame = |app: &mut SolveApp, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(340.0, 2400.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| form_content_in_unit(app, ui));
        out.textures_delta.clear();
    };
    let press = |app: &mut SolveApp, name: &str| {
        for _ in 0..3 {
            frame(app, Vec::new());
        }
        let pos = crate::scenario::handle_at(name).unwrap_or_else(|| panic!("{name} is on the card"));
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        frame(app, vec![egui::Event::PointerMoved(pos), button(true)]);
        frame(app, vec![button(false)]);
    };
    let of_row = |app: &SolveApp| match app.manufacture.as_ref().and_then(|w| w.form.as_ref()) {
        Some(Form::Setup(f)) => (f.workholding.uses[0].def.clone(), f.workholding.uses[0].piece.is_some(), f.workholding.library.len()),
        other => panic!("a setup form: {other:?}"),
    };
    let wait = |app: &mut SolveApp| {
        for _ in 0..5000 {
            frame(app, Vec::new());
            if !of_row(app).1 {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("it was not saved: {:?}", app.manufacture.as_ref().map(|w| &w.form));
    };
    let button = |key: &str| format!("dialog:button::{key}");
    press(&mut h.app, "cam:fix-to-library:b");
    press(&mut h.app, &button("Save as New"));
    wait(&mut h.app);
    let (new, _, count) = of_row(&h.app);
    assert_eq!((new.name.as_str(), count), ("Bed plate (2)", 2));
    assert!(new.id != "bed" && new.model.sha256 != sha);
    // Closed without a Save the setup has the changed one still; opened again, it takes the library's place.
    let mut w = h.app.manufacture.take().unwrap();
    w.form = None;
    row_action(&mut h.app, &program, &mut w, RowAction::EditSetup(setup.clone()), &mut None);
    h.app.manufacture = Some(w);
    assert_eq!((of_row(&h.app).0.id.as_str(), of_row(&h.app).1), ("bed", true));
    press(&mut h.app, "cam:fix-to-library:b");
    press(&mut h.app, &button("Replace"));
    assert!(of_row(&h.app).1, "it asks first");
    press(&mut h.app, &button("Replace for Every Job"));
    wait(&mut h.app);
    let (new, _, count) = of_row(&h.app);
    assert_eq!((new.id.as_str(), new.name.as_str(), count), ("bed", "Bed plate", 2));
    assert_ne!(new.model.sha256, sha);
    let read = h.app.run("cam.fixtures.library", json!({"folder": folder})).unwrap();
    let there = read["fixtures"].as_array().unwrap().iter().find(|f| f["id"] == "bed").unwrap();
    assert_eq!(there["model"]["sha256"].as_str(), Some(new.model.sha256.as_str()));
    let _ = std::fs::remove_dir_all(&root);
}

/// "Change in Design" on a vise just picked: the save waits while the vise is read beside the window,
/// and then goes to its component all the same.
#[test]
fn change_in_design_on_a_vise_still_to_be_read_goes_there_once_it_is() {
    crate::i18n::install();
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-change-new-vise-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut h = crate::scenario::Harness::new();
    h.app.preferences.cam_fixture_library = root.to_string_lossy().into_owned();
    h.app.run("solid.box", json!({"length": 41, "width": 31, "height": 21, "body_name": "Bed"})).unwrap();
    h.app.run("file.export", json!({"path": root.join("vise.step")})).unwrap();
    h.app.run("body.rename", json!({"body": "Bed", "name": "Part"})).unwrap();
    let sha = solidcraft_engine::cmd::manufacture_fixture_solids::sha256_hex(&std::fs::read(root.join("vise.step")).unwrap());
    let vise = json!({
        "id": "v", "at": {"origin": [0, 0, -100], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]}, "config": {"name": ""},
        "def": {"id": "vise", "name": "Vise", "kind": "custom", "source": "test", "model": {"path": "vise.step", "sha256": sha},
            "parts": [{"name": "Bed", "bodies": ["Bed"], "role": "base"}], "slide": null, "jaw_sets": [], "seat": null, "mounts": [],
            "stations": [], "min_grip": null, "dovetail": null, "configs": [], "datums": []}
    });
    let made = h.app.run("cam.setup.create", json!({"part_bodies": ["Part"], "workholding": [vise]})).unwrap();
    let setup = made["setup"].as_str().unwrap().to_string();
    h.app.ui.tab = TAB.into();
    h.app.start("cam.program");
    let program = program(&mut h.app);
    let mut w = h.app.manufacture.take().unwrap();
    row_action(&mut h.app, &program, &mut w, RowAction::EditSetup(setup.clone()), &mut None);
    // The saved setup has no vise: the form's is one just picked.
    h.app.run("cam.setup.update", json!({"setup": setup, "workholding": []})).unwrap();
    assert!(h.app.session.model.state().body("Bed").is_none());
    match &mut w.form {
        Some(Form::Setup(f)) => {
            f.workholding.uses[0].piece = None;
            (f.workholding.loaded, f.workholding.to_design) = (None, Some("v".into()));
        }
        other => panic!("a setup form: {other:?}"),
    }
    h.app.manufacture = Some(w);
    h.app.session.cam_fixture_files_beside = true;
    let ctx = egui::Context::default();
    let frame = |app: &mut SolveApp| {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(340.0, 2400.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| form_content_in_unit(app, ui));
        out.textures_delta.clear();
    };
    frame(&mut h.app);
    let waits = |app: &SolveApp| matches!(&app.manufacture.as_ref().unwrap().form, Some(Form::Setup(f)) if f.vises_read.is_some());
    assert!(waits(&h.app), "{:?}", h.app.manufacture.as_ref().unwrap().error);
    for _ in 0..5000 {
        if h.app.manufacture.as_ref().unwrap().form.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
        frame(&mut h.app);
    }
    let w = h.app.manufacture.as_ref().unwrap();
    assert!(w.form.is_none() && w.error.is_none(), "{:?}", w.error);
    let component = h.app.session.doc.manufacture.setup(&setup).unwrap().workholding[0].piece.as_ref().unwrap().component;
    assert_eq!((h.app.session.active_component, h.app.ui.tab.as_str()), (component, "MODEL"));
    let _ = std::fs::remove_dir_all(&root);
}

/// The setup's form knows a stock changed in Design, and has one button back to what was typed; the
/// button undoes in one step.
#[test]
fn a_stock_changed_in_design_is_locked_in_the_form_until_its_button_puts_it_back() {
    crate::i18n::install();
    let mut h = crate::scenario::Harness::new();
    h.app.run("solid.box", json!({"length": 60, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    let stock = json!({"kind": "box", "min": [-2, -2, -2], "max": [62, 32, 22]});
    let setup = h.app.run("cam.setup.create", json!({"part_bodies": ["Part"], "stock": stock})).unwrap()["setup"].as_str().unwrap().to_string();
    let typed = h.app.session.doc.manufacture.setup(&setup).unwrap().stock.clone();
    let component = h.app.session.doc.manufacture.setup(&setup).unwrap().stock_piece.as_ref().unwrap().component;
    h.app.run("component.activate", json!({"component": component})).unwrap();
    let corner = json!({"length": 20, "width": 10, "height": 60, "corner": [52, 27, -20], "operation": "cut", "targets": ["Stock"]});
    h.app.run("solid.box", corner).unwrap();
    h.app.run("component.activate", json!({"component": 0})).unwrap();
    let now = |app: &SolveApp| {
        let s = app.session.doc.manufacture.setup(&setup).unwrap();
        (s.stock.clone(), s.stock_typed.is_some())
    };
    let changed = now(&h.app);
    assert!(changed.1 && changed.0 != typed);
    h.app.ui.tab = TAB.into();
    h.app.start("cam.program");
    let program = program(&mut h.app);
    let mut w = h.app.manufacture.take().unwrap();
    row_action(&mut h.app, &program, &mut w, RowAction::EditSetup(setup.clone()), &mut None);
    assert!(matches!(&w.form, Some(Form::Setup(f)) if f.stock.changed));
    h.app.manufacture = Some(w);
    let ctx = egui::Context::default();
    let frame = |app: &mut SolveApp, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(340.0, 2400.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| form_content_in_unit(app, ui));
        out.textures_delta.clear();
    };
    for _ in 0..3 {
        frame(&mut h.app, Vec::new());
    }
    assert_eq!(now(&h.app), changed, "opening the form changes nothing");
    let pos = crate::scenario::handle_at("cam:stock-as-typed").expect("the button is over the stock's rows");
    let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    frame(&mut h.app, vec![egui::Event::PointerMoved(pos), button(true)]);
    frame(&mut h.app, vec![button(false)]);
    assert_eq!(now(&h.app), (typed, false));
    h.app.run("edit.undo", json!({})).unwrap();
    assert_eq!(now(&h.app), changed);
}

/// OP50 with one toolpath on two machines, cut deeper a step on the first, and OP60 after it; the
/// setups' ids, OP60's last.
fn op_on_two_machines(h: &mut Harness) -> [String; 3] {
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
    let [one, two] = ["haas-vf-2ss", "haas-vm-3-2017"];
    for machine in [one, two] {
        h.app.run("cam.machine.add", json!({"machine": machine})).unwrap();
    }
    let setup = |h: &mut Harness, command: &str, p: serde_json::Value| h.app.run(command, p).unwrap()["setup"].as_str().unwrap().to_string();
    let first = setup(h, "cam.setup.create", json!({"name": "OP50", "machine": one}));
    let kind = |stepdown: f64| {
        let passes = json!({"top": 25.4, "bottom": 24.4, "stepdown": stepdown, "stepover": 6.0, "radial_stock_to_leave": 0.0,
            "axial_stock_to_leave": 0.0, "clearance_height": 45.0, "retract_height": 35.0, "ramp_angle": null, "lead_radius": 0.0});
        json!({"kind": "three_axis", "strategy": "face", "passes": passes})
    };
    let op = json!({"setup": first, "tool": "em", "kind": kind(1.0), "spindle_rpm": 5000.0, "cutting_feed": 500.0, "plunge_feed": 200.0});
    h.app.run("cam.operation.create", op).unwrap();
    let after = setup(h, "cam.setup.create", json!({"name": "OP60", "stock": {"kind": "from_setup", "setup": first}}));
    let second = setup(h, "cam.setup.copy_for_machine", json!({"setup": first, "machine": two}));
    let copied = h.app.session.doc.manufacture.setup(&second).unwrap().operations[0].id.clone();
    h.app.run("cam.operation.update", json!({"operation": copied, "kind": kind(0.5)})).unwrap();
    [first, second, after]
}

/// One op on two machines is one row with a tab for each; the line under the tabs opens the list
/// that brings a change over, and deleting the version OP60 goes on from asks first.
#[test]
fn an_op_on_two_machines_is_one_row_with_a_tab_for_each() {
    let mut h = Harness::new();
    let [first, second, after] = op_on_two_machines(&mut h);
    let ops = |h: &Harness, id: &str| h.app.session.doc.manufacture.setup(id).unwrap().operations.clone();
    let copied = ops(&h, &second)[0].id.clone();
    h.frames(3);
    h.app.manufacture.as_mut().unwrap().pick = None;
    h.frames(3);
    let at = |h: &mut Harness, name: String| h.at(&json!({"handle": name})).map(|[x, y]| egui::pos2(x as f32, y as f32)).ok();
    let press = |h: &mut Harness, name: String| {
        let pos = at(h, name.clone()).unwrap_or_else(|| panic!("{name} is drawn"));
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        h.frame_with_modifiers(vec![egui::Event::PointerMoved(pos)], egui::Modifiers::NONE);
        h.frame_with_modifiers(vec![button(true)], egui::Modifiers::NONE);
        h.frame_with_modifiers(vec![button(false)], egui::Modifiers::NONE);
        h.frames(2);
    };
    // The first's own toolpath is listed, and nothing says it differs: the copy says that.
    let own = ops(&h, &first)[0].id.clone();
    assert!(at(&mut h, format!("cam:{own}")).is_some());
    assert!(at(&mut h, format!("cam:{copied}")).is_none(), "one version is listed at a time");
    assert!(at(&mut h, format!("cam:versions-differ:{first}")).is_none());
    press(&mut h, format!("cam:version:{second}"));
    assert_eq!(h.app.manufacture.as_ref().unwrap().pick, Some(Pick::Setup(second.clone())));
    assert!(at(&mut h, format!("cam:{copied}")).is_some() && at(&mut h, format!("cam:{own}")).is_none());
    assert!(at(&mut h, format!("cam:{after}")).is_some(), "OP60 stays under it");
    // A form of a toolpath says which machine it is for, where there is more than one.
    let titled = |h: &Harness, id: &str| crate::manufacture_versions::titled(&h.app, "Toolpath", id);
    let named = crate::manufacture_versions::named(&h.app.session.doc.manufacture, h.app.session.doc.manufacture.setup(&second).unwrap());
    assert!(named.starts_with("OP50") && named.len() > "OP50".len(), "{named}");
    assert_eq!((titled(&h, &second), titled(&h, &after)), (format!("Toolpath · {named}"), "Toolpath".to_string()));
    // Its change goes over to the first.
    press(&mut h, format!("cam:versions-differ:{second}"));
    let form = |h: &mut Harness| match h.app.manufacture.as_mut().unwrap().form.take() {
        Some(Form::BringOver(f)) => f,
        other => panic!("the list: {other:?}"),
    };
    let mut f = form(&mut h);
    f.to = 0;
    h.app.manufacture.as_mut().unwrap().form = Some(Form::BringOver(f));
    h.frames(3);
    press(&mut h, format!("cam:bring:cut:{copied}"));
    let f = form(&mut h);
    assert_eq!(f.ticked, [format!("cut:{copied}")]);
    // Deleting the first asks, as OP60 goes on from it; deleting the copy doesn't.
    let m = &h.app.session.doc.manufacture;
    let asked = |id: &str| crate::manufacture_versions::DeleteVersion::asked(m, id).is_some();
    assert!(asked(&first) && !asked(&second) && !asked(&after));
    assert_eq!(crate::manufacture_versions::last_op(m).unwrap().id, after);
    // The list says what else isn't alike, once it isn't.
    let apart = |h: &Harness| {
        let of = |id: &str| h.app.session.doc.manufacture.setup(id).unwrap();
        crate::manufacture_versions::apart_words(of(&first), of(&second))
    };
    assert_eq!(apart(&h), None);
    h.app.run("cam.setup.update", json!({"setup": second, "wcs": {"origin_at": {"at": "model", "x": "max", "y": "max", "z": "min"}}})).unwrap();
    assert!(apart(&h).is_some_and(|line| line.contains("zero") && !line.contains("fixtures")), "{:?}", apart(&h));
}

#[test]
fn what_is_generated_is_named_with_its_machine_where_the_op_has_more_than_one() {
    let mut h = Harness::new();
    let [first, second, after] = op_on_two_machines(&mut h);
    let passes = h.app.session.doc.manufacture.setup(&first).unwrap().operations[0].clone();
    let alone = json!({"setup": after, "tool": "em", "kind": passes.kind, "spindle_rpm": 5000.0, "cutting_feed": 500.0, "plunge_feed": 200.0});
    h.app.run("cam.operation.create", alone).unwrap();
    let program = h.app.run("cam.program", json!({})).unwrap()["program"].clone();
    let said = [&first, &second, &after].map(|x| {
        let op = &h.app.session.doc.manufacture.setup(x).unwrap().operations[0];
        (op.name.clone(), made_name(&h.app, &program, &op.id).unwrap())
    });
    assert_eq!(said[0].0, said[1].0, "a copy has the name of the first");
    for (words, machine) in said.iter().zip(["VF-2SS", "VM3-B"]) {
        assert_eq!(words.1, tr!("ui.cam.versions_named", name = words.0.as_str(), machine = machine));
    }
    assert_eq!(said[2].0, said[2].1);
    assert_eq!(made_name(&h.app, &program, "gone"), None);
}

/// Pulled wide, the panel has the op's machines beside each other: the same toolpath on one line, and
/// the column pressed is the one meant. Narrow again it has the tabs, on that machine.
#[test]
fn a_wide_panel_has_an_ops_machines_beside_each_other() {
    let mut h = Harness::new();
    let [first, second, after] = op_on_two_machines(&mut h);
    h.app.start("cam.program");
    let op = |h: &Harness, id: &str| h.app.session.doc.manufacture.setup(id).unwrap().operations[0].id.clone();
    let (own, copied) = (op(&h, &first), op(&h, &second));
    let ctx = egui::Context::default();
    let frame = |app: &mut SolveApp, wide: f32, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(wide, 1200.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| panel_content(app, ui));
        out.textures_delta.clear();
    };
    let at = |app: &mut SolveApp, wide: f32, name: &str| {
        (0..3).for_each(|_| frame(app, wide, Vec::new()));
        crate::scenario::handle_at(name).unwrap_or_else(|| panic!("{name} is drawn"))
    };
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    let press = |app: &mut SolveApp, wide: f32, name: &str| {
        let pos = at(app, wide, name);
        frame(app, wide, vec![egui::Event::PointerMoved(pos), button(pos, true)]);
        frame(app, wide, vec![button(pos, false)]);
    };
    let picked = |app: &SolveApp| app.manufacture.as_ref().unwrap().pick.clone();
    const WIDE: f32 = 760.0;
    let [one, two] = [&own, &copied].map(|o| at(&mut h.app, WIDE, &format!("cam:{o}")));
    assert!((one.y - two.y).abs() < 0.5 && one.x < WIDE / 2.0 && two.x > WIDE / 2.0, "{one} {two}");
    let [one, two, next] = [&first, &second, &after].map(|x| at(&mut h.app, WIDE, &format!("cam:{x}")));
    assert!((one.y - two.y).abs() < 0.5 && next.y > one.y, "{one} {two} {next}");
    press(&mut h.app, WIDE, &format!("cam:{copied}"));
    assert_eq!(picked(&h.app), Some(Pick::Operation(copied.clone())));
    press(&mut h.app, WIDE, &format!("cam:version:{first}"));
    assert_eq!(picked(&h.app), Some(Pick::Setup(first.clone())));
    // The band over them has the menu of the machine picked last.
    let band = at(&mut h.app, WIDE, &format!("cam:op:{first}"));
    for pressed in [true, false] {
        let event = egui::Event::PointerButton { pos: band, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE };
        frame(&mut h.app, WIDE, vec![egui::Event::PointerMoved(band), event]);
    }
    press(&mut h.app, WIDE, "menu:cam:edit");
    let form = h.app.manufacture.as_mut().unwrap().form.take();
    assert!(matches!(&form, Some(Form::Setup(f)) if f.editing.as_deref() == Some(first.as_str())), "{}", form.is_some());
    // The line over them opens the list of what differs.
    press(&mut h.app, WIDE, &format!("cam:versions-differ:{second}"));
    assert!(matches!(h.app.manufacture.as_mut().unwrap().form.take(), Some(Form::BringOver(_))));
    // A toolpath dragged onto the other machine's stays where it is.
    let drag = |app: &mut SolveApp, from: &str, to: egui::Pos2| {
        let pos = at(app, WIDE, from);
        frame(app, WIDE, vec![egui::Event::PointerMoved(pos), button(pos, true)]);
        frame(app, WIDE, vec![egui::Event::PointerMoved(pos + (to - pos) * 0.5)]);
        frame(app, WIDE, vec![egui::Event::PointerMoved(to)]);
        assert!(app.manufacture.as_ref().unwrap().drag.is_some(), "it is being dragged");
        frame(app, WIDE, vec![button(to, false)]);
    };
    let before = h.app.session.doc.manufacture.setups.clone();
    let other = at(&mut h.app, WIDE, &format!("cam:{copied}"));
    drag(&mut h.app, &format!("cam:{own}"), other + egui::vec2(0.0, 6.0));
    assert_eq!(h.app.session.doc.manufacture.setups, before);
    // Folded they are one row with the tabs, and open again beside each other.
    press(&mut h.app, WIDE, &format!("cam:version:{second}"));
    press(&mut h.app, WIDE, &format!("cam:fold:op:{second}"));
    assert_eq!(h.app.manufacture.as_ref().unwrap().folded, std::slice::from_ref(&second));
    press(&mut h.app, WIDE, &format!("cam:fold:{second}"));
    let [one, two] = [&own, &copied].map(|o| at(&mut h.app, WIDE, &format!("cam:{o}")));
    assert!((one.y - two.y).abs() < 0.5, "{one} {two}");
    // Narrow, the machine picked last has its tab on.
    let narrow = at(&mut h.app, 360.0, &format!("cam:{copied}"));
    assert!(narrow.x < 180.0, "{narrow}");
    // The eye that comes with the pointer moves no row, in either.
    for wide in [WIDE, 360.0] {
        frame(&mut h.app, wide, vec![egui::Event::PointerGone]);
        let still = at(&mut h.app, wide, "cam:under");
        for row in [&copied, &second] {
            let on = at(&mut h.app, wide, &format!("cam:{row}"));
            frame(&mut h.app, wide, vec![egui::Event::PointerMoved(on)]);
            assert_eq!(at(&mut h.app, wide, "cam:under"), still, "{row} at {wide}");
        }
    }
}

/// A new toolpath has its row in the list from the start, last in its setup, and is the one picked:
/// the one before it is neither highlighted nor drawn meanwhile. Closed without saving, what was
/// picked is back.
#[test]
fn a_new_toolpath_is_the_one_picked_in_the_list_while_its_form_is_open() {
    use crate::manufacture_toolpath_view as view;
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    h.app.ui.tab = TAB.into();
    h.frames(2);
    let setup = h.app.run("cam.setup.create", json!({})).unwrap()["setup"].as_str().unwrap().to_string();
    let tool = json!({"id": "fm2", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "face_mill", "description": "",
        "vendor": null, "product_id": null, "diameter": 50.8, "corner_radius": 0.0, "tip_angle": null, "flute_length": 10.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 20.0, "flutes": 5,
        "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null, "presets": []});
    h.app.run("cam.tools.add", json!({"tools": [tool]})).unwrap();
    let passes = json!({"top": 0.0, "bottom": -1.0, "stepdown": 1.0, "stepover": 5.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
                        "clearance_height": 15.0, "retract_height": 5.0, "ramp_angle": null, "lead_radius": 1.0});
    let kind = json!({"kind": "three_axis", "strategy": "face", "passes": passes});
    let (first, last) = (face_made(&mut h.app, &setup, &kind), face_made(&mut h.app, &setup, &kind));
    h.frames(2);
    let click = |h: &mut Harness, on: &str| {
        h.step(&json!({"click": {"handle": on}})).unwrap();
        h.frames(2);
    };
    click(&mut h, &format!("cam:{last}"));
    let picked = |h: &Harness| h.app.manufacture.as_ref().unwrap().pick.clone();
    let drawn = |h: &Harness| (view::picked(&h.ctx), view::selected_operations(&h.ctx));
    assert_eq!(drawn(&h), (Some(last.clone()), vec![last.clone()]));

    h.app.start("cam.operation.drill");
    h.frames(3);
    let new = crate::scenario::rect_of("cam:new-toolpath-row").expect("its row");
    let before = solidcraft_ui_registry::handle_at(&format!("cam:{last}")).unwrap();
    assert!(new.top() > before.y, "under the one before it: {new:?} {before:?}");
    assert_eq!(drawn(&h), (None, Vec::new()), "the one before is not drawn");
    assert!(new_picked(h.app.manufacture.as_ref().unwrap()));
    assert_eq!(picked(&h), Some(Pick::Setup(setup.clone())), "another new one goes in the same setup");
    // A Manual NC entry goes after the toolpath picked before, not at the end of the setup.
    let now = program(&mut h.app);
    let after = crate::manufacture_manual_form::ManualForm::new(&h.app.session.doc, &now, &setup, Some(&last));
    assert_eq!(new_manual_form(&h.app, &now), Ok(after));
    // The job has no drill, and a face mill drills no hole.
    let form = |h: &Harness| match &h.app.manufacture.as_ref().unwrap().form {
        Some(Form::Operation(f)) => (f.tool.clone(), f.hole_from.clone(), f.hole_to.clone()),
        _ => panic!("no toolpath form"),
    };
    assert_eq!(form(&h), Default::default(), "no tool, and no hole size from one");

    // Any other row can still be looked at meanwhile, and the setup with all of its toolpaths.
    click(&mut h, &format!("cam:{first}"));
    assert_eq!(drawn(&h), (Some(first.clone()), vec![first.clone()]));
    assert!(!new_picked(h.app.manufacture.as_ref().unwrap()));
    click(&mut h, "cam:new-toolpath-row");
    assert_eq!(drawn(&h), (None, Vec::new()));
    click(&mut h, &format!("cam:{setup}"));
    assert_eq!(drawn(&h), (None, vec![first.clone(), last.clone()]));
    click(&mut h, "cam:new-toolpath-row");

    h.app.manufacture.as_mut().unwrap().form = None;
    h.frames(2);
    assert_eq!(drawn(&h), (Some(last.clone()), vec![last.clone()]), "closed: what was picked is back");
    assert!(crate::scenario::rect_of("cam:new-toolpath-row").is_none());

    // A new setup has its own row too, under all of the first one, and it is the one picked.
    h.app.start("cam.setup.create");
    h.frames(3);
    let new = crate::scenario::rect_of("cam:new-setup-row").expect("its row");
    let before = solidcraft_ui_registry::handle_at(&format!("cam:{last}")).unwrap();
    assert!(new.top() > before.y, "under the setup before it: {new:?} {before:?}");
    assert_eq!((drawn(&h), picked(&h)), ((None, Vec::new()), None), "nothing old is drawn or picked");
    assert!(new_picked(h.app.manufacture.as_ref().unwrap()));
    let setups = program(&mut h.app)["setups"].as_array().unwrap().clone();
    assert_eq!(target_setup(h.app.manufacture.as_ref().unwrap(), &setups), Some(setup.clone()), "Simulate and Post go by the one before");
    click(&mut h, &format!("cam:{setup}"));
    assert_eq!(drawn(&h), (None, vec![first.clone(), last.clone()]));
    click(&mut h, "cam:new-setup-row");
    assert_eq!(drawn(&h), (None, Vec::new()));
    h.app.manufacture.as_mut().unwrap().form = None;
    h.frames(2);
    assert_eq!(drawn(&h), (Some(last.clone()), vec![last.clone()]), "canceled: what was picked is back");
    assert!(crate::scenario::rect_of("cam:new-setup-row").is_none());

    // Saved, the new one is the one picked, and the next new one puts it aside in its turn.
    h.app.start("cam.operation.pocket");
    h.frames(2);
    let made = face_made(&mut h.app, &setup, &kind);
    let w = h.app.manufacture.as_mut().unwrap();
    (w.form, w.pick) = (None, Some(Pick::Operation(made.clone())));
    h.frames(2);
    assert_eq!(drawn(&h), (Some(made.clone()), vec![made]));
}

fn face_made(app: &mut crate::SolveApp, setup: &str, kind: &Value) -> String {
    let made = app.run("cam.operation.create", json!({"setup": setup, "tool": "fm2", "kind": kind})).unwrap();
    made["operation"].as_str().unwrap().to_string()
}
