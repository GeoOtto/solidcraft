//! The shop's table as an operation's starting values, on a made-up table file: what a new
//! operation gets, what a tool or material change fills afresh, and that typed values stay.

use serde_json::Value;
use solidcraft_derive::json;

use super::{Arc, model, with_speed_findings};
use crate::Session;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

const MADE_UP: &str = r#"{"format":"solidcraft-shop-feeds","version":1,"rows":[
 {"group":"Aluminum","band":"as supplied","tool":"end mill","cut":"adaptive","size_in":0.5,"sfm":1000,"chip":0.004,"chip_is":"ipt","woc_x_dia":0.2,"doc_x_dia":1.0},
 {"group":"Aluminum","band":"as supplied","tool":"end mill","cut":"adaptive","size_in":0.25,"sfm":800,"chip":0.002,"chip_is":"ipt","woc_x_dia":0.1,"doc_x_dia":1.0},
 {"group":"Steel","band":"as supplied","tool":"end mill","cut":"adaptive","size_in":0.5,"sfm":400,"chip":0.003,"chip_is":"ipt","woc_x_dia":0.1,"doc_x_dia":1.0}
]}"#;

fn folder(name: &str, file: Option<&str>) -> String {
    let dir = std::env::temp_dir().join(format!("solidcraft-shop-feeds-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    if let Some(text) = file {
        std::fs::write(dir.join("shop-feeds.json"), text).unwrap();
    }
    dir.to_string_lossy().into_owned()
}

fn end_mill(id: &str, number: u32, inches: f64, presets: Value) -> Value {
    let d = inches * 25.4;
    json!({
        "id": id, "number": number, "length_offset": number, "diameter_offset": number,
        "kind": "flat_end_mill", "description": "end mill", "vendor": null, "product_id": null,
        "diameter": d, "corner_radius": 0.0, "tip_angle": null, "flute_length": 30.0,
        "shoulder_length": 32.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": d,
        "flutes": 4, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null,
        "presets": presets
    })
}

/// A setup in 6061 with a 1/2" and a 1/4" end mill, and a 3/8" one that carries a preset.
fn session() -> Session {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    run(&mut s, "cam.setup.create", json!({"material_text": "Aluminum 6061-T6"}));
    let preset = json!([{
        "name": "Shop steel", "material": null, "spindle_rpm": 3000.0, "ramp_spindle_rpm": null,
        "cutting_feed": 600.0, "entry_feed": 300.0, "exit_feed": 600.0, "ramp_feed": 300.0,
        "plunge_feed": 200.0, "feed_per_tooth": null, "stepdown": null, "stepover": null, "coolant": "flood"
    }]);
    run(
        &mut s,
        "cam.tools.add",
        json!({"tools": [end_mill("half", 1, 0.5, json!([])), end_mill("quarter", 2, 0.25, json!([])), end_mill("preset", 3, 0.375, preset)]}),
    );
    s
}

fn adaptive(stepover: f64) -> Value {
    json!({"kind": "three_axis", "strategy": "adaptive2d", "faces": [], "optimal_load": stepover, "passes": {
        "top": 0.0, "bottom": -10.0, "stepdown": 5.0, "stepover": stepover, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 15.0, "retract_height": 5.0, "ramp_angle": null, "lead_radius": 1.0}})
}

fn setup_id(s: &Session) -> String {
    s.doc.manufacture.setups[0].id.clone()
}

fn create(s: &mut Session, extra: Value) -> String {
    let mut p = json!({"setup": setup_id(s), "tool": "half", "kind": adaptive(1.0)});
    p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    run(s, "cam.operation.create", p)["operation"].as_str().unwrap().to_string()
}

/// The operation as it is saved.
fn op(s: &mut Session, id: &str) -> Value {
    let program = run(s, "cam.program", json!({}))["program"].clone();
    program["setups"][0]["operations"].as_array().unwrap().iter().find(|o| o["id"] == id).unwrap().clone()
}

fn from(op: &Value, field: &str) -> Option<String> {
    let f = op["feeds_filled"].as_array()?.iter().find(|f| f["field"] == field)?;
    f["from"]["kind"].as_str().map(str::to_string)
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

/// 1000 sfm on 1/2" is 7639 rpm; 0.004" a tooth on 4 flutes is 122.2 in/min.
#[test]
fn a_new_operation_starts_from_the_shops_row_and_says_so() {
    let mut s = session();
    let dir = folder("new", Some(MADE_UP));
    let id = create(&mut s, json!({"feeds_folder": dir, "fill": ["stepover", "stepdown"]}));
    let o = op(&mut s, &id);
    assert_eq!(num(&o["spindle_rpm"]), 7639.0);
    assert!((num(&o["cutting_feed"]) - 7639.0 * 0.016 * 25.4).abs() < 1e-6);
    assert!((num(&o["kind"]["passes"]["stepover"]) - 2.54).abs() < 1e-9, "{o}");
    assert!((num(&o["kind"]["optimal_load"]) - 2.54).abs() < 1e-9, "the width an adaptive cut really takes");
    assert!((num(&o["kind"]["passes"]["stepdown"]) - 12.7).abs() < 1e-9);
    for f in ["spindle_rpm", "cutting_feed", "stepover", "stepdown"] {
        assert_eq!(from(&o, f).as_deref(), Some("shop_row"), "{f}");
    }
    assert_eq!(from(&o, "plunge_feed").as_deref(), Some("built_in"));
    assert_eq!(o["feeds_source"], "calculated");
    // What was asked beforehand is what was filled.
    let setup = setup_id(&s);
    let told = run(&mut s, "cam.feeds.suggest", json!({"folder": dir, "setup": setup, "tool": "half", "strategy": "adaptive2d"}));
    assert_eq!(told["material_group"], "Aluminum");
    for v in told["values"].as_array().unwrap() {
        let field = v["field"].as_str().unwrap();
        let now = if field.starts_with("step") { &o["kind"]["passes"][field] } else { &o[field] };
        assert!((num(now) - num(&v["value"])).abs() < 1e-9, "{field}");
    }
}

/// A tool still being edited is asked about whole, and a value from a row says what the row is.
#[test]
fn a_tool_not_in_the_program_can_be_asked_about() {
    let mut s = session();
    let dir = folder("whole", Some(MADE_UP));
    let setup = setup_id(&s);
    let told = run(
        &mut s,
        "cam.feeds.suggest",
        json!({"folder": dir, "setup": setup, "tool": end_mill("new", 9, 0.5, json!([])), "strategy": "adaptive2d"}),
    );
    let rpm = &told["values"][0];
    assert_eq!(num(&rpm["value"]), 7639.0);
    assert_eq!((&rpm["why"]["material"], num(&rpm["why"]["diameter"])), (&json!("Aluminum"), 12.7));
    // The tool form has no strategy: an end mill is asked about for 2D milling.
    let alone = run(&mut s, "cam.feeds.suggest", json!({"folder": dir, "setup": setup, "tool": "half"}));
    assert_eq!(alone["cut"], "2D and other");
    // What is filled in is always the file as it is now, however lately it was read.
    std::fs::write(std::path::Path::new(&dir).join("shop-feeds.json"), MADE_UP.replace("\"sfm\":1000", "\"sfm\":500")).unwrap();
    let id = create(&mut s, json!({"feeds_folder": dir}));
    assert_eq!(num(&op(&mut s, &id)["spindle_rpm"]), 3820.0);
    assert!(s.execute("cam.feeds.suggest", &json!({"folder": dir, "setup": setup, "tool": {"id": 7}, "strategy": "face"})).is_err());
}

/// Without the folder nothing changes: a script made before the table gets what it always did.
#[test]
fn without_the_folder_nothing_is_filled() {
    let mut s = session();
    let id = create(&mut s, json!({"spindle_rpm": 1000.0}));
    let o = op(&mut s, &id);
    assert!(o.get("feeds_filled").is_none(), "{o}");
    assert_eq!(num(&o["kind"]["passes"]["stepover"]), 1.0);
}

/// A new tool fills afresh what was filled, and leaves the typed speed alone; the feed follows it.
#[test]
fn a_new_tool_fills_afresh_only_what_nobody_typed() {
    let mut s = session();
    let dir = folder("tool", Some(MADE_UP));
    let id = create(&mut s, json!({"feeds_folder": dir, "fill": ["stepover", "stepdown"]}));
    run(&mut s, "cam.operation.update", json!({"operation": id, "spindle_rpm": 5000.0, "kind": adaptive(2.0)}));
    let o = op(&mut s, &id);
    assert_eq!(from(&o, "spindle_rpm"), None, "typed now");
    assert_eq!(from(&o, "stepover"), None, "typed now");
    assert!(from(&o, "cutting_feed").is_some());
    run(&mut s, "cam.operation.update", json!({"operation": id, "tool": "quarter", "feeds_folder": dir}));
    let o = op(&mut s, &id);
    assert_eq!(num(&o["spindle_rpm"]), 5000.0);
    assert!((num(&o["cutting_feed"]) - 5000.0 * 0.008 * 25.4).abs() < 1e-6);
    assert_eq!(num(&o["kind"]["passes"]["stepover"]), 2.0);
    // Asked for by name, the typed speed goes back to the table's: 800 sfm on 1/4" is 12223 rpm.
    run(&mut s, "cam.operation.update", json!({"operation": id, "feeds_folder": dir, "fill": ["spindle_rpm", "cutting_feed"]}));
    let o = op(&mut s, &id);
    assert_eq!(num(&o["spindle_rpm"]), 12223.0);
    assert_eq!(from(&o, "spindle_rpm").as_deref(), Some("shop_row"));
}

/// Beside a new tool, a value given as it already was is a choice to keep it, unless `fill` names it.
#[test]
fn a_value_given_beside_a_new_tool_is_kept_though_it_is_the_old_one() {
    let mut s = session();
    let dir = folder("again", Some(MADE_UP));
    let id = create(&mut s, json!({"feeds_folder": dir, "fill": ["stepover", "stepdown"]}));
    let o = op(&mut s, &id);
    let (rpm, over) = (num(&o["spindle_rpm"]), num(&o["kind"]["passes"]["stepover"]));
    let swap =
        json!({"operation": id, "tool": "quarter", "spindle_rpm": rpm, "kind": o["kind"], "feeds_folder": dir, "fill": ["stepdown", "cutting_feed"]});
    run(&mut s, "cam.operation.update", swap);
    let o = op(&mut s, &id);
    assert_eq!((num(&o["spindle_rpm"]), num(&o["kind"]["passes"]["stepover"])), (rpm, over));
    assert_eq!((from(&o, "spindle_rpm"), from(&o, "stepover")), (None, None), "typed now");
    assert!(from(&o, "cutting_feed").is_some() && from(&o, "stepdown").is_some());
    // Named in `fill`, the old number sent along does not count.
    let back = json!({"operation": id, "tool": "half", "spindle_rpm": rpm, "feeds_folder": dir, "fill": ["spindle_rpm"]});
    run(&mut s, "cam.operation.update", back);
    assert_eq!(from(&op(&mut s, &id), "spindle_rpm").as_deref(), Some("shop_row"));
}

/// A form that sends every value back unchanged types nothing.
#[test]
fn values_sent_back_unchanged_are_not_typed() {
    let mut s = session();
    let dir = folder("same", Some(MADE_UP));
    let id = create(&mut s, json!({"feeds_folder": dir}));
    let o = op(&mut s, &id);
    run(
        &mut s,
        "cam.operation.update",
        json!({"operation": id, "name": "Rough", "spindle_rpm": o["spindle_rpm"], "cutting_feed": o["cutting_feed"], "plunge_feed": o["plunge_feed"]}),
    );
    assert_eq!(op(&mut s, &id)["feeds_filled"], o["feeds_filled"]);
}

#[test]
fn a_new_material_fills_the_setups_operations_afresh_in_one_undo_step() {
    let mut s = session();
    let dir = folder("material", Some(MADE_UP));
    let filled = create(&mut s, json!({"feeds_folder": dir}));
    let typed = create(&mut s, json!({"spindle_rpm": 1234.0, "cutting_feed": 100.0, "plunge_feed": 50.0, "feeds_folder": dir}));
    let setup = setup_id(&s);
    let r = run(&mut s, "cam.setup.update", json!({"setup": setup, "material_text": "Steel 1018", "feeds_folder": dir}));
    assert_eq!(r["feeds_filled"], json!([filled]));
    // 400 sfm on 1/2" is 3056 rpm.
    assert_eq!(num(&op(&mut s, &filled)["spindle_rpm"]), 3056.0);
    assert_eq!(num(&op(&mut s, &typed)["spindle_rpm"]), 1234.0);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(num(&op(&mut s, &filled)["spindle_rpm"]), 7639.0);
}

/// No table, a damaged one or a material it lacks: the tool's preset if it has one, else built-in
/// numbers. Never blank, never a refusal.
#[test]
fn with_no_row_the_tools_preset_comes_first_then_the_built_in_numbers() {
    for file in [None, Some("not a table")] {
        let mut s = session();
        let dir = folder(if file.is_some() { "bad" } else { "none" }, file);
        let own = create(&mut s, json!({"tool": "preset", "feeds_folder": dir}));
        let o = op(&mut s, &own);
        assert_eq!((num(&o["spindle_rpm"]), from(&o, "spindle_rpm").as_deref()), (3000.0, Some("tool_preset")));
        assert_eq!(o["preset"], 0);
        // The preset's coolant comes with it, never over one given in the same call.
        assert_ne!(o["coolant"], "mist");
        let mist = create(&mut s, json!({"tool": "preset", "coolant": "mist", "feeds_folder": dir}));
        let m = op(&mut s, &mist);
        assert_eq!((num(&m["spindle_rpm"]), &m["coolant"]), (3000.0, &json!("mist")));
        let bare = create(&mut s, json!({"feeds_folder": dir}));
        let o = op(&mut s, &bare);
        assert_eq!(from(&o, "spindle_rpm").as_deref(), Some("built_in"));
        for f in ["spindle_rpm", "cutting_feed", "plunge_feed"] {
            assert!(num(&o[f]) > 0.0, "{f}");
        }
        // The table turns up later: the preset's numbers were nobody's typing, so they give way.
        std::fs::write(std::path::Path::new(&dir).join("shop-feeds.json"), MADE_UP).unwrap();
        run(&mut s, "cam.operation.update", json!({"operation": own, "tool": "half", "feeds_folder": dir}));
        let o = op(&mut s, &own);
        assert_eq!((num(&o["spindle_rpm"]), &o["preset"]), (7639.0, &Value::Null));
    }
}

#[test]
fn what_was_filled_is_kept_when_the_design_is_saved() {
    let mut s = session();
    let dir = folder("saved", Some(MADE_UP));
    let id = create(&mut s, json!({"feeds_folder": dir}));
    let saved = serde_json::to_string(&*s.doc).unwrap();
    let mut again = Session::new(serde_json::from_str(&saved).unwrap());
    assert_eq!(op(&mut again, &id), op(&mut s, &id));
    assert!(!op(&mut again, &id)["feeds_filled"].as_array().unwrap().is_empty());
}

/// A speed typed beside a preset's feeds, or on its own later, moves the feeds nobody typed with
/// it: the feed for each turn stays. A feed somebody typed stays put.
#[test]
fn feeds_nobody_typed_follow_a_typed_speed() {
    let mut s = session();
    let none = folder("follow-none", None);
    // The preset runs 600 mm/min at 3000 rpm and plunges at 200.
    let id = create(&mut s, json!({"tool": "preset", "spindle_rpm": 1500.0, "feeds_folder": none}));
    let o = op(&mut s, &id);
    assert_eq!((num(&o["spindle_rpm"]), num(&o["cutting_feed"]), num(&o["plunge_feed"])), (1500.0, 300.0, 100.0));
    assert_eq!((from(&o, "spindle_rpm"), from(&o, "cutting_feed").as_deref()), (None, Some("tool_preset")));

    let dir = folder("follow", Some(MADE_UP));
    let id = create(&mut s, json!({"feeds_folder": dir}));
    let was = op(&mut s, &id);
    let half = num(&was["spindle_rpm"]) / 2.0;
    run(&mut s, "cam.operation.update", json!({"operation": id, "spindle_rpm": half}));
    let o = op(&mut s, &id);
    assert_eq!(num(&o["spindle_rpm"]), half);
    for f in ["cutting_feed", "plunge_feed"] {
        assert!((num(&o[f]) - num(&was[f]) / 2.0).abs() < 1e-6, "{f}");
        assert_eq!(from(&o, f).as_deref(), Some(if f == "cutting_feed" { "shop_row" } else { "built_in" }));
    }
    run(&mut s, "cam.operation.update", json!({"operation": id, "cutting_feed": 777.0}));
    let plunge = num(&op(&mut s, &id)["plunge_feed"]);
    run(&mut s, "cam.operation.update", json!({"operation": id, "spindle_rpm": half / 2.0}));
    let o = op(&mut s, &id);
    assert_eq!(num(&o["cutting_feed"]), 777.0);
    assert!((num(&o["plunge_feed"]) - plunge / 2.0).abs() < 1e-6);
}

/// With no row in the table: the preset made for the material, else the shop's materials file for
/// what the tool is made of, else the built-in numbers. A preset for another material is not used.
#[test]
fn with_no_row_the_materials_file_goes_before_the_built_in_numbers() {
    let mut s = session();
    let dir = folder("materials", None);
    let file = json!({"format": "solidcraft-materials/1", "materials": [{
        "id": "al6061", "name": "6061 Aluminum", "group": "Aluminum", "aliases": ["Aluminum 6061-T6"],
        "cutting": [{"tool_material": "carbide", "speed": {"low": 200.0, "high": 300.0}, "chip_load": [{"diameter": 12.7, "low": 0.04, "high": 0.06}]}]
    }]});
    std::fs::write(std::path::Path::new(&dir).join("materials.json"), file.to_string()).unwrap();
    let id = create(&mut s, json!({"feeds_folder": dir}));
    let o = op(&mut s, &id);
    assert_eq!(from(&o, "spindle_rpm").as_deref(), Some("materials_file"));
    // The middle, 250 m/min on 12.7 mm, is 6266 rpm; 0.05 mm a tooth on 4 teeth, less for a long reach.
    assert_eq!(num(&o["spindle_rpm"]), 6266.0);
    assert!(num(&o["cutting_feed"]) <= 6266.0 * 0.2 + 1e-6 && num(&o["cutting_feed"]) > 600.0);

    let mut hss = end_mill("hss", 4, 0.5, json!([]));
    hss["material"] = json!("HSS");
    let mut other = end_mill(
        "other",
        5,
        0.375,
        json!([{
            "name": "Aluminum", "material": "Titanium", "spindle_rpm": 900.0, "ramp_spindle_rpm": null,
            "cutting_feed": 100.0, "entry_feed": 50.0, "exit_feed": 50.0, "ramp_feed": 50.0, "plunge_feed": 50.0,
            "feed_per_tooth": null, "stepdown": null, "stepover": null, "coolant": "flood"
        }]),
    );
    other["material"] = json!("HSS");
    run(&mut s, "cam.tools.add", json!({"tools": [hss, other]}));
    // The file has carbide numbers only, which are never taken for high-speed steel; nor is a
    // preset made for another material.
    for tool in ["hss", "other"] {
        let id = create(&mut s, json!({"tool": tool, "feeds_folder": dir}));
        let o = op(&mut s, &id);
        assert_eq!(from(&o, "spindle_rpm").as_deref(), Some("built_in"), "{tool}");
        let inches = if tool == "hss" { 0.5 } else { 0.375 };
        let sfm = num(&o["spindle_rpm"]) * std::f64::consts::PI * inches / 12.0;
        assert!((sfm - 280.0).abs() < 1.0, "{tool}: {sfm}");
    }
}

/// A 1/2-13 tap and a .500 reamer and drill in 1018, all high-speed steel, with a high-speed steel
/// speed in the materials file (made up): the tap keeps the built-in speed and feeds its pitch,
/// the reamer turns half as fast as the drill.
#[test]
fn a_tap_never_takes_the_materials_files_speed_and_a_reamer_takes_half() {
    let mut s = session();
    let setup = setup_id(&s);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "material_text": "1018 Steel"}));
    let (none, dir) = (folder("taps-none", None), folder("taps", None));
    let file = json!({"format": "solidcraft-materials/1", "materials": [{
        "id": "1018", "name": "1018 Steel", "group": "Steel",
        "cutting": [{"tool_material": "hss", "speed": {"low": 30.0, "high": 30.0}, "drill_feed": [{"diameter": 12.7, "low": 0.1, "high": 0.2}]}]
    }]});
    std::fs::write(std::path::Path::new(&dir).join("materials.json"), file.to_string()).unwrap();
    let mut ask = |kind: &str, folder: &str| -> (f64, f64) {
        let mut tool = end_mill(kind, 7, 0.5, json!([]));
        tool["kind"] = json!(kind);
        tool["material"] = json!("HSS");
        if kind == "tap" {
            tool["thread_pitch"] = json!(25.4 / 13.0);
        }
        let told = run(&mut s, "cam.feeds.suggest", json!({"folder": folder, "setup": setup, "tool": tool, "strategy": "drill"}));
        let value = |field: &str| num(&told["values"].as_array().unwrap().iter().find(|v| v["field"] == field).unwrap()["value"]);
        (value("spindle_rpm"), value("cutting_feed"))
    };
    let (rpm, feed) = ask("tap", &dir);
    assert!((feed - rpm * 25.4 / 13.0).abs() < 1e-6, "{rpm} rpm, {feed}");
    assert_eq!(rpm, ask("tap", &none).0);
    let (drill, reamer) = (ask("drill", &dir).0, ask("reamer", &dir).0);
    // 30 m/min on 12.7 mm.
    assert_eq!(drill, 752.0);
    assert_eq!(reamer, 376.0);
}

