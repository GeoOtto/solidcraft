use super::*;

fn answer() -> Value {
    json!({
        "material_group": "Aluminum",
        "surface_speed": 304.8,
        "feed_per_rev": 0.3048,
        "values": [
            {"field": "spindle_rpm", "value": 7640.0, "from": {"kind": "shop_row", "row": "a row"},
                "why": {"tool_kind": "end mill", "diameter": 12.7, "material": "Aluminum", "parts": 38}},
            {"field": "cutting_feed", "value": 2328.0, "from": {"kind": "nearest_diameter", "row": "a row", "row_diameter": 9.525}, "why": {"diameter": 9.525}},
            {"field": "plunge_feed", "value": 500.0, "from": {"kind": "built_in", "why": "no row"}},
            {"field": "stepdown", "value": -1.0, "from": {"kind": "shop_row", "row": "a row"}},
            {"field": "stepover", "value": 5.0, "from": {"kind": "somewhere_new"}},
        ]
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
    for odd in [json!(null), json!([]), json!({"values": 3}), json!({"values": [{"field": "spindle_rpm", "value": "x", "from": 1}, 4]})] {
        assert_eq!(ShopFeeds::read(&odd), ShopFeeds::default());
    }
}

#[test]
fn the_hover_names_the_source_size_material_and_parts() {
    crate::i18n::install();
    let doc = Document { units: "in".into(), ..Default::default() };
    let f = ShopFeeds::read(&answer());
    let why = |field| why_text(&doc, f.value(field).unwrap());
    let table = why(ShopField::Rpm);
    assert!(table.starts_with("From the shop table\n"), "{table}");
    assert!(table.contains("0.5 in · Aluminum"), "{table}");
    assert!(table.ends_with("Parts it came from: 38"), "{table}");
    assert!(why(ShopField::CuttingFeed).contains("0.375 in"));
    assert_eq!(why(ShopField::PlungeFeed), "Built-in value: the shop table has nothing for this");
    let listed = json!({"values": [{"field": "spindle_rpm", "value": 900.0, "from": {"kind": "materials_file", "material": "304 Stainless"}}]});
    let v = ShopFeeds::read(&listed).value(ShopField::Rpm).cloned().unwrap();
    assert_eq!(why_text(&doc, &v), "From the shop's materials file, for this material and tool\n304 Stainless");
}
