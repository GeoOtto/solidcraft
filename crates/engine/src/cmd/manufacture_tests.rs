//! Manufacture commands: setups, operations and tools; saving, undo and hostile input.

use serde_json::Value;
use solidcraft_derive::json;

use crate::Session;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// A 10 mm flat end mill with one preset, in the CAM model's JSON.
fn end_mill(id: &str, number: u32) -> Value {
    json!({
        "id": id, "number": number, "length_offset": number, "diameter_offset": number,
        "kind": "flat_end_mill", "description": "10 mm 3 flute", "vendor": null, "product_id": null,
        "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0,
        "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null,
        "presets": [{
            "name": "Aluminium", "material": "aluminium", "spindle_rpm": 9000.0, "ramp_spindle_rpm": null,
            "cutting_feed": 2000.0, "entry_feed": 1000.0, "exit_feed": 2000.0, "ramp_feed": 800.0,
            "plunge_feed": 500.0, "feed_per_tooth": null, "stepdown": null, "stepover": null, "coolant": "flood"
        }]
    })
}

fn passes() -> Value {
    json!({"top": 0.0, "bottom": -1.0, "stepdown": 1.0, "stepover": 7.0, "radial_stock_to_leave": 0.0,
           "axial_stock_to_leave": 0.0, "clearance_height": 15.0, "retract_height": 5.0, "ramp_angle": null, "lead_radius": 1.0})
}

fn face() -> Value {
    json!({"kind": "three_axis", "strategy": "face", "passes": passes()})
}

/// A 40 x 30 x 20 mm box named Part, from the origin up.
fn session_with_part() -> Session {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    s
}

fn program(s: &mut Session) -> Value {
    run(s, "cam.program", json!({}))["program"].clone()
}

fn stock_box(s: &mut Session, setup: usize) -> ([f64; 3], [f64; 3]) {
    let p = program(s);
    let st = &p["setups"][setup]["stock"];
    assert_eq!(st["kind"], "box");
    let v = |k: &str| -> [f64; 3] {
        let a = st[k].as_array().unwrap();
        [a[0].as_f64().unwrap(), a[1].as_f64().unwrap(), a[2].as_f64().unwrap()]
    };
    (v("min"), v("max"))
}

fn close(a: [f64; 3], b: [f64; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6)
}

#[test]
fn a_setup_takes_the_visible_bodies_and_a_box_around_them() {
    let mut s = session_with_part();
    let id = run(&mut s, "cam.setup.create", json!({"op_number": 20, "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.5}}))["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let p = program(&mut s);
    let setup = &p["setups"][0];
    assert_eq!(setup["id"], json!(id));
    assert_eq!(setup["name"], "OP20");
    assert_eq!(setup["op_number"], json!(20));
    assert_eq!(setup["part_bodies"], json!(["Part"]));
    assert_eq!(setup["wcs"]["offset"], json!({"kind": "standard", "number": 54}));
    // The box is the part's exact 40 x 30 x 20 box, grown by 2 on each side, 1 on top and 0.5
    // below.
    let (min, max) = stock_box(&mut s, 0);
    assert!(close([max[0] - min[0], max[1] - min[1], max[2] - min[2]], [44.0, 34.0, 21.5]), "{min:?} {max:?}");
}

#[test]
fn a_turned_wcs_measures_the_stock_in_its_own_axes() {
    let mut s = session_with_part();
    // X along design Y, Z up: the part's 30 mm side lies along the WCS X axis.
    run(&mut s, "cam.setup.create", json!({"wcs": {"x_axis": [0.0, 1.0, 0.0], "z_axis": [0.0, 0.0, 1.0], "offset": 55}}));
    let (min, max) = stock_box(&mut s, 0);
    assert!(close([max[0] - min[0], max[1] - min[1], max[2] - min[2]], [30.0, 40.0, 20.0]), "{min:?} {max:?}");
    assert_eq!(program(&mut s)["setups"][0]["wcs"]["offset"], json!({"kind": "standard", "number": 55}));
    run(&mut s, "cam.setup.create", json!({"wcs": {"offset": {"kind": "extended", "p": 7}}}));
    assert_eq!(program(&mut s)["setups"][1]["wcs"]["offset"], json!({"kind": "extended", "p": 7}));
}

/// A Manual NC entry is made with no tool (plan "Manual NC"): no speeds, feeds or coolant, and
/// one given a tool, speed or coolant is refused by name.
#[test]
fn a_manual_nc_entry_is_made_without_a_tool() {
    let mut s = session_with_part();
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("em10", 1)]}));
    let setup = run(&mut s, "cam.setup.create", json!({}))["setup"].as_str().unwrap().to_string();
    let stop = json!({"kind": "three_axis", "strategy": "manual_nc", "action": "stop", "text": "flip part"});
    let op = run(&mut s, "cam.operation.create", json!({"setup": setup, "kind": stop}))["operation"].as_str().unwrap().to_string();
    let p = program(&mut s);
    let made = &p["setups"][0]["operations"][0];
    assert_eq!(made["id"], json!(op));
    assert_eq!(made["tool"], json!(""));
    assert_eq!(made["spindle_rpm"], json!(0.0));
    assert_eq!(made["coolant"], json!("off"));
    let before = s.doc.manufacture.clone();
    for refused in [
        json!({"setup": setup, "kind": stop, "tool": "em10"}),
        json!({"setup": setup, "kind": stop, "spindle_rpm": 1000.0}),
        json!({"setup": setup, "kind": stop, "coolant": "flood"}),
        json!({"setup": setup, "kind": face()}),
    ] {
        assert!(s.execute("cam.operation.create", &refused).is_err(), "{refused} was accepted");
        assert_eq!(s.doc.manufacture, before, "{refused} changed the program");
    }
}

/// Made without a tool, a Manual NC entry is still edited, renamed and turned off like any other.
#[test]
fn a_manual_nc_entry_is_edited_without_a_tool() {
    let mut s = session_with_part();
    let setup = run(&mut s, "cam.setup.create", json!({}))["setup"].as_str().unwrap().to_string();
    let stop = json!({"kind": "three_axis", "strategy": "manual_nc", "action": "stop", "text": "flip part"});
    let op = run(&mut s, "cam.operation.create", json!({"setup": setup, "kind": stop}))["operation"].as_str().unwrap().to_string();
    let other = json!({"kind": "three_axis", "strategy": "manual_nc", "action": "stop", "text": "check the bore"});
    run(&mut s, "cam.operation.update", json!({"operation": op, "kind": other, "name": "Look at it"}));
    run(&mut s, "cam.operation.update", json!({"operation": op, "suppressed": true}));
    let made = &program(&mut s)["setups"][0]["operations"][0];
    assert_eq!((&made["name"], &made["kind"]["text"], &made["suppressed"]), (&json!("Look at it"), &json!("check the bore"), &json!(true)));
    let before = s.doc.manufacture.clone();
    assert!(s.execute("cam.operation.update", &json!({"operation": op, "kind": face()})).is_err());
    assert_eq!(s.doc.manufacture, before);
}

/// A facing's own ends keep their shares of the tool, not their lengths, whichever way its tool
/// changes (Verify Vera): another tool on the operation, or the job's tool edited.
#[test]
fn a_facings_own_ends_follow_its_tools_diameter() {
    let mut s = session_with_part();
    let mut big = end_mill("em50", 2);
    (big["diameter"], big["shaft_diameter"]) = (json!(50.0), json!(50.0));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("em10", 1), big]}));
    let setup = run(&mut s, "cam.setup.create", json!({}))["setup"].as_str().unwrap().to_string();
    // Its middle 7 mm past the stock with the 10 mm tool, on an arc of a fifth of it.
    let mut kind = face();
    kind["ends"] = json!({"extension": 7.0, "arc_radius": 2.0});
    let op = run(&mut s, "cam.operation.create", json!({"setup": setup, "tool": "em10", "kind": kind}))["operation"].as_str().unwrap().to_string();
    let ends = |s: &mut Session| {
        let ends = program(s)["setups"][0]["operations"][0]["kind"]["ends"].clone();
        (ends["extension"].as_f64().unwrap(), ends["arc_radius"].as_f64().unwrap())
    };
    run(&mut s, "cam.operation.update", json!({"operation": op, "tool": "em50"}));
    assert_eq!(ends(&mut s), (35.0, 10.0));
    let mut small = end_mill("em50", 2);
    (small["diameter"], small["shaft_diameter"]) = (json!(20.0), json!(20.0));
    run(&mut s, "cam.tools.add", json!({"tools": [small]}));
    assert_eq!(ends(&mut s), (14.0, 4.0));
    // Typed beside the new tool, they are what was typed.
    run(&mut s, "cam.operation.update", json!({"operation": op, "tool": "em10", "kind": kind}));
    assert_eq!(ends(&mut s), (7.0, 2.0));
}

#[test]
fn operations_take_speeds_from_the_tools_preset_and_keep_their_order() {
    let mut s = session_with_part();
    assert_eq!(run(&mut s, "cam.tools.add", json!({"tools": [end_mill("em10", 1)]})), json!({"added": 1, "replaced": 0}));
    let setup = run(&mut s, "cam.setup.create", json!({}))["setup"].as_str().unwrap().to_string();
    let a = run(&mut s, "cam.operation.create", json!({"setup": setup, "tool": "em10", "kind": face()}))["operation"].as_str().unwrap().to_string();
    let b = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "em10", "kind": face(), "name": "Finish face", "spindle_rpm": 10000.0, "before": a}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let p = program(&mut s);
    let ops = p["setups"][0]["operations"].as_array().unwrap();
    assert_eq!(ops.len(), 2);
    assert_eq!(ops[0]["id"], json!(b));
    assert_eq!(ops[0]["name"], "Finish face");
    assert_eq!(ops[0]["spindle_rpm"], json!(10000.0));
    assert_eq!(ops[0]["preset"], Value::Null, "a typed speed replaces the preset's");
    assert_eq!(ops[0]["cutting_feed"], json!(2000.0), "the rest are copied from it");
    assert_eq!(ops[1]["name"], "Face 1");
    assert_eq!(ops[1]["spindle_rpm"], json!(9000.0));
    assert_eq!(ops[1]["cutting_feed"], json!(2000.0));
    assert_eq!(ops[1]["coolant"], "flood");
    assert_eq!(ops[1]["preset"], json!(0));

    run(&mut s, "cam.operation.move", json!({"operation": b}));
    let p = program(&mut s);
    assert_eq!(p["setups"][0]["operations"][1]["id"], json!(b));

    run(&mut s, "cam.operation.update", json!({"operation": a, "suppressed": true, "cutting_feed": 1500.0}));
    let p = program(&mut s);
    assert_eq!(p["setups"][0]["operations"][0]["suppressed"], json!(true));
    assert_eq!(p["setups"][0]["operations"][0]["cutting_feed"], json!(1500.0));

    // Cutter compensation: Computer unless asked for, kept by an update that doesn't name it.
    assert_eq!(p["setups"][0]["operations"][0]["compensation"], json!("computer"));
    run(&mut s, "cam.operation.update", json!({"operation": a, "compensation": "wear"}));
    run(&mut s, "cam.operation.update", json!({"operation": a, "cutting_feed": 1400.0}));
    assert_eq!(program(&mut s)["setups"][0]["operations"][0]["compensation"], json!("wear"));
    assert!(s.execute("cam.operation.update", &json!({"operation": a, "compensation": "g41"})).is_err());

    // A tool in use can't be removed; once its operations are gone it can.
    assert!(s.execute("cam.tool.remove", &json!({"tool": "em10"})).is_err());
    run(&mut s, "cam.operation.delete", json!({"operation": a}));
    run(&mut s, "cam.operation.delete", json!({"operation": b}));
    assert_eq!(run(&mut s, "cam.tool.remove", json!({"tool": "em10"})), json!({"deleted": "em10"}));
}

