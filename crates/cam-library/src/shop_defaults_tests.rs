//! The shop defaults file: built-in values, limits, hostile files and the round trip.

use super::*;

#[test]
fn the_built_in_values_are_what_the_forms_used_and_pass_their_limits() {
    let d = ShopDefaults::default();
    assert_eq!((d.clearance_above, d.retract_above), (0.4 * 25.4, 0.2 * 25.4));
    assert_eq!((d.ramp_angle, d.steep_angle, d.finish_stepover), (3.0, 30.0, 0.254));
    assert_eq!((d.engrave_height, d.engrave_depth, d.engrave_clearance, d.engrave_feed, d.engrave_plunge), (3.175, 0.127, 2.54, 381.0, 254.0));
    assert_eq!(d.free_feed, 0.0);
    assert_eq!((d.drill_dwell, d.rigid_tap, d.heavy_bite, d.bore_finish_turns, d.spring_pass), (0.0, true, 0, 1, false));
    assert_eq!((d.stock_round_to, d.tenon_height, d.parallels_height), (0.0, 0.080 * 25.4, 0.0));
    assert_eq!(d.first_op, 50);
    assert_eq!(d.lead_radius_of_diameter, 0.25);
    assert_eq!((d.rough_tolerance, d.finish_tolerance, d.thread_radial_passes), (0.004 * 25.4, 0.0004 * 25.4, 1));
    assert!(d.problems().is_empty(), "{:?}", d.problems());
}