/// A tap's own preset may hold any feed: what is offered is one pitch a turn at its speed. A tap
/// with no pitch keeps the preset's feed.
#[test]
fn a_taps_own_preset_feeds_one_pitch_a_turn() {
    let mut s = session();
    let setup = setup_id(&s);
    let none = folder("tap-preset", None);
    let mut ask = |pitch: Option<f64>| -> [f64; 3] {
        let preset = json!([{"name": "own", "material": null, "spindle_rpm": 500.0, "ramp_spindle_rpm": null, "cutting_feed": 900.0, "entry_feed": 900.0, "exit_feed": 900.0, "ramp_feed": 300.0, "plunge_feed": 300.0, "feed_per_tooth": null, "stepdown": null, "stepover": null, "coolant": "flood"}]);
        let mut tool = end_mill("tap", 7, 0.5, preset);
        tool["kind"] = json!("tap");
        tool["thread_pitch"] = json!(pitch);
        let told = run(&mut s, "cam.feeds.suggest", json!({"folder": none, "setup": setup, "tool": tool, "strategy": "drill"}));
        ["spindle_rpm", "cutting_feed", "plunge_feed"]
            .map(|f| num(&told["values"].as_array().unwrap().iter().find(|v| v["field"] == f).unwrap()["value"]))
    };
    assert_eq!(ask(Some(1.25)), [500.0, 625.0, 625.0]);
    assert_eq!(ask(None), [500.0, 900.0, 300.0]);
}