#[test]
fn an_operation_moves_to_another_setup() {
    let mut s = session_with_part();
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("em10", 1)]}));
    let one = run(&mut s, "cam.setup.create", json!({"op_number": 20}))["setup"].as_str().unwrap().to_string();
    let two = run(&mut s, "cam.setup.create", json!({"op_number": 30}))["setup"].as_str().unwrap().to_string();
    let op = run(&mut s, "cam.operation.create", json!({"setup": one, "tool": "em10", "kind": face()}))["operation"].as_str().unwrap().to_string();
    run(&mut s, "cam.operation.move", json!({"operation": op, "setup": two}));
    let p = program(&mut s);
    assert!(p["setups"][0]["operations"].as_array().unwrap().is_empty());
    assert_eq!(p["setups"][1]["operations"][0]["id"], json!(op));
    // Several at once, from both setups, land together in the program's order: one undo step.
    let ops: Vec<String> = (0..3)
        .map(|_| {
            run(&mut s, "cam.operation.create", json!({"setup": one, "tool": "em10", "kind": face()}))["operation"].as_str().unwrap().to_string()
        })
        .collect();
    let ids = |s: &mut Session, k: usize| -> Vec<String> {
        program(s)["setups"][k]["operations"].as_array().unwrap().iter().map(|o| o["id"].as_str().unwrap().to_string()).collect()
    };
    run(&mut s, "cam.operation.move", json!({"operation": ops[2], "also": [op, ops[0]], "setup": one, "before": ops[1]}));
    assert_eq!(ids(&mut s, 0), [ops[0].clone(), ops[2].clone(), op.clone(), ops[1].clone()]);
    assert!(ids(&mut s, 1).is_empty());
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(ids(&mut s, 0), ops);
    assert_eq!(ids(&mut s, 1), std::slice::from_ref(&op));
    for (params, says) in [
        (json!({"operation": ops[0], "also": [ops[1]], "before": ops[1]}), "before itself"),
        (json!({"operation": ops[0], "also": ["nope"]}), "nope"),
    ] {
        let e = s.execute("cam.operation.move", &params).unwrap_err().to_string();
        assert!(e.contains(says), "{params}: {e}");
    }
    // Several suppressed, then deleted, each in one undo step; a wrong id does nothing at all.
    let suppressed = |s: &mut Session| -> Vec<bool> {
        let p = program(s);
        let setups = p["setups"].as_array().unwrap();
        setups.iter().flat_map(|x| x["operations"].as_array().unwrap()).map(|o| o["suppressed"] == true).collect()
    };
    run(&mut s, "cam.operation.update", json!({"operation": ops[0], "also": [op, ops[2]], "suppressed": true}));
    assert_eq!(suppressed(&mut s), [true, false, true, true]);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(suppressed(&mut s), [false; 4]);
    for (params, says) in [
        (json!({"operation": ops[0], "also": [op], "suppressed": true, "spindle_rpm": 5000.0}), "`suppressed` alone"),
        (json!({"operation": ops[0], "also": [op]}), "`suppressed` alone"),
        (json!({"operation": ops[0], "also": [op], "suppressed": false}), "nothing to change"),
        (json!({"operation": ops[0], "also": ["nope"], "suppressed": true}), "nope"),
    ] {
        let e = s.execute("cam.operation.update", &params).unwrap_err().to_string();
        assert!(e.contains(says), "{params}: {e}");
    }
    let e = s.execute("cam.operation.delete", &json!({"operation": ops[0], "also": [op, "nope"]})).unwrap_err().to_string();
    assert!(e.contains("nope"), "{e}");
    assert_eq!(ids(&mut s, 0), ops, "nothing deleted");
    let many = vec![op.clone(); solidcraft_doc::manufacture::MAX_OPERATIONS];
    for cmd in ["cam.operation.delete", "cam.operation.generate", "cam.operation.move", "cam.operation.update"] {
        let mut p = json!({"operation": ops[0], "also": many});
        if cmd == "cam.operation.update" {
            p["suppressed"] = json!(true);
        }
        let e = s.execute(cmd, &p).unwrap_err().to_string();
        assert!(e.contains("too many"), "{cmd}: {e}");
    }
    run(&mut s, "cam.operation.delete", json!({"operation": ops[2], "also": [op, ops[0], ops[2]]}));
    assert_eq!(ids(&mut s, 0), std::slice::from_ref(&ops[1]));
    assert!(ids(&mut s, 1).is_empty());
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(ids(&mut s, 0), ops);
    assert_eq!(ids(&mut s, 1), std::slice::from_ref(&op));
}

#[test]
fn the_program_survives_a_save_and_reopen_and_an_empty_one_is_not_saved() {
    let mut s = session_with_part();
    let saved = serde_json::to_value(&*s.doc).unwrap();
    assert!(saved.get("manufacture").is_none());
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("em10", 1)]}));
    let setup = run(&mut s, "cam.setup.create", json!({"name": "Vise, first side"}))["setup"].as_str().unwrap().to_string();
    run(&mut s, "cam.operation.create", json!({"setup": setup, "tool": "em10", "kind": face()}));
    let saved = serde_json::to_string(&*s.doc).unwrap();
    let reopened = Session::new(serde_json::from_str(&saved).unwrap());
    assert_eq!(reopened.doc.manufacture, s.doc.manufacture);
    assert_eq!(reopened.doc.manufacture.setups[0].name, "Vise, first side");
}

/// George's plate, 2026-12-25: a second Flow had to be typed from nothing.
#[test]
fn a_duplicated_operation_lands_after_its_own_with_everything_set_on_it() {
    let mut s = session_with_part();
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("em", 1)]}));
    let setup = run(&mut s, "cam.setup.create", json!({}))["setup"].as_str().unwrap().to_string();
    let mut add = |name: &str| {
        let params = json!({"setup": setup, "tool": "em", "name": name, "kind": face(), "spindle_rpm": 4321.0, "coolant": "air"});
        run(&mut s, "cam.operation.create", params)["operation"].as_str().unwrap().to_string()
    };
    let (first, second) = (add("EM 10 Face"), add("Last"));
    let copies: Vec<String> =
        (0..2).map(|_| run(&mut s, "cam.operation.duplicate", json!({"operation": first}))["operation"].as_str().unwrap().to_string()).collect();
    let again = run(&mut s, "cam.operation.duplicate", json!({"operation": copies[0]}))["operation"].as_str().unwrap().to_string();
    let ops = &s.doc.manufacture.setups[0].operations;
    let listed: Vec<(&str, &str)> = ops.iter().map(|o| (o.id.as_str(), o.name.as_str())).collect();
    assert_eq!(
        listed,
        [
            (first.as_str(), "EM 10 Face"),
            (copies[1].as_str(), "EM 10 Face 2"),
            (copies[0].as_str(), "EM 10 Face 1"),
            (again.as_str(), "EM 10 Face 3"),
            (second.as_str(), "Last")
        ]
    );
    let same = solidcraft_doc::manufacture::model::Operation { id: first.clone(), name: "EM 10 Face".into(), ..ops[1].clone() };
    assert_eq!(same, ops[0]);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc.manufacture.setups[0].operations.len(), 4);
    assert!(s.execute("cam.operation.duplicate", &json!({"operation": "nope"})).is_err());
}

/// A probe that corrects a tool, copied whole, would move the same offset a second time.
#[test]
fn a_duplicated_probe_checks_the_size_and_corrects_no_tool() {
    let mut s = session_with_part();
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("em", 1)]}));
    let setup = run(&mut s, "cam.setup.create", json!({}))["setup"].as_str().unwrap().to_string();
    let first = run(&mut s, "cam.operation.create", json!({"setup": setup, "tool": "em", "name": "Probe", "kind": face()}))["operation"]
        .as_str()
        .unwrap()
        .to_string();
    for (update, copied) in [
        (json!({"set": "tool_offset", "tool": "em", "null_band": 0.0, "limit": 0.254}), "check_size"),
        (json!({"set": "check_size", "tolerance": 0.05}), "check_size"),
        (json!({"set": "work_offset"}), "work_offset"),
    ] {
        let kind = json!({"kind": "three_axis", "strategy": "probe", "probe": "bore", "target": ["Part::F1"], "update": update});
        std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].operations[0].kind = serde_json::from_value(kind).unwrap();
        let copy = run(&mut s, "cam.operation.duplicate", json!({"operation": first}))["operation"].as_str().unwrap().to_string();
        let ops = &s.doc.manufacture.setups[0].operations;
        let set = |i: usize| serde_json::to_value(&ops[i].kind).unwrap()["update"].clone();
        assert_eq!(ops[1].id, copy);
        assert_eq!(set(1)["set"].as_str().unwrap_or("work_offset"), copied);
        // The one copied keeps what it does, and a size check keeps its own tolerance.
        assert_eq!(set(0)["set"].as_str().unwrap_or("work_offset"), update["set"].as_str().unwrap());
        assert!(copied != update["set"].as_str().unwrap() || set(0) == set(1));
    }
}

#[test]
fn undo_undoes_program_changes() {
    let mut s = session_with_part();
    run(&mut s, "cam.setup.create", json!({"name": "first"}));
    run(&mut s, "cam.setup.create", json!({"name": "second"}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc.manufacture.setups.len(), 1);
    let id = s.doc.manufacture.setups[0].id.clone();
    run(&mut s, "cam.setup.update", json!({"setup": id, "name": "renamed"}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc.manufacture.setups[0].name, "first");
}

#[test]
fn a_setup_used_as_stock_is_kept() {
    let mut s = session_with_part();
    let one = run(&mut s, "cam.setup.create", json!({}))["setup"].as_str().unwrap().to_string();
    let two = run(&mut s, "cam.setup.create", json!({"stock": {"kind": "from_setup", "setup": one}}))["setup"].as_str().unwrap().to_string();
    assert!(s.execute("cam.setup.delete", &json!({"setup": one})).is_err());
    assert!(s.execute("cam.setup.update", &json!({"setup": two, "stock": {"kind": "from_setup", "setup": two}})).is_err());
    run(&mut s, "cam.setup.delete", json!({"setup": two}));
    run(&mut s, "cam.setup.delete", json!({"setup": one}));
    // The machine the setups ran on stays in the program.
    assert!(s.doc.manufacture.setups.is_empty());
}

#[test]
fn deleting_a_dovetail_pre_op_clears_the_link_to_it() {
    let mut s = session_with_part();
    let pre = run(&mut s, "cam.setup.create", json!({}))["setup"].as_str().unwrap().to_string();
    let held = run(&mut s, "cam.setup.create", json!({}))["setup"].as_str().unwrap().to_string();
    for x in &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups {
        if x.id == held {
            x.made_by = Some(pre.clone());
        }
    }
    run(&mut s, "cam.setup.delete", json!({"setup": pre}));
    let left = s.doc.manufacture.setup(&held).unwrap();
    assert_eq!(left.made_by, None);
}

#[test]
fn hostile_calls_are_refused_and_change_nothing() {
    let mut s = session_with_part();
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("em10", 1)]}));
    let setup = run(&mut s, "cam.setup.create", json!({}))["setup"].as_str().unwrap().to_string();
    let before = s.doc.manufacture.clone();
    let refused = [
        ("cam.setup.create", json!({"wcs": {"z_axis": [0.0, 0.0, 0.0]}})),
        ("cam.setup.create", json!({"wcs": {"x_axis": [1.0, 0.0, 1.0]}})),
        ("cam.setup.create", json!({"wcs": {"offset": 0}})),
        ("cam.setup.create", json!({"wcs": {"offset": 60}})),
        ("cam.setup.create", json!({"wcs": {"offset": {"kind": "extended", "p": 100}}})),
        (
            "cam.operation.create",
            json!({"setup": setup, "tool": "em10", "kind": {"kind": "three_axis", "strategy": "engrave", "content": {"content": "text", "text": "  "}, "start": [0, 0], "top": 0, "face": null, "height": 3, "depth": 0.1, "angle": 0, "clearance": 2, "sharp_corners": true}}),
        ),
        ("cam.setup.create", json!({"part_bodies": ["Nope"]})),
        ("cam.setup.create", json!({"part_bodies": []})),
        ("cam.setup.create", json!({"stock": {"kind": "box", "min": [0, 0, 0], "max": [1e300, 1, 1]}})),
        ("cam.setup.create", json!({"stock": {"kind": "box", "min": [0, 0, 0], "max": [0, 1, 1]}})),
        ("cam.setup.create", json!({"stock": {"kind": "sphere"}})),
        (
            "cam.setup.create",
            json!({"stock": {"kind": "box", "min": [0, 0, -30], "max": [80, 60, 0], "tenon": {"width": 12.7, "height": 4, "angle": 2.0, "along": "x"}}}),
        ),
        (
            "cam.setup.create",
            json!({"stock": {"kind": "box", "min": [0, 0, -30], "max": [80, 60, 0], "tenon": {"width": 70, "height": 4, "angle": 0.35, "along": "x"}}}),
        ),
        (
            "cam.setup.create",
            json!({"stock": {"kind": "box", "min": [0, 0, -30], "max": [80, 60, 0], "tenon": {"width": 12.7, "height": 40, "angle": 0.35, "along": "x"}}}),
        ),
        (
            "cam.setup.create",
            json!({"stock": {"kind": "box", "min": [0, 0, -30], "max": [80, 60, 0], "tenon": {"width": 12.7, "height": 4, "angle": 0.35, "along": "z"}}}),
        ),
        (
            "cam.setup.update",
            json!({"setup": setup, "stock": {"kind": "box", "min": [0, 0, -30], "max": [80, 60, 0], "tenon": {"width": -1, "height": 4, "angle": 0.35, "along": "x"}}}),
        ),
        ("cam.setup.create", json!({"stock_around": {"side": -1.0}})),
        ("cam.setup.create", json!({"name": "  "})),
        ("cam.setup.create", json!({"machine": "umc-750"})),
        ("cam.setup.update", json!({"setup": setup})),
        ("cam.setup.update", json!({"setup": "setup-999", "name": "x"})),
        ("cam.operation.create", json!({"setup": setup, "tool": "nope", "kind": face()})),
        ("cam.operation.create", json!({"setup": setup, "tool": "em10", "kind": {"kind": "three_axis", "strategy": "teleport"}})),
        ("cam.operation.create", json!({"setup": setup, "tool": "em10", "kind": face(), "spindle_rpm": -5.0})),
        ("cam.operation.create", json!({"setup": setup, "tool": "em10", "kind": face(), "preset": 7})),
        ("cam.operation.create", json!({"setup": setup, "tool": "em10", "kind": face(), "coolant": "lava"})),
        ("cam.operation.create", json!({"setup": setup, "tool": "em10", "kind": face(), "before": "op-1"})),
        (
            "cam.operation.create",
            json!({"setup": setup, "tool": "em10", "kind": {"kind": "positional", "origin": [0,0,0], "x_axis": [1,0,0], "z_axis": [1,0,0], "strategy": "face", "passes": passes()}}),
        ),
        ("cam.operation.update", json!({"operation": "op-999", "name": "x"})),
        ("cam.tools.add", json!({"tools": []})),
        ("cam.tools.add", json!({"tools": [{"id": "x"}]})),
        ("cam.tools.add", json!({"tools": [end_mill("a", 1), end_mill("a", 2)]})),
        ("cam.tool.remove", json!({"tool": "nope"})),
    ];
    for (id, params) in refused {
        assert!(s.execute(id, &params).is_err(), "{id} {params} was accepted");
        assert_eq!(s.doc.manufacture, before, "{id} {params} changed the program");
    }
    let mut bad_tool = end_mill("b", 2);
    bad_tool["diameter"] = json!(0.0);
    assert!(s.execute("cam.tools.add", &json!({"tools": [bad_tool]})).is_err());
    let mut bad_radius = end_mill("c", 3);
    bad_radius["corner_radius"] = json!(6.0);
    assert!(s.execute("cam.tools.add", &json!({"tools": [bad_radius]})).is_err());
    // A taper is never negative (the kind gives its direction) and stays below a right angle; a neck
    // is a length.
    for (field, v) in [
        ("taper_angle", -0.1),
        ("taper_angle", std::f64::consts::FRAC_PI_2),
        ("taper_angle", 1e300),
        ("neck_diameter", -1.0),
        ("neck_diameter", 1e300),
    ] {
        let mut t = end_mill("d", 4);
        t[field] = json!(v);
        assert!(s.execute("cam.tools.add", &json!({"tools": [t]})).is_err(), "{field} {v} was accepted");
    }
    assert_eq!(s.doc.manufacture, before);
    // A set helix is a positive length and cuts a hole wider than the tool (10 mm here).
    let helix = |d: f64| {
        let mut p = passes();
        p["ramp_angle"] = json!(0.05);
        p["helix_diameter"] = json!(d);
        json!({"kind": "three_axis", "strategy": "pocket2d", "faces": ["Part/face-1"], "passes": p})
    };
    for d in [-1.0, 0.0, 1e300, 10.0, 8.0] {
        assert!(s.execute("cam.operation.create", &json!({"setup": setup, "tool": "em10", "kind": helix(d)})).is_err(), "helix {d} was accepted");
    }
    assert_eq!(s.doc.manufacture, before);
    let op =
        run(&mut s, "cam.operation.create", json!({"setup": setup, "tool": "em10", "kind": helix(16.0)}))["operation"].as_str().unwrap().to_string();
    let made = s.doc.manufacture.clone();
    assert!(s.execute("cam.operation.update", &json!({"operation": op, "kind": helix(9.0)})).is_err());
    assert_eq!(s.doc.manufacture, made);
}

