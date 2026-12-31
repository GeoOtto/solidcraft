use serde_json::json;

use super::*;
use crate::manufacture_tool_shelf::Shelf;

fn tool(id: &str, n: u32, kind: &str) -> Value {
    json!({
        "id": id, "number": n, "length_offset": n, "diameter_offset": n, "kind": kind, "description": id, "diameter": 12.7,
        "corner_radius": 0.0, "flute_length": 25.4, "shoulder_length": 25.4, "body_length": 38.1, "overall_length": 0.0,
        "shaft_diameter": 12.7, "flutes": 3, "coolant": "flood"
    })
}

/// The setup's machine's tools come before the other libraries', Find looks through all of them, a
/// tool in two libraries is there once, and the job's own are not offered again.
#[test]
fn the_shops_tools_are_offered_with_the_setups_machine_first() {
    let shop: Vec<ShopTool> = [
        Shelf::of("750", &[tool("far", 1, "flat_end_mill"), tool("both", 2, "flat_end_mill")]),
        Shelf::of("500 - Out Machine - 500", &[tool("out", 3, "flat_end_mill")]),
        Shelf::of("500 - In Machine - 500", &[tool("in", 9, "flat_end_mill"), tool("both", 7, "flat_end_mill"), tool("job", 5, "flat_end_mill")]),
        Shelf::of("500", &[tool("touch", 40, "probe")]),
    ]
    .iter()
    .flat_map(|s| s.tools.iter().cloned())
    .collect();
    let mut job = Manufacture::default();
    job.tools.push(serde_json::from_value(tool("job", 5, "flat_end_mill")).unwrap());
    let umc = crate::manufacture_tool_shelf::tests::machine("haas-umc-500");
    let ids = |machine: Option<&Machine>, find: &str| -> Vec<String> {
        let doc = Document::default();
        offered(&shop, &job, machine, StrategyChoice::Contour, |t| found(&doc, t, find)).iter().map(|(_, t)| t.tool.id.clone()).collect()
    };
    assert_eq!(ids(Some(&umc), ""), ["both", "in", "out", "far"]);
    assert_eq!(ids(None, ""), ["far", "both", "out", "in"]);
    assert_eq!(ids(Some(&umc), "far"), ["far"], "Find reaches the other machines' tools");
}

/// Six "T3 EM .75" and seven "T10 TAP .2362" stood alike in the list, and "DR 1" put every drill
/// with a 1 in it before the 1 in ones (home PC, 2026-12-26).
#[test]
fn alike_tools_are_told_apart_and_a_code_typed_whole_comes_first() {
    crate::i18n::install();
    let made = |id: &str, kind: &str, inches: f64, flute: f64, pitch: Option<f64>| {
        let mut t = tool(id, 3, kind);
        (t["diameter"], t["flute_length"]) = (json!(inches * 25.4), json!(flute * 25.4));
        t["thread_pitch"] = json!(pitch);
        t
    };
    let shop = Shelf::of(
        "500",
        &[
            made("small", "drill", 0.125, 1.0, None),
            made("inch", "drill", 1.0, 4.0, None),
            made("short", "tap", 0.25, 0.5, Some(25.4 / 20.0)),
            made("fine", "tap", 0.25, 0.5, Some(25.4 / 28.0)),
        ],
    )
    .tools;
    let doc = Document { units: "in".into(), ..Document::default() };
    let look = |find: &str| {
        let found = Found::look(&shop, find, &doc, &Manufacture::default(), None, StrategyChoice::Drill, "");
        found.tools.into_iter().map(|(_, t)| t.tool).collect::<Vec<Tool>>()
    };
    assert_eq!(look("DR 1").first().map(|t| t.id.clone()).as_deref(), Some("inch"));
    let taps = look("tap .25");
    let mut alike = BTreeMap::new();
    taps.iter().for_each(|t| *alike.entry(tool_label(&doc, t)).or_insert(0) += 1);
    let said: Vec<String> = taps.iter().map(|t| told_apart(&doc, t, &alike)).collect();
    assert_eq!(said, ["T3 TAP .25 [6.35]  20 TPI, flutes .5, out 1.5", "T3 TAP .25 [6.35]  28 TPI, flutes .5, out 1.5"]);
    assert_eq!(told_apart(&doc, &taps[0], &BTreeMap::new()), "T3 TAP .25 [6.35]", "alone it needs no more");
}

/// A 5 mm drill in a library kept in inches is listed as one, found by either size.
#[test]
fn a_metric_drill_is_listed_in_its_own_size_and_found_by_either() {
    crate::i18n::install();
    let mut five = tool("five", 9, "drill");
    (five["diameter"], five["description"]) = (json!(0.1969 * 25.4), json!("DR 5mm (M6 tap)"));
    let shop = Shelf::of("500", &[five]).tools;
    let doc = Document { units: "in".into(), ..Document::default() };
    assert_eq!(tool_label(&doc, &shop[0].tool), "T9 DR 5mm [.1969]");
    // In a box too narrow for both.
    for (label, own) in [("T9 DR 5mm [.1969]", "T9 DR 5mm"), ("T3 EM .5 [12.7] R.03", "T3 EM .5 R.03"), ("Pick a tool", "Pick a tool")] {
        assert_eq!(own_size(label), own);
    }
    for find in ["5mm", ".1969", "dr 5mm", "DR .1969", "m6"] {
        let found = Found::look(&shop, find, &doc, &Manufacture::default(), None, StrategyChoice::Drill, "");
        assert_eq!(found.tools.len(), 1, "{find}");
    }
}