/// With no folder, or one that is gone, the answer is the tool's own numbers or built-in ones and
/// says which it was; a folder that comes back is read (George, 2026-12-23: nothing blank).
#[test]
fn a_folder_that_is_not_there_still_answers_and_says_so() {
    let mut s = session();
    let setup = setup_id(&s);
    let gone = std::env::temp_dir().join(format!("solidcraft-feeds-gone-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&gone);
    let gone = gone.to_string_lossy().into_owned();
    let ask = |s: &mut Session, folder: Option<&str>, tool: &str| {
        let mut p = json!({"setup": setup, "tool": tool, "strategy": "adaptive2d"});
        if let Some(f) = folder {
            p["folder"] = json!(f);
        }
        run(s, "cam.feeds.suggest", p)
    };
    for (folder, word, why) in [
        (None, "not_set", "no tool library folder is set"),
        (Some(""), "not_set", "no tool library folder is set"),
        (Some(gone.as_str()), "unreachable", "the shop's folder can't be reached"),
    ] {
        let told = ask(&mut s, folder, "half");
        assert_eq!(told["folder"], word);
        assert!(told["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().contains(why)), "{told}");
        let rpm = &told["values"][0];
        assert_eq!(
            (rpm["field"].as_str(), rpm["from"]["kind"].as_str(), rpm["from"]["why"].as_str()),
            (Some("spindle_rpm"), Some("built_in"), Some(why))
        );
        assert!(num(&rpm["value"]) > 0.0);
        assert_eq!(ask(&mut s, folder, "preset")["values"][0]["from"]["kind"], "tool_preset");
    }
    std::fs::create_dir_all(&gone).unwrap();
    std::fs::write(std::path::Path::new(&gone).join("shop-feeds.json"), MADE_UP).unwrap();
    std::thread::sleep(super::LOOK_AGAIN);
    let told = ask(&mut s, Some(&gone), "half");
    assert_eq!((told["folder"].as_str(), told["values"][0]["from"]["kind"].as_str()), (Some("read"), Some("shop_row")), "{told}");

    // Gone again between the form and OK: the numbers given are the ones saved.
    std::fs::remove_dir_all(&gone).unwrap();
    let all = json!(["spindle_rpm", "cutting_feed", "plunge_feed", "stepover"]);
    let given = json!({"feeds_folder": gone.clone(), "spindle_rpm": 7777.0, "cutting_feed": 700.0, "plunge_feed": 350.0, "fill": all.clone()});
    let id = create(&mut s, given.clone());
    let o = op(&mut s, &id);
    assert_eq!((num(&o["spindle_rpm"]), num(&o["cutting_feed"]), num(&o["plunge_feed"])), (7777.0, 700.0, 350.0));
    let mut again = given;
    (again["operation"], again["spindle_rpm"]) = (json!(id), json!(8888.0));
    run(&mut s, "cam.operation.update", again);
    let o = op(&mut s, &id);
    assert_eq!((num(&o["spindle_rpm"]), num(&o["cutting_feed"])), (8888.0, 700.0));

    // A form's Save fills from the reading it shows, without looking at the drive again: with the
    // folder just gone it is still the shop's row. One reading is kept for the whole program, so
    // another test's folder may take its place in between: tried again then.
    let from_reading = (0..50).any(|_| {
        std::fs::create_dir_all(&gone).unwrap();
        std::fs::write(std::path::Path::new(&gone).join("shop-feeds.json"), MADE_UP).unwrap();
        let read = create(&mut s, json!({"feeds_folder": gone.clone()}));
        let shown = num(&op(&mut s, &read)["spindle_rpm"]);
        std::fs::remove_dir_all(&gone).unwrap();
        let id = create(
            &mut s,
            json!({"feeds_folder": gone.clone(), "feeds_folder_as_read": true, "spindle_rpm": shown, "cutting_feed": 700.0, "plunge_feed": 350.0, "fill": all.clone()}),
        );
        let o = op(&mut s, &id);
        num(&o["spindle_rpm"]) == shown && from(&o, "spindle_rpm").as_deref() == Some("shop_row")
    });
    assert!(from_reading);

    // A caller that says the folder is away gets the built-in values, marked, unread.
    let away =
        json!({"feeds_folder": gone, "feeds_folder_away": true, "spindle_rpm": 7777.0, "cutting_feed": 700.0, "plunge_feed": 350.0, "fill": all});
    let id = create(&mut s, away);
    let o = op(&mut s, &id);
    assert_ne!(num(&o["spindle_rpm"]), 7777.0);
    assert_eq!(from(&o, "spindle_rpm").as_deref(), Some("built_in"));
    assert!(o["feeds_filled"][0]["from"]["why"].as_str().unwrap().contains("can't be reached"));
}

/// The setup changed while the shop's folder is away: another machine keeps the shop's numbers and
/// their marks, another material takes built-in ones, marked (Verify Vera, 2026-12-23).
#[test]
fn a_setup_changed_with_the_folder_away_keeps_the_shops_numbers_for_the_same_material() {
    let dir = std::env::temp_dir().join(format!("solidcraft-feeds-setup-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("shop-feeds.json"), MADE_UP).unwrap();
    let folder = dir.to_string_lossy().into_owned();
    for said in [true, false] {
        let mut s = session();
        let setup = setup_id(&s);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("shop-feeds.json"), MADE_UP).unwrap();
        let id = create(&mut s, json!({"feeds_folder": folder.clone()}));
        let shops = op(&mut s, &id);
        assert_eq!(from(&shops, "spindle_rpm").as_deref(), Some("shop_row"));
        // The caller says it is away, though it is there; or it is found gone.
        if !said {
            std::fs::remove_dir_all(&dir).unwrap();
        }
        run(
            &mut s,
            "cam.setup.update",
            json!({"setup": setup.clone(), "machine": "haas-umc-750", "feeds_folder": folder.clone(), "feeds_folder_away": said}),
        );
        assert_eq!(op(&mut s, &id), shops, "another machine, said: {said}");
        // The common material the setup's own words name, picked as the form opens, is no other one.
        run(
            &mut s,
            "cam.setup.update",
            json!({"setup": setup.clone(), "material": "al-6061", "feeds_folder": folder.clone(), "feeds_folder_away": said}),
        );
        assert_eq!(op(&mut s, &id), shops, "the same material, said: {said}");
        let r = run(
            &mut s,
            "cam.setup.update",
            json!({"setup": setup, "material_text": "Steel 1018", "feeds_folder": folder.clone(), "feeds_folder_away": said}),
        );
        assert_eq!(r["feeds_filled"][0], id.as_str());
        let steel = op(&mut s, &id);
        assert_eq!(from(&steel, "spindle_rpm").as_deref(), Some("built_in"));
        assert_ne!(steel["spindle_rpm"], shops["spindle_rpm"]);
    }
}

/// A form that keeps the shop's file read beside its window saves a setup from that reading: the
/// folder isn't looked at again, so a drive that hangs at Save holds nothing.
#[test]
fn a_setup_saved_from_the_last_reading_does_not_look_in_the_folder() {
    let dir = std::env::temp_dir().join(format!("solidcraft-feeds-setup-read-{}", std::process::id()));
    let folder = dir.to_string_lossy().into_owned();
    // Another test may read its own folder in between, so this is tried a few times.
    let from_reading = (0..20).any(|_| {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("shop-feeds.json"), MADE_UP).unwrap();
        let mut s = session();
        let setup = setup_id(&s);
        let id = create(&mut s, json!({"feeds_folder": folder.clone()}));
        let there = crate::cmd::keep_shop_feeds(&folder);
        std::fs::remove_dir_all(&dir).unwrap();
        run(
            &mut s,
            "cam.setup.update",
            json!({"setup": setup, "material_text": "Steel 1018", "feeds_folder": folder.clone(), "feeds_folder_as_read": true}),
        );
        let o = op(&mut s, &id);
        there && from(&o, "spindle_rpm").as_deref() == Some("shop_row")
    });
    assert!(from_reading);
    assert!(!crate::cmd::keep_shop_feeds(&folder), "the folder is gone");
}

/// 3D Adaptive goes down along walls it leaves standing: with a rounded end mill the stepdown nobody typed
/// is held under the flutes by the foot of stock the corner leaves there, as offered and as filled in,
/// so its shank clears it. A typed one stays, and the other types keep the flutes (Vera, 2026-12-25).
#[test]
fn a_3d_adaptives_stepdown_is_held_under_the_flutes_by_its_corner_radius() {
    let mut s = session();
    let mut bull = end_mill("bull", 4, 1.0, json!([]));
    for (field, value) in
        [("kind", json!("bull_nose_end_mill")), ("corner_radius", json!(2.0)), ("flute_length", json!(8.0)), ("shoulder_length", json!(8.0))]
    {
        bull[field] = value;
    }
    run(&mut s, "cam.tools.add", json!({"tools": [bull]}));
    let (setup, dir) = (setup_id(&s), folder("foot", Some(MADE_UP)));
    let mut offered = |strategy: &str| {
        let got = run(&mut s, "cam.feeds.suggest", json!({"setup": setup, "tool": "bull", "strategy": strategy, "folder": dir}));
        got["values"].as_array().unwrap().iter().find(|v| v["field"] == "stepdown").unwrap()["value"].as_f64().unwrap()
    };
    assert_eq!((offered("adaptive2d"), offered("adaptive3d")), (8.0, 6.0));
    let mut kind = adaptive(3.0);
    (kind["strategy"], kind["tolerance"], kind["passes"]["stepdown"]) = (json!("adaptive3d"), json!(0.1), json!(7.5));
    let mut made = |fill: Value| {
        let id = create(&mut s, json!({"tool": "bull", "kind": kind, "fill": fill, "feeds_folder": dir}));
        op(&mut s, &id)["kind"]["passes"]["stepdown"].as_f64().unwrap()
    };
    assert_eq!((made(json!(["stepdown"])), made(json!([]))), (6.0, 7.5));
}

/// The made-up table with steel rows as for carbide.
const STEEL: &str = r#"{"format":"solidcraft-shop-feeds","version":1,"rows":[
 {"group":"Steel","band":"as supplied","tool":"end mill","cut":"adaptive","size_in":0.5,"sfm":400,"chip":0.003,"chip_is":"ipt","parts":4}
]}"#;

fn notes(s: &Session, op: &str) -> Vec<(model::Level, String)> {
    let bare = Arc::new(model::Toolpath {
        operation: op.into(),
        tool: String::new(),
        spindle_rpm: 0.0,
        coolant: model::Coolant::Off,
        work_plane: None,
        findings: Vec::new(),
        moves: Vec::new(),
        control_profile: None,
    });
    with_speed_findings(s, op, bare)
        .findings
        .iter()
        .map(|f| match &f.kind {
            model::FindingKind::Note { text, .. } => (f.kind.level(), text.clone()),
            other => panic!("{other:?}"),
        })
        .collect()
}

/// 400 sfm on 1/2" is 3056 rpm and 350 x .35 is 936. A job saved with the fast speed keeps it and
/// says so once; filling the speeds in again, or typing one, ends the line.
#[test]
fn a_high_speed_steel_tool_filled_in_at_a_carbide_speed_says_so_until_it_is_filled_again() {
    let mut s = session();
    let setup = setup_id(&s);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "material_text": "1018 steel"}));
    let dir = folder("held", Some(STEEL));
    let id = create(&mut s, json!({"feeds_folder": dir}));
    assert_eq!(num(&op(&mut s, &id)["spindle_rpm"]), 3056.0);
    assert!(notes(&s, &id).is_empty(), "carbide");
    let set = |s: &mut Session, material: Option<&str>| {
        Arc::make_mut(&mut Arc::make_mut(&mut s.doc).manufacture).tools.iter_mut().find(|t| t.id == "half").unwrap().material = material.map(str::to_owned);
    };
    set(&mut s, None);
    assert!(notes(&s, &id).is_empty(), "a blank record is no warning");
    let told = run(&mut s, "cam.feeds.suggest", json!({"folder": dir, "operation": id}));
    assert_eq!(told["values"][0]["why"]["held"], "not_said");
    set(&mut s, Some("HSS"));
    let said = notes(&s, &id);
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0].0, model::Level::Yellow);
    assert!(said[0].1.contains("3056 rpm") && said[0].1.contains("936 rpm"), "{said:?}");
    assert_eq!(num(&op(&mut s, &id)["spindle_rpm"]), 3056.0, "a saved speed never moves by itself");

    run(&mut s, "cam.operation.update", json!({"operation": id, "feeds_folder": dir, "fill": ["spindle_rpm", "cutting_feed", "plunge_feed"]}));
    let o = op(&mut s, &id);
    assert_eq!(num(&o["spindle_rpm"]), 936.0);
    assert!((num(&o["cutting_feed"]) - 936.0 * 0.012 * 25.4).abs() < 1e-6);
    assert_eq!(from(&o, "spindle_rpm").as_deref(), Some("shop_row"));
    assert!(notes(&s, &id).is_empty());
    let told = run(&mut s, "cam.feeds.suggest", json!({"folder": dir, "operation": id}));
    assert_eq!(told["values"][0]["why"]["held"], "hss");

    run(&mut s, "cam.operation.update", json!({"operation": id, "spindle_rpm": 3000.0}));
    assert!(notes(&s, &id).is_empty(), "a typed speed is the programmer's");
}