#[test]
fn a_tool_library_file_is_imported_and_a_bad_one_changes_nothing() {
    let mut s = Session::default();
    let dir = std::env::temp_dir().join(format!("solidcraft-cam-tools-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let good = dir.join("library.json");
    std::fs::write(&good, json!({"name": "Shop mills", "source": null, "tools": [end_mill("em10", 1), end_mill("em6", 2)]}).to_string()).unwrap();
    let bad = dir.join("bad.json");
    std::fs::write(&bad, "{\"tools\": [{\"id\": \"broken\"}]}").unwrap();
    assert_eq!(run(&mut s, "cam.tools.import", json!({"path": good.to_string_lossy()})), json!({"added": 2, "replaced": 0}));
    assert_eq!(run(&mut s, "cam.tools.import", json!({"path": good.to_string_lossy()})), json!({"added": 0, "replaced": 2}));
    let before = s.doc.manufacture.clone();
    assert!(s.execute("cam.tools.import", &json!({"path": bad.to_string_lossy()})).is_err());
    assert!(s.execute("cam.tools.import", &json!({"path": dir.join("missing.json").to_string_lossy()})).is_err());
    assert_eq!(s.doc.manufacture, before);
    let _ = std::fs::remove_dir_all(&dir);
}

fn stock_of(s: &mut Session, setup: usize) -> Value {
    program(s)["setups"][setup]["stock"].clone()
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(f64::NAN)
}

#[test]
fn round_stock_sits_around_the_part_and_rounds_up() {
    // The part is 0..40 x 0..30 x 0..20: its XY diagonal is 50, so the circle round it has radius
    // 25 about (20, 15).
    let mut s = session_with_part();
    run(&mut s, "cam.setup.create", json!({"stock_around": {"shape": "cylinder", "side": 1.0, "top": 1.0}}));
    let st = stock_of(&mut s, 0);
    assert_eq!(st["kind"], "cylinder");
    assert!((num(&st["radius"]) - 26.0).abs() < 1e-9, "{st}");
    assert!(close([num(&st["center"][0]), num(&st["center"][1]), num(&st["z_min"])], [20.0, 15.0, 0.0]), "{st}");
    assert!((num(&st["z_max"]) - 21.0).abs() < 1e-9);
    assert_eq!(program(&mut s)["setups"][0]["stock_rule"], json!({"kind": "relative_cylinder", "side": 1.0, "top": 1.0, "bottom": 0.0}));
    // A tube rounded up to 5 mm: OD 52 -> 55, length 21 -> 25 (the extra below the part), ID 10.
    run(&mut s, "cam.setup.create", json!({"stock_around": {"shape": "tube", "side": 1.0, "top": 1.0, "inner_diameter": 10.0, "round_to": 5.0}}));
    let st = stock_of(&mut s, 1);
    assert_eq!(st["kind"], "tube");
    assert!(close([num(&st["outer_radius"]), num(&st["inner_radius"]), num(&st["z_min"])], [27.5, 5.0, -4.0]), "{st}");
    assert!((num(&st["z_max"]) - 21.0).abs() < 1e-9);
    // A box rounded up to 5 mm: 44 x 34 x 21.5 -> 45 x 35 x 25, centred, top kept.
    run(&mut s, "cam.setup.create", json!({"stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.5, "round_to": 5.0}}));
    let (min, max) = stock_box(&mut s, 2);
    assert!(close(min, [-2.5, -2.5, -4.0]) && close(max, [42.5, 32.5, 21.0]), "{min:?} {max:?}");
}

#[test]
fn fixed_stock_is_centred_on_the_part_with_its_top_above() {
    let mut s = session_with_part();
    run(&mut s, "cam.setup.create", json!({"stock_fixed": {"size": [50.0, 40.0, 30.0], "top": 2.0}}));
    let (min, max) = stock_box(&mut s, 0);
    assert!(close(min, [-5.0, -5.0, -8.0]) && close(max, [45.0, 35.0, 22.0]), "{min:?} {max:?}");
    assert!(program(&mut s)["setups"][0].get("stock_rule").is_none());
    run(&mut s, "cam.setup.create", json!({"stock_fixed": {"shape": "tube", "diameter": 60.0, "length": 25.0, "inner_diameter": 20.0, "top": 1.0}}));
    let st = stock_of(&mut s, 1);
    assert_eq!(st["kind"], "tube");
    assert!(close([num(&st["outer_radius"]), num(&st["inner_radius"]), num(&st["z_min"])], [30.0, 10.0, -4.0]), "{st}");
    // Fixed sizes are not sized again.
    let id = program(&mut s)["setups"][1]["id"].clone();
    assert!(s.execute("cam.setup.refit_stock", &json!({"setup": id})).is_err());
}

/// George (2026-12-29): "Place stock asymmetrically in the setup". The part is 40 x 30 x 20 with
/// its corner at zero.
#[test]
fn stock_can_stand_to_one_side_of_the_part() {
    let mut s = session_with_part();
    run(&mut s, "cam.setup.create", json!({"stock_fixed": {"size": [50.0, 40.0, 30.0], "top": 2.0, "off_center": [4.0, -3.0]}}));
    let (min, max) = stock_box(&mut s, 0);
    assert!(close(min, [-1.0, -8.0, -8.0]) && close(max, [49.0, 32.0, 22.0]), "{min:?} {max:?}");
    run(&mut s, "cam.setup.create", json!({"stock_fixed": {"shape": "cylinder", "diameter": 60.0, "length": 25.0, "off_center": [4.0, -3.0]}}));
    let st = stock_of(&mut s, 1);
    assert!(close([num(&st["center"][0]), num(&st["center"][1]), num(&st["z_max"])], [24.0, 12.0, 20.0]), "{st}");
    // Around the part: 1 mm on every side, 10 more on the plus X side and 6 more on the minus Y side.
    run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 1.0, "extra": [10.0, -6.0]}}));
    let (min, max) = stock_box(&mut s, 2);
    assert!(close(min, [-1.0, -7.0, 0.0]) && close(max, [51.0, 31.0, 20.0]), "{min:?} {max:?}");
    // Sized again after the part changes, it still has more on those sides.
    let setup = &program(&mut s)["setups"][2];
    assert_eq!(setup["stock_rule"]["extra"], json!([10.0, -6.0]));
    let id = setup["id"].clone();
    let mut wider = s.doc.manufacture.setups[2].clone();
    let solidcraft_doc::manufacture::model::Stock::Box { max, .. } = &mut wider.stock else { panic!("a box") };
    max[0] = 45.0;
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[2] = wider;
    run(&mut s, "cam.setup.refit_stock", json!({"setup": id}));
    let (min, max) = stock_box(&mut s, 2);
    assert!(close(min, [-1.0, -7.0, 0.0]) && close(max, [51.0, 31.0, 20.0]), "{min:?} {max:?}");
    for bad in [
        json!({"stock_around": {"shape": "cylinder", "side": 1.0, "extra": [1.0, 0.0]}}),
        json!({"stock_around": {"extra": [1e300, 0.0]}}),
        json!({"stock_fixed": {"size": [50.0, 40.0, 30.0], "off_center": [0.0, -1e300]}}),
    ] {
        assert!(s.execute("cam.setup.create", &bad).is_err(), "{bad}");
    }
}

/// George (2026-12-22): the stock can be any bodies or components picked, not one body.
#[test]
fn a_stock_of_several_bodies_is_all_of_them() {
    let mut s = session_with_part();
    let boxed = |s: &mut Session, name: &str, size: [f64; 3], at: [f64; 3]| {
        run(s, "solid.box", json!({"length": size[0], "width": size[1], "height": size[2], "corner": at, "body_name": name}));
    };
    boxed(&mut s, "Blank", [60.0, 50.0, 30.0], [0.0; 3]);
    boxed(&mut s, "Tab", [10.0, 10.0, 30.0], [70.0, 0.0, 0.0]);
    let stock = json!({"kind": "body", "body": "Blank", "also": ["Tab"]});
    run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock": stock}));
    assert_eq!(stock_of(&mut s, 0), stock);
    let setup = s.doc.manufacture.setups[0].clone();
    let (min, max) = crate::cmd::manufacture::stock_box("test", &s, &setup.wcs, &setup.stock, 0).unwrap();
    assert!(close([max[0] - min[0], max[1] - min[1], max[2] - min[2]], [80.0, 50.0, 30.0]), "{min:?} {max:?}");
    let st = s.world_state().unwrap();
    let solid = |stock: &solidcraft_doc::manufacture::model::Stock| crate::cmd::manufacture_stock_check::stock_solid(&st, stock);
    let both = solid(&setup.stock).unwrap().unwrap();
    assert_eq!((both.name.as_str(), &both.note), ("Blank\nTab", &None));
    let (lo, hi) = solidcraft_cam_sim::Obstacle::bounds(&*both.solid);
    assert!((hi.x - lo.x - 80.0).abs() < 1e-6, "{lo:?} {hi:?}");
    // One gone from the design is named.
    let mut gone = setup.stock;
    if let solidcraft_doc::manufacture::model::Stock::Body { also, .. } = &mut gone {
        also.push("Nope".into());
    }
    assert!(solid(&gone).is_err_and(|e| e.contains("Nope")));
    for bad in [json!(["Nope"]), json!(["Blank"]), json!([""])] {
        assert!(s.execute("cam.setup.create", &json!({"stock": {"kind": "body", "body": "Blank", "also": bad}})).is_err(), "{bad}");
    }
}

#[test]
fn stock_from_a_solid_and_updating_a_relative_stock() {
    let mut s = session_with_part();
    run(&mut s, "solid.box", json!({"length": 60, "width": 50, "height": 30, "body_name": "Blank"}));
    run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock": {"kind": "body", "body": "Blank"}}));
    assert_eq!(stock_of(&mut s, 0), json!({"kind": "body", "body": "Blank"}));
    // Other part bodies given with no stock leave a relative box as it is until "update stock".
    let id = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 1.0}}))["setup"].clone();
    assert!(s.execute("cam.setup.refit_stock", &json!({"setup": id})).is_err(), "nothing changed, so nothing to update");
    run(&mut s, "cam.setup.update", json!({"setup": id, "part_bodies": ["Part", "Blank"]}));
    let (_, max) = stock_box(&mut s, 1);
    assert!(close(max, [41.0, 31.0, 20.0]), "the stock stays until it is updated: {max:?}");
    run(&mut s, "cam.setup.refit_stock", json!({"setup": id}));
    let (min, max) = stock_box(&mut s, 1);
    assert!(close(min, [-1.0, -1.0, 0.0]) && close(max, [61.0, 51.0, 30.0]), "{min:?} {max:?}");
    run(&mut s, "edit.undo", json!({}));
    let (_, max) = stock_box(&mut s, 1);
    assert!(close(max, [41.0, 31.0, 20.0]));
}

