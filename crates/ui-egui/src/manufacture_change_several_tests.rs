use super::*;
use crate::Services;
use solidcraft_engine::doc::manufacture::model::Coolant;

fn run(app: &mut SolveApp, id: &str, p: Value) -> Value {
    app.run(id, p.clone()).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn tool(id: &str, number: u32, kind: &str, diameter: f64, rpm: f64) -> Value {
    json!({
        "id": id, "number": number, "length_offset": number, "diameter_offset": number,
        "kind": kind, "description": id, "vendor": null, "product_id": null,
        "diameter": diameter, "corner_radius": 0.0, "tip_angle": (kind == "drill").then_some(2.0595), "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": diameter,
        "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null,
        "presets": [{
            "name": "Start", "material": "", "spindle_rpm": rpm, "ramp_spindle_rpm": null,
            "cutting_feed": 2000.0, "entry_feed": 1000.0, "exit_feed": 2000.0, "ramp_feed": 800.0,
            "plunge_feed": 500.0, "feed_per_tooth": null, "stepdown": null, "stepover": null, "coolant": "flood"
        }]
    })
}

/// Two facing toolpaths and a drill, picked together: the app and their ids.
fn picked() -> (SolveApp, Vec<String>) {
    let mut app = SolveApp::new(Session::default(), Services::default());
    run(&mut app, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    let tools =
        [tool("em10", 3, "flat_end_mill", 10.0, 9000.0), tool("em8", 5, "flat_end_mill", 8.0, 12000.0), tool("dr5", 11, "drill", 5.0, 3000.0)];
    run(&mut app, "cam.tools.add", json!({"tools": tools}));
    let setup = run(&mut app, "cam.setup.create", json!({"stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))["setup"].clone();
    let passes = json!({"top": 0.0, "bottom": -1.0, "stepdown": 1.0, "stepover": 7.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 15.0, "retract_height": 5.0, "ramp_angle": null, "lead_radius": 1.0});
    let face = json!({"kind": "three_axis", "strategy": "face", "passes": passes});
    let drill = json!({"kind": "three_axis", "strategy": "drill", "holes": ["part::hole"], "cycle": {"cycle": "drill", "dwell_s": 0.0}});
    let ops = [("em10", &face, 8000.0), ("em10", &face, 9000.0), ("dr5", &drill, 3000.0)].map(|(tool, kind, rpm)| {
        let p = json!({"setup": setup, "tool": tool, "kind": kind, "spindle_rpm": rpm, "cutting_feed": 1500.0, "plunge_feed": 300.0});
        run(&mut app, "cam.operation.create", p)["operation"].as_str().unwrap().to_string()
    });
    (app, ops.to_vec())
}

fn ops_of(app: &SolveApp, ids: &[String]) -> Vec<Operation> {
    ids.iter().map(|id| find(&app.session.doc, id).unwrap()).collect()
}

fn typed(set: impl Fn(&mut Typed)) -> Typed {
    let mut t = Typed::default();
    set(&mut t);
    t
}

#[test]
fn nothing_typed_changes_nothing() {
    let (app, ops) = picked();
    let out = outcome(&app.session, &ops, &Typed::default(), "");
    assert!(out.steps.is_empty(), "{:?}", out.steps);
    assert_eq!((out.after.len(), out.error), (3, None));
}

#[test]
fn a_tool_goes_only_to_the_toolpaths_it_fits_and_one_undo_takes_it_all_back() {
    let (mut app, ops) = picked();
    let before = ops_of(&app, &ops);
    let out = outcome(
        &app.session,
        &ops,
        &typed(|t| (t.tool, t.coolant) = (Some("em8".into()), COOLANTS.iter().position(|c| *c != before[0].coolant))),
        "",
    );
    assert_eq!(out.error, None);
    // The drill keeps its own tool and the form says why; the others don't.
    let keeps: Vec<bool> = out.after.iter().map(|a| a.keeps.is_some()).collect();
    assert_eq!(keeps, [false, false, true]);
    app.run_as_one(&out.steps).unwrap();
    let after = ops_of(&app, &ops);
    let tools: Vec<&str> = after.iter().map(|o| o.tool.as_str()).collect();
    assert_eq!(tools, ["em8", "em8", "dr5"]);
    // Its speed and feed stay with it; coolant isn't the tool's, so that changes on all three.
    assert_eq!((after[2].spindle_rpm, after[2].plunge_feed), (before[2].spindle_rpm, before[2].plunge_feed));
    assert!(after.iter().zip(&before).all(|(a, b)| a.coolant != b.coolant));
    // What the form promised is what was saved.
    assert_eq!(out.after.iter().map(|a| a.op.clone()).collect::<Vec<_>>(), after);
    run(&mut app, "edit.undo", json!({}));
    assert_eq!(ops_of(&app, &ops), before);
}

#[test]
fn a_surface_speed_and_a_feed_per_tooth_go_by_each_ones_own_tool() {
    let (mut app, ops) = picked();
    let out = outcome(&app.session, &ops, &typed(|t| t.surface = Some("100".into())), "");
    app.run_as_one(&out.steps).unwrap();
    let rpm: Vec<f64> = ops_of(&app, &ops).iter().map(|o| o.spindle_rpm).collect();
    // 100 m/min over pi times 10 mm, and over pi times 5 mm.
    assert_eq!(rpm, [3183.0, 3183.0, 6366.0]);
    let out = outcome(&app.session, &ops[..2], &typed(|t| (t.rpm, t.chip) = (Some("5000".into()), Some("0.05".into()))), "");
    app.run_as_one(&out.steps).unwrap();
    for o in &ops_of(&app, &ops)[..2] {
        // 5000 turns, 3 teeth, .05 mm each.
        assert!((o.cutting_feed - 750.0).abs() < 1e-6 && o.spindle_rpm == 5000.0, "{} {}", o.cutting_feed, o.spindle_rpm);
    }
}

#[test]
fn a_feed_typed_for_a_drill_is_its_plunge_feed() {
    let (mut app, ops) = picked();
    let before = ops_of(&app, &ops);
    let out = outcome(&app.session, &ops, &typed(|t| t.feed = Some("600".into())), "");
    app.run_as_one(&out.steps).unwrap();
    let after = ops_of(&app, &ops);
    assert_eq!([after[0].cutting_feed, after[1].cutting_feed, after[2].plunge_feed], [600.0; 3]);
    assert_eq!([after[0].plunge_feed, after[2].cutting_feed], [before[0].plunge_feed, before[2].cutting_feed]);
}

#[test]
fn a_box_that_cant_be_read_says_so_and_never_panics() {
    let (app, ops) = picked();
    for bad in ["abc", "-5", "0", "1/0", "1e999", "", "  "] {
        for t in [typed(|t| t.rpm = Some(bad.into())), typed(|t| t.surface = Some(bad.into())), typed(|t| t.feed = Some(bad.into()))] {
            let out = outcome(&app.session, &ops, &t, "");
            assert!(out.error.is_some() && out.after.len() == 3, "{bad:?}: {:?}", out.steps);
        }
    }
}

#[test]
fn a_toolpath_deleted_meanwhile_leaves_the_form() {
    let (mut app, ops) = picked();
    run(&mut app, "cam.operation.delete", json!({"operation": ops[0]}));
    let f = ChangeForm::new(ops.clone()).kept(&app.session.doc).unwrap();
    assert_eq!(f.ops, ops[1..]);
    assert!(ChangeForm::new(vec![ops[0].clone()]).kept(&app.session.doc).is_none());
}

/// The form in the window: it names the toolpath that keeps its tool, and Enter saves the rest.
#[test]
fn the_form_says_what_keeps_its_tool_and_enter_saves() {
    use crate::manufacture_window::Form;
    let (app, ops) = picked();
    let mut h = crate::scenario::Harness::new();
    *h.app = app;
    h.app.home.open = false;
    crate::manufacture_window::open(&mut h.app);
    let mut form = ChangeForm::new(ops.clone());
    form.typed = typed(|t| (t.tool, t.rpm) = (Some("em8".into()), Some("7000".into())));
    h.app.manufacture.as_mut().expect("window open").form = Some(Form::Change(Box::new(form)));
    h.frames(4);
    let drill = find(&h.app.session.doc, &ops[2]).unwrap();
    let keeps = format!("{} {}", drill.name, tr!("ui.cam_several_keeps", tool = "T11"));
    assert!(h.widget(&keeps).is_some(), "{keeps}");
    let key = |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    // With no box in hand it is the form the pointer is over that Enter saves.
    let area = match h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) {
        Some(Form::Change(f)) => f.area.expect("drawn"),
        _ => panic!("the form is open"),
    };
    h.frame_with(vec![key(true)]);
    h.frame_with(vec![key(false)]);
    assert!(h.app.manufacture.as_ref().is_some_and(|w| w.form.is_some()), "Enter elsewhere is not the form's");
    h.frame_with(vec![egui::Event::PointerMoved(egui::pos2(area.center().x, area.top() + 10.0))]);
    h.frame_with(vec![key(true)]);
    h.frame_with(vec![key(false)]);
    h.frames(2);
    assert!(h.app.manufacture.as_ref().is_some_and(|w| w.form.is_none()), "{:?}", h.app.manufacture.as_ref().map(|w| &w.error));
    let after = ops_of(&h.app, &ops);
    assert_eq!(after.iter().map(|o| (o.tool.as_str(), o.spindle_rpm)).collect::<Vec<_>>(), [("em8", 7000.0), ("em8", 7000.0), ("dr5", 3000.0)]);
}

/// A tool with no speeds of its own brings none, and the toolpath's line says it goes on with those
/// it had; one with speeds typed beside the tool has nothing to say.
#[test]
fn a_tool_without_speeds_leaves_the_ones_they_had_and_says_so() {
    let (mut app, ops) = picked();
    let mut bare = tool("em6", 6, "flat_end_mill", 6.0, 0.0);
    bare["presets"] = json!([]);
    run(&mut app, "cam.tools.add", json!({"tools": [bare]}));
    let before = ops_of(&app, &ops);
    let old = |t: &Typed| outcome(&app.session, &ops, t, "").after.iter().map(|a| a.old_speeds).collect::<Vec<_>>();
    assert_eq!(old(&typed(|t| t.tool = Some("em6".into()))), [true, true, false]);
    assert_eq!(old(&typed(|t| t.tool = Some("em8".into()))), [false; 3]);
    assert_eq!(old(&typed(|t| (t.tool, t.rpm) = (Some("em6".into()), Some("5000".into())))), [false; 3]);
    let out = outcome(&app.session, &ops, &typed(|t| t.tool = Some("em6".into())), "");
    app.run_as_one(&out.steps).unwrap();
    let after = ops_of(&app, &ops);
    assert_eq!((after[0].tool.as_str(), after[0].spindle_rpm, after[0].cutting_feed), ("em6", before[0].spindle_rpm, before[0].cutting_feed));
}

/// Several changed at once is no look at each one's heights: the setup's warning goes on naming
/// those that kept their numbers when it turned, until each is saved from its own form.
#[test]
fn the_warning_that_toolpaths_did_not_follow_the_setup_stays() {
    use solidcraft_engine::doc::manufacture::model::SetupFinding;
    let (mut app, ops) = picked();
    let setup = app.session.doc.manufacture.setups[0].id.clone();
    run(&mut app, "cam.setup.update", json!({"setup": setup, "wcs": {"z_axis": [0, 0, -1], "x_axis": [1, 0, 0]}}));
    let named = |app: &SolveApp| -> Vec<String> {
        let of = |f: &SetupFinding| if let SetupFinding::OperationsNotFollowed { operations, .. } = f { operations.clone() } else { Vec::new() };
        app.session.doc.manufacture.setups[0].findings.iter().flat_map(of).collect()
    };
    let was = named(&app);
    assert!(ops[..2].iter().all(|op| was.contains(op)), "{was:?}");
    let coolant = COOLANTS.iter().position(|c| *c == Coolant::Mist);
    let out = outcome(&app.session, &ops, &typed(|t| (t.tool, t.coolant) = (Some("em8".into()), coolant)), "");
    assert_eq!(out.error, None);
    app.run_as_one(&out.steps).unwrap();
    assert_eq!(ops_of(&app, &ops)[0].coolant, Coolant::Mist);
    assert_eq!(named(&app), was);
    let program = run(&mut app, "cam.program", json!({}))["program"].take();
    let form = OperationForm::edit(&app.session.doc, &program, &ops[0]).unwrap();
    let (id, params) = form.command(&app.session.doc).unwrap();
    run(&mut app, id, params);
    assert_eq!(named(&app), was.into_iter().filter(|op| *op != ops[0]).collect::<Vec<_>>());
}

/// Math typed for a number reads the new tool's sizes, and the undo that takes the tool back takes
/// the number back with it.
#[test]
fn math_kept_in_a_toolpath_follows_the_tool_picked_for_several() {
    let (mut app, ops) = picked();
    let math = json!([{"field": "stepover", "text": "tool_diameter / 2", "unit": "mm"}]);
    let mut kind = serde_json::to_value(&find(&app.session.doc, &ops[0]).unwrap().kind).unwrap();
    kind["passes"]["stepover"] = json!(5.0);
    run(&mut app, "cam.operation.update", json!({"operation": ops[0], "kind": kind, "formulas": math}));
    let stepover = |app: &SolveApp, i: usize| find(&app.session.doc, &ops[i]).unwrap().formula_number("stepover");
    assert_eq!((stepover(&app, 0), stepover(&app, 1)), (Some(5.0), Some(7.0)));
    let out = outcome(&app.session, &ops, &typed(|t| t.tool = Some("em8".into())), "");
    app.run_as_one(&out.steps).unwrap();
    assert_eq!((stepover(&app, 0), stepover(&app, 1)), (Some(4.0), Some(7.0)));
    run(&mut app, "edit.undo", json!({}));
    assert_eq!((stepover(&app, 0), stepover(&app, 1)), (Some(5.0), Some(7.0)));
}

/// The tool they have now is the Tool list's first line and isn't listed again below it; toolpaths
/// with different tools have every one of them to pick.
#[test]
fn the_tool_they_have_now_is_in_the_list_once() {
    let (app, ops) = picked();
    let doc = &app.session.doc;
    let listed = |ops: &[String], tool: Option<&str>| {
        let mut f = ChangeForm::new(ops.to_vec());
        f.typed.tool = tool.map(Into::into);
        f.outcome = outcome(&app.session, ops, &f.typed, "");
        let (first, rest) = tool_choices(doc, &f);
        (first, rest.iter().map(|t| t.id.clone()).collect::<Vec<_>>())
    };
    let own = tool_label(doc, doc.manufacture.tool("em10").unwrap());
    let (first, rest) = listed(&ops[..2], None);
    assert_eq!(first, own);
    assert!(rest.contains(&"em8".to_string()) && !rest.contains(&"em10".to_string()), "{rest:?}");
    // With another one picked it is still the first line, the way back.
    assert_eq!(listed(&ops[..2], Some("em8")), (own, rest));
    let (first, rest) = listed(&ops, None);
    assert_eq!(first, tr!("ui.cam_several_differ").to_string());
    assert!(["em10", "em8", "dr5"].iter().all(|id| rest.iter().any(|r| r == id)), "{rest:?}");
}

/// With the shop's folder set and nothing known there or in the tool, the toolpaths keep the speeds
/// and feeds they have: the app's own starting values are not put in their place. A tool with its own
/// brings those, and the form says where they came from.
#[test]
fn a_tool_nothing_is_known_for_leaves_the_toolpaths_own_speeds() {
    let (mut app, ops) = picked();
    let mut bare = tool("em6", 6, "flat_end_mill", 6.0, 0.0);
    bare["presets"] = json!([]);
    run(&mut app, "cam.tools.add", json!({"tools": [bare]}));
    let folder = std::env::temp_dir().join(format!("solidcraft-several-none-{}", std::process::id())).to_string_lossy().into_owned();
    let speeds = |o: &Operation| (o.spindle_rpm, o.cutting_feed, o.plunge_feed);
    let before = ops_of(&app, &ops);
    let out = outcome(&app.session, &ops[..2], &typed(|t| t.tool = Some("em6".into())), &folder);
    assert!(out.after.iter().all(|a| a.op.tool == "em6" && a.old_speeds && a.keeps.is_none()));
    assert!(out.after.iter().all(|a| source(a, FeedField::SpindleRpm).is_none()));
    app.run_as_one(&out.steps).unwrap();
    let after = ops_of(&app, &ops[..2]);
    assert_eq!(after.iter().map(speeds).collect::<Vec<_>>(), before[..2].iter().map(speeds).collect::<Vec<_>>());
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(ops_of(&app, &ops), before, "one undo");
    let out = outcome(&app.session, &ops[..2], &typed(|t| t.tool = Some("em8".into())), &folder);
    let own = ("cam_tool", format!("{}\nStart", tr!("ui.cam_shop_feeds_preset")));
    for a in &out.after {
        assert_eq!((a.op.spindle_rpm, a.old_speeds), (12000.0, false));
        assert_eq!(source(a, FeedField::SpindleRpm).as_ref(), Some(&own));
        assert_eq!(with_speeds(a, "T5".into()), tr!("ui.cam_several_tool_speeds", tool = "T5").to_string());
    }
}

/// Every place a speed can come from has its words, those of the toolpath's own form.
#[test]
fn the_form_says_where_the_speeds_came_from() {
    let (app, ops) = picked();
    let mut after = read(&app.session.doc, &ops[0], None).unwrap();
    assert_eq!(source(&after, FeedField::CuttingFeed), None, "typed");
    for (from, icon, says) in [
        (json!({"kind": "shop_row", "row": "Steel"}), "library", format!("{}\nSteel", tr!("ui.cam_shop_feeds_table"))),
        (json!({"kind": "nearest_diameter", "row": "Steel", "row_diameter": 6.0}), "library", format!("{}\nSteel", tr!("ui.cam_shop_feeds_nearest"))),
        (json!({"kind": "materials_file", "material": "1018"}), "library", format!("{}\n1018", tr!("ui.cam_shop_feeds_materials"))),
        (json!({"kind": "built_in", "why": "no row"}), "cam_tool", tr!("ui.cam_shop_feeds_built_in").to_owned()),
    ] {
        after.op.feeds_filled = serde_json::from_value(json!([{"field": "cutting_feed", "from": from}])).unwrap();
        assert_eq!(source(&after, FeedField::CuttingFeed), Some((icon, says)));
        assert_eq!(source(&after, FeedField::SpindleRpm), None);
    }
    after.op.feeds_filled = serde_json::from_value(json!([{"field": "spindle_rpm", "from": {"kind": "shop_row", "row": "Steel"}}])).unwrap();
    assert_eq!(with_speeds(&after, "T5".into()), tr!("ui.cam_several_shop_speeds", tool = "T5").to_string());
    after.op.feeds_filled.clear();
    assert_eq!(with_speeds(&after, "T5".into()), "T5", "typed");
}

/// Where the toolpath's own numbers were the app's starting values too, they went by the old tool's
/// size: a smaller tool gets its own, still marked as starting values.
#[test]
fn starting_values_go_by_the_new_tool() {
    let (mut app, _) = picked();
    let bare = [("big", 20, 20.0), ("small", 21, 3.0)].map(|(id, number, diameter)| {
        let mut t = tool(id, number, "flat_end_mill", diameter, 0.0);
        t["presets"] = json!([]);
        t
    });
    run(&mut app, "cam.tools.add", json!({"tools": bare}));
    let folder = std::env::temp_dir().join(format!("solidcraft-several-start-{}", std::process::id())).to_string_lossy().into_owned();
    let (setup, kind) = {
        let setup = &app.session.doc.manufacture.setups[0];
        (setup.id.clone(), serde_json::to_value(&setup.operations[0].kind).unwrap())
    };
    let mut made = |tool: &str| {
        let p = json!({"setup": setup, "tool": tool, "kind": kind, "feeds_folder": folder, "feeds_folder_as_read": true});
        run(&mut app, "cam.operation.create", p)["operation"].as_str().unwrap().to_string()
    };
    let ids = [made("big"), made("small")];
    let [big, small] = ids.each_ref().map(|id| find(&app.session.doc, id).unwrap());
    let speeds = |o: &Operation| (o.spindle_rpm, o.cutting_feed, o.plunge_feed);
    assert_ne!(speeds(&big), speeds(&small));
    let out = outcome(&app.session, &ids[..1], &typed(|t| t.tool = Some("small".into())), &folder);
    let after = &out.after[0];
    assert_eq!((speeds(&after.op), after.old_speeds), (speeds(&small), false), "as for a new toolpath with it");
    assert_eq!(after.op.feeds_filled, small.feeds_filled);
    assert_eq!(with_speeds(after, "T21".into()), tr!("ui.cam_several_starting_speeds", tool = "T21").to_string());
}
