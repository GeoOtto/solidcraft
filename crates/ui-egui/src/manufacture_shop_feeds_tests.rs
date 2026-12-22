use super::*;

fn answer() -> Value {
    json!({
        "material": "6061",
        "surface_speed": 304.8,
        "feed_per_tooth": 0.1016,
        "values": {
            "spindle_rpm": {"value": 7640.0, "from": "shop_table", "why": {"tool_kind": "flat_end_mill", "diameter": 12.7, "material": "6061", "parts": 38}},
            "cutting_feed": {"value": 2328.0, "from": "nearest_size", "why": {"diameter": 9.525}},
            "plunge_feed": {"value": 500.0, "from": "built_in", "why": null},
            "stepdown": {"value": -1.0, "from": "shop_table"},
            "stepover": {"value": 5.0, "from": "somewhere_new"},
        }
    })
}

#[test]
fn only_values_the_form_can_vouch_for_are_read() {
    let f = ShopFeeds::read(&answer());
    assert_eq!(f.value(ShopField::Rpm).map(|v| (v.value, v.from)), Some((7640.0, Source::ShopTable)));
    assert_eq!(f.value(ShopField::CuttingFeed).map(|v| v.from), Some(Source::NearestSize));
    assert_eq!(f.value(ShopField::PlungeFeed).map(|v| v.from), Some(Source::BuiltIn));
    assert_eq!(f.value(ShopField::Stepdown), None, "a negative stepdown is not a value");
    assert_eq!(f.value(ShopField::Stepover), None, "a source this build doesn't know");
    for odd in [json!(null), json!([]), json!({"values": 3}), json!({"values": {"spindle_rpm": {"value": "x", "from": 1}}})] {
        assert_eq!(ShopFeeds::read(&odd), ShopFeeds::default());
    }
}

#[test]
fn the_hover_names_the_source_size_material_and_parts() {
    let mut doc = Document::default();
    doc.units = "in".into();
    let f = ShopFeeds::read(&answer());
    let why = |field| why_text(&doc, f.value(field).unwrap());
    let table = why(ShopField::Rpm);
    assert!(table.starts_with("From the shop table\n"), "{table}");
    assert!(table.contains("0.5 in · 6061"), "{table}");
    assert!(table.ends_with("Parts it came from: 38"), "{table}");
    assert!(why(ShopField::CuttingFeed).contains("0.375 in"));
    assert_eq!(why(ShopField::PlungeFeed), "Built-in value: the shop table has nothing for this");
}
