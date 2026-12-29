//! The shop's speeds and feeds table, on a made-up file: which row a query gets, the nearest size,
//! the built-in fallback, and hostile files. The numbers here are invented.

use super::*;

const MADE_UP: &str = r#"{"format":"solidcraft-shop-feeds","version":1,"rows":[
 {"group":"Aluminum","band":"as supplied","tool":"end mill","cut":"adaptive","size_in":0.5,"sfm":1000,"chip":0.004,"chip_is":"ipt","woc_x_dia":0.2,"doc_x_dia":1.5,"parts":9},
 {"group":"Aluminum","band":"as supplied","tool":"end mill","cut":"adaptive","size_in":0.5,"flutes":3,"sfm":1100,"chip":0.005,"chip_is":"ipt","parts":2},
 {"group":"Aluminum","band":"as supplied","tool":"drill","cut":"holes","size_in":0.25,"sfm":300,"chip":0.006,"chip_is":"ipr","parts":4},
 {"group":"Steel","band":"pre-hard (28-40 HRC)","tool":"end mill","cut":"2D and other","size_in":0.25,"sfm":200,"chip":0.001,"chip_is":"ipt","parts":5}
]}"#;

fn table() -> Table {
    let t = read(MADE_UP.as_bytes()).unwrap();
    assert!(t.left_out.is_empty(), "{:?}", t.left_out);
    t
}

fn query(material: &str, tool: &str, cut: &str, diameter_in: f64, flutes: u32) -> Query {
    Query {
        material: material_group(material).map(|(g, b)| (g.into(), b.into())),
        tool: tool.into(),
        cut: cut.into(),
        diameter: diameter_in * 25.4,
        flutes,
        made_of: crate::materials::ToolMaterial::Carbide,
        tap_pitch: None,
        max_rpm: None,
    }
}

fn near(a: f64, b: f64) {
    assert!((a - b).abs() <= 1e-6 * b.abs().max(1.0), "{a} is not {b}");
}

/// 1000 sfm on a 1/2" tool is 1000·12/(π·0.5) = 7639 rpm; at 0.004" a tooth on 4 flutes that is
/// 122.2 in/min. The steps are 0.2 and 1.5 of the diameter.
#[test]
fn the_row_for_the_size_gives_speed_feed_and_steps() {
    let s = suggest(Ok(&table()), &query("6061-T6", "end mill", "adaptive", 0.5, 4));
    near(s.spindle_rpm.value, 7639.0);
    near(s.cutting_feed.value, 7639.0 * 0.004 * 4.0 * 25.4);
    near(s.surface_speed, 304.8);
    near(s.stepover.as_ref().unwrap().value, 2.54);
    near(s.stepdown.as_ref().unwrap().value, 19.05);
    assert_eq!(s.spindle_rpm.from, FeedFrom::ShopRow { row: "Aluminum · as supplied · end mill · adaptive · 1/2\"".into() });
    // The plunge isn't in the table: half the feed, and it says so.
    near(s.plunge_feed.value, s.cutting_feed.value / 2.0);
    assert!(matches!(s.plunge_feed.from, FeedFrom::BuiltIn { .. }));
}

#[test]
fn a_row_for_the_flute_count_beats_one_for_any() {
    let s = suggest(Ok(&table()), &query("6061", "end mill", "adaptive", 0.5, 3));
    near(s.chip, 0.005 * 25.4);
    // That row gives no steps: an adaptive cut gets the built-in ones and says so.
    near(s.stepover.as_ref().unwrap().value, 1.27);
    assert!(matches!(s.stepover.unwrap().from, FeedFrom::BuiltIn { .. }));
}

/// A 3/8" tool has no row; the 1/2" one is the nearest, and its 0.004" chip load becomes 0.003".
#[test]
fn the_nearest_size_is_used_with_its_chip_load_scaled() {
    let s = suggest(Ok(&table()), &query("6061", "end mill", "adaptive", 0.375, 4));
    near(s.chip, 0.003 * 25.4);
    let FeedFrom::NearestDiameter { row, row_diameter } = &s.cutting_feed.from else { panic!("{:?}", s.cutting_feed.from) };
    near(*row_diameter, 12.7);
    assert!(row.ends_with("1/2\""), "{row}");
}

#[test]
fn a_cut_that_is_not_adaptive_gets_no_made_up_steps() {
    let s = suggest(Ok(&table()), &query("4140 HT", "end mill", "2D and other", 0.25, 4));
    assert!(s.stepover.is_none() && s.stepdown.is_none());
}