/// An aluminum preset in steel is said, and never started with while another preset fits.
#[test]
fn an_aluminum_preset_in_steel_is_said_and_passed_over_for_one_that_fits() {
    let preset = |name: &str, material: Value, rpm: f64| {
        json!({
            "name": name, "material": material, "spindle_rpm": rpm, "ramp_spindle_rpm": null, "cutting_feed": 600.0, "entry_feed": 300.0,
            "exit_feed": 600.0, "ramp_feed": 300.0, "plunge_feed": 200.0, "feed_per_tooth": null, "stepdown": null, "stepover": null, "coolant": "flood"
        })
    };
    let mut s = session();
    let setup = setup_id(&s);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "material_text": "1018 steel"}));
    let alu = preset("Fast", json!("Aluminum"), 9000.0);
    let both = end_mill("both", 7, 0.5, json!([alu, preset("Slow", json!("Steel"), 2000.0)]));
    let general = end_mill("general", 8, 0.5, json!([alu, preset("Any", Value::Null, 2500.0)]));
    let only = end_mill("only", 9, 0.5, json!([alu]));
    run(&mut s, "cam.tools.add", json!({"tools": [both, general, only]}));
    for (tool, rpm, lines) in [("both", 2000.0, 0), ("general", 2500.0, 0), ("only", 9000.0, 1)] {
        let id = create(&mut s, json!({"tool": tool}));
        assert_eq!(num(&op(&mut s, &id)["spindle_rpm"]), rpm, "{tool}");
        assert_eq!(notes(&s, &id).len(), lines, "{tool}");
    }
    // In aluminum the same preset is right.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "material_text": "Aluminum 6061-T6"}));
    let id = create(&mut s, json!({"tool": "both"}));
    assert_eq!(num(&op(&mut s, &id)["spindle_rpm"]), 9000.0);
    assert!(notes(&s, &id).is_empty());
}
