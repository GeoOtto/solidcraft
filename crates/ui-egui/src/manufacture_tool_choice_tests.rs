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
        offered(&shop, &job, machine, StrategyChoice::Contour, |t| list::finds(&doc, t, find)).iter().map(|(_, t)| t.tool.id.clone()).collect()
    };
    assert_eq!(ids(Some(&umc), ""), ["both", "in", "out", "far"]);
    assert_eq!(ids(None, ""), ["far", "both", "out", "in"]);
    assert_eq!(ids(Some(&umc), "far"), ["far"], "Find reaches the other machines' tools");
}

/// The open list looks through the libraries again only when what it shows would change.
#[test]
fn the_found_tools_are_kept_until_the_find_the_type_or_the_tools_change() {
    let shop = Shelf::of("500", &[tool("a", 1, "flat_end_mill"), tool("b", 2, "flat_end_mill")]).tools;
    let doc = Document::default();
    let mut job = Manufacture::default();
    let found = Found::look(&shop, "", &doc, &job, None, StrategyChoice::Contour);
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
    click(&mut h, "cam:op-tool");
    let width = |target: &str| solidcraft_ui_registry::rect_of(target).map_or(0.0, |r| r.width());
    let line = width("dialog:list:cam_op_tool_shop");
    assert!(line > width("cam:op-tool") + 20.0, "the list is as wide as its longest line, library and all: {line}");
    click(&mut h, "dialog:list:cam_op_tool_shop");
    assert_eq!(form(&h).map(|(tool, _)| tool).as_deref(), Some("shop"));
    let job = &h.app.session.doc.manufacture.tools;
    assert_eq!(job.len(), 1);
    assert_eq!(job[0].source.as_ref().map(|s| s.library.as_str()), Some("500 - In Machine - 500 long"));
    let _ = std::fs::remove_dir_all(&dir);
}