#[test]
fn bad_stock_sizes_are_refused_and_change_nothing() {
    let mut s = session_with_part();
    let setup = run(&mut s, "cam.setup.create", json!({}))["setup"].clone();
    let before = s.doc.manufacture.clone();
    let refused = [
        json!({"stock_around": {"shape": "tube", "side": 1.0}}),
        json!({"stock_around": {"shape": "box", "inner_diameter": 5.0}}),
        json!({"stock_around": {"shape": "tube", "inner_diameter": 200.0}}),
        json!({"stock_around": {"shape": "tube", "inner_diameter": -2.0}}),
        json!({"stock_around": {"side": -1.0}}),
        json!({"stock_around": {"top": 1e300}}),
        json!({"stock_around": {"round_to": 0.0}}),
        json!({"stock_around": {"round_to": -5.0}}),
        json!({"stock_around": {"shape": "sphere"}}),
        json!({"stock_fixed": {}}),
        json!({"stock_fixed": {"size": [10.0, 0.0, 10.0]}}),
        json!({"stock_fixed": {"size": [10.0, 10.0, 10.0], "diameter": 5.0}}),
        json!({"stock_fixed": {"shape": "cylinder", "size": [10.0, 10.0, 10.0]}}),
        json!({"stock_fixed": {"shape": "cylinder", "diameter": 20.0}}),
        json!({"stock_fixed": {"shape": "cylinder", "diameter": 20.0, "length": 10.0, "inner_diameter": 5.0}}),
        json!({"stock_fixed": {"shape": "tube", "diameter": 20.0, "length": 10.0}}),
        json!({"stock_fixed": {"shape": "tube", "diameter": 20.0, "length": 10.0, "inner_diameter": 30.0}}),
        json!({"stock_fixed": {"size": [10.0, 10.0, 10.0], "top": 1e300}}),
        json!({"stock": {"kind": "tube", "center": [0, 0, 0], "outer_radius": 5.0, "inner_radius": 5.0, "z_min": 0.0, "z_max": 1.0}}),
        json!({"stock": {"kind": "body", "body": "Nope"}}),
        json!({"stock_around": {}, "stock_fixed": {"size": [10.0, 10.0, 10.0]}}),
    ];
    for extra in refused {
        let mut create = extra.clone();
        assert!(s.execute("cam.setup.create", &create).is_err(), "create {extra} was accepted");
        create["setup"] = setup.clone();
        assert!(s.execute("cam.setup.update", &create).is_err(), "update {extra} was accepted");
        assert_eq!(s.doc.manufacture, before, "{extra} changed the program");
    }
    assert!(s.execute("cam.setup.refit_stock", &json!({"setup": "setup-999"})).is_err());
}

#[test]
fn a_tenon_with_no_width_is_two_thirds_of_the_stock_across_it() {
    let mut s = session_with_part();
    let angle = std::f64::consts::FRAC_PI_4;
    let width = |s: &mut Session, i: usize| stock_of(s, i)["tenon"]["width"].as_f64().unwrap_or(f64::NAN);
    // Along X the width is across Y (40 mm), along Y across X (60 mm).
    run(&mut s, "cam.setup.create", json!({"stock_fixed": {"size": [60.0, 40.0, 30.0], "tenon": {"height": 2.032, "angle": angle, "along": "x"}}}));
    assert!((width(&mut s, 0) - 40.0 * 2.0 / 3.0).abs() < 1e-9);
    run(
        &mut s,
        "cam.setup.create",
        json!({"stock_fixed": {"size": [60.0, 40.0, 30.0], "tenon": {"width": null, "height": 2.032, "angle": angle, "along": "y"}}}),
    );
    assert!((width(&mut s, 1) - 40.0).abs() < 1e-9);
    // Stock around the part: the width follows the stock made, not the part.
    run(
        &mut s,
        "cam.setup.create",
        json!({"part_bodies": ["Part"], "stock_around": {"side": 1.0, "tenon": {"height": 2.032, "angle": angle, "along": "x"}}}),
    );
    let st = stock_of(&mut s, 2);
    let across = st["max"][1].as_f64().unwrap_or(f64::NAN) - st["min"][1].as_f64().unwrap_or(f64::NAN);
    assert!((width(&mut s, 2) - across * 2.0 / 3.0).abs() < 1e-9);
    // A tall tenon is narrowed so its far face is no wider than the stock (45 deg, 10 mm tall on
    // 40 mm across: 40 - 20 = 20 mm, under 2/3 of 40), and one with no width left is refused.
    run(&mut s, "cam.setup.create", json!({"stock_fixed": {"size": [60.0, 40.0, 30.0], "tenon": {"height": 10.0, "angle": angle, "along": "x"}}}));
    assert!((width(&mut s, 3) - 20.0).abs() < 1e-9, "{}", width(&mut s, 3));
    let before = s.doc.manufacture.clone();
    let too_tall = json!({"stock_fixed": {"size": [60.0, 40.0, 30.0], "tenon": {"height": 20.0, "angle": angle, "along": "x"}}});
    let e = s.execute("cam.setup.create", &too_tall).err().map(|e| e.to_string()).unwrap_or_default();
    assert!(e.contains("too tall"), "{e}");
    assert_eq!(s.doc.manufacture, before);
    // A typed width is kept as typed.
    run(
        &mut s,
        "cam.setup.create",
        json!({"stock_fixed": {"size": [60.0, 40.0, 30.0], "tenon": {"width": 12.7, "height": 2.032, "angle": angle, "along": "x"}}}),
    );
    assert_eq!(width(&mut s, 4), 12.7);
}

#[test]
fn a_dovetail_blank_is_a_box_with_a_tenon_kept_when_updated() {
    let mut s = session_with_part();
    let tenon = json!({"width": 10.0, "height": 5.0, "angle": 0.2, "along": "x"});
    let id = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 1.0, "tenon": tenon}}))["setup"].clone();
    let st = stock_of(&mut s, 0);
    assert_eq!(st["kind"], "box");
    assert_eq!(st["tenon"], tenon);
    run(&mut s, "solid.box", json!({"length": 60, "width": 50, "height": 30, "body_name": "Blank"}));
    run(&mut s, "cam.setup.update", json!({"setup": id, "part_bodies": ["Part", "Blank"]}));
    run(&mut s, "cam.setup.refit_stock", json!({"setup": id}));
    assert_eq!(stock_of(&mut s, 0)["tenon"], tenon);
    run(&mut s, "cam.setup.create", json!({"stock_fixed": {"size": [50.0, 40.0, 30.0], "tenon": tenon}}));
    assert_eq!(stock_of(&mut s, 1)["tenon"], tenon);
    let before = s.doc.manufacture.clone();
    for bad in [
        json!({"stock_around": {"shape": "cylinder", "tenon": tenon}}),
        json!({"stock_fixed": {"shape": "tube", "diameter": 60.0, "length": 20.0, "inner_diameter": 10.0, "tenon": tenon}}),
        json!({"stock_around": {"tenon": {"width": 100.0, "height": 5.0, "angle": 0.2, "along": "x"}}}),
        json!({"stock_around": {"tenon": {"width": 10.0, "height": 50.0, "angle": 0.2, "along": "x"}}}),
        json!({"stock_around": {"tenon": {"width": 10.0, "height": 5.0, "angle": -0.1, "along": "x"}}}),
        json!({"stock_around": {"tenon": {"width": 10.0, "height": 5.0, "angle": 0.2, "along": "z"}}}),
        json!({"stock_around": {"tenon": "dovetail"}}),
    ] {
        assert!(s.execute("cam.setup.create", &bad).is_err(), "{bad} was accepted");
    }
    assert_eq!(s.doc.manufacture, before);
}

#[test]
fn each_operation_type_has_its_own_command_that_fills_in_its_strategy() {
    let mut s = session_with_part();
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("em10", 1)]}));
    let setup = run(&mut s, "cam.setup.create", json!({}))["setup"].as_str().unwrap().to_string();
    // The strategy tag and the 3-axis kind may be left out.
    let op = run(&mut s, "cam.operation.face", json!({"setup": setup, "tool": "em10", "kind": {"passes": passes()}}))["operation"].clone();
    let p = program(&mut s);
    let made = &p["setups"][0]["operations"][0];
    assert_eq!(made["id"], op);
    assert_eq!((made["kind"]["kind"].as_str(), made["kind"]["strategy"].as_str()), (Some("three_axis"), Some("face")));
    assert_eq!(made["name"], "Face 1");
    // The same tag is fine; another strategy, a multi-axis kind or no kind is refused and changes nothing.
    run(&mut s, "cam.operation.face", json!({"setup": setup, "tool": "em10", "kind": face()}));
    let before = s.doc.manufacture.clone();
    for bad in [
        json!({"setup": setup, "tool": "em10", "kind": {"kind": "three_axis", "strategy": "pocket2d", "passes": passes()}}),
        json!({"setup": setup, "tool": "em10", "kind": {"kind": "multi_axis", "strategy": "swarf"}}),
        json!({"setup": setup, "tool": "em10"}),
        json!({"setup": setup, "tool": "em10", "kind": "face"}),
    ] {
        assert!(s.execute("cam.operation.face", &bad).is_err(), "{bad}");
    }
    assert_eq!(s.doc.manufacture, before);
    // Every type is a command of its own, so each can have a button and a shortcut.
    for &(id, _, _) in super::OPERATION_TYPES {
        assert!(crate::command_specs().iter().any(|c| c.id == id), "{id}");
    }
}

fn origin(s: &mut Session, setup: usize) -> [f64; 3] {
    let p = program(s);
    let a = p["setups"][setup]["wcs"]["origin"].as_array().unwrap().clone();
    [a[0].as_f64().unwrap(), a[1].as_f64().unwrap(), a[2].as_f64().unwrap()]
}

/// George's setup order ends with the origin (2026-12-06): it can sit on a point of the stock
/// box, of the part's box, on a picked corner or round edge, or the design origin, and moving it
/// never moves the stock in the design.
#[test]
fn a_setup_origin_goes_where_it_is_asked_and_the_stock_stays_put() {
    let mut s = session_with_part();
    let around = json!({"side": 2.0, "top": 1.0, "bottom": 0.5});
    run(&mut s, "cam.setup.create", json!({"stock_around": around}));
    let (min, max) = stock_box(&mut s, 0);
    assert!(close(origin(&mut s, 0), [0.0; 3]));

    // Top of stock, front-left corner.
    let corner = json!({"at": "stock", "x": "min", "y": "min", "z": "max"});
    run(&mut s, "cam.setup.create", json!({"stock_around": around, "wcs": {"origin_at": corner}}));
    assert!(close(origin(&mut s, 1), [min[0], min[1], max[2]]), "{:?}", origin(&mut s, 1));
    let (min1, max1) = stock_box(&mut s, 1);
    assert!(close(min1, [0.0, 0.0, min[2] - max[2]]) && close(max1, [max[0] - min[0], max[1] - min[1], 0.0]), "{min1:?} {max1:?}");

    // A second setup from the first one's stock: what OP1 left is not its stock box (a face
    // pass took the top off), so zero can't go on that box yet; the part's box works.
    let first = program(&mut s)["setups"][0]["id"].clone();
    let e = s.execute("cam.setup.create", &json!({"stock": {"kind": "from_setup", "setup": first}, "wcs": {"origin_at": corner}})).unwrap_err();
    assert!(e.to_string().contains("earlier setup"), "{e}");
    let part_corner = json!({"at": "model", "x": "min", "y": "min", "z": "max"});
    run(&mut s, "cam.setup.create", json!({"stock": {"kind": "from_setup", "setup": first}, "wcs": {"origin_at": part_corner}}));
    assert!(close(origin(&mut s, 2), [min[0] + 2.0, min[1] + 2.0, max[2] - 1.0]), "{:?}", origin(&mut s, 2));

    // Flipped over (Z down): the part box's "top" in the WCS is the part's bottom in the design.
    let part_min = [min[0] + 2.0, min[1] + 2.0, min[2] + 0.5];
    let part_max = [max[0] - 2.0, max[1] - 2.0, max[2] - 1.0];
    let flipped = json!({"z_axis": [0, 0, -1], "x_axis": [1, 0, 0], "origin_at": {"at": "model", "x": "mid", "y": "mid", "z": "max"}});
    run(&mut s, "cam.setup.create", json!({"stock_around": around, "wcs": flipped}));
    let centre = [(part_min[0] + part_max[0]) / 2.0, (part_min[1] + part_max[1]) / 2.0, part_min[2]];
    assert!(close(origin(&mut s, 3), centre), "{:?} {centre:?}", origin(&mut s, 3));

    // A picked corner of the part.
    let (name, at) = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::vertex_names(b);
        let i = (0..names.len()).find(|i| b.body.vertex_point(*i).is_some_and(|p| close([p.x, p.y, p.z], part_max))).unwrap();
        (names[i].clone(), part_max)
    };
    let geometry = format!("Part::{name}");
    run(&mut s, "cam.setup.create", json!({"wcs": {"origin_at": {"at": "point", "geometry": geometry}}}));
    assert!(close(origin(&mut s, 4), at), "{:?}", origin(&mut s, 4));

    // A picked flat face square to the tool axis puts zero on its height and leaves X and Y; a
    // side face is refused.
    let (top, side) = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::face_names(b);
        let normal = |i: usize| match solidcraft_kernel::face_surface(&b.body, i) {
            Some(solidcraft_kernel::FaceSurface::Plane { normal, .. }) => [normal.vec().x, normal.vec().y, normal.vec().z],
            _ => [0.0; 3],
        };
        let top = (0..names.len()).find(|i| close(normal(*i), [0.0, 0.0, 1.0])).unwrap();
        let side = (0..names.len()).find(|i| close(normal(*i), [1.0, 0.0, 0.0])).unwrap();
        (format!("Part::{}", names[top]), format!("Part::{}", names[side]))
    };
    let id = program(&mut s)["setups"][4]["id"].clone();
    run(&mut s, "cam.setup.update", json!({"setup": id, "wcs": {"origin_at": {"at": "design"}}}));
    run(&mut s, "cam.setup.update", json!({"setup": id, "wcs": {"origin_at": {"at": "point", "geometry": top}}}));
    assert!(close(origin(&mut s, 4), [0.0, 0.0, part_max[2]]), "{:?}", origin(&mut s, 4));
    let e = s.execute("cam.setup.update", &json!({"setup": id, "wcs": {"origin_at": {"at": "point", "geometry": side}}})).unwrap_err();
    assert!(e.to_string().contains("square to the tool axis"), "{e}");

    // Edited back to the design origin.
    run(&mut s, "cam.setup.update", json!({"setup": id, "wcs": {"origin_at": {"at": "design"}}}));
    assert!(close(origin(&mut s, 4), [0.0; 3]));
}