/// The face mill rows without a depth take the adaptive ones' (invented here), whatever is cut; with no
/// row at all it is a fiftieth of the diameter, never half of it.
#[test]
fn a_face_mill_goes_as_deep_as_the_shops_adaptive_rows_say_in_any_cut() {
    let text = MADE_UP.replace(
        "\n]}",
        r#",
 {"group":"Steel","band":"as supplied","tool":"face mill","cut":"2D and other","size_in":3,"sfm":500,"chip":0.005,"chip_is":"ipt","parts":5},
 {"group":"Steel","band":"as supplied","tool":"face mill","cut":"adaptive","size_in":3,"sfm":500,"chip":0.005,"chip_is":"ipt","doc_x_dia":0.04,"parts":5}
]}"#,
    );
    let t = read(text.as_bytes()).unwrap();
    let deep = |material: &str, cut: &str| suggest(Ok(&t), &query(material, "face mill", cut, 3.0, 5)).stepdown.unwrap();
    for cut in ["2D and other", "adaptive"] {
        let d = deep("1018", cut);
        near(d.value, 0.04 * 3.0 * 25.4);
        assert!(matches!(d.from, FeedFrom::ShopRow { .. }), "{:?}", d.from);
        let d = deep("6061", cut);
        near(d.value, FACE_MILL_DEPTH * 3.0 * 25.4);
        assert!(matches!(d.from, FeedFrom::BuiltIn { .. }), "{:?}", d.from);
    }
}

#[test]
fn a_drill_feeds_per_revolution_whatever_its_flutes_and_plunges_at_its_feed() {
    let s = suggest(Ok(&table()), &query("6061", "drill", "holes", 0.25, 2));
    assert_eq!(s.chip_is, ChipIs::PerRev);
    near(s.cutting_feed.value, s.spindle_rpm.value * 0.006 * 25.4);
    assert_eq!(s.plunge_feed, s.cutting_feed);
}

/// Past twice the nearest size, for a material the table lacks, or with no file at all, every
/// value still comes, from the built-in numbers, and says why.
#[test]
fn nothing_is_ever_left_blank() {
    let t = table();
    let far = query("6061", "end mill", "adaptive", 0.125, 2);
    let lacks = query("1018", "end mill", "adaptive", 0.5, 4);
    let unknown = query("mystery metal", "end mill", "adaptive", 0.5, 4);
    for (table, q, says) in [
        (Ok(&t), &far, "no end mill adaptive row near 1/8\""),
        (Ok(&t), &lacks, "Steel (as supplied)"),
        (Ok(&t), &unknown, "not known"),
        (Err("no shop speeds and feeds file"), &far, "no shop speeds and feeds file"),
    ] {
        let s = suggest(table, q);
        let FeedFrom::BuiltIn { why } = &s.spindle_rpm.from else { panic!("{:?}", s.spindle_rpm.from) };
        assert!(why.contains(says), "{why}");
        for v in [&s.spindle_rpm, &s.cutting_feed, &s.plunge_feed] {
            assert!(v.value.is_finite() && v.value > 0.0, "{v:?}");
        }
        assert!(s.stepover.is_some() && s.stepdown.is_some());
    }
}

/// The machine's top speed holds the rpm and the chip load is kept, so the feed drops with it.
#[test]
fn the_machines_top_speed_holds_the_rpm_and_keeps_the_chip_load() {
    let q = Query { max_rpm: Some(5000.0), ..query("6061", "end mill", "adaptive", 0.5, 4) };
    let s = suggest(Ok(&table()), &q);
    near(s.spindle_rpm.value, 5000.0);
    near(s.cutting_feed.value, 5000.0 * 0.004 * 4.0 * 25.4);
    assert_eq!(s.notes.len(), 1);
}

#[test]
fn materials_are_grouped_and_banded_by_their_words() {
    for (text, want) in [
        ("Aluminum 6061-T6", Some(("Aluminum", "as supplied"))),
        // Pre-heat-treated: the shop's table is made with these jobs in its pre-hard rows.
        ("Steel 4140 PHT", Some(("Steel", "pre-hard (28-40 HRC)"))),
        ("4140 PH", Some(("Steel", "pre-hard (28-40 HRC)"))),
        ("17-4 PH", Some(("Stainless steel", "as supplied"))),
        ("Steel 4140 HT", Some(("Steel", "pre-hard (28-40 HRC)"))),
        ("4140 28-32 HRC", Some(("Steel", "pre-hard (28-40 HRC)"))),
        ("P-20", Some(("Steel", "pre-hard (28-40 HRC)"))),
        ("D2 58-60 HRC", Some(("Steel", "hardened (over 40 HRC)"))),
        ("304 Stainless Steel", Some(("Stainless steel", "as supplied"))),
        ("Delrin", Some(("Plastic", "as supplied"))),
        ("Aluminum Bronze C954", Some(("Bronze and copper", "as supplied"))),
        ("Nickel Aluminum Bronze", Some(("Bronze and copper", "as supplied"))),
        ("6061 Aluminum", Some(("Aluminum", "as supplied"))),
        ("C932 Bronze", Some(("Bronze and copper", "as supplied"))),
        ("Kirksite", None),
        ("", None),
    ] {
        assert_eq!(material_group(text), want, "{text}");
    }
}