/// The open list looks through the libraries again only when what it shows would change.
#[test]
fn the_found_tools_are_kept_until_the_find_the_type_or_the_tools_change() {
    let shop = Shelf::of("500", &[tool("a", 1, "flat_end_mill"), tool("b", 2, "flat_end_mill")]).tools;
    let doc = Document::default();
    let mut job = Manufacture::default();
    let found = Found::look(&shop, "", &doc, &job, None, StrategyChoice::Contour, "");
    assert_eq!(found.tools.len(), 2);
    assert!(found.holds(&shop, "", &doc, &job, None, StrategyChoice::Contour));
    assert!(!found.holds(&shop, "a", &doc, &job, None, StrategyChoice::Contour));
    assert!(!found.holds(&shop, "", &doc, &job, None, StrategyChoice::Probe));
    let read_again = Arc::new(shop.to_vec());
    assert!(!found.holds(&read_again, "", &doc, &job, None, StrategyChoice::Contour));
    job.tools.push(shop[0].tool.clone());
    assert!(!found.holds(&shop, "", &doc, &job, None, StrategyChoice::Contour), "a tool that joined the job leaves the list");
}

/// With no tool in the job an operation still opens; the shop's tools are in its Tool list, and a
/// press on one puts it in the job, linked to its library, and in the form.
#[test]
fn an_operation_starts_with_no_tools_and_takes_one_from_the_shop() {
    let dir = std::env::temp_dir().join(format!("solidcraft-op-shop-tool-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = json!({"format": "solidcraft-tool-library/1", "name": "500 - In Machine - 500 long", "source": null, "tools": [tool("shop", 5, "flat_end_mill")]});
    std::fs::write(dir.join("500 - In Machine - 500 long.json"), file.to_string()).unwrap();
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.preferences.cam_tool_library = dir.to_string_lossy().to_string();
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    h.app.run("cam.setup.create", json!({})).unwrap();
    h.app.start("cam.operation.create");
    let form = |h: &crate::scenario::Harness| match h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) {
        Some(crate::manufacture_window::Form::Operation(f)) => Some((f.tool.clone(), f.library.tools.len())),
        _ => None,
    };
    for _ in 0..500 {
        h.frames(1);
        if form(&h).is_some_and(|(_, shop)| shop > 0) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    h.frames(20);
    assert_eq!(form(&h), Some((String::new(), 1)), "open, with no tool yet and the shop's one to pick");
    let click = |h: &mut crate::scenario::Harness, target: &str| {
        let at = solidcraft_ui_registry::rect_of(target).unwrap_or_else(|| panic!("{target} is not on screen"));
        h.step(&json!({"click": [at.center().x, at.center().y]})).unwrap();
        h.frames(5);
    };
    click(&mut h, "cam:op-type:cam_pocket");
    assert!(solidcraft_ui_registry::rect_of("cam:op-tool-edit").is_none(), "no tool yet, so no pencil");
    click(&mut h, "cam:op-tool");
    let width = |target: &str| solidcraft_ui_registry::rect_of(target).map_or(0.0, |r| r.width());
    let line = width("dialog:list:cam_op_tool_shop");
    assert!(line > width("cam:op-tool") + 20.0, "the list is as wide as its longest line, library and all: {line}");
    click(&mut h, "dialog:list:cam_op_tool_shop");
    assert_eq!(form(&h).map(|(tool, _)| tool).as_deref(), Some("shop"));
    assert!(solidcraft_ui_registry::rect_of("cam:op-tool-edit").is_some(), "and now there is one to edit");
    let job = &h.app.session.doc.manufacture.tools;
    assert_eq!(job.len(), 1);
    assert_eq!(job[0].source.as_ref().map(|s| s.library.as_str()), Some("500 - In Machine - 500 long"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The list opened while the libraries were still being read grows when they come in: it stayed as
/// low as it opened, with only a heading in it, as if there were no tools.
#[test]
fn an_open_tool_list_grows_when_the_shops_tools_come_in() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.call("ui.resize", json!({"width": 1366, "height": 768}));
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    h.app.run("cam.setup.create", json!({})).unwrap();
    h.app.start("cam.operation.create");
    h.frames(20);
    for target in ["cam:op-type:cam_pocket", "cam:op-tool"] {
        let at = solidcraft_ui_registry::rect_of(target).unwrap_or_else(|| panic!("{target} is not on screen")).center();
        h.step(&json!({"click": [at.x, at.y]})).unwrap();
        h.frames(10);
    }
    let tools: Vec<Value> = (1..=30).map(|n| tool(&format!("t{n}"), n, "flat_end_mill")).collect();
    match h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) {
        Some(crate::manufacture_window::Form::Operation(f)) => f.library.tools = Shelf::of("500", &tools).tools,
        _ => panic!("the form is open"),
    }
    h.frames(10);
    let layer = |h: &crate::scenario::Harness, n: u32| {
        let row = solidcraft_ui_registry::rect_of(&format!("dialog:list:cam_op_tool_t{n}")).unwrap_or_else(|| panic!("tool {n} is not in the list"));
        h.ctx.layer_id_at(row.center())
    };
    assert_eq!(layer(&h, 1).map(|l| l.order), Some(egui::Order::Foreground));
    assert_eq!(layer(&h, 8), layer(&h, 1), "eight tools show at once");
    // The find box still has the keyboard: less asked for shows less, and all of it comes back.
    h.step(&json!({"text": "t30"})).unwrap();
    h.frames(5);
    h.step(&json!({"key": "Backspace"})).unwrap();
    h.step(&json!({"key": "Backspace"})).unwrap();
    h.frames(10);
    assert_eq!(layer(&h, 8), layer(&h, 1), "and again after a find");
}