#[test]
fn a_setup_origin_that_cannot_be_found_is_refused_with_its_reason() {
    let mut s = session_with_part();
    for (wcs, says) in [
        (json!({"origin": [0, 0, 0], "origin_at": {"at": "design"}}), "one of"),
        (json!({"origin_at": {"at": "point", "geometry": "Part"}}), "<body>::"),
        (json!({"origin_at": {"at": "point", "geometry": "Nope::x"}}), "no body"),
        (json!({"origin_at": {"at": "point", "geometry": "Part::not a name"}}), "no vertex, edge or face"),
        // Read by the schema: refused, in its words.
        (json!({"origin_at": {"at": "stock", "x": "min"}}), ""),
        (json!({"origin_at": {"at": "stock", "x": "left", "y": "min", "z": "max"}}), ""),
    ] {
        let e = s.execute("cam.setup.create", &json!({"wcs": wcs})).unwrap_err().to_string();
        assert!(e.contains(says), "{wcs}: {e}");
    }
}

/// Turning a setup over (Z down) keeps its stock where it is in the design; a round stock can't be
/// laid on its side.
#[test]
fn a_setup_turned_over_keeps_its_stock_in_place() {
    let mut s = session_with_part();
    run(&mut s, "cam.setup.create", json!({"stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.5}}));
    let (min, max) = stock_box(&mut s, 0);
    let id = program(&mut s)["setups"][0]["id"].clone();
    run(&mut s, "cam.setup.update", json!({"setup": id, "wcs": {"z_axis": [0, 0, -1], "x_axis": [1, 0, 0]}}));
    // WCS Y is Z x X = design -Y, WCS Z design -Z.
    let (min1, max1) = stock_box(&mut s, 0);
    assert!(close(min1, [min[0], -max[1], -max[2]]) && close(max1, [max[0], -min[1], -min[2]]), "{min1:?} {max1:?}");

    run(&mut s, "cam.setup.create", json!({"stock_around": {"shape": "cylinder", "side": 1.0, "top": 1.0, "bottom": 0.0}}));
    let id = program(&mut s)["setups"][1]["id"].clone();
    let e = s.execute("cam.setup.update", &json!({"setup": id, "wcs": {"z_axis": [1, 0, 0], "x_axis": [0, 1, 0]}})).unwrap_err();
    assert!(e.to_string().contains("on its side"), "{e}");
}

/// A dovetail blank's tenon is on its bottom: the setup can turn it about Z (the tenon keeps its
/// direction in the design), never over or onto a side.
#[test]
fn a_dovetail_blank_turns_about_z_but_never_over() {
    let mut s = session_with_part();
    let tenon = json!({"width": 12.0, "height": 2.032, "angle": 0.7853981633974483, "along": "x"});
    run(&mut s, "cam.setup.create", json!({"stock_around": {"side": 2.0, "top": 1.0, "bottom": 5.0, "tenon": tenon}}));
    let id = program(&mut s)["setups"][0]["id"].clone();
    for (z, x) in [([0, 0, -1], [1, 0, 0]), ([1, 0, 0], [0, 1, 0]), ([0, -1, 0], [1, 0, 0])] {
        let e = s.execute("cam.setup.update", &json!({"setup": id, "wcs": {"z_axis": z, "x_axis": x}})).unwrap_err();
        assert!(e.to_string().contains("tenon must stay at the bottom"), "{z:?}: {e}");
    }
    // A quarter turn about Z: design X is now WCS -Y, so the tenon runs along Y.
    run(&mut s, "cam.setup.update", json!({"setup": id, "wcs": {"z_axis": [0, 0, 1], "x_axis": [0, 1, 0]}}));
    assert_eq!(program(&mut s)["setups"][0]["stock"]["tenon"]["along"], "y");
}

#[test]
fn a_setups_material_is_set_cleared_and_checked() {
    let mut s = session_with_part();
    let id = run(&mut s, "cam.setup.create", json!({"material": "al-6061", "material_text": "6061-T6"}))["setup"].as_str().unwrap().to_string();
    let p = program(&mut s);
    assert_eq!((p["setups"][0]["material"].clone(), p["setups"][0]["material_text"].clone()), (json!("al-6061"), json!("6061-T6")));
    run(&mut s, "cam.setup.update", json!({"setup": id, "material": ""}));
    let p = program(&mut s);
    assert_eq!(p["setups"][0]["material"], Value::Null);
    assert_eq!(p["setups"][0]["material_text"], json!("6061-T6"));
    let long = "x".repeat(solidcraft_doc::manufacture::MAX_NAME_CHARS + 1);
    assert!(s.execute("cam.setup.update", &json!({"setup": id, "material": "  "})).is_err());
    assert!(s.execute("cam.setup.update", &json!({"setup": id, "material_text": long})).is_err());
    assert!(s.execute("cam.setup.create", &json!({"material": "\t"})).is_err());
    assert_eq!(program(&mut s)["setups"].as_array().map(Vec::len), Some(1));
}

/// Bench Ben's case on #56: 1 in stock, zero on top, a pocket 0 to -0.200. Moving zero to the
/// stock bottom keeps the pocket 0.200 below the top (one undo puts it back), and turning the
/// setup while it has operations goes through with a warning.
#[test]
fn moving_zero_keeps_the_operations_where_they_were_and_a_turn_goes_through_with_a_warning() {
    let mut s = session_with_part();
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("em10", 1)]}));
    let setup = run(
        &mut s,
        "cam.setup.create",
        json!({"stock_fixed": {"size": [40.0, 30.0, 25.4], "top": 0.0}, "wcs": {"origin_at": {"at": "stock", "x": "min", "y": "min", "z": "max"}}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let pocket = json!({"top": 0.0, "bottom": -5.08, "stepdown": 1.0, "stepover": 5.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
                        "clearance_height": 15.0, "retract_height": 5.0, "ramp_angle": null, "lead_radius": 1.0});
    run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "em10", "kind": {"kind": "three_axis", "strategy": "face", "passes": pocket}}),
    );
    let heights = |s: &mut Session| {
        let p = program(s)["setups"][0]["operations"][0]["kind"]["passes"].clone();
        ["top", "bottom", "clearance_height", "retract_height"].map(|k| p[k].as_f64().unwrap_or(f64::NAN))
    };
    run(&mut s, "cam.setup.update", json!({"setup": setup, "wcs": {"origin_at": {"at": "stock", "x": "min", "y": "min", "z": "min"}}}));
    let h = heights(&mut s);
    assert!(close([h[0], h[1], h[2]], [25.4, 20.32, 40.4]) && (h[3] - 30.4).abs() < 1e-9, "{h:?}");
    run(&mut s, "edit.undo", json!({}));
    let h = heights(&mut s);
    assert!(close([h[0], h[1], h[2]], [0.0, -5.08, 15.0]), "one undo puts zero and the heights back: {h:?}");
    // A turn goes through (George, 2026-12-09): the operation keeps its numbers, and a warning
    // names it until it is saved again, even with nothing changed.
    let op = program(&mut s)["setups"][0]["operations"][0]["id"].as_str().unwrap().to_string();
    run(&mut s, "cam.setup.update", json!({"setup": setup, "wcs": {"z_axis": [0, 0, -1], "x_axis": [1, 0, 0]}}));
    assert!(close([heights(&mut s)[0], heights(&mut s)[1], heights(&mut s)[2]], [0.0, -5.08, 15.0]));
    let findings = program(&mut s)["setups"][0]["findings"].clone();
    assert_eq!(findings[0]["kind"], json!("operations_not_followed"), "{findings}");
    assert_eq!(findings[0]["operations"], json!([op]), "{findings}");
    // Its speed or coolant changed is no look at its heights: the warning stays.
    run(&mut s, "cam.operation.update", json!({"operation": op, "coolant": "mist", "spindle_rpm": 4321.0}));
    assert!(s.execute("cam.operation.update", &json!({"operation": op, "coolant": "mist"})).is_err(), "the coolant it has");
    assert_eq!(program(&mut s)["setups"][0]["findings"][0]["operations"], json!([op]));
    run(&mut s, "cam.operation.update", json!({"operation": op}));
    assert_eq!(program(&mut s)["setups"][0]["findings"], Value::Null);
    assert!(s.execute("cam.operation.update", &json!({"operation": op})).is_err(), "nothing to change once looked at");
}

/// An operation dragged to a setup with another zero keeps cutting the same place on the part
/// (Bench Ben on #220): a face 0 to -1 under a top-of-stock zero, moved to a setup zeroed on the
/// stock bottom, runs 20 mm up, not into the table.
#[test]
fn an_operation_moved_to_a_setup_with_another_zero_stays_where_it_was_on_the_part() {
    let mut s = session_with_part();
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("em10", 1)]}));
    let at = |z: &str| json!({"origin_at": {"at": "stock", "x": "min", "y": "min", "z": z}});
    let top = run(&mut s, "cam.setup.create", json!({"wcs": at("max")}))["setup"].as_str().unwrap().to_string();
    let bottom = run(&mut s, "cam.setup.create", json!({"wcs": at("min")}))["setup"].as_str().unwrap().to_string();
    let flipped = json!({"z_axis": [0, 0, -1], "x_axis": [1, 0, 0], "origin_at": {"at": "stock", "x": "min", "y": "min", "z": "max"}});
    let turned = run(&mut s, "cam.setup.create", json!({"wcs": flipped}))["setup"].as_str().unwrap().to_string();
    let op = run(&mut s, "cam.operation.create", json!({"setup": top, "tool": "em10", "kind": face()}))["operation"].as_str().unwrap().to_string();
    // Dragged into one that is turned over it goes there, its typed heights red until it is saved.
    run(&mut s, "cam.operation.move", json!({"operation": op, "setup": turned}));
    let there = program(&mut s)["setups"][2]["operations"][0].clone();
    assert_eq!(there["pasted"]["heights"].as_array().map(Vec::len), Some(4), "{there}");
    run(&mut s, "edit.undo", json!({}));
    assert!(program(&mut s)["setups"][0]["operations"][0]["pasted"].is_null(), "one undo puts it back");
    run(&mut s, "cam.operation.move", json!({"operation": op, "setup": bottom}));
    let p = program(&mut s);
    let passes = &p["setups"][1]["operations"][0]["kind"]["passes"];
    let near = |v: &Value, want: f64| (v.as_f64().unwrap() - want).abs() < 1e-9;
    assert!(near(&passes["top"], 20.0) && near(&passes["bottom"], 19.0), "{passes}");
    assert!(near(&passes["clearance_height"], 35.0) && near(&passes["retract_height"], 25.0), "{passes}");
}

/// The name of the flat face of `body` whose outward normal is `normal`.
fn flat_face(s: &mut Session, body: &str, normal: [f64; 3]) -> String {
    let st = s.world_state().unwrap();
    let b = st.body(body).unwrap();
    let names = solidcraft_doc::naming::face_names(b);
    let i = (0..names.len())
        .find(|i| match solidcraft_kernel::face_surface(&b.body, *i) {
            Some(solidcraft_kernel::FaceSurface::Plane { normal: n, .. }) => close([n.vec().x, n.vec().y, n.vec().z], normal),
            _ => false,
        })
        .unwrap();
    names[i].clone()
}

