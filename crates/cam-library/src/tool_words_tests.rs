use super::*;

fn cutter() -> Tool {
    match serde_json::from_value(serde_json::json!({
        "id": "t11", "number": 11, "length_offset": 11, "diameter_offset": 11, "kind": "flat_end_mill",
        "description": "", "diameter": 12.7, "corner_radius": 0.0, "flute_length": 25.4,
        "shoulder_length": 30.0, "body_length": 40.0, "overall_length": 0.0, "shaft_diameter": 12.7, "flutes": 3, "coolant": "flood", "manual_tool_change": false, "holder": null, "presets": [],
    })) {
        Ok(t) => t,
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn every_name_reads_the_tools_size_and_only_whole_words_count() {
    let tool = cutter();
    let get = |n: &str| find(n).and_then(|(w, _)| w.size(&tool));
    for (names, mm) in [
        (["flute", "flute_length", "tool_fluteLength", "Flute"], 25.4),
        (["dia", "diameter", "tool_diameter", "DIA"], 12.7),
        (["stickout", "stick_out", "tool_bodyLength", "StickOut"], 40.0),
        (["radius", "corner_radius", "tool_cornerRadius", "RADIUS"], 0.0),
    ] {
        for name in names {
            assert_eq!(get(name), Some(Size::Length(mm)), "{name}");
        }
    }
    assert_eq!((get("flutes"), get("tool_other"), get("fluted")), (Some(Size::Number(3.0)), None, None));
    assert!(names_tool("-flute + .02") && names_tool("dia*0.4") && names_tool("-tool_fluteLength") && names_tool("-Flute  length"));
    assert!(!names_tool("fluted + 1") && !names_tool("0.5 in") && !names_tool("tool_other") && !names_tool("part.flute"));
}

#[test]
fn a_list_has_only_the_sizes_the_tool_has() {
    let mut tool = cutter();
    let names = |t: &Tool| of(t).iter().map(|(w, _)| w.name).collect::<Vec<_>>();
    assert_eq!(names(&tool), ["diameter", "flute_length", "stickout", "shoulder", "shank", "flutes"]);
    (tool.corner_radius, tool.tip_angle, tool.thread_pitch) = (0.5, Some(2.0), Some(1.27));
    assert_eq!(names(&tool).len(), WORDS.len());
    (tool.diameter, tool.flute_length) = (f64::NAN, f64::INFINITY);
    assert!(!names(&tool).contains(&"diameter") && !names(&tool).contains(&"flute_length"));
}

/// 0 for a size that isn't there would be a depth or a step of 0.
#[test]
fn a_size_the_tool_does_not_have_is_none_and_a_square_end_is_0() {
    let mut tool = cutter();
    (tool.flute_length, tool.flutes) = (0.0, 0);
    let get = |n: &str| find(n).and_then(|(w, _)| w.size(&tool));
    assert_eq!(["pitch", "tip_angle", "flute", "flutes"].map(get), [None; 4]);
    assert_eq!(get("radius"), Some(Size::Length(0.0)));
}

#[test]
fn a_dash_between_two_names_of_the_design_takes_one_from_the_other() {
    let own = |n: &str| ["stick", "out"].contains(&n);
    assert_eq!(one_word("stick-out", &own), "stick-out");
    assert_eq!(one_word("stick-out", &|n| n == "out"), "tool_bodyLength");
    assert_eq!(one_word("stick out", &own), "tool_bodyLength");
}

#[test]
fn names_in_two_words_are_read_as_one() {
    for (typed, read) in [
        ("-flute length + .02", "-tool_fluteLength + .02"),
        ("stick-out-Flute  Length", "tool_bodyLength-tool_fluteLength"),
        ("2*(Corner Radius)", "2*(tool_cornerRadius)"),
        ("tool diameter/number of flutes", "tool_diameter/tool_numberOfFlutes"),
        ("flute lengths", "flute lengths"),
        ("my_flute length", "my_flute length"),
        ("stick - out", "stick - out"),
        ("\u{e9}flute length \u{fc}", "\u{e9}flute length \u{fc}"),
        ("", ""),
    ] {
        assert_eq!(one_word(typed, &|_| false), read);
    }
}

#[test]
fn the_start_of_any_of_its_names_finds_a_size() {
    let found = |typed: &str| WORDS.iter().filter(|w| w.starts_with(typed)).map(|w| w.name).collect::<Vec<_>>();
    assert_eq!(found("flu"), ["flute_length", "flutes"]);
    assert_eq!(found("Dia"), ["diameter"]);
    assert_eq!(found("rad"), ["corner_radius"]);
    assert_eq!(found("st"), ["stickout"]);
    assert_eq!(found("stick-o"), ["stickout"]);
    assert_eq!(found("t"), ["diameter", "pitch", "tip_angle"]);
    assert_eq!(found("leng"), ["flute_length"]);
    assert_eq!(found("tool_"), WORDS.map(|w| w.name));
    assert_eq!(found("tool_f"), ["flute_length"]);
}

#[test]
fn a_name_in_two_words_is_one_word_while_it_is_typed() {
    for (typed, said) in [
        ("-flute l", Some("flute l")),
        ("2 * Stick-Ou", Some("Stick-Ou")),
        ("corner radius", Some("corner radius")),
        ("flute", None),
        ("flute ", None),
        ("my_flute l", None),
        ("flute x", None),
        ("", None),
    ] {
        assert_eq!(being_said(typed), said, "{typed}");
    }
}