#[test]
fn a_written_file_reads_back_the_same() {
    let d = ShopDefaults { clearance_above: 25.4, retract_above: 2.0, rigid_tap: false, heavy_bite: 1, ..ShopDefaults::default() };
    let text = write(&d).unwrap();
    assert!(text.contains(r#""format": "solidcraft-shop-defaults/1""#), "{text}");
    let r = read(text.as_bytes()).unwrap();
    assert_eq!(r, Read { defaults: d, bad: Vec::new(), newer: false });
}

/// Vera's rule 3: a value outside its field's limits is never written and, read from a hand
/// edited file, stands back to the built-in value and is named. A 0 clearance never seeds.
#[test]
fn values_outside_their_limits_are_never_written_or_seeded() {
    for bad in [
        ShopDefaults { clearance_above: 0.0, ..ShopDefaults::default() },
        ShopDefaults { retract_above: 20.0, ..ShopDefaults::default() },
        ShopDefaults { probe_clearance: 0.0, ..ShopDefaults::default() },
        ShopDefaults { engrave_depth: -0.1, ..ShopDefaults::default() },
        ShopDefaults { engrave_feed: f64::NAN, ..ShopDefaults::default() },
        ShopDefaults { ramp_angle: 0.0, ..ShopDefaults::default() },
        ShopDefaults { steep_angle: 90.0, ..ShopDefaults::default() },
        ShopDefaults { bore_finish_turns: 0, ..ShopDefaults::default() },
        ShopDefaults { first_op: 0, ..ShopDefaults::default() },
        ShopDefaults { first_op: 1000, ..ShopDefaults::default() },
        ShopDefaults { heavy_bite: 2, ..ShopDefaults::default() },
        ShopDefaults { stock_round_to: -1.0, ..ShopDefaults::default() },
        ShopDefaults { tenon_height: 0.0, ..ShopDefaults::default() },
        ShopDefaults { parallels_height: 300.0, ..ShopDefaults::default() },
        ShopDefaults { lead_radius_of_diameter: 0.01, ..ShopDefaults::default() },
        ShopDefaults { lead_radius_of_diameter: 1.5, ..ShopDefaults::default() },
        ShopDefaults { rough_tolerance: 0.0, ..ShopDefaults::default() },
        ShopDefaults { finish_tolerance: 2.0, ..ShopDefaults::default() },
        ShopDefaults { thread_radial_passes: 0, ..ShopDefaults::default() },
    ] {
        assert!(write(&bad).is_err(), "{bad:?}");
    }
    let file = br#"{"format": "solidcraft-shop-defaults/1", "clearance_above": 0, "retract_above": 3.0,
        "ramp_angle": "steep", "engrave_feed": -5, "rigid_tap": false, "unknown": 1}"#;
    let r = read(file).unwrap();
    let built_in = ShopDefaults::default();
    assert_eq!(r.defaults.clearance_above, built_in.clearance_above);
    assert_eq!(r.defaults.retract_above, 3.0, "a good value beside a bad one is kept");
    assert_eq!(r.defaults.ramp_angle, built_in.ramp_angle);
    assert_eq!(r.defaults.engrave_feed, built_in.engrave_feed);
    assert!(!r.defaults.rigid_tap);
    let named: Vec<&str> = r.bad.iter().map(|b| b.field).collect();
    assert_eq!(named, ["ramp_angle", "clearance_above", "engrave_feed"]);
    assert!(r.defaults.problems().is_empty());
}

/// A file's retract above its clearance makes both heights stand back together, so a seeded pair
/// always agrees.
#[test]
fn a_retract_above_the_clearance_stands_both_heights_back() {
    let r = read(br#"{"format": "solidcraft-shop-defaults/1", "clearance_above": 1.0, "retract_above": 3.0}"#).unwrap();
    let d = ShopDefaults::default();
    assert_eq!((r.defaults.clearance_above, r.defaults.retract_above), (d.clearance_above, d.retract_above));
    assert!(r.bad.iter().any(|b| b.field == "retract_above"));
}

#[test]
fn files_that_are_not_shop_defaults_are_refused_and_a_newer_one_is_said() {
    assert!(read(b"[1, 2]").is_err());
    assert!(read(b"not json").is_err());
    assert!(read(br#"{"format": "solidcraft-materials/1"}"#).is_err());
    assert!(read(&vec![b' '; MAX_FILE_BYTES + 1]).is_err());
    let newer = read(br#"{"format": "solidcraft-shop-defaults/2", "lead_radius": 2.0}"#).unwrap();
    assert!(newer.newer);
    assert_eq!(newer.defaults.lead_radius, 2.0);
}

/// A save keeps the values a later build added to the file, and writes its own over the ones it
/// knows (Verify Vera, #459).
#[test]
fn a_save_keeps_values_a_later_build_added() {
    let later = br#"{"format": "solidcraft-shop-defaults/1", "clearance_above": 30.0, "added_later": {"x": 1}, "another": 2}"#;
    let d = ShopDefaults { clearance_above: 25.4, ..ShopDefaults::default() };
    let text = write_keeping(&d, Some(later)).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["added_later"], serde_json::json!({"x": 1}));
    assert_eq!(v["another"], 2);
    assert_eq!(v["clearance_above"], 25.4, "the value this build knows is the one saved");
    assert_eq!(read(text.as_bytes()).unwrap().defaults, d);
    assert_eq!(write_keeping(&d, Some(b"not json")).unwrap(), write(&d).unwrap());
    assert_eq!(write_keeping(&d, None).unwrap(), write(&d).unwrap());
}

/// A file from a build that still had the facing run past the stock and arc (now the cutter's)
/// reads with nothing to say and every other value as it was, even with a number there that
/// build would refuse, and a save leaves both where they were (Verify Vera).
#[test]
fn a_file_with_the_old_facing_values_reads_and_saves_as_it_was() {
    let old = br#"{"format": "solidcraft-shop-defaults/1", "clearance_above": 30.0, "drill_feed_above": 5.0,
        "face_run_out": 3.0, "face_arc_of_diameter": -1}"#;
    let r = read(old).unwrap();
    let kept = ShopDefaults { clearance_above: 30.0, drill_feed_above: 5.0, ..ShopDefaults::default() };
    assert_eq!(r, Read { defaults: kept.clone(), bad: Vec::new(), newer: false });
    let v: Value = serde_json::from_str(&write_keeping(&kept, Some(old)).unwrap()).unwrap();
    assert_eq!((&v["face_run_out"], &v["face_arc_of_diameter"]), (&serde_json::json!(3.0), &serde_json::json!(-1)));
}

/// A record sent without a field a later build added (a script written before it) gives that
/// field its built-in value, never a refusal (Verify Vera, on #569).
#[test]
fn a_record_without_a_newer_field_takes_its_built_in_value() {
    let d: ShopDefaults = serde_json::from_value(serde_json::json!({"clearance_above": 20.0})).unwrap();
    assert_eq!(d, ShopDefaults { clearance_above: 20.0, ..Default::default() });
}

/// Which work cell each machine is lives in the shop's file, never in the code.
#[test]
fn the_shops_work_cells_come_from_the_file_and_a_bad_list_reads_as_none() {
    assert!(ShopDefaults::default().machine_resources.is_empty());
    let file = br#"{"format": "solidcraft-shop-defaults/1", "machine_resources": {"mill-1": ["C-01"], "mill-2": ["C-02", "C-03"]}}"#;
    let r = read(file).unwrap();
    assert_eq!(r.bad, []);
    assert_eq!(r.defaults.machine_resources["mill-2"], ["C-02", "C-03"]);
    assert_eq!(read(write(&r.defaults).unwrap().as_bytes()).unwrap().defaults, r.defaults);
    for bad in [r#"["C-01"]"#, r#"{"mill-1": "C-01"}"#, r#"{"mill-1": [""]}"#, r#"{"": ["C-01"]}"#] {
        let text = format!(r#"{{"format": "solidcraft-shop-defaults/1", "first_op": 40, "machine_resources": {bad}}}"#);
        let r = read(text.as_bytes()).unwrap();
        assert!(r.defaults.machine_resources.is_empty(), "{bad}");
        assert_eq!((r.bad.len(), r.bad[0].field, r.defaults.first_op), (1, "machine_resources", 40), "{bad}");
    }
}

/// The drill cart is named by its library's plain name, under the one rule a
/// machine's library name follows too (`library_name_problem`, which the design's check uses):
/// the same hostile names fail both, are never written and, read from a hand edited file, stand
/// back to no cart.
#[test]
fn the_drill_cart_is_a_plain_library_name_or_none() {
    assert_eq!(ShopDefaults::default().drill_cart, "");
    let d = ShopDefaults { drill_cart: "Drill Cart".into(), ..ShopDefaults::default() };
    assert!(d.problems().is_empty());
    assert_eq!(read(write(&d).unwrap().as_bytes()).unwrap().defaults, d);
    let long = "x".repeat(solidcraft_cam_model::LIBRARY_NAME_MAX + 1);
    let hostile = [
        "..\\secrets",
        "K:\\cart",
        "a/b",
        "CON",
        "nul.json",
        "lpt1.json",
        "COM9",
        "a*",
        "a?",
        "a\"",
        "a<",
        "a>",
        "a|",
        " cart",
        "cart ",
        "cart.",
        ".",
        "..",
        "a\u{7}b",
        "a\nb",
        " ",
        long.as_str(),
    ];
    for name in hostile {
        assert!(solidcraft_cam_model::library_name_problem(name).is_some(), "{name:?} passes the machine library rule");
        let bad = ShopDefaults { drill_cart: name.into(), ..ShopDefaults::default() };
        assert!(write(&bad).is_err(), "{name:?} written");
        let text = serde_json::json!({"format": "solidcraft-shop-defaults/1", "drill_cart": name}).to_string();
        let r = read(text.as_bytes()).unwrap();
        assert_eq!(r.defaults.drill_cart, "", "{name:?} seeded");
        assert!(r.bad.iter().any(|b| b.field == "drill_cart"), "{name:?} not named");
    }
    for good in ["Drill Cart", "_VF2ss", "UMC-750", "COM10", "Console", "500 In.Out", "LPT"] {
        assert!(solidcraft_cam_model::library_name_problem(good).is_none(), "{good:?}");
        assert!(ShopDefaults { drill_cart: good.into(), ..ShopDefaults::default() }.problems().is_empty(), "{good:?}");
    }
    let r = read(br#"{"format": "solidcraft-shop-defaults/1", "drill_cart": 3}"#).unwrap();
    assert_eq!((r.defaults.drill_cart.as_str(), r.bad.len()), ("", 1));
    let old = read(br#"{"format": "solidcraft-shop-defaults/1"}"#).unwrap();
    assert_eq!(old.defaults.drill_cart, "", "a file from before the cart reads as no cart");
}