/// George (2026-12-07): "select the origin as 3 planes or 2 axis or whatever combo". Zero goes
/// where picks on the part and the stock pin it, the setup keeps the picks, and a set that does
/// not pin a point is refused in words.
#[test]
fn a_setup_zero_is_pinned_by_picks_on_the_part_and_the_stock() {
    let mut s = session_with_part();
    let part = |s: &mut Session, n: [f64; 3]| json!({"on": "part", "body": "Part", "geometry": {"kind": "face", "name": flat_face(s, "Part", n)}});
    let (right, back, top) = (part(&mut s, [1.0, 0.0, 0.0]), part(&mut s, [0.0, 1.0, 0.0]), part(&mut s, [0.0, 0.0, 1.0]));
    let around = json!({"side": 2.0, "top": 1.0, "bottom": 0.5});
    let picks = json!([right, back, top]);
    run(&mut s, "cam.setup.create", json!({"stock_around": around, "wcs": {"origin_at": {"at": "picks", "picks": picks}}}));
    // The part is 40 x 30 x 20 from the design origin up.
    assert!(close(origin(&mut s, 0), [40.0, 30.0, 20.0]), "{:?}", origin(&mut s, 0));
    assert_eq!(program(&mut s)["setups"][0]["zero_from"], picks);
    // The stock stayed where it was in the design: 2 mm past the part's sides, 1 mm over its top.
    let (min, max) = stock_box(&mut s, 0);
    assert!(close(min, [-42.0, -32.0, -20.5]) && close(max, [2.0, 2.0, 1.0]), "{min:?} {max:?}");
    assert_eq!(crate::cmd::manufacture_zero::check_setup(&s, &s.doc.manufacture.setups[0]), crate::cmd::manufacture_zero::ZeroCheck::Holds);

    // Mixed with the stock: the stock's top, its left side, and the part's back face.
    let picks = json!([
        {"on": "stock", "geometry": {"kind": "face", "name": "+z"}},
        {"on": "stock", "geometry": {"kind": "face", "name": "-x"}},
        back,
    ]);
    run(&mut s, "cam.setup.create", json!({"stock_around": around, "wcs": {"origin_at": {"at": "picks", "picks": picks}}}));
    assert!(close(origin(&mut s, 1), [-2.0, 30.0, 21.0]), "{:?}", origin(&mut s, 1));
    // The middle of the stock across X, an edge of it and nothing else: X from the middle, Y and
    // Z from the edge.
    let picks = json!([
        {"on": "stock", "geometry": {"kind": "mid_faces", "a": "-x", "b": "+x"}},
        {"on": "stock", "geometry": {"kind": "edge", "name": "-y+z"}},
    ]);
    run(&mut s, "cam.setup.create", json!({"stock_around": around, "wcs": {"origin_at": {"at": "picks", "picks": picks}}}));
    assert!(close(origin(&mut s, 2), [20.0, -2.0, 21.0]), "{:?}", origin(&mut s, 2));

    // Too few, two that disagree, a curved or unknown name, a body that is not the part's, and
    // too many: each refused in words, nothing made.
    let before = program(&mut s);
    for (picks, says) in [
        (json!([top, back]), "slide along X"),
        (json!([top]), "slide along X and Y"),
        (json!([]), "slide anywhere"),
        (json!([top, {"on": "stock", "geometry": {"kind": "face", "name": "+z"}}, back, right]), "1.0000 mm apart"),
        (json!([{"on": "part", "body": "Part", "geometry": {"kind": "face", "name": "no such face"}}]), "zero pick 1: no face"),
        (json!([{"on": "part", "body": "Nope", "geometry": {"kind": "face", "name": "x"}}]), "not a part body"),
        (json!([{"on": "design_fixture", "body": "Part", "geometry": {"kind": "face", "name": "x"}}]), "not a fixture body"),
        (json!([{"on": "stock", "geometry": {"kind": "face", "name": "+w"}}]), "the stock has no"),
        (json!([{"on": "stock", "geometry": {"kind": "axis", "name": "a"}}]), "no axis"),
        (json!([{"on": "fixture", "fixture": "vise", "body": "b", "geometry": {"kind": "face", "name": "f"}}]), "no longer in this setup"),
        (json!([{"on": "datum", "fixture": "vise", "datum": "bed"}]), "no longer in this setup"),
        (json!([{"on": "something_new"}]), "newer version"),
        (json!([{"on": "part"}]), "origin_at.picks"),
        (json!([top, top, top, top, top, top, top, top, top]), "at most 8"),
    ] {
        let e = s.execute("cam.setup.create", &json!({"stock_around": around, "wcs": {"origin_at": {"at": "picks", "picks": picks}}})).unwrap_err();
        assert!(e.to_string().contains(says), "{picks}: {e}");
    }
    assert_eq!(program(&mut s), before);
}

/// George (2026-12-21): "click somewhere for x and y to be and then set z to bottom of stock or
/// model or whatever i need", or click for one axis and take the others from faces. Plan "Zero set
/// axis by axis" with Verify Vera's points.
#[test]
fn a_zero_is_set_axis_by_axis_from_a_clicked_spot_and_box_sides() {
    let mut s = session_with_part();
    let top = flat_face(&mut s, "Part", [0.0, 0.0, 1.0]);
    let spot = |at: [f64; 3]| json!({"on": "part", "body": "Part", "geometry": {"kind": "on_face", "name": top, "at": at}});
    let around = json!({"side": 2.0, "top": 1.0, "bottom": 0.5});
    let create = |s: &mut Session, picks: Value| {
        s.execute("cam.setup.create", &json!({"stock_around": around, "wcs": {"origin_at": {"at": "picks", "picks": picks}}}))
    };
    // X and Y from a spot clicked on the part's top, Z from the bottom of the stock.
    let picks = json!([
        {"on": "axes", "axes": ["x", "y"], "pick": spot([10.0, 5.0, 20.0])},
        {"on": "side", "of": "stock", "axis": "z", "side": "min"},
    ]);
    create(&mut s, picks.clone()).unwrap();
    assert!(close(origin(&mut s, 0), [10.0, 5.0, -0.5]), "{:?}", origin(&mut s, 0));
    assert_eq!(program(&mut s)["setups"][0]["zero_from"], picks);
    assert_eq!(crate::cmd::manufacture_zero::check_setup(&s, &s.doc.manufacture.setups[0]), crate::cmd::manufacture_zero::ZeroCheck::Holds);
    // X from the spot, Y from the part's front, Z from the part's top (the middle of its box too).
    let picks = json!([
        {"on": "axes", "axes": ["x"], "pick": spot([10.0, 5.0, 20.0])},
        {"on": "side", "of": "part", "axis": "y", "side": "min"},
        {"on": "side", "of": "part", "axis": "z", "side": "max"},
    ]);
    create(&mut s, picks).unwrap();
    assert!(close(origin(&mut s, 1), [10.0, 0.0, 20.0]), "{:?}", origin(&mut s, 1));
    let picks = json!([{"on": "axes", "axes": ["z"], "pick": spot([10.0, 5.0, 20.0])}, {"on": "side", "of": "part", "axis": "x", "side": "mid"}, {"on": "side", "of": "part", "axis": "y", "side": "mid"}]);
    create(&mut s, picks).unwrap();
    assert!(close(origin(&mut s, 2), [20.0, 15.0, 20.0]), "{:?}", origin(&mut s, 2));

    // Refused in words, naming the pick and its axes, nothing made: a spot off its face, a face
    // set to an axis it is not square to, a box side wrapped in an axes pick, a missing axis.
    let before = program(&mut s);
    let side_face = flat_face(&mut s, "Part", [1.0, 0.0, 0.0]);
    for (picks, says) in [
        (
            json!([{"on": "axes", "axes": ["x", "y"], "pick": spot([10.0, 5.0, 25.0])}, {"on": "side", "of": "stock", "axis": "z", "side": "min"}]),
            "no longer on that face",
        ),
        (
            json!([{"on": "axes", "axes": ["y"], "pick": {"on": "part", "body": "Part", "geometry": {"kind": "face", "name": side_face}}}]),
            "zero pick 1: Y: the face is not square",
        ),
        (json!([{"on": "axes", "axes": ["x"], "pick": {"on": "side", "of": "part", "axis": "y", "side": "min"}}]), "own axis"),
        (json!([{"on": "axes", "axes": ["x", "x"], "pick": spot([10.0, 5.0, 20.0])}]), "same axis twice"),
        (json!([{"on": "axes", "axes": ["x", "y"], "pick": spot([10.0, 5.0, 20.0])}]), "slide along Z"),
    ] {
        let e = create(&mut s, picks.clone()).unwrap_err();
        assert!(e.to_string().contains(says), "{picks}: {e}");
    }
    assert_eq!(program(&mut s), before);
}