#[test]
fn a_damaged_row_is_left_out_and_named_and_a_foreign_file_is_refused() {
    let t = read(br#"{"rows":[{"group":"Aluminum"},{"group":"Steel","band":"as supplied","tool":"drill","cut":"holes","size_in":-1,"sfm":1,"chip":0.1,"chip_is":"ipr"},7]}"#).unwrap();
    assert!(t.rows.is_empty());
    assert_eq!(t.left_out.len(), 3, "{:?}", t.left_out);
    for bad in [&b"not json"[..], br#"{"rows":7}"#, br#"{"format":"other","rows":[]}"#, br#"{"version":2,"rows":[]}"#] {
        assert!(read(bad).is_err());
    }
}

#[test]
fn hostile_queries_never_panic() {
    let t = table();
    for d in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e-300, 1e300] {
        for max in [None, Some(0.0), Some(f64::NAN)] {
            let q = Query { diameter: d, flutes: 0, max_rpm: max, ..query("6061", "end mill", "adaptive", 0.5, 4) };
            let _ = suggest(Ok(&t), &q);
        }
    }
}

#[test]
fn sizes_are_said_as_the_shop_says_them() {
    for (x, want) in [(0.25, "1/4\""), (0.015625, "1/64\""), (1.25, "1-1/4\""), (2.0, "2\""), (0.201, "0.201\"")] {
        assert_eq!(size_words(x), want);
    }
}

/// A tap turns one pitch a turn even if someone put a feed for taps in the table.
#[test]
fn a_tap_feeds_one_pitch_a_turn() {
    let q = Query { tap_pitch: Some(1.27), ..query("6061", "tap", "holes", 0.25, 3) };
    let s = suggest(Ok(&table()), &q);
    near(s.cutting_feed.value, s.spindle_rpm.value * 1.27);
    assert_eq!(s.plunge_feed.value, s.cutting_feed.value);
}

/// The built-in numbers follow what the tool is made of, and a material nobody knows (titanium,
/// Inconel) starts at 100 sfm.
#[test]
fn the_built_in_speeds_are_slower_for_high_speed_steel_and_slowest_for_an_unknown_material() {
    use crate::materials::ToolMaterial::{Carbide, Cobalt, Hss};
    let sfm = |material: &str, tool: &str, made_of| {
        let cut = if tool == "end mill" { "2D and other" } else { "holes" };
        suggest(Err("no file"), &Query { made_of, ..query(material, tool, cut, 0.5, 4) }).surface_speed / 0.3048
    };
    near(sfm("1018", "end mill", Carbide), 350.0);
    near(sfm("1018", "end mill", Hss), 122.5);
    assert!(sfm("1018", "drill", Hss) < 80.0);
    assert!(sfm("1018", "end mill", Cobalt) < 160.0);
    near(sfm("Inconel 718", "end mill", Carbide), 100.0);
    near(sfm("Ti-6Al-4V", "end mill", Hss), 35.0);
    // A tap is high-speed steel to begin with.
    near(sfm("1018", "tap", Hss), sfm("1018", "tap", Carbide));
}

/// The materials file has one speed for each tool material: a tap takes none of it, and a reamer
/// half. Numbers made up.
#[test]
fn the_materials_file_never_sets_a_taps_speed_and_gives_a_reamer_half() {
    let materials: Materials = serde_json::from_value(serde_json::json!({"format": "solidcraft-materials/1", "materials": []})).unwrap();
    let steel: Material = serde_json::from_value(serde_json::json!({
        "id": "1018", "name": "1018 Steel", "group": "Steel", "aliases": [], "source": "made up",
        "cutting": [{"tool_material": "hss", "speed": {"low": 27.0, "high": 33.0}, "drill_feed": [{"diameter": 12.7, "low": 0.1, "high": 0.2}]}]
    }))
    .unwrap();
    let hss = |kind: &str, pitch: Option<f64>| -> Tool {
        serde_json::from_value(serde_json::json!({
            "id": kind, "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": kind, "description": kind, "vendor": null,
            "product_id": null, "diameter": 12.7, "corner_radius": 0.0, "tip_angle": null, "flute_length": 50.0, "shoulder_length": 50.0,
            "body_length": 60.0, "overall_length": 90.0, "shaft_diameter": 12.7, "flutes": 4, "thread_pitch": pitch, "material": "HSS",
            "coolant": "flood", "holder": null, "presets": []
        }))
        .unwrap()
    };
    let built_in = |tool: &str, tap_pitch| {
        suggest(Err("no file"), &Query { made_of: crate::materials::ToolMaterial::Hss, tap_pitch, ..query("1018", tool, "holes", 0.5, 4) })
    };
    let tap = hss("tap", Some(25.4 / 13.0));
    assert_eq!(from_materials(&built_in("tap", tap.thread_pitch), &tap, &steel, &materials, None), None);
    let drill = from_materials(&built_in("drill", None), &hss("drill", None), &steel, &materials, None).unwrap();
    let reamer = from_materials(&built_in("reamer", None), &hss("reamer", None), &steel, &materials, None).unwrap();
    assert!((reamer.spindle_rpm.value - 0.5 * drill.spindle_rpm.value).abs() <= 1.0, "{} and {}", reamer.spindle_rpm.value, drill.spindle_rpm.value);
    near(reamer.feed_per_rev, drill.feed_per_rev);
    assert!(reamer.notes.iter().any(|n| n.contains("half")) && !drill.notes.iter().any(|n| n.contains("half")));
}
