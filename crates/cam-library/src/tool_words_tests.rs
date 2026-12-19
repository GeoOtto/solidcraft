use super::*;

#[test]
fn every_word_reads_the_tools_size_and_only_whole_words_count() {
    let tool: Tool = match serde_json::from_value(serde_json::json!({
        "id": "t11", "number": 11, "length_offset": 11, "diameter_offset": 11, "kind": "flat_end_mill",
        "description": "", "diameter": 12.7, "corner_radius": 0.0, "flute_length": 25.4,
        "shoulder_length": 30.0, "body_length": 40.0, "overall_length": 0.0, "shaft_diameter": 12.7, "flutes": 3, "coolant": "flood", "manual_tool_change": false, "holder": null, "presets": [],
    })) {
        Ok(t) => t,
        Err(e) => panic!("{e}"),
    };
    let v = values(&tool);
    let get = |n: &str| v.iter().find(|(k, _)| *k == n).map(|(_, x)| *x);
    assert_eq!((get("flute"), get("tool_fluteLength"), get("dia"), get("radius")), (Some(25.4), Some(25.4), Some(12.7), Some(0.0)));
    assert_eq!((get("stickout"), get("shoulder"), get("shank")), (Some(40.0), Some(30.0), Some(12.7)));
    assert_eq!(v.len(), 2 * WORDS.len());
    assert!(names_tool("-flute + .02") && names_tool("dia*0.4") && names_tool("-tool_fluteLength"));
    assert!(!names_tool("fluted + 1") && !names_tool("0.5 in") && !names_tool("tool_other"));
}