/// George (2026-12-21): "being able to select same origin as previous setup", and "i would like
/// it to follow". An earlier setup's zero is read as a spot; moving that zero by a command moves
/// every setup that took it in the same step, operations staying put on the part. One that can not
/// follow stays and says why. A setup gone or put later leaves it unresolved (Verify Vera on #630).
#[test]
fn a_zero_can_be_taken_from_an_earlier_setup_and_follows_it() {
    use crate::cmd::manufacture_zero::{ZeroCheck, check_setup};
    let mut s = session_with_part();
    let around = json!({"side": 2.0, "top": 1.0, "bottom": 0.5});
    let corner = json!({"at": "stock", "x": "min", "y": "min", "z": "max"});
    let first = run(&mut s, "cam.setup.create", json!({"name": "First", "stock_around": around, "wcs": {"origin_at": corner}}))["setup"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(close(origin(&mut s, 0), [-2.0, -2.0, 21.0]), "{:?}", origin(&mut s, 0));
    let create =
        |s: &mut Session, wcs: Value| run(s, "cam.setup.create", json!({"stock_around": around, "wcs": wcs}))["setup"].as_str().unwrap().to_string();
    // X and Y the same as the first setup's, Z from the bottom of this setup's stock.
    let picks = json!([
        {"on": "axes", "axes": ["x", "y"], "pick": {"on": "setup", "setup": first}},
        {"on": "side", "of": "stock", "axis": "z", "side": "min"},
    ]);
    let second = create(&mut s, json!({"origin_at": {"at": "picks", "picks": picks}}));
    assert!(close(origin(&mut s, 1), [-2.0, -2.0, -0.5]), "{:?}", origin(&mut s, 1));
    // The whole zero, in a setup turned over: the same point in the design.
    let all = json!([{"on": "setup", "setup": first}]);
    let third = create(&mut s, json!({"z_axis": [0, 0, -1], "x_axis": [1, 0, 0], "origin_at": {"at": "picks", "picks": all}}));
    assert!(close(origin(&mut s, 2), [-2.0, -2.0, 21.0]), "{:?}", origin(&mut s, 2));
    // The whole zero and its own stock top, which agree now.
    let with_top = json!([{"on": "setup", "setup": first}, {"on": "side", "of": "stock", "axis": "z", "side": "max"}]);
    let fourth = create(&mut s, json!({"origin_at": {"at": "picks", "picks": with_top}}));
    assert_eq!(check_setup(&s, &s.doc.manufacture.setups[1]), ZeroCheck::Holds);
    // Its own zero is refused in words.
    let own = json!([{"on": "setup", "setup": second}]);
    let e = s.execute("cam.setup.update", &json!({"setup": second, "wcs": {"origin_at": {"at": "picks", "picks": own}}})).unwrap_err().to_string();
    assert!(e.contains("from itself"), "{e}");

    // An operation in the second setup: its toolpath goes out of date when the zero follows.
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("em10", 1)]}));
    let op = run(&mut s, "cam.operation.create", json!({"setup": second, "tool": "em10", "kind": face()}))["operation"].as_str().unwrap().to_string();
    let key_before = crate::cmd::manufacture_toolpath::key_of(&s, &op).unwrap().0;
    let before_move = program(&mut s);

    // The first setup's zero moves to the stock's right front bottom: the second and third follow
    // in the same step, the fourth's stock top no longer agrees, so it stays and says why.
    let got = run(&mut s, "cam.setup.update", json!({"setup": first, "wcs": {"origin_at": {"at": "stock", "x": "max", "y": "min", "z": "min"}}}));
    assert!(close(origin(&mut s, 0), [42.0, -2.0, -0.5]), "{:?}", origin(&mut s, 0));
    assert!(close(origin(&mut s, 1), [42.0, -2.0, -0.5]), "{:?}", origin(&mut s, 1));
    assert!(close(origin(&mut s, 2), [42.0, -2.0, -0.5]), "{:?}", origin(&mut s, 2));
    assert!(close(origin(&mut s, 3), [-2.0, -2.0, 21.0]), "{:?}", origin(&mut s, 3));
    let followed = got["followed"].as_array().unwrap();
    assert_eq!(followed.len(), 3, "{got}");
    assert_eq!(followed[0]["setup"], second.as_str());
    assert!((followed[0]["by"].as_f64().unwrap() - 44.0).abs() < 1e-6, "{got}");
    assert_eq!(followed[1]["setup"], third.as_str());
    assert_eq!(followed[2]["setup"], fourth.as_str());
    assert!(followed[2]["why"].as_str().unwrap().contains("do not agree"), "{got}");
    assert_eq!(check_setup(&s, &s.doc.manufacture.setups[1]), ZeroCheck::Holds);
    // A follower left behind says so from what is saved, after the answer is gone (Verify Vera on
    // #648): its picks no longer agree.
    assert!(matches!(check_setup(&s, &s.doc.manufacture.setups[3]), ZeroCheck::Unresolved(_)));
    // The followers carry a note naming the setup they followed; saving one again takes it off.
    assert_eq!(program(&mut s)["setups"][1]["findings"], json!([{"kind": "zero_followed", "from": "First", "by": 44.0}]));
    assert_ne!(crate::cmd::manufacture_toolpath::key_of(&s, &op).unwrap().0, key_before);
    run(&mut s, "cam.setup.update", json!({"setup": third, "name": "Flipped"}));
    assert!(program(&mut s)["setups"][2].get("findings").is_none_or(|f| f.as_array().is_some_and(Vec::is_empty)), "{}", program(&mut s)["setups"][2]);
    run(&mut s, "edit.undo", json!({}));
    // Undo of the first setup's edit puts every follower back as it was.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(program(&mut s), before_move);
    run(&mut s, "edit.redo", json!({}));
    assert!(close(origin(&mut s, 1), [42.0, -2.0, -0.5]));
    // The stock stayed where it was in the design while the second setup's zero moved.
    let (min, max) = stock_box(&mut s, 1);
    assert!(close(min, [-44.0, 0.0, 0.0]) && close(max, [0.0, 34.0, 21.5]), "{min:?} {max:?}");

    // Put later than the setup that reads it: unresolved, the order is never refused.
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups.swap(0, 1);
    match check_setup(&s, &s.doc.manufacture.setups[0]) {
        ZeroCheck::Unresolved(why) => assert!(why.contains("now comes after this setup"), "{why}"),
        other => panic!("{other:?}"),
    }
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups.swap(0, 1);
    // Gone: unresolved, and the zero stays.
    run(&mut s, "cam.setup.delete", json!({"setup": first}));
    match check_setup(&s, &s.doc.manufacture.setups[0]) {
        ZeroCheck::Unresolved(why) => assert!(why.contains("no longer in the program"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(close(origin(&mut s, 0), [42.0, -2.0, -0.5]));
}

/// Verify Vera on #630: a side of the stock carried from an earlier setup is refused, top and
/// sides as well as the bottom, since that box is deliberately too big; a setup whose stock turns
/// carried afterwards keeps its zero, and its box picks report as unresolved, naming the axis.
#[test]
fn a_carried_stock_has_no_box_side_to_put_zero_on() {
    let mut s = session_with_part();
    let around = json!({"side": 2.0, "top": 1.0, "bottom": 0.5});
    let first = run(&mut s, "cam.setup.create", json!({"stock_around": around}))["setup"].as_str().unwrap().to_string();
    let sides = json!([
        {"on": "side", "of": "part", "axis": "x", "side": "min"},
        {"on": "side", "of": "part", "axis": "y", "side": "min"},
        {"on": "side", "of": "stock", "axis": "z", "side": "max"},
    ]);
    let e = s
        .execute("cam.setup.create", &json!({"stock": {"kind": "from_setup", "setup": first}, "wcs": {"origin_at": {"at": "picks", "picks": sides}}}))
        .unwrap_err()
        .to_string();
    assert!(e.contains("zero pick 3: Z: This stock is carried from the setup before"), "{e}");
    let second = run(&mut s, "cam.setup.create", json!({"stock_around": around, "wcs": {"origin_at": {"at": "picks", "picks": sides}}}))["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let was = origin(&mut s, 1);
    assert!(close(was, [0.0, 0.0, 21.0]), "{was:?}");
    run(&mut s, "cam.setup.update", json!({"setup": second, "stock": {"kind": "from_setup", "setup": first}}));
    assert!(close(origin(&mut s, 1), was));
    match crate::cmd::manufacture_zero::check_setup(&s, &s.doc.manufacture.setups[1]) {
        crate::cmd::manufacture_zero::ZeroCheck::Unresolved(why) => assert!(why.contains("Z: This stock is carried"), "{why}"),
        other => panic!("{other:?}"),
    }
}

/// Verify Vera on #630: the part's box in a turned setup is its real reach along each setup axis,
/// never the turned corners of its box in the design's axes. A round part in a setup turned 30
/// degrees about Z: its lowest X in the setup is one radius from its axis.
#[test]
fn a_turned_setup_measures_the_parts_real_box() {
    let mut s = Session::default();
    run(&mut s, "solid.cylinder", json!({"radius": 10, "height": 20, "base": [0, 0, 0], "body_name": "Part"}));
    let (c, n) = (30.0_f64.to_radians().cos(), 30.0_f64.to_radians().sin());
    let turned = |origin_at: Value| json!({"part_bodies": ["Part"], "wcs": {"x_axis": [c, n, 0.0], "z_axis": [0, 0, 1], "origin_at": origin_at}});
    let want = [-10.0 * c + 10.0 * n, -10.0 * n - 10.0 * c, 0.0];
    let sides = json!([
        {"on": "side", "of": "part", "axis": "x", "side": "min"},
        {"on": "side", "of": "part", "axis": "y", "side": "min"},
        {"on": "side", "of": "part", "axis": "z", "side": "min"},
    ]);
    run(&mut s, "cam.setup.create", turned(json!({"at": "picks", "picks": sides})));
    assert!(close(origin(&mut s, 0), want), "{:?} want {want:?}", origin(&mut s, 0));
    run(&mut s, "cam.setup.create", turned(json!({"at": "model", "x": "min", "y": "min", "z": "min"})));
    assert!(close(origin(&mut s, 1), want), "{:?} want {want:?}", origin(&mut s, 1));
}

/// Verify Vera, on the plan: a stored zero and picks that disagree are never saved together, and
/// a zero never moves by itself.
#[test]
fn another_way_of_setting_zero_drops_the_picks_and_a_changed_part_only_reports() {
    use crate::cmd::manufacture_zero::{ZeroCheck, check_setup};
    let mut s = session_with_part();
    let part = |s: &mut Session, n: [f64; 3]| json!({"on": "part", "body": "Part", "geometry": {"kind": "face", "name": flat_face(s, "Part", n)}});
    let picks = json!([part(&mut s, [1.0, 0.0, 0.0]), part(&mut s, [0.0, 1.0, 0.0]), part(&mut s, [0.0, 0.0, 1.0])]);
    let id = run(&mut s, "cam.setup.create", json!({"wcs": {"origin_at": {"at": "picks", "picks": picks}}}))["setup"].clone();
    // A rename or a new work offset leaves zero and its picks alone.
    run(&mut s, "cam.setup.update", json!({"setup": id, "name": "Vise 2", "wcs": {"offset": 55}}));
    assert_eq!(program(&mut s)["setups"][0]["zero_from"], picks);
    assert!(close(origin(&mut s, 0), [40.0, 30.0, 20.0]));
    // Picked again with other faces: the new picks replace the old.
    let left = json!([part(&mut s, [-1.0, 0.0, 0.0]), picks[1], picks[2]]);
    run(&mut s, "cam.setup.update", json!({"setup": id, "wcs": {"origin_at": {"at": "picks", "picks": left}}}));
    assert!(close(origin(&mut s, 0), [0.0, 30.0, 20.0]), "{:?}", origin(&mut s, 0));
    assert_eq!(program(&mut s)["setups"][0]["zero_from"], left);
    // The stock was carried with the move: still a box around the part in the design.
    let (min, max) = stock_box(&mut s, 0);
    assert!(close(min, [0.0, -30.0, -20.0]) && close(max, [40.0, 0.0, 0.0]), "{min:?} {max:?}");
    // Zero typed, put on the stock box, or turned: each drops the picks.
    for wcs in [
        json!({"origin": [1, 2, 3]}),
        json!({"origin_at": {"at": "design"}}),
        json!({"origin_at": {"at": "stock", "x": "min", "y": "min", "z": "max"}}),
    ] {
        run(&mut s, "cam.setup.update", json!({"setup": id, "wcs": {"origin_at": {"at": "picks", "picks": picks}}}));
        assert_eq!(program(&mut s)["setups"][0]["zero_from"], picks);
        run(&mut s, "cam.setup.update", json!({"setup": id, "wcs": wcs}));
        assert!(program(&mut s)["setups"][0].get("zero_from").is_none(), "{wcs}");
    }
    run(&mut s, "cam.setup.update", json!({"setup": id, "wcs": {"origin_at": {"at": "picks", "picks": picks}}}));
    run(&mut s, "cam.setup.update", json!({"setup": id, "wcs": {"z_axis": [0, 0, -1], "x_axis": [1, 0, 0]}}));
    assert!(program(&mut s)["setups"][0].get("zero_from").is_none(), "a turned setup");

    // The part's body goes away: the stored zero stays where it was, and the check says the
    // picks no longer resolve.
    run(
        &mut s,
        "cam.setup.update",
        json!({"setup": id, "wcs": {"z_axis": [0, 0, 1], "x_axis": [1, 0, 0], "origin_at": {"at": "picks", "picks": picks}}}),
    );
    let stored = origin(&mut s, 0);
    assert_eq!(check_setup(&s, &s.doc.manufacture.setups[0]), ZeroCheck::Holds);
    let mut gone = s.doc.manufacture.setups[0].clone();
    gone.part_bodies.clear();
    assert!(matches!(check_setup(&s, &gone), ZeroCheck::Unresolved(why) if why.contains("not a part body")));
    let mut shifted = s.doc.manufacture.setups[0].clone();
    shifted.wcs.origin[0] += 0.25;
    assert!(matches!(check_setup(&s, &shifted), ZeroCheck::Moved { by } if (by - 0.25).abs() < 1e-9));
    assert!(close(origin(&mut s, 0), stored));
}

/// George (2026-12-22): clicking a circle should put zero at its center, and a construction point
/// should be pickable. A hole's or boss's wall and rim, a corner, a construction point, axis and
/// plane, and a sketch point and circle all give zero; one that is gone says so.
#[test]
fn zero_goes_on_a_circles_center_and_on_construction_and_sketch_geometry() {
    use crate::Sel;
    use crate::cmd::manufacture_pick::Clicked;
    use crate::cmd::manufacture_zero::{ZeroCheck, check_setup, corner, read, reference, spot};
    use solidcraft_doc::manufacture::model::{ZeroGeometry, ZeroPick};
    // An inch design: bare lengths sent are inches; points, sent (a base) and read back, are mm.
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "solid.cylinder", json!({"radius": 1.0, "height": 1.0, "base": [12.7, 25.4, 0], "body_name": "Part"}));
    let plane = run(&mut s, "construct.plane.offset", json!({"base": "XY", "offset": 2.0, "name": "Two inch"}))["feature"].as_u64().unwrap();
    let axis = run(&mut s, "construct.axis.two_planes", json!({"a": "XZ", "b": "YZ", "name": "Spine"}))["feature"].as_u64().unwrap();
    let point =
        run(&mut s, "construct.point.three_planes", json!({"a": "Two inch", "b": "XZ", "c": "YZ", "name": "Peg"}))["feature"].as_u64().unwrap();
    let sketch = run(&mut s, "sketch.create", json!({"plane": "XY"}))["sketch"].as_u64().unwrap();
    run(&mut s, "sketch.circle.center", json!({"center": [76.2, 50.8], "radius": 0.5}));
    run(&mut s, "sketch.line", json!({"points": [[0, 0], [1, 0]]}));
    run(&mut s, "sketch.finish", json!({}));
    let st = s.world_state().unwrap();
    let ss = st.sketch(sketch).unwrap();
    let round = |c: &&solidcraft_sketch::Curve| matches!(c.kind, solidcraft_sketch::CurveKind::Circle { .. });
    let circle = ss.sketch.curves.iter().find(round).unwrap().id.clone();
    let line = ss.sketch.curves.iter().find(|c| !round(c)).unwrap().id.clone();

    // Clicks: the round wall and the rim give the center.
    let b = st.body("Part").unwrap();
    let wall = (0..b.body.face_count())
        .find(|i| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(solidcraft_kernel::FaceSurface::Cylinder { .. })))
        .unwrap();
    let (x, y, z) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    let on_wall = |axes: &[[f64; 3]]| spot(&st, Clicked::Face { body: "Part", index: wall }, [38.1, 25.4, 10.0], axes).unwrap().1;
    // For Z the wall has no height to give: the spot clicked is kept.
    assert!(matches!(on_wall(&[z]), ZeroGeometry::OnFace { .. }) && matches!(on_wall(&[x, z]), ZeroGeometry::OnFace { .. }));
    let wall = on_wall(&[x, y]);
    assert!(matches!(wall, ZeroGeometry::Axis { .. }), "{wall:?}");
    let rim =
        (0..b.body.edge_count()).find(|i| solidcraft_kernel::edge_circle(&b.body, *i).is_some_and(|c| (c.center.z - 25.4).abs() < 1e-9)).unwrap();
    let (_, rim) = spot(&st, Clicked::Edge { body: "Part", index: rim, near: [38.1, 25.4, 25.4] }, [38.1, 25.4, 25.4], &[x, y]).unwrap();
    assert!(corner(&st, "Part", [0.0, 0.0, 99.0]).is_err() && corner(&st, "Nope", [0.0; 3]).is_err());
    let named = |f: u64, n: &str| ZeroPick::Construction { feature: f, name: n.into() };
    let peg = named(point, "Peg");
    assert_eq!(reference(&st, &Sel::ConstructionPoint { name: "Peg".into(), feature: Some(point) }), Some(Ok(peg.clone())));
    let round = ZeroPick::Sketch { sketch, id: circle.clone() };
    assert_eq!(reference(&st, &Sel::ExternalSketchCurve { sketch, id: circle }), Some(Ok(round.clone())));
    assert!(reference(&st, &Sel::ExternalSketchCurve { sketch, id: line }).unwrap().is_err(), "a line has no center");
    assert_eq!(reference(&st, &Sel::Axis { name: "X".into(), feature: None }), None, "the origin's own axis is no feature");

    // What each gives.
    let params = json!({"stock_around": {"side": 0.1, "top": 0.0, "bottom": 0.0}, "wcs": {"origin_at": {"at": "design"}}});
    let at = |picks: &[ZeroPick]| read(&s, &params, picks).unwrap();
    let part = |geometry: ZeroGeometry| ZeroPick::Part { body: "Part".into(), geometry };
    let zero = |picks: &[ZeroPick], want: [f64; 3]| {
        let got = at(picks);
        assert!(got.zero.as_ref().is_ok_and(|p| close(*p, want)), "{picks:?}: {got:?}");
    };
    // The rim closes on a vertex of the same name: the center wins, in the picks and in the plain
    // origin by geometry.
    let ZeroGeometry::Point { name } = &rim else { panic!("{rim:?}") };
    let geometry = format!("Part::{name}");
    assert_eq!(crate::cmd::manufacture_pick::zero_kind(&st, &geometry), Some(crate::cmd::manufacture_pick::Zero::RoundCentre));
    let by_geometry = json!({"wcs": {"origin_at": {"at": "point", "geometry": geometry}}, "stock_around": {"side": 0.1, "top": 0.0, "bottom": 0.0}});
    assert!(close(crate::cmd::manufacture::setup_preview(&s, &by_geometry).unwrap().wcs.origin, [12.7, 25.4, 25.4]));
    zero(&[part(rim)], [12.7, 25.4, 25.4]);
    zero(&[part(wall), named(plane, "Two inch")], [12.7, 25.4, 50.8]);
    zero(std::slice::from_ref(&peg), [0.0, 0.0, 50.8]);
    zero(std::slice::from_ref(&round), [76.2, 50.8, 0.0]);
    assert_eq!(at(&[named(axis, "Spine")]).pins, vec![Ok("X Y".to_string())]);
    // Inside an axis-by-axis zero: X and Y at the sketch circle's center, Z at the stock's bottom.
    let rows = json!([
        {"on": "axes", "axes": ["x", "y"], "pick": round},
        {"on": "side", "of": "stock", "axis": "z", "side": "min"},
    ]);
    zero(&serde_json::from_value::<Vec<ZeroPick>>(rows).unwrap(), [76.2, 50.8, 0.0]);
    let gone = at(&[named(9999, "Gone"), ZeroPick::Sketch { sketch, id: "nope".into() }]);
    assert!(gone.pins.iter().all(Result::is_err), "{gone:?}");

    // Saved on the construction point, the zero holds against it; a point that is gone leaves it
    // unresolved, by name.
    let picks = json!([peg]);
    run(
        &mut s,
        "cam.setup.create",
        json!({"stock_around": {"side": 0.1, "top": 0.0, "bottom": 0.0}, "wcs": {"origin_at": {"at": "picks", "picks": picks}}}),
    );
    let setup = s.doc.manufacture.setups[0].clone();
    assert!(close(setup.wcs.origin, [0.0, 0.0, 50.8]));
    assert_eq!(check_setup(&s, &setup), ZeroCheck::Holds);
    let mut lost = setup;
    lost.zero_from = Some(vec![named(9999, "Peg")]);
    assert!(matches!(check_setup(&s, &lost), ZeroCheck::Unresolved(why) if why.contains("Peg")));
}

/// The setup form's helpers: a click read as a pick, and the picks read before anything is
/// saved, with the axes each pins and what is still missing.
#[test]
fn the_form_reads_a_click_and_the_picks_before_saving() {
    use crate::cmd::manufacture_pick::Clicked;
    use crate::cmd::manufacture_zero::{clicked, read};
    use solidcraft_doc::manufacture::model::{ZeroGeometry, ZeroPick};
    let mut s = session_with_part();
    let (top, back) = (flat_face(&mut s, "Part", [0.0, 0.0, 1.0]), flat_face(&mut s, "Part", [0.0, 1.0, 0.0]));
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let index = solidcraft_doc::naming::face_names(b).iter().position(|n| *n == top).unwrap();
    assert_eq!(clicked(&st, Clicked::Face { body: "Part", index }).unwrap(), ("Part".to_string(), ZeroGeometry::Face { name: top.clone() }));
    // A box's edges are straight: an edge is a line pick.
    let (_, edge) = clicked(&st, Clicked::Edge { body: "Part", index: 0, near: [0.0; 3] }).unwrap();
    assert!(matches!(edge, ZeroGeometry::Edge { .. }));
    assert!(clicked(&st, Clicked::Face { body: "Nope", index: 0 }).is_err());
    assert!(clicked(&st, Clicked::Face { body: "Part", index: 999 }).is_err());

    let part = |name: &str| ZeroPick::Part { body: "Part".into(), geometry: ZeroGeometry::Face { name: name.into() } };
    let params = json!({"stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}, "wcs": {"origin_at": {"at": "design"}}});
    let corner = ZeroPick::Stock { geometry: ZeroGeometry::Point { name: "-x-y+z".into() } };
    let got = read(&s, &params, &[part(&top), part(&back), part("no such face")]).unwrap();
    assert_eq!(got.pins[0], Ok("Z".to_string()));
    assert_eq!(got.pins[1], Ok("Y".to_string()));
    assert!(got.pins[2].as_ref().is_err_and(|e| e.contains("no face")));
    assert!(got.zero.as_ref().is_err_and(|e| e.contains("zero pick 3")));
    let got = read(&s, &params, &[part(&top), part(&back)]).unwrap();
    assert!(got.zero.as_ref().is_err_and(|e| e.contains("slide along X")), "{got:?}");
    let got = read(&s, &params, &[corner]).unwrap();
    assert_eq!(got.pins, vec![Ok("X Y Z".to_string())]);
    assert!(got.zero.is_ok_and(|p| close(p, [-2.0, -2.0, 21.0])));
    // Picks for some axes read as the axes they set (Verify Vera on #656): X and Y from the
    // stock's corner, Z from the stock's bottom.
    let side: ZeroPick = serde_json::from_value(json!({"on": "side", "of": "stock", "axis": "z", "side": "min"})).unwrap();
    let axes: ZeroPick =
        serde_json::from_value(json!({"on": "axes", "axes": ["x", "y"], "pick": {"on": "stock", "geometry": {"kind": "point", "name": "-x-y+z"}}}))
            .unwrap();
    let got = read(&s, &params, &[side, axes]).unwrap();
    assert_eq!(got.pins, vec![Ok("Z".to_string()), Ok("X Y".to_string())]);
    assert!(got.zero.as_ref().is_ok_and(|p| close(*p, [-2.0, -2.0, 0.0])), "{:?}", got.zero);
    // Nothing was made.
    assert!(program(&mut s)["setups"].as_array().is_none_or(Vec::is_empty));
}

/// Where the work offset sits on the machine (#433): typed on create or update, carried by a
/// zero move, cleared with `null`, a value past the limit refused with nothing changed.
#[test]
fn a_setups_work_offset_place_is_typed_carried_by_a_zero_move_and_cleared() {
    let place = |s: &mut Session| program(s)["setups"][0]["offset_place"].clone();
    let mut s = session_with_part();
    let id = run(&mut s, "cam.setup.create", json!({"offset_place": {"at": [-400.0, -200.0, -450.0]}}))["setup"].clone();
    assert_eq!(place(&mut s), json!({"at": [-400.0, -200.0, -450.0], "from": {"kind": "typed"}}));

    // Zero moves 10 mm in X and 20 mm up on the part: the register's values move the same way.
    let o = origin(&mut s, 0);
    run(&mut s, "cam.setup.update", json!({"setup": id, "wcs": {"origin": [o[0] + 10.0, o[1], o[2] + 20.0]}}));
    assert_eq!(place(&mut s)["at"], json!([-390.0, -200.0, -430.0]));

    // A typed value in the same call wins over the carried one.
    let o = origin(&mut s, 0);
    run(&mut s, "cam.setup.update", json!({"setup": id, "wcs": {"origin": [o[0] + 5.0, o[1], o[2]]}, "offset_place": {"at": [1.0, 2.0, 3.0]}}));
    assert_eq!(place(&mut s)["at"], json!([1.0, 2.0, 3.0]));

    // Past the limit or not a number: refused, nothing changes.
    for at in [json!([0.0, 0.0, 1.0e6]), json!([0.0, "x", 0.0])] {
        assert!(s.execute("cam.setup.update", &json!({"setup": id, "offset_place": {"at": at}})).is_err(), "{at}");
        assert_eq!(place(&mut s)["at"], json!([1.0, 2.0, 3.0]));
    }

    // Left out keeps it; null clears it, and then no key is written.
    run(&mut s, "cam.setup.update", json!({"setup": id, "name": "OP50"}));
    assert_eq!(place(&mut s)["at"], json!([1.0, 2.0, 3.0]));
    run(&mut s, "cam.setup.update", json!({"setup": id, "offset_place": {"at": null}}));
    assert_eq!(place(&mut s), Value::Null);
}

/// A 3D toolpath made by a command starts as the form's does: a 3D Adaptive cuts only the stock left,
/// and it and a 3D finish pass over holes not drilled yet, unless it says no. A 2D Adaptive, a saved
/// file, and a command that changes one read them off (Verify Vera, 2026-12-23).
#[test]
fn a_3d_toolpath_made_by_a_command_starts_as_the_forms_does() {
    use super::{command_kind, new_kind};
    for (strategy, field) in [("adaptive3d", "rest"), ("adaptive3d", "cover_undrilled"), ("parallel3d", "cover_undrilled"), ("steep_shallow3d", "cover_undrilled")] {
        let bare = json!({"kind": "three_axis", "strategy": strategy});
        assert_eq!(new_kind(&bare)[field], json!(true), "{strategy}");
        let tilted = json!({"kind": "positional", "strategy": {"strategy": strategy}});
        assert_eq!(new_kind(&tilted)["strategy"][field], json!(true), "{strategy} tilted");
        let mut no = bare.clone();
        no[field] = json!(false);
        assert_eq!(new_kind(&no)[field], json!(false), "{strategy}: no is kept");
        assert_eq!(command_kind(&bare), bare, "{strategy}: changing one adds nothing");
    }
    let flat = json!({"kind": "three_axis", "strategy": "adaptive2d"});
    assert_eq!(new_kind(&flat), flat);
}

#[test]
fn a_chamfer_made_by_a_command_means_width_past_the_model_unless_it_says_otherwise() {
    // Verify Vera on #661: a scripted or MCP 2D chamfer that leaves `past_model` out cuts its
    // Width past a modelled chamfer, as the form's does; only a file saved before 2026-12-22
    // reads it false. One that says false keeps it, in either orientation.
    let three = json!({"kind": "three_axis", "strategy": "chamfer2d", "edges": ["e"], "width": 0.5, "tip_offset": 0.5});
    let tilted = json!({"kind": "positional", "strategy": {"strategy": "chamfer2d", "edges": ["e"], "width": 0.5, "tip_offset": 0.5}});
    use super::{OperationKind, command_kind, model, read_kind};
    let past = |k: &OperationKind| match k {
        OperationKind::ThreeAxis(model::Strategy::Chamfer2d { past_model, .. }) => Some(*past_model),
        _ => None,
    };
    assert_eq!(past(&read_kind("t", &three).unwrap()), Some(true));
    assert_eq!(command_kind(&tilted)["strategy"]["past_model"], json!(true), "a tilted one too");
    let mut said = three.clone();
    said["past_model"] = json!(false);
    assert_eq!(past(&read_kind("t", &said).unwrap()), Some(false));
    // As a file reads it: false.
    assert_eq!(past(&serde_json::from_value::<OperationKind>(three).unwrap()), Some(false));
    // Other strategies are passed through untouched.
    let face = json!({"kind": "three_axis", "strategy": "slot", "edges": [], "passes": null});
    assert_eq!(command_kind(&face), face);
}

/// A stock with a damaged face is still measured, off its picture, to draw the setup before it is
/// saved (George's vise that vanished, 2026-12-24); never outside that.
#[test]
fn a_damaged_body_is_measured_off_its_picture_only_while_a_setup_is_drawn() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "corner": [0, 0, 0], "body_name": "Part"}));
    run(&mut s, "cam.setup.create", json!({}));
    let mut wcs = s.doc.manufacture.setups[0].wcs.clone();
    wcs.origin = [0.0, 0.0, 20.0];
    let mesh = s.model.state().body("Part").unwrap().mesh();
    let measured = || super::picture::box_of("Part", &mesh, &wcs);
    assert_eq!(measured(), None, "a setup is never made from a picture");
    let ((lo, hi), taken) = super::picture::allowed(|| (measured().unwrap(), measured()).0);
    for (a, b) in lo.iter().chain(&hi).zip([0.0, 0.0, -20.0, 40.0, 30.0, 0.0]) {
        assert!((a - b).abs() < 1e-9, "{lo:?} {hi:?}");
    }
    assert_eq!(taken, ["Part"], "said once");
    assert_eq!(measured(), None);
    // A sound body is measured as ever.
    let (made, taken) = super::picture::allowed(|| super::part_bounds("cam.setup.create", &s, &wcs, &["Part".into()]));
    assert!(made.is_ok() && taken.is_empty());
}
