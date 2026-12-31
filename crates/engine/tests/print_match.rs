//! Callouts read from a print matched to the model's exact sizes (`print.match`): holes with
//! their counts, distances between flat faces, rounds, and the limits each callout carries.

use serde_json::{Value, json};
use solidcraft_doc::manufacture_print::PrintSize;
use solidcraft_engine::Session;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

/// A 60 x 40 x 20 mm block with two 10 mm holes through it, a 6 mm blind hole 8 deep in its
/// front, and its upright edges rounded 3 mm.
fn drilled_block() -> Session {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20}));
    for x in [15.0, 45.0] {
        run(&mut s, "solid.cylinder", json!({"radius": 5, "height": 20, "base": [x, 20, 0], "axis": [0, 0, 1], "operation": "cut"}));
    }
    run(&mut s, "solid.cylinder", json!({"radius": 3, "height": 8, "base": [30, 0, 10], "axis": [0, 1, 0], "operation": "cut"}));
    s
}

fn row(reply: &Value, number: u64) -> &Value {
    reply["rows"].as_array().unwrap().iter().find(|r| r["number"] == number).unwrap_or_else(|| panic!("no row {number}: {reply}"))
}

#[test]
fn a_prints_callouts_find_the_sizes_they_call_out() {
    let mut s = drilled_block();
    let callouts = json!([
        // "2X .394 THRU": the diameter sign drawn as lines, as some prints do.
        {"number": 1, "kind": "hole", "count": 2, "value": 0.394, "places": 3, "thru": true},
        // "Ø.236 x .315 DEEP".
        {"number": 2, "kind": "hole", "value": 0.236, "places": 3, "diameter_sign": true, "depth": 0.315},
        // "2.362" with the title block's three-place ±.005.
        {"number": 3, "kind": "dimension", "value": 2.362, "places": 3},
        // "1.575 +.001/-.000": 40.005 mm is outside.
        {"number": 4, "kind": "dimension", "value": 1.5752, "places": 4, "deviations": [0.0001, 0.0]},
        // A size the part does not have.
        {"number": 5, "kind": "dimension", "value": 5.0, "places": 2},
        {"number": 6, "kind": "note", "lines": ["BREAK ALL EDGES"]},
        {"number": 7, "kind": "tolerance_note", "lines": ["THREE PLACE DECIMAL: .005"], "defaults": [{"places": 3, "tolerance": 0.005}]},
        {"number": 8, "kind": "chamfer", "value": 0.03},
        // "M6x1 TAP THRU": no tapped hole near 6 mm, so the 6 mm blind hole is near it but not through.
        {"number": 9, "kind": "thread", "thread": "M10x1.5", "thru": true, "count": 2},
    ]);
    let reply = run(&mut s, "print.match", json!({"callouts": callouts}));
    assert_eq!(reply["units"], "in");
    assert_eq!(reply["units_from"], "default");
    assert_eq!(reply["measured"]["holes"], 3, "{reply}");

    let r = row(&reply, 1);
    assert_eq!(r["status"], "matched", "{r}");
    assert_eq!(r["candidates"][0]["what"], "hole");
    assert!((r["candidates"][0]["size"].as_f64().unwrap() - 10.0).abs() < 1e-9);
    assert_eq!(r["candidates"][0]["count"], 2);
    assert_eq!(r["limits_from"], "title_block");
    assert_eq!(r["candidates"][0]["at"].as_array().unwrap().len(), 2);

    let r = row(&reply, 2);
    assert_eq!(r["status"], "matched", "{r}");
    assert!((r["candidates"][0]["size"].as_f64().unwrap() - 6.0).abs() < 1e-9);
    assert!(r.get("notes").is_none(), "the depth agrees: {r}");

    let r = row(&reply, 3);
    assert_eq!(r["status"], "matched", "{r}");
    assert_eq!(r["candidates"][0]["what"], "distance");
    assert!((r["candidates"][0]["size"].as_f64().unwrap() - 60.0).abs() < 1e-9);
    assert_eq!(r["candidates"][0]["faces"].as_array().unwrap().len(), 2);

    // Its own limits: 1.5752 to 1.5753 in is 40.010 to 40.013 mm; the part's 40 is outside, and
    // listed as the nearest.
    let r = row(&reply, 4);
    assert_eq!(r["limits_from"], "callout");
    assert_eq!(r["status"], "outside", "{r}");
    assert!((r["candidates"][0]["size"].as_f64().unwrap() - 40.0).abs() < 1e-9, "{r}");

    assert_eq!(row(&reply, 5)["status"], "unmatched");
    assert_eq!(row(&reply, 6)["status"], "not_a_size");
    assert_eq!(row(&reply, 7)["status"], "not_a_size");
    assert_eq!(row(&reply, 8)["status"], "unmatched", "the block has no chamfer");

    let r = row(&reply, 9);
    assert_eq!(r["status"], "matched", "{r}");
    assert!((r["candidates"][0]["size"].as_f64().unwrap() - 10.0).abs() < 1e-9);
}

#[test]
fn brackets_in_the_other_unit_tell_the_print_unit() {
    let mut s = drilled_block();
    let callouts = json!([
        {"number": 1, "kind": "dimension", "value": 60.0, "places": 1, "bracketed": 2.362},
        {"number": 2, "kind": "dimension", "value": 40.0, "places": 1, "bracketed": 1.575},
    ]);
    let reply = run(&mut s, "print.match", json!({"callouts": callouts}));
    assert_eq!(reply["units"], "mm");
    assert_eq!(reply["units_from"], "bracketed");
    assert_eq!(row(&reply, 1)["status"], "matched");
    let given = run(&mut s, "print.match", json!({"callouts": callouts, "units": "in"}));
    assert_eq!(given["units_from"], "given");
    assert_eq!(row(&given, 1)["status"], "unmatched");
    assert!(s.execute("print.match", &json!({"callouts": [], "units": "ft"})).is_err());
    assert!(s.execute("print.match", &json!({"callouts": [], "bodies": ["Nope"]})).is_err());
}

#[test]
fn limit_dimensions_match_and_title_block_text_is_left_alone() {
    let mut s = drilled_block();
    let callouts = json!([
        // ".396/.392": the 10 mm (.3937 in) holes are between.
        {"number": 1, "kind": "dimension", "limits": [0.392, 0.396], "value": 0.396, "places": 3},
        // A weight in the title block that happens to look like a size of the part.
        {"number": 2, "kind": "note", "value": 2.362, "places": 3, "place": "title_block"},
        {"number": 3, "kind": "dimension", "value": 2.362, "places": 3, "place": "border"},
    ]);
    let reply = run(&mut s, "print.match", json!({"callouts": callouts}));
    let r = row(&reply, 1);
    assert_eq!(r["limits_from"], "callout", "{r}");
    assert_eq!(r["status"], "matched", "{r}");
    assert!((r["limits_mm"][0].as_f64().unwrap() - 0.392 * 25.4).abs() < 1e-9);
    for n in [2, 3] {
        let r = row(&reply, n);
        assert_eq!(r["status"], "not_a_size", "{r}");
        assert!(r["candidates"].as_array().is_none_or(Vec::is_empty), "{r}");
    }
}

#[test]
fn hole_positions_ordinates_and_bolt_circles_are_measured() {
    let mut s = drilled_block();
    // A 8 mm bore through the middle: the two 10 mm holes sit on a 30 mm circle round it.
    run(&mut s, "solid.cylinder", json!({"radius": 4, "height": 20, "base": [30, 20, 0], "axis": [0, 0, 1], "operation": "cut"}));
    let callouts = json!([
        // An ordinate: the first hole 15 mm (.591 in) from the left face.
        {"number": 1, "kind": "dimension", "value": 0.591, "places": 3},
        // The two holes 30 mm (1.181 in) apart.
        {"number": 2, "kind": "dimension", "value": 1.181, "places": 3},
        // "Ø1.181 B.C."
        {"number": 3, "kind": "dimension", "value": 1.181, "places": 3, "diameter_sign": true},
        // The ordinates' zero.
        {"number": 4, "kind": "dimension", "value": 0.0, "places": 3},
        // Nothing on the part is 0.5 in from anything.
        {"number": 5, "kind": "dimension", "value": 0.5, "places": 3},
    ]);
    let reply = run(&mut s, "print.match", json!({"callouts": callouts}));
    assert!(reply["measured"]["positions"].as_u64().unwrap() > 0, "{reply}");

    let r = row(&reply, 1);
    assert_eq!(r["status"], "matched", "{r}");
    assert_eq!(r["candidates"][0]["what"], "hole_to_face", "{r}");
    assert!((r["candidates"][0]["size"].as_f64().unwrap() - 15.0).abs() < 1e-6);

    let r = row(&reply, 2);
    assert!(r["candidates"].as_array().unwrap().iter().any(|c| c["what"] == "hole_spacing" && c["within"] == true), "{r}");
    // 20 mm is the block's height and also each hole's distance from the front face: the size wins, the position is named
    // (print.features keys on this note's start).
    let r = run(&mut s, "print.match", json!({"callouts": [{"number": 1, "kind": "dimension", "value": 0.787, "places": 3}]}));
    let r = row(&r, 1);
    assert_eq!(r["status"], "matched", "{r}");
    assert_eq!(r["candidates"][0]["what"], "distance");
    assert!(r["notes"].as_array().is_some_and(|n| n.iter().any(|t| t.as_str().is_some_and(|t| t.starts_with("also a hole position (")))), "{r}");

    let r = row(&reply, 3);
    assert_eq!(r["status"], "matched", "{r}");
    assert_eq!(r["candidates"][0]["what"], "bolt_circle", "{r}");
    assert_eq!(r["candidates"][0]["count"], 2, "{r}");

    let r = row(&reply, 4);
    assert_eq!(r["status"], "not_a_size", "{r}");

    assert_ne!(row(&reply, 5)["status"], "matched");
}

#[test]
fn a_round_parts_holes_are_placed_from_its_centre() {
    let mut s = Session::default();
    run(&mut s, "solid.cylinder", json!({"radius": 40, "height": 10, "base": [0, 0, 0], "axis": [0, 0, 1]}));
    for x in [-30.0, 30.0] {
        run(&mut s, "solid.cylinder", json!({"radius": 3, "height": 10, "base": [x, 0, 0], "axis": [0, 0, 1], "operation": "cut"}));
    }
    let callouts = json!([
        // "30.00": each hole from the centre line.
        {"number": 1, "kind": "dimension", "value": 30.0, "places": 2},
        // "Ø60.00 B.C."
        {"number": 2, "kind": "dimension", "value": 60.0, "places": 2, "diameter_sign": true},
    ]);
    let reply = run(&mut s, "print.match", json!({"callouts": callouts, "units": "mm"}));
    let r = row(&reply, 1);
    assert_eq!(r["status"], "matched", "{r}");
    assert_eq!(r["candidates"][0]["what"], "hole_from_axis", "{r}");
    let r = row(&reply, 2);
    assert_eq!(r["status"], "matched", "{r}");
    assert_eq!(r["candidates"][0]["what"], "bolt_circle", "{r}");
}

#[test]
fn whole_numbers_and_a_callouts_own_unit() {
    let mut s = drilled_block();
    let callouts = json!([
        // "2" on an inch print takes the fraction tolerance, not half an inch.
        {"number": 1, "kind": "dimension", "value": 2.0, "places": 0},
        {"number": 2, "kind": "tolerance_note", "defaults": [{"places": 0, "fractional": true, "tolerance": 0.015625}, {"places": 3, "tolerance": 0.005}]},
        // "Ø6.0 MM X .315 DEEP" on an inch print.
        {"number": 3, "kind": "hole", "value": 6.0, "places": 1, "diameter_sign": true, "depth": 0.315, "lines": ["\u{00D8}6.0 MM X .315 DEEP"]},
    ]);
    let reply = run(&mut s, "print.match", json!({"callouts": callouts}));
    let r = row(&reply, 1);
    assert_eq!(r["limits_from"], "title_block", "{r}");
    let limits = r["limits_mm"].as_array().unwrap();
    assert!((limits[1].as_f64().unwrap() - limits[0].as_f64().unwrap() - 2.0 * 0.015625 * 25.4).abs() < 1e-9, "{r}");
    let r = row(&reply, 3);
    assert_eq!(r["status"], "matched", "{r}");
    assert!((r["value_mm"].as_f64().unwrap() - 6.0).abs() < 1e-9, "{r}");
    // The depth's unit is not known when the callout mixes units: no depth note rather than a wrong one.
    let notes = r["notes"].as_array().map(|n| n.iter().filter_map(Value::as_str).collect::<Vec<_>>()).unwrap_or_default();
    assert!(!notes.iter().any(|n| n.contains("depth")), "{r}");
}

#[test]
fn the_numbered_feature_list_has_one_row_a_drawing_callout() {
    let mut s = drilled_block();
    let callouts = json!([
        // Title block and border text are not rows.
        {"number": 1, "page": 1, "kind": "tolerance_note", "place": "title_block", "lines": ["THREE PLACE DECIMAL: .005"], "defaults": [{"places": 3, "tolerance": 0.005}]},
        {"number": 2, "page": 1, "kind": "dimension", "place": "border", "value": 4.0, "lines": ["4"]},
        // "2X Ø.394 THRU" in the upper left of a 432 x 279 mm sheet.
        {"number": 3, "page": 1, "kind": "hole", "count": 2, "value": 0.394, "places": 3, "diameter_sign": true, "thru": true,
         "lines": ["2X \u{00D8}.394 THRU"], "box_mm": [[43.2, 223.2], [86.4, 251.1]]},
        // A zero ordinate and a hole tag are not rows.
        {"number": 4, "page": 1, "kind": "dimension", "value": 0.0, "places": 0, "lines": ["0"]},
        {"number": 5, "page": 1, "kind": "note", "lines": ["A1"]},
        // "1.575 +.001/-.000": 40.005 mm is outside.
        {"number": 6, "page": 1, "kind": "dimension", "value": 1.5752, "places": 4, "deviations": [0.0001, 0.0], "lines": ["1.5752 +.0001 -.0000"]},
        // "Ø6.0 MM" on an inch print is written in inches.
        {"number": 7, "page": 1, "kind": "hole", "value": 6.0, "places": 1, "diameter_sign": true, "lines": ["\u{00D8}6.0 MM"]},
        {"number": 8, "page": 1, "kind": "note", "lines": ["BREAK ALL EDGES"]},
        {"number": 9, "page": 1, "kind": "dimension", "value": 5.0, "places": 2, "lines": ["5.00"]},
        // Sheet text that is not a balloon: a revision table's letters and date, a view label and
        // its arrow's letter, a stacked tolerance's leftover piece.
        {"number": 10, "page": 1, "kind": "note", "lines": ["A+ B+"]},
        {"number": 11, "page": 1, "kind": "note", "lines": ["12/04/23"]},
        {"number": 12, "page": 1, "kind": "note", "lines": ["SECTION A-A", "SCALE 1 : 1"]},
        {"number": 13, "page": 1, "kind": "note", "lines": ["A"]},
        {"number": 14, "page": 1, "kind": "note", "lines": ["-.000"]},
        // A model drawn to the lower limit is within: 20 mm against .7874016 +.001/-.000.
        {"number": 15, "page": 1, "kind": "dimension", "value": 0.7874016, "places": 7, "deviations": [0.001, 0.0], "lines": [".7874016 +.001 -.000"]},
        // ".236" whose diameter sign is drawn as lines: the hole it matches makes it a diameter.
        {"number": 16, "page": 1, "kind": "dimension", "value": 0.236, "places": 3, "lines": [".236"]},
        {"number": 17, "page": 1, "kind": "chamfer", "count": 4, "value": 0.125, "degrees": 45.0, "lines": ["4X 1/8\" X 45\u{00B0}"]},
        // ".394" is a 10 mm hole and also the side hole's 10 mm from the bottom: nothing says
        // diameter, so it stays a length and a person picks. Spaces in brackets are tidied.
        {"number": 18, "page": 1, "kind": "dimension", "value": 0.394, "places": 3, "lines": [".394 [ 10.0 ]"]},
    ]);
    let reply = run(
        &mut s,
        "print.features",
        json!({
            "callouts": callouts,
            "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}, {"number": 2, "width_mm": 279.0, "height_mm": 216.0, "scan": true}],
            "part": {"number": "2-99999", "revision": "B"},
            "print": {"file": "2-99999_Rev_B.pdf"},
            "units": "in",
        }),
    );
    assert_eq!(reply["file_name"], "2-99999_REVB.features.json", "{reply}");
    let list = &reply["list"];
    assert_eq!(list["format"], "solidcraft-feature-list");
    assert_eq!(list["units"], "in");
    assert_eq!(list["print"]["pages"], 2);
    let rows = list["features"].as_array().unwrap();
    let texts: Vec<&str> = rows.iter().map(|r| r["nominal_text"].as_str().unwrap()).collect();
    assert_eq!(
        texts,
        [
            "2X \u{00D8}.394 THRU",
            "1.5752 +.0001 -.0000",
            "\u{00D8}6.0 MM",
            "BREAK ALL EDGES",
            "5.00",
            ".7874016 +.001 -.000",
            ".236",
            "4X 1/8\" X 45\u{00B0}",
            ".394 [10.0]"
        ],
        "{reply}"
    );
    let numbers: Vec<u64> = rows.iter().map(|r| r["number"].as_u64().unwrap()).collect();
    assert_eq!(numbers, [1, 2, 3, 4, 5, 6, 7, 8, 9]);
    assert_eq!(
        (rows[7]["kind"].as_str(), rows[7]["angle"].as_f64(), rows[7]["count"].as_u64()),
        (Some("chamfer"), Some(45.0), Some(4)),
        "{}",
        rows[7]
    );
    assert_eq!(rows[6]["kind"], "diameter", "{}", rows[6]);
    assert_eq!((rows[8]["kind"].as_str(), rows[8]["status"].as_str()), (Some("linear"), Some("needs_review")), "{}", rows[8]);
    assert_eq!(rows[1]["kind"], "linear", "a width stays linear");
    assert_eq!(rows[5]["in_tolerance"], true, "{}", rows[5]);

    let hole = &rows[0];
    assert_eq!(hole["kind"], "diameter");
    assert_eq!(hole["count"], 2);
    assert_eq!(hole["status"], "confirmed");
    assert_eq!(hole["in_tolerance"], true);
    assert_eq!(hole["default_applied"], true, "{hole}");
    assert_eq!((hole["default_upper"].as_f64(), hole["default_lower"].as_f64()), (Some(0.005), Some(-0.005)), "{hole}");
    assert!(hole["upper"].is_null(), "{hole}");
    assert!((hole["model_value"].as_f64().unwrap() - 10.0 / 25.4).abs() < 1e-5, "{hole}");
    assert_eq!(hole["print"]["box"], json!([0.1, 0.1, 0.2, 0.2]), "{hole}");
    assert_eq!(hole["accepted_by_person"], false);

    let outside = &rows[1];
    assert_eq!(outside["status"], "needs_review", "{outside}");
    assert_eq!(outside["in_tolerance"], false);
    assert_eq!(outside["upper"], 0.0001);
    assert_eq!(outside["lower"], 0.0);
    assert_eq!(outside["default_applied"], false);
    assert!(outside.get("default_upper").is_none(), "{outside}");

    let metric = &rows[2];
    assert!((metric["nominal"].as_f64().unwrap() - 6.0 / 25.4).abs() < 1e-6, "{metric}");
    assert_eq!(metric["status"], "confirmed", "{metric}");

    assert_eq!(rows[3]["kind"], "note");
    assert_eq!(rows[4]["status"], "unmatched");
    // The 1/8" chamfer callout is a chamfer now, and the block has none.
    assert_eq!(rows[7]["status"], "unmatched", "{}", rows[7]);
    assert_eq!(reply["unmatched"], 2);
    assert!(reply["needs_review"].as_u64().is_some_and(|n| n >= 1), "{reply}");
    let warnings = list["warnings"].as_array().unwrap();
    assert!(warnings.iter().any(|w| w.as_str().is_some_and(|w| w.starts_with("page 2 "))), "{list}");

    assert!(s.execute("print.features", &json!({"callouts": [], "part": {"number": " "}, "print": {"file": "x.pdf"}})).is_err());
}

/// A callout read off a scan's picture is a scan row: it waits for a person whatever the model
/// says, is judged neither in nor out, and says when its limits are defaults read off the scan.
#[test]
fn a_row_read_from_a_scan_waits_for_a_person() {
    let mut s = drilled_block();
    let callouts = json!([
        {"number": 1, "page": 1, "kind": "tolerance_note", "place": "title_block", "scan": true, "lines": ["THREE PLACE DECIMAL: .005"],
         "defaults": [{"places": 3, "tolerance": 0.005}]},
        {"number": 2, "page": 1, "kind": "hole", "count": 2, "value": 0.394, "places": 3, "diameter_sign": true, "thru": true, "scan": true,
         "lines": ["2X \u{00D8}.394 THRU"]},
    ]);
    let reply =
        run(&mut s, "print.features", json!({"callouts": callouts, "part": {"number": "2-99999"}, "print": {"file": "x.pdf"}, "units": "in"}));
    let f = &reply["list"]["features"][0];
    assert_eq!(
        (f["source"].as_str(), f["status"].as_str(), f["accepted_by_person"].as_bool()),
        (Some("scan"), Some("needs_review"), Some(false)),
        "{f}"
    );
    assert!(f.get("in_tolerance").is_none_or(Value::is_null), "{f}");
    assert!((f["model_value"].as_f64().unwrap() - 10.0 / 25.4).abs() < 1e-5, "the model's value is still shown: {f}");
    let warnings = reply["list"]["warnings"].as_array().unwrap();
    assert!(
        warnings.iter().any(|w| w.as_str().is_some_and(|w| w.starts_with("F1: its limits are the title block's defaults, read from a scan"))),
        "{warnings:?}"
    );
}

/// A plain "6.2" from a face to a hole whose drill is 6.24: both read as 6.2 and neither is clearly
/// nearer, so the nearer position wins, the round size is named, and the feature list asks a person.
#[test]
fn a_plain_length_nearer_a_hole_position_than_its_drill_is_the_position() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20}));
    run(&mut s, "solid.cylinder", json!({"radius": 3.12, "height": 20, "base": [6.21, 20, 0], "axis": [0, 0, 1], "operation": "cut"}));
    let callout = json!({"number": 1, "page": 1, "kind": "dimension", "value": 6.2, "places": 1, "deviations": [0.3, -0.3], "lines": ["6.2"]});
    let reply = run(&mut s, "print.match", json!({"callouts": [callout.clone()], "units": "mm"}));
    let r = row(&reply, 1);
    assert_eq!(r["status"], "matched", "{r}");
    assert_eq!(r["candidates"][0]["what"], "hole_to_face", "{r}");
    assert!((r["candidates"][0]["size"].as_f64().unwrap() - 6.21).abs() < 1e-6, "{r}");
    assert!(r["notes"].as_array().is_some_and(|n| n.iter().any(|t| t.as_str().is_some_and(|t| t.starts_with("also a round size (")))), "{r}");

    let reply =
        run(&mut s, "print.features", json!({"callouts": [callout], "part": {"number": "2-99999"}, "print": {"file": "x.pdf"}, "units": "mm"}));
    let f = &reply["list"]["features"][0];
    assert_eq!((f["kind"].as_str(), f["status"].as_str()), (Some("linear"), Some("needs_review")), "{f}");
    assert!((f["model_value"].as_f64().unwrap() - 6.21).abs() < 1e-6, "{f}");
}

/// A pin's length to where its end taper starts: no flat face is there, only the taper's round
/// edge.
#[test]
fn a_length_to_where_a_taper_starts_is_measured_from_its_round_edge() {
    let mut s = Session::default();
    run(&mut s, "solid.cylinder", json!({"radius": 10, "height": 100, "base": [0, 0, 0], "axis": [0, 0, 1]}));
    run(&mut s, "solid.chamfer", json!({"edges": [[10, 0, 100]], "distance": 5}));
    let to_taper = json!({"number": 1, "page": 1, "kind": "dimension", "value": 95.0, "places": 1, "lines": ["95.0"]});
    let overall = json!({"number": 2, "page": 1, "kind": "dimension", "value": 100.0, "places": 1, "lines": ["100.0"]});
    let reply = run(&mut s, "print.match", json!({"callouts": [to_taper, overall], "units": "mm"}));
    let r = row(&reply, 1);
    assert_eq!((r["status"].as_str(), r["candidates"][0]["what"].as_str()), (Some("matched"), Some("edge_distance")), "{r}");
    assert!((r["candidates"][0]["size"].as_f64().unwrap() - 95.0).abs() < 1e-6, "{r}");
    // It says where it starts: the taper's round edge, on the axis at its level.
    let at = r["candidates"][0]["at"].as_array().unwrap_or_else(|| panic!("{r}"));
    assert!(at.iter().any(|p| (p[2].as_f64().unwrap_or(0.0) - 95.0).abs() < 1e-6), "{r}");
    let r = row(&reply, 2);
    assert_eq!((r["status"].as_str(), r["candidates"][0]["what"].as_str()), (Some("matched"), Some("distance")), "{r}");
}

/// The print's rows go on the model as notes beside the faces they matched, on the print's own
/// annotation plane, each "not OK'd"; notes are not PMI, so a STEP export carries none
/// of them; a second run replaces them, and undo takes the run back.
#[test]
fn a_prints_rows_go_on_the_model_as_notes_until_a_person_oks_them() {
    let mut s = drilled_block();
    let params = json!({
        "callouts": [
            {"number": 1, "page": 1, "kind": "tolerance_note", "place": "title_block", "lines": ["THREE PLACE DECIMAL: .005"], "defaults": [{"places": 3, "tolerance": 0.005}]},
            {"number": 2, "page": 1, "kind": "hole", "count": 2, "value": 0.394, "places": 3, "diameter_sign": true, "thru": true, "lines": ["2X \u{00D8}.394 THRU"]},
            {"number": 3, "page": 1, "kind": "dimension", "value": 1.5752, "places": 4, "deviations": [0.0001, 0.0], "lines": ["1.5752 +.0001 -.0000"]},
            {"number": 4, "page": 1, "kind": "dimension", "value": 2.362, "places": 3, "lines": ["2.362"]},
            {"number": 5, "page": 1, "kind": "note", "lines": ["BREAK ALL EDGES"]},
            {"number": 6, "page": 1, "kind": "dimension", "value": 5.0, "places": 2, "lines": ["5.00"]},
        ],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99999", "revision": "B"},
        "print": {"file": "2-99999_Rev_B.pdf"},
        "units": "in",
    });
    let reply = run(&mut s, "print.to_model", params.clone());
    assert_eq!(reply["plane_name"], "Print 2-99999 Rev B", "{reply}");
    let notes = reply["notes"].as_array().unwrap();
    let text = |n: u64| notes.iter().find(|r| r["number"] == n).and_then(|r| r["text"].as_str()).unwrap_or_else(|| panic!("no F{n}: {reply}"));
    assert_eq!(notes.len(), 5, "{reply}");
    assert_eq!(text(1), "F1  2X \u{00D8}.394 THRU  .xxx tol \u{00B1}.005  (not OK'd)");
    assert_eq!(text(2), "F2  1.5752 +.0001 -.0000  model 1.5748, outside  (not OK'd)");
    assert_eq!(text(3), "F3  2.362  .xxx tol \u{00B1}.005  (not OK'd)");
    assert_eq!(text(4), "F4  BREAK ALL EDGES  (not OK'd)");
    assert_eq!(text(5), "F5  5.00  not found on the model  (not OK'd)");
    assert!(reply["left_off"].as_array().unwrap().is_empty(), "every row is on the model: {reply}");

    // Each note sits where it matched: F1 at one of the 10 mm holes' centres, at its mouth.
    let plane = reply["plane"].as_u64().unwrap();
    let listed = run(&mut s, "note.list", json!({}));
    let ours: Vec<&Value> = listed["notes"].as_array().unwrap().iter().filter(|n| n["plane"] == plane).collect();
    assert_eq!(ours.len(), 3, "{listed}");
    // The size the model doesn't have and the print's note: a column beside the block (60 x 40
    // x 20) on the print's top view, right of it, level with its top.
    let top = s.doc.manufacture.prints[0].views.iter().find(|v| v.view == "top").map(|v| v.plane).unwrap();
    assert_eq!(s.doc.annotations.plane(top).unwrap().name, "Print 2-99999 Rev B top");
    let beside: Vec<&Value> = listed["notes"].as_array().unwrap().iter().filter(|n| n["plane"] == top).collect();
    assert_eq!(beside.len(), 2, "{listed}");
    for n in &beside {
        assert!(n["anchor"][0].as_f64().unwrap() > 60.0 && (n["anchor"][2].as_f64().unwrap() - 20.0).abs() < 1e-6, "{n}");
    }
    assert!(beside[0]["anchor"][1].as_f64().unwrap() > beside[1]["anchor"][1].as_f64().unwrap(), "F4 above F5: {listed}");
    let f1 = ours.iter().find(|n| n["text"].as_str().is_some_and(|t| t.starts_with("F1 "))).unwrap();
    let a = &f1["anchor"];
    let (x, y, z) = (a[0].as_f64().unwrap(), a[1].as_f64().unwrap(), a[2].as_f64().unwrap());
    assert!([15.0, 45.0].iter().any(|cx| (x - cx).abs() < 1e-6) && (y - 20.0).abs() < 1e-6 && (z.abs() < 1e-6 || (z - 20.0).abs() < 1e-6), "{f1}");
    // F2 (1.5752, the block's 40 mm depth) on an edge of a face it measured: on the block's outline.
    let f2 = ours.iter().find(|n| n["text"].as_str().is_some_and(|t| t.starts_with("F2 "))).unwrap();
    let b: Vec<f64> = (0..3).map(|i| f2["anchor"][i].as_f64().unwrap()).collect();
    let on_side = |v: f64, hi: f64| v.abs() < 1e-6 || (v - hi).abs() < 1e-6;
    assert!([on_side(b[0], 60.0), on_side(b[1], 40.0), on_side(b[2], 20.0)].iter().filter(|o| **o).count() >= 2, "{f2}");

    // Not PMI: a STEP with PMI asked for carries none of them.
    let path = std::env::temp_dir().join(format!("print-to-model-{}.step", std::process::id()));
    let exported = run(&mut s, "file.export_step", json!({"path": path.to_string_lossy(), "pmi": true}));
    let _ = std::fs::remove_file(&path);
    let pmi = &exported["pmi"];
    assert_eq!((pmi["datums"].as_u64(), pmi["tolerances"].as_u64(), pmi["dimensions"].as_u64()), (Some(0), Some(0), Some(0)), "{exported}");

    // Again on the same print: the plane's notes are replaced, not doubled.
    let again = run(&mut s, "print.to_model", params.clone());
    assert_eq!((again["plane"].as_u64(), again["replaced"].as_u64()), (Some(plane), Some(5)), "{again}");
    let listed = run(&mut s, "note.list", json!({}));
    assert_eq!(listed["notes"].as_array().unwrap().iter().filter(|n| n["plane"] == plane).count(), 3, "{listed}");
    assert_eq!(listed["notes"].as_array().unwrap().len(), 5, "{listed}");

    // One undo step a run.
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    let listed = run(&mut s, "note.list", json!({}));
    assert!(listed["notes"].as_array().unwrap().is_empty(), "{listed}");
    assert!(s.doc.manufacture.prints.is_empty(), "undo takes the print's record off too");
    assert!(s.doc.annotations.planes.is_empty(), "and the print's plane");
    // One run, one undo: plane, notes and record all go together.
    run(&mut s, "print.to_model", params.clone());
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc.annotations.planes.is_empty() && s.doc.notes.is_empty() && s.doc.manufacture.prints.is_empty());

    // The record beside the Manufacture data: each row's note and where its tolerance comes from.
    use solidcraft_engine::doc::manufacture_print::ToleranceFrom;
    let first = run(&mut s, "print.to_model", params.clone());
    let plane = first["plane"].as_u64().unwrap();
    let record = s.doc.manufacture.prints[0].clone();
    assert_eq!(
        (record.part.as_str(), record.revision.as_deref(), record.file.as_str(), record.plane),
        ("2-99999", Some("B"), "2-99999_Rev_B.pdf", plane)
    );
    let from: Vec<(u32, Option<ToleranceFrom>, bool)> = record.rows.iter().map(|r| (r.number, r.tolerance_from, r.accepted)).collect();
    assert_eq!(
        from,
        [
            (1, Some(ToleranceFrom::TitleBlock), false),
            (2, Some(ToleranceFrom::Print), false),
            (3, Some(ToleranceFrom::TitleBlock), false),
            (4, None, false),
            (5, None, false)
        ]
    );
    // Every balloon is in the record, as printed; one not on the model says why.
    assert_eq!(record.rows[0].text, "2X \u{00D8}.394 THRU");
    assert_eq!(record.rows[3].text.as_str(), "BREAK ALL EDGES");
    assert!(record.rows[3].note.is_some());
    assert_eq!(record.rows[3].why.as_deref(), Some("a note on the print, not a size"));
    // Any view that shows notes shows each one as not OK'd.
    let listed = run(&mut s, "note.list", json!({}));
    for n in listed["notes"].as_array().unwrap() {
        assert!(n["text"].as_str().unwrap().ends_with("(not OK'd)"), "{n}");
    }

    // A note someone deleted by hand: a rerun doesn't fail on it, and puts it back.
    let f1 = record.rows[0].note.unwrap();
    run(&mut s, "note.delete", json!({"note": f1}));
    let again = run(&mut s, "print.to_model", params.clone());
    assert_eq!(
        (again["plane"].as_u64(), again["replaced"].as_u64(), again["notes"].as_array().map(Vec::len)),
        (Some(plane), Some(4), Some(5)),
        "{again}"
    );

    // Saved and opened again, the record is still there.
    let dir = std::env::temp_dir().join(format!("print-to-model-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let design = dir.join("print.solidcraft");
    run(&mut s, "file.save_as", json!({"path": design.to_string_lossy()}));
    let mut reopened = Session::default();
    run(&mut reopened, "doc.open", json!({"path": design.to_string_lossy()}));
    std::fs::remove_dir_all(&dir).ok();
    assert_eq!(reopened.doc.manufacture.prints, s.doc.manufacture.prints);

    // A changed print (same part and revision, other contents) gets a plane of its own; the old
    // print's rows stay as they were.
    let mut a = params.clone();
    a["print"]["sha256"] = json!("a".repeat(64));
    let with_sha = run(&mut s, "print.to_model", a);
    assert_eq!(
        (with_sha["plane"].as_u64(), with_sha["changed_print"].as_bool()),
        (Some(plane), Some(false)),
        "the same print, now with its SHA-256: {with_sha}"
    );
    let mut b = params;
    b["print"]["sha256"] = json!("B".repeat(64));
    let changed = run(&mut s, "print.to_model", b);
    assert_eq!(changed["changed_print"], true, "{changed}");
    assert_eq!(changed["plane_name"], "Print 2-99999 Rev B (bbbbbbbb)", "{changed}");
    assert_ne!(changed["plane"].as_u64(), Some(plane), "{changed}");
    assert_eq!(s.doc.manufacture.prints.len(), 2);
    let listed = run(&mut s, "note.list", json!({}));
    assert_eq!(listed["notes"].as_array().unwrap().len(), 10, "{listed}");
}

/// Piece 2: a person OKs rows and each becomes a driven, toleranced dimension that an exported
/// STEP carries as PMI. Accept all takes only confirmed rows; a row outside its limits goes on
/// only by itself, when the person says so; one undo step a call.
#[test]
fn accepted_print_rows_become_toleranced_dimensions_on_the_model() {
    use solidcraft_engine::doc::manufacture_print::ToleranceFrom;
    let mut s = drilled_block();
    let params = json!({
        "callouts": [
            {"number": 1, "page": 1, "kind": "tolerance_note", "place": "title_block", "lines": ["THREE PLACE DECIMAL: .005"], "defaults": [{"places": 3, "tolerance": 0.005}]},
            {"number": 2, "page": 1, "kind": "hole", "count": 2, "value": 0.394, "places": 3, "diameter_sign": true, "thru": true, "lines": ["2X \u{00D8}.394 THRU"]},
            {"number": 3, "page": 1, "kind": "dimension", "value": 1.5752, "places": 4, "deviations": [0.0001, 0.0], "lines": ["1.5752 +.0001 -.0000"]},
            {"number": 4, "page": 1, "kind": "dimension", "value": 2.362, "places": 3, "lines": ["2.362"]},
        ],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99999", "revision": "B"},
        "print": {"file": "2-99999_Rev_B.pdf"},
        "units": "in",
    });
    let put = run(&mut s, "print.to_model", params.clone());
    let plane = put["plane"].as_u64().unwrap();

    // Accept all: F1 (the holes) and F3 (the length); F2 is outside, so not taken.
    let all = run(&mut s, "print.accept", json!({"plane": plane, "confirmed": true}));
    let numbers: Vec<u64> = all["accepted"].as_array().unwrap().iter().map(|r| r["number"].as_u64().unwrap()).collect();
    assert_eq!(numbers, [1, 3], "{all}");
    assert!(all["left"].as_array().unwrap().is_empty(), "{all}");
    let f1 = &all["accepted"][0];
    assert_eq!(f1["tolerance_from"], "title_block", "{all}");
    assert_ne!(f1["plane"].as_u64(), Some(plane), "the holes run along Z: seen end on from the top, on a plane of their own: {all}");
    assert_eq!(all["accepted"][1]["plane"].as_u64(), Some(plane), "the 60 mm length is seen from the front: {all}");
    let top = f1["plane"].as_u64().unwrap();
    let planes = run(&mut s, "annotation.plane.list", json!({}));
    assert!(planes.to_string().contains("Print 2-99999 Rev B top"), "{planes}");

    // The dimensions carry the print's band (title block .005 in) and the 2X. The holes are
    // 10.000 mm on the model (.3937) against .394 on the print, so the print's own limits are
    // written, .389 / .399, never .3937 +/- .005.
    let hole = s.doc.annotations.plane(top).unwrap().sketch.constraints.iter().find(|c| c.id == f1["dimension"].as_str().unwrap()).unwrap().clone();
    assert_eq!(hole.count, Some(2));
    // Its text is placed next to its own hole, clear of the other one (not left to the default).
    assert!(hole.text.is_some(), "{hole:?}");
    match hole.tolerance {
        Some(solidcraft_engine::sketch::DimensionTolerance::Limits { upper, lower }) => {
            assert!((upper - 0.399 * 25.4).abs() < 1e-9 && (lower - 0.389 * 25.4).abs() < 1e-9, "{upper} {lower}");
        }
        other => panic!("{other:?}"),
    }

    // Only F2's note is left; the export carries the two accepted rows and nothing else.
    let listed = run(&mut s, "note.list", json!({}));
    let texts: Vec<&str> = listed["notes"].as_array().unwrap().iter().filter_map(|n| n["text"].as_str()).collect();
    assert_eq!(texts.len(), 1, "{listed}");
    assert!(texts[0].starts_with("F2 "), "{listed}");
    let path = std::env::temp_dir().join(format!("print-accept-{}.step", std::process::id()));
    let exported = run(&mut s, "file.export_step", json!({"path": path.to_string_lossy(), "pmi": true}));
    let _ = std::fs::remove_file(&path);
    assert_eq!(exported["pmi"]["dimensions"].as_u64(), Some(2), "{exported}");

    // F2 with another row: refused (and F1 is already in).
    let both = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}, {"number": 2, "outside_ok": true}]}));
    assert!(both["accepted"].as_array().unwrap().is_empty(), "{both}");
    let why: Vec<&str> = both["left"].as_array().unwrap().iter().filter_map(|r| r["why"].as_str()).collect();
    assert_eq!(why.len(), 2, "{both}");
    assert!(why[0].contains("already accepted") && why[1].contains("by itself"), "{both}");
    // By itself without saying so: refused too.
    let quiet = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 2}]}));
    assert!(quiet["accepted"].as_array().unwrap().is_empty(), "{quiet}");

    // By itself, the person keeping it: both values shown, the print's own limits on it.
    let alone = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 2, "outside_ok": true}]}));
    let f2 = &alone["accepted"][0];
    assert_eq!((f2["number"].as_u64(), f2["tolerance_from"].as_str()), (Some(2), Some("print")), "{alone}");
    assert!((f2["model_mm"].as_f64().unwrap() - 40.0).abs() < 1e-6, "{alone}");
    assert!((f2["print_mm"].as_f64().unwrap() - 1.5752 * 25.4).abs() < 1e-6, "{alone}");
    let record = s.doc.manufacture.prints[0].clone();
    assert!(record.rows.iter().all(|r| r.accepted && r.note.is_none() && r.annotation.is_some()), "{record:?}");
    assert_eq!(record.rows[1].tolerance_from, Some(ToleranceFrom::Print));
    assert!(run(&mut s, "note.list", json!({}))["notes"].as_array().unwrap().is_empty());

    // One undo: F2 is a note again, not accepted.
    run(&mut s, "edit.undo", json!({}));
    let listed = run(&mut s, "note.list", json!({}));
    assert_eq!(listed["notes"].as_array().unwrap().len(), 1, "{listed}");
    assert!(!s.doc.manufacture.prints[0].rows[1].accepted);

    // Putting the print on again keeps what was accepted and puts F2's note back alone.
    let again = run(&mut s, "print.to_model", params);
    let renoted: Vec<u64> = again["notes"].as_array().unwrap().iter().map(|r| r["number"].as_u64().unwrap()).collect();
    assert_eq!(renoted, [2], "{again}");
    assert_eq!(s.doc.manufacture.prints[0].rows.iter().filter(|r| r.accepted).count(), 2);
}

/// Hole positions go on as dimensions too: a hole's centre from a flat face (point to the face's
/// edge line) and the spacing between two holes' centres, both seen end on from the top.
#[test]
fn accepted_hole_positions_become_dimensions_from_the_hole_centres() {
    let mut s = drilled_block();
    let params = json!({
        "callouts": [
            {"number": 1, "page": 1, "kind": "tolerance_note", "place": "title_block", "lines": ["THREE PLACE DECIMAL: .005"], "defaults": [{"places": 3, "tolerance": 0.005}]},
            // The first hole 15 mm (.591 in) from the left face.
            {"number": 2, "page": 1, "kind": "dimension", "value": 0.591, "places": 3, "lines": [".591"]},
            // The two holes 30 mm (1.181 in) apart (also the blind hole from the left face).
            {"number": 3, "page": 1, "kind": "dimension", "value": 1.181, "places": 3, "lines": ["1.181"]},
        ],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99998", "revision": "A"},
        "print": {"file": "2-99998_Rev_A.pdf"},
        "units": "in",
    });
    let put = run(&mut s, "print.to_model", params);
    let plane = put["plane"].as_u64().unwrap();
    let rows = s.doc.manufacture.prints[0].rows.clone();
    let candidates = |n: u32| rows.iter().find(|r| r.number == n).and_then(|r| r.size.clone()).unwrap().candidates;
    assert_eq!(candidates(1)[0].what, "hole_to_face", "{:?}", candidates(1));
    let spacing = candidates(2).iter().position(|c| c.what == "hole_spacing").unwrap_or_else(|| panic!("{:?}", candidates(2)));
    let to_face = candidates(2).iter().position(|c| c.what == "hole_to_face").unwrap_or_else(|| panic!("{:?}", candidates(2)));

    let measured = |s: &Session, plane: u64, id: &Value| {
        let c = s.doc.annotations.plane(plane).unwrap().sketch.constraints.iter().find(|c| c.id == id.as_str().unwrap()).unwrap().clone();
        (serde_json::to_value(&c).unwrap()["value"].as_f64().unwrap(), c.tolerance.is_some())
    };

    // Rows are numbered by the drawing callouts: F1 the .591, F2 the 1.181.
    let one = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}]}));
    let f2 = &one["accepted"][0];
    assert_eq!(f2["number"], 1, "{one}");
    let top = f2["plane"].as_u64().unwrap();
    assert_ne!(top, plane, "the holes run along Z: seen end on from the top: {one}");
    let (value, toleranced) = measured(&s, top, &f2["dimension"]);
    assert!((value - 15.0).abs() < 1e-6 && toleranced, "{value}");

    let two = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 2, "pick": spacing}]}));
    let f3 = &two["accepted"][0];
    assert_eq!(f3["plane"].as_u64(), Some(top), "{two}");
    let (value, toleranced) = measured(&s, top, &f3["dimension"]);
    assert!((value - 30.0).abs() < 1e-6 && toleranced, "{value}");

    // The blind hole runs along Y: its 30 mm from the left face is seen from the front.
    run(&mut s, "edit.undo", json!({}));
    let front = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 2, "pick": to_face}]}));
    assert_eq!(front["accepted"][0]["plane"].as_u64(), Some(plane), "{front}");
    let (value, _) = measured(&s, plane, &front["accepted"][0]["dimension"]);
    assert!((value - 30.0).abs() < 1e-6, "{value}");

    let path = std::env::temp_dir().join(format!("print-accept-holes-{}.step", std::process::id()));
    let exported = run(&mut s, "file.export_step", json!({"path": path.to_string_lossy(), "pmi": true}));
    let _ = std::fs::remove_file(&path);
    assert_eq!(exported["pmi"]["dimensions"].as_u64(), Some(2), "{exported}");
}

/// On a round part, a hole's centre from the part's axis and the bolt circle the holes sit on go
/// on too: centre to centre from the axis, and the bolt circle as the distance between two holes
/// straight across it (no 2X on it: the count is the holes').
#[test]
fn a_round_parts_hole_from_its_axis_and_bolt_circle_are_accepted() {
    let mut s = Session::default();
    run(&mut s, "solid.cylinder", json!({"radius": 40, "height": 10, "base": [0, 0, 0], "axis": [0, 0, 1]}));
    for x in [-30.0, 30.0] {
        run(&mut s, "solid.cylinder", json!({"radius": 3, "height": 10, "base": [x, 0, 0], "axis": [0, 0, 1], "operation": "cut"}));
    }
    let params = json!({
        "callouts": [
            {"number": 1, "page": 1, "kind": "tolerance_note", "place": "title_block", "lines": ["TWO PLACE DECIMAL: .13"], "defaults": [{"places": 2, "tolerance": 0.13}]},
            {"number": 2, "page": 1, "kind": "dimension", "value": 30.0, "places": 2, "lines": ["30.00"]},
            {"number": 3, "page": 1, "kind": "dimension", "value": 60.0, "places": 2, "diameter_sign": true, "lines": ["\u{00D8}60.00 B.C."]},
        ],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99997", "revision": "A"},
        "print": {"file": "2-99997_Rev_A.pdf"},
        "units": "mm",
    });
    let put = run(&mut s, "print.to_model", params);
    let plane = put["plane"].as_u64().unwrap();
    let rows = s.doc.manufacture.prints[0].rows.clone();
    let first = |n: u32| rows.iter().find(|r| r.number == n).and_then(|r| r.size.clone()).unwrap().candidates[0].what.clone();
    assert_eq!((first(1).as_str(), first(2).as_str()), ("hole_from_axis", "bolt_circle"));

    let all = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}, {"number": 2}]}));
    assert!(all["left"].as_array().unwrap().is_empty(), "{all}");
    let top = all["accepted"][0]["plane"].as_u64().unwrap();
    let sketch = s.doc.annotations.plane(top).unwrap().sketch.clone();
    for (k, want) in [(0, 30.0), (1, 60.0)] {
        let c = sketch.constraints.iter().find(|c| c.id == all["accepted"][k]["dimension"].as_str().unwrap()).unwrap();
        let v = serde_json::to_value(c).unwrap();
        assert!((v["value"].as_f64().unwrap() - want).abs() < 1e-6 && c.tolerance.is_some(), "{v}");
        if k == 1 {
            assert_eq!(c.count, None, "{v}");
        }
    }

    let path = std::env::temp_dir().join(format!("print-accept-round-{}.step", std::process::id()));
    let exported = run(&mut s, "file.export_step", json!({"path": path.to_string_lossy(), "pmi": true}));
    let _ = std::fs::remove_file(&path);
    assert_eq!(exported["pmi"]["dimensions"].as_u64(), Some(2), "{exported}");
}

/// Two bolt circles of one size: the first was taken without a word. One of its own, or both called
/// out, goes on by itself.
#[test]
fn a_bolt_circle_the_part_has_twice_waits_for_a_person() {
    let bosses = |centers: &[f64]| {
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 200, "width": 80, "height": 10, "corner": [-50, -40, 0]}));
        for x in centers {
            let up =
                |radius: f64, base: [f64; 3], op: &str| json!({"radius": radius, "height": 20, "base": base, "axis": [0, 0, 1], "operation": op});
            run(&mut s, "solid.cylinder", up(10.0, [*x, 0.0, 0.0], "join"));
            for (dx, dy) in [(-30.0, 0.0), (30.0, 0.0), (0.0, 30.0)] {
                run(&mut s, "solid.cylinder", up(3.0, [x + dx, dy, 0.0], "cut"));
            }
        }
        s
    };
    let asked = |count: u32| {
        json!([{"number": 1, "page": 1, "kind": "dimension", "value": 60.0, "places": 2, "count": count, "diameter_sign": true,
        "deviations": [0.05, -0.05], "lines": ["\u{00D8}60.00 B.C."]}])
    };
    // Three holes are "3X"; two circles are "2X".
    for (centers, count, waits) in [(vec![0.0], 1, false), (vec![0.0, 100.0], 1, true), (vec![0.0, 100.0], 3, true), (vec![0.0, 100.0], 2, false)] {
        let mut s = bosses(&centers);
        let plane = run(&mut s, "print.to_model", print_of(asked(count), "mm"))["plane"].as_u64().unwrap();
        assert_eq!(s.doc.manufacture.prints[0].rows[0].size.as_ref().unwrap().candidates[0].what, "bolt_circle");
        let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}, {"number": 999}]}));
        if !waits {
            assert!(done["accepted"][0]["one_of"].is_null() && done["accepted"][0]["number"] == json!(1), "{centers:?} {count}X: {done}");
            continue;
        }
        assert!(done["accepted"] == json!([]) && done["left"][0]["why"].as_str().unwrap().contains("in 2 places"), "{centers:?} {count}X: {done}");
        // By itself it goes on, and says it is one of two.
        let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}]}));
        assert_eq!(done["accepted"][0]["one_of"], json!(2), "{count}X: {done}");
    }
}

/// The list a person goes down: every balloon as printed with where it stands, "Leave off" takes
/// a row's note away for good (a rerun leaves it off), and Accept can still take it later.
#[test]
fn the_print_list_shows_every_balloon_and_leave_off_keeps_a_row_off() {
    let mut s = drilled_block();
    let params = json!({
        "callouts": [
            {"number": 1, "page": 1, "kind": "tolerance_note", "place": "title_block", "lines": ["THREE PLACE DECIMAL: .005"], "defaults": [{"places": 3, "tolerance": 0.005}]},
            {"number": 2, "page": 1, "kind": "hole", "count": 2, "value": 0.394, "places": 3, "diameter_sign": true, "thru": true, "lines": ["2X \u{00D8}.394 THRU"]},
            {"number": 3, "page": 1, "kind": "dimension", "value": 1.5752, "places": 4, "deviations": [0.0001, 0.0], "lines": ["1.5752 +.0001 -.0000"]},
            {"number": 4, "page": 1, "kind": "dimension", "value": 2.362, "places": 3, "lines": ["2.362"]},
            {"number": 5, "page": 1, "kind": "note", "lines": ["BREAK ALL EDGES"]},
        ],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99999", "revision": "B"},
        "print": {"file": "2-99999_Rev_B.pdf"},
        "units": "in",
    });
    let plane = run(&mut s, "print.to_model", params.clone())["plane"].as_u64().unwrap();
    let listed = run(&mut s, "print.rows", json!({}));
    let print = &listed["prints"][0];
    assert_eq!(
        (print["plane"].as_u64(), print["name"].as_str(), print["confirmed"].as_u64()),
        (Some(plane), Some("Print 2-99999 Rev B"), Some(2)),
        "{listed}"
    );
    let rows = print["rows"].as_array().unwrap();
    let states: Vec<(u64, &str, &str)> =
        rows.iter().map(|r| (r["number"].as_u64().unwrap(), r["text"].as_str().unwrap(), r["state"].as_str().unwrap())).collect();
    assert_eq!(
        states,
        [(1, "2X \u{00D8}.394 THRU", "waiting"), (2, "1.5752 +.0001 -.0000", "waiting"), (3, "2.362", "waiting"), (4, "BREAK ALL EDGES", "waiting")]
    );
    assert_eq!((rows[1]["status"].as_str(), rows[1]["confirmed"].as_bool()), (Some("outside"), Some(false)), "{listed}");
    assert!((rows[1]["sizes"][0]["model_mm"].as_f64().unwrap() - 40.0).abs() < 1e-6, "{listed}");
    assert!(!rows[1]["sizes"][0]["faces"].as_array().unwrap().is_empty(), "{listed}");

    // Leave off F2: its note goes; a rerun keeps it off; one undo puts it back.
    let off = run(&mut s, "print.leave_off", json!({"plane": plane, "rows": [2, 9]}));
    assert_eq!(off["left_off"], json!([2]), "{off}");
    assert_eq!(off["left"][0]["number"], 9, "{off}");
    let notes = |s: &mut Session| run(s, "note.list", json!({}))["notes"].as_array().unwrap().len();
    assert_eq!(notes(&mut s), 3);
    let params_again = params.clone();
    run(&mut s, "print.to_model", params);
    assert_eq!(notes(&mut s), 3, "a rerun leaves a left-off row off");
    let listed = run(&mut s, "print.rows", json!({"plane": plane}));
    assert_eq!(listed["prints"][0]["rows"][1]["state"], "left_off", "{listed}");
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(notes(&mut s), 4);

    // Accept all, then a left-off row can still be accepted alone.
    run(&mut s, "print.leave_off", json!({"plane": plane, "rows": [2]}));
    let all = run(&mut s, "print.accept", json!({"plane": plane, "confirmed": true}));
    assert_eq!(all["accepted"].as_array().unwrap().len(), 2, "{all}");
    let refused = run(&mut s, "print.leave_off", json!({"plane": plane, "rows": [1]}));
    assert!(refused["left"][0]["why"].as_str().unwrap().contains("already accepted"), "{refused}");
    let back = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 2, "outside_ok": true}]}));
    assert_eq!(back["accepted"][0]["number"], 2, "{back}");
    let listed = run(&mut s, "print.rows", json!({}));
    assert_eq!(listed["prints"][0]["rows"][1]["state"], "accepted", "{listed}");

    // F1's dimension deleted by hand: the row is not on the model and is accepted again.
    let (dplane, dim) = (back["accepted"][0]["plane"].as_u64().unwrap(), back["accepted"][0]["dimension"].as_str().unwrap().to_owned());
    let first = all["accepted"][0].clone();
    let (f1_plane, f1_dim) = (first["plane"].as_u64().unwrap(), first["dimension"].as_str().unwrap().to_owned());
    assert_ne!((dplane, dim.as_str()), (f1_plane, f1_dim.as_str()));
    s.doc_mut().annotations.plane_mut(f1_plane).unwrap().sketch.constraints.retain(|c| c.id != f1_dim);
    let listed = run(&mut s, "print.rows", json!({}));
    let f1 = &listed["prints"][0]["rows"][0];
    assert_eq!(
        (f1["state"].as_str(), f1["why"].as_str()),
        (Some("not_on_model"), Some("it was deleted from the model: accept it again")),
        "{listed}"
    );
    assert!(!f1["confirmed"].as_bool().unwrap(), "{listed}");
    let again = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": first["number"]}]}));
    assert_eq!(again["accepted"].as_array().unwrap().len(), 1, "{again}");
    assert_eq!(run(&mut s, "print.rows", json!({}))["prints"][0]["rows"][0]["state"], "accepted");

    // "Point at face": the note goes onto the face picked, off the column beside the part, and a
    // rerun keeps it there.
    let anchor_of = |s: &mut Session, id: u64| -> Vec<f64> {
        let listed = run(s, "note.list", json!({}));
        let n = listed["notes"].as_array().unwrap().iter().find(|n| n["id"] == id).cloned().unwrap();
        (0..3).map(|i| n["anchor"][i].as_f64().unwrap()).collect()
    };
    let f4_note = s.doc.manufacture.prints[0].rows[3].note.unwrap();
    assert!(anchor_of(&mut s, f4_note)[0] > 60.0, "in the column");
    let body = s.world_state().unwrap().bodies[0].name.clone();
    let pointed = run(&mut s, "print.note_face", json!({"plane": plane, "row": 4, "face": {"body": body, "index": 0}}));
    assert_eq!((pointed["number"].as_u64(), pointed["note"].as_u64()), (Some(4), Some(f4_note)), "{pointed}");
    let on_face = anchor_of(&mut s, f4_note);
    assert!(on_face.iter().zip([60.0, 40.0, 20.0]).all(|(v, hi)| *v >= -1e-6 && *v <= hi + 1e-6), "on the block: {on_face:?}");
    run(&mut s, "print.to_model", params_again.clone());
    let f4_note = s.doc.manufacture.prints[0].rows[3].note.unwrap();
    assert_eq!(anchor_of(&mut s, f4_note), on_face, "a rerun keeps it on its face");
    let bad_face = s.execute("print.note_face", &json!({"plane": plane, "row": 4, "face": {"body": body, "index": 9999}})).unwrap_err();
    assert!(bad_face.to_string().contains("no face"), "{bad_face}");

    // Accept all never turns a row into a note (Vera): it waits, with why.
    let all = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 4}], "confirmed": true}));
    assert!(all["left"][0]["why"].as_str().unwrap().contains("accept it by itself to keep it as an OK'd note"), "{all}");
    assert_eq!(run(&mut s, "print.rows", json!({}))["prints"][0]["rows"][3]["state"], "waiting");

    // The print's note: Accept always goes through, keeping it as its note reworded OK'd (George:
    // "it says accept by hand but wont let me"). Never PMI.
    let note = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 4}]}));
    assert!(note["left"].as_array().unwrap().is_empty(), "{note}");
    let f4 = &note["accepted"][0];
    assert!(f4["kept_as_note"].as_str().unwrap().starts_with("kept as an OK'd note, not a dimension: a note on the print"), "{note}");
    assert_eq!(f4["dimension"], "", "{note}");
    let texts = run(&mut s, "note.list", json!({}));
    assert!(texts["notes"].as_array().unwrap().iter().any(|n| n["text"] == "F4  BREAK ALL EDGES  (OK'd)"), "{texts}");
    let listed = run(&mut s, "print.rows", json!({}));
    let f4 = &listed["prints"][0]["rows"][3];
    assert_eq!((f4["state"].as_str(), f4["kept_as_note"].as_bool()), (Some("accepted"), Some(true)), "{listed}");
    assert_eq!((f4["pointed"]["body"].as_str(), f4["pointed"]["index"].as_u64()), (Some(body.as_str()), Some(0)), "{listed}");
    assert!(listed["prints"][0]["rows"][0]["kept_as_note"].is_null(), "a dimension row is not a note: {listed}");
    let refused = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 4}]}));
    assert!(refused["left"][0]["why"].as_str().unwrap().contains("already accepted"), "{refused}");
    // A rerun keeps it as it is, OK'd.
    run(&mut s, "print.to_model", params_again);
    let texts = run(&mut s, "note.list", json!({}));
    assert!(texts["notes"].as_array().unwrap().iter().any(|n| n["text"] == "F4  BREAK ALL EDGES  (OK'd)"), "{texts}");
}

#[test]
fn a_note_pointed_at_a_face_that_is_gone_goes_back_with_a_warning() {
    let mut s = drilled_block();
    run(&mut s, "solid.box", json!({"length": 7, "width": 7, "height": 7, "corner": [200, 0, 0], "operation": "new", "body_name": "Other"}));
    let params = json!({
        "callouts": [{"number": 1, "page": 1, "kind": "note", "lines": ["HARDEN THIS FACE"]}],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99997", "revision": "A"},
        "print": {"file": "2-99997_Rev_A.pdf"},
        "units": "in",
    });
    let plane = run(&mut s, "print.to_model", params.clone())["plane"].as_u64().unwrap();
    let pointed = run(&mut s, "print.note_face", json!({"plane": plane, "row": 1, "face": {"body": "Other", "index": 0}}));
    assert!(pointed["anchor"][0].as_f64().unwrap() >= 200.0 - 1e-6, "on Other: {pointed}");
    let other = s.doc.features.last().unwrap().id;
    run(&mut s, "timeline.delete", json!({"feature": other}));
    let again = run(&mut s, "print.to_model", params);
    let warning = again["warnings"][0].as_str().unwrap_or_default();
    assert!(warning.starts_with("F1: the face its note was pointed at") && warning.contains("is gone"), "{again}");
    let note = s.doc.manufacture.prints[0].rows[0].note.unwrap();
    let listed = run(&mut s, "note.list", json!({}));
    let at = listed["notes"].as_array().unwrap().iter().find(|n| n["id"] == note).unwrap()["anchor"][0].as_f64().unwrap();
    assert!(at < 200.0, "back in the column beside the block: {listed}");
    assert!(s.doc.manufacture.prints[0].rows[0].pointed.is_none());
}

#[test]
fn an_accept_that_fails_late_leaves_no_dimension_behind() {
    let mut s = Session::default();
    // One 10.000 mm hole and a 60.000 mm length, the print calling .3937 +/-.005 (on the model's
    // size, so written as +/-) and 2.362 (60 mm on the dot).
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20}));
    run(&mut s, "solid.cylinder", json!({"radius": 5, "height": 20, "base": [15, 20, 0], "axis": [0, 0, 1], "operation": "cut"}));
    let params = json!({
        "callouts": [
            {"number": 1, "page": 1, "kind": "hole", "value": 0.3937008, "places": 3, "deviations": [0.005, -0.005], "diameter_sign": true, "thru": true, "lines": ["\u{00D8}.394 THRU"]},
        ],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99998", "revision": "A"},
        "print": {"file": "2-99998_Rev_A.pdf"},
        "units": "in",
    });
    let put = run(&mut s, "print.to_model", params);
    let plane = put["plane"].as_u64().unwrap();
    let planes_before = s.doc.annotations.planes.len();

    // The dimension goes on, then fails: no plane or dimension is left, the STEP has no PMI
    // dimension, and the accept still goes through, as the row's note reworded OK'd.
    solidcraft_engine::cmd::fail_next_accept_after_dimension();
    let failed = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}]}));
    assert!(failed["left"].as_array().unwrap().is_empty(), "{failed}");
    let kept = &failed["accepted"][0];
    assert!(kept["kept_as_note"].as_str().unwrap().contains("did not land"), "{failed}");
    assert_eq!((kept["dimension"].as_str(), kept["plane"].as_u64()), (Some(""), Some(plane)), "{failed}");
    assert_eq!(s.doc.annotations.planes.len(), planes_before, "the top plane made for it is taken away again");
    assert!(s.doc.annotations.planes.iter().all(|p| !p.sketch.constraints.iter().any(|c| c.kind.is_dimension())));
    let record = s.doc.manufacture.prints[0].clone();
    assert!(record.views.is_empty() && record.rows[0].accepted && record.rows[0].note.is_none(), "{record:?}");
    let notes = run(&mut s, "note.list", json!({}));
    assert_eq!(notes["notes"].as_array().unwrap().len(), 1);
    assert!(notes["notes"][0]["text"].as_str().unwrap().ends_with("(OK'd)"), "{notes}");
    let rows = run(&mut s, "print.rows", json!({}));
    assert_eq!(rows["prints"][0]["rows"][0]["state"], "accepted", "{rows}");
    let path = std::env::temp_dir().join(format!("print-accept-late-{}.step", std::process::id()));
    let exported = run(&mut s, "file.export_step", json!({"path": path.to_string_lossy(), "pmi": true}));
    let _ = std::fs::remove_file(&path);
    assert_eq!(exported["pmi"]["dimensions"].as_u64().unwrap_or(0), 0, "{exported}");

    // Undone and asked again, it goes on as a dimension, and a model on the print's size keeps its +/-.
    run(&mut s, "edit.undo", json!({}));
    assert!(!s.doc.manufacture.prints[0].rows[0].accepted);
    let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}]}));
    assert_eq!(done["accepted"].as_array().unwrap().len(), 1, "{done}");
    let top = done["accepted"][0]["plane"].as_u64().unwrap();
    let dim = done["accepted"][0]["dimension"].as_str().unwrap();
    let c = s.doc.annotations.plane(top).unwrap().sketch.constraints.iter().find(|c| c.id == dim).unwrap().clone();
    match c.tolerance {
        Some(solidcraft_engine::sketch::DimensionTolerance::PlusMinus { plus, minus }) => {
            assert!((plus - 0.127).abs() < 1e-9 && (minus - 0.127).abs() < 1e-9, "{plus} {minus}");
        }
        other => panic!("{other:?}"),
    }
}

/// A one-sheet 17 x 11 print with a text layer: each `(x pt, y pt, text)` in 10 pt Helvetica.
fn synthetic_print(lines: &[(f32, f32, &str)]) -> Vec<u8> {
    drawn_print(lines, "")
}

/// The same sheet with line work, in the page's own drawing operators.
fn drawn_print(lines: &[(f32, f32, &str)], drawn: &str) -> Vec<u8> {
    drawn_pages(lines, drawn, 1)
}

/// The same sheet `count` times over.
fn drawn_pages(lines: &[(f32, f32, &str)], drawn: &str, count: i32) -> Vec<u8> {
    use pdf_writer::{Finish, Name, Pdf, Rect, Ref};
    let (catalog, tree, font, content) = (Ref::new(1), Ref::new(2), Ref::new(4), Ref::new(5));
    let pages: Vec<Ref> = (0..count).map(|k| Ref::new(6 + k)).collect();
    let mut doc = Pdf::new();
    doc.catalog(catalog).pages(tree);
    doc.pages(tree).kids(pages.iter().copied()).count(count);
    for page in pages {
        let mut p = doc.page(page);
        p.media_box(Rect::new(0.0, 0.0, 1224.0, 792.0)).parent(tree).contents(content);
        p.resources().fonts().pair(Name(b"F1"), font);
        p.finish();
    }
    let mut f = doc.type1_font(font);
    f.base_font(Name(b"Helvetica")).encoding_predefined(Name(b"WinAnsiEncoding"));
    f.first_char(32);
    f.widths(vec![500.0; 224]);
    f.finish();
    let text: String = lines.iter().map(|(x, y, t)| format!("BT /F1 10 Tf {x} {y} Td ({t}) Tj ET ")).collect();
    doc.stream(content, format!("{drawn}{text}").as_bytes());
    doc.finish()
}

/// Points a millimetre on a sheet at 1:1.
const PT: f64 = 72.0 / 25.4;

/// A circle as four curves, the way a CAD program writes one.
fn circle([x, y]: [f64; 2], r: f64) -> String {
    let k = 0.5523 * r;
    let (l, r2, b, t) = (x - r, x + r, y - r, y + r);
    format!(
        "{r2} {y} m {r2} {} {} {t} {x} {t} c {} {t} {l} {} {l} {y} c {l} {} {} {b} {x} {b} c {} {b} {r2} {} {r2} {y} c S ",
        y + k,
        x + k,
        x - k,
        y + k,
        y - k,
        x - k,
        x + k,
        y - k
    )
}

/// A 17 x 11 print of [`drilled_block`] at 1:1: its top view with the bottom left corner at
/// (300, 450) pt and its front view at (300, 250) pt, each with a size beside it.
fn block_print() -> Vec<u8> {
    block_pages(1, "")
}

/// [`block_print`] `count` pages long, with `more` drawn on each.
fn block_pages(count: i32, more: &str) -> Vec<u8> {
    block_pages_with(count, more, &[])
}

/// [`block_pages`] with `words` as well.
fn block_pages_with(count: i32, more: &str, words: &[(f32, f32, &str)]) -> Vec<u8> {
    let (w, d, h) = (60.0 * PT, 40.0 * PT, 20.0 * PT);
    let mut drawn = format!("1 w 300 450 {w} {d} re S 300 250 {w} {h} re S ");
    for x in [15.0, 45.0] {
        drawn += &circle([300.0 + x * PT, 450.0 + 20.0 * PT], 5.0 * PT);
    }
    drawn += &circle([300.0 + 30.0 * PT, 250.0 + 10.0 * PT], 3.0 * PT);
    // The overall length's extension and dimension lines under the top view.
    drawn += &format!("0.5 w 300 445 m 300 410 l S {0} 445 m {0} 410 l S 300 418 m {0} 418 l S ", 300.0 + w);
    // And the height's, right of the front view.
    let (right, top) = (300.0 + w, 250.0 + h);
    drawn += &format!("{0} 250 m {1} 250 l S {0} {top} m {1} {top} l S {2} 250 m {2} {top} l S ", right + 5.0, right + 24.0, right + 18.0);
    drawn_pages(&[&[(370.0, 405.0, "2.362"), (490.0, 272.0, ".787")], words].concat(), &format!("{drawn}{more}"), count)
}

/// The print's outside views are laid over the part (George, 2026-12-22) on the sides they show,
/// at true size; they slide off and back, hide, move with the part and come off again, and the
/// list's callouts are found on them.
#[test]
fn a_prints_views_are_laid_on_the_sides_of_the_part_they_show() {
    let mut s = drilled_block();
    let folder = tempfile::tempdir().unwrap();
    let print = folder.path().join("2-99997_Rev_C.pdf");
    std::fs::write(&print, block_print()).unwrap();
    let pdf = print.to_string_lossy().to_string();
    let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
    let canvases = s.doc.canvases.len();
    let laid = run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
    let sides: Vec<&str> = laid["views"].as_array().unwrap().iter().map(|v| v["side"].as_str().unwrap()).collect();
    assert!(sides.len() == 2 && sides.contains(&"top") && sides.contains(&"front"), "{laid}");
    for v in laid["views"].as_array().unwrap() {
        assert!((v["scale"].as_f64().unwrap() - 1.0).abs() < 2e-3, "{laid}");
        assert_eq!(v["shown"], true, "{laid}");
    }

    // Each callout lies on its view's side, where the sheet has it beside the part.
    let place = |s: &mut Session, text: &str| {
        let number = s.doc.manufacture.prints[0].rows.iter().find(|r| r.text.contains(text)).unwrap().number;
        let rows = run(s, "print.laid_rows", json!({"plane": plane}));
        let row = rows["rows"].as_array().unwrap().iter().find(|r| r["number"] == number).cloned();
        let row = row.unwrap_or_else(|| panic!("{text} is on no view: {rows}"));
        let c: [[f64; 3]; 4] = serde_json::from_value(row["corners"].clone()).unwrap();
        [0, 1, 2].map(|k| c.iter().map(|p| p[k]).sum::<f64>() / 4.0)
    };
    let length = place(&mut s, "2.362");
    assert!((15.0..45.0).contains(&length[0]) && (-18.0..-10.0).contains(&length[1]), "{length:?}");
    assert!((20.0..20.1).contains(&length[2]), "on the top face: {length:?}");
    let height = place(&mut s, ".787");
    assert!(height[0] > 62.0 && (5.0..15.0).contains(&height[2]), "{height:?}");
    assert!((-0.1..0.0).contains(&height[1]), "on the front face: {height:?}");

    // Slid out along each view's own side, and one hidden.
    run(&mut s, "print.edit_views", json!({"plane": plane, "stand_off_mm": 25.0}));
    assert!((place(&mut s, "2.362")[2] - length[2] - 25.0).abs() < 1e-6);
    assert!((place(&mut s, ".787")[1] - height[1] + 25.0).abs() < 1e-6);
    let top = laid["views"].as_array().unwrap().iter().find(|v| v["side"] == "top").unwrap()["canvas"].as_u64().unwrap();
    run(&mut s, "print.edit_views", json!({"plane": plane, "canvases": [top], "visible": false}));
    assert_eq!(s.doc.canvases.iter().filter(|c| c.visible).count(), canvases + 1);
    for bad in [json!({"plane": plane, "canvases": [999_999]}), json!({"plane": plane, "stand_off_mm": -1.0}), json!({"plane": 77})] {
        assert!(s.execute("print.edit_views", &bad).is_err(), "{bad}");
    }

    // Laid again: the old pictures go, and the views stand where they stood. One undo step.
    let again = run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
    assert_eq!(again["replaced"], 2, "{again}");
    assert!((place(&mut s, "2.362")[2] - length[2] - 25.0).abs() < 1e-6);
    assert_eq!(s.doc.canvases.len(), canvases + 2);
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc.canvases.iter().any(|c| c.id.number() == Some(top)), "undone in one step");

    // Another print is refused, by what to do about it.
    let other = folder.path().join("other.pdf");
    std::fs::write(&other, synthetic_print(&[(600.0, 300.0, "2.362")])).unwrap();
    let e = s.execute("print.lay_views", &json!({"plane": plane, "pdf": other.to_string_lossy()})).unwrap_err().to_string();
    assert!(e.contains("not the print the list was read from"), "{e}");

    let off = run(&mut s, "print.edit_views", json!({"plane": plane, "remove": true}));
    assert_eq!(off["removed"], 2, "{off}");
    assert_eq!(s.doc.canvases.len(), canvases);
    assert!(s.doc.manufacture.prints[0].laid.is_empty());
}

/// A matched callout goes on the face it is for, at its own depth where the part steps down, and on
/// the far side too (George, 2026-12-24); the rest of the view keeps the strips its texts cover.
#[test]
fn a_matched_callout_goes_on_the_face_it_is_for() {
    let mut s = drilled_block();
    // The right end 8 mm lower, so the right hole opens at z = 12.
    run(&mut s, "solid.box", json!({"length": 20, "width": 40, "height": 8, "corner": [40, 0, 12], "operation": "cut"}));
    let folder = tempfile::tempdir().unwrap();
    let print = folder.path().join("2-99996_Rev_A.pdf");
    let (x, y, front) = (300.0 + 40.0 * PT, 450.0, 250.0);
    let (end, step) = (300.0 + 60.0 * PT, front + 12.0 * PT);
    let mut lines = format!("1 w {x} {y} m {x} {0} l S {x} {1} m {x} {step} l {end} {step} l S ", y + 40.0 * PT, front + 20.0 * PT);
    // The hole's leader, and the lines of the .787.
    let (hole, across, out) = (300.0 + 45.0 * PT, y + 20.0 * PT, end + 30.0);
    lines += &format!("0.5 w {0} {1} m 480 548 l 488 548 l S ", hole + 3.6 * PT, across + 3.6 * PT);
    lines +=
        &format!("{0} {y} m {out} {y} l S {1} {across} m {out} {across} l S {2} {y} m {2} {across} l S ", end + 4.0, hole + 6.0 * PT, end + 24.0);
    // The hole's .787 up from the front edge; the step is .787 long too.
    let up = (end as f32 + 24.0, y as f32 + 8.0 * PT as f32, ".787");
    let words = [(490.0, 545.0, "\u{d8}.394 THRU"), (320.0, 585.0, "BREAK EDGES"), up];
    std::fs::write(&print, block_pages_with(1, &lines, &words)).unwrap();
    let pdf = print.to_string_lossy().to_string();
    let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
    run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
    let places = |s: &mut Session, text: &str| -> Vec<Value> {
        let row = s.doc.manufacture.prints[0].rows.iter().find(|r| r.text.contains(text)).unwrap_or_else(|| panic!("no {text}")).clone();
        let rows = run(s, "print.laid_rows", json!({"plane": plane}));
        let laid = rows["rows"].as_array().unwrap().iter().find(|r| r["number"] == row.number).unwrap_or_else(|| panic!("{text} not laid: {row:?}"));
        laid["on_faces"].as_array().cloned().unwrap_or_default()
    };
    let depth = |place: &Value| place["middle"][2].as_f64().unwrap();
    let hole = places(&mut s, ".394");
    assert_eq!(hole.len(), 2, "both ends of a hole through: {hole:?}");
    assert!((depth(&hole[0]) - 12.0).abs() < 1e-6 && depth(&hole[1]).abs() < 1e-6, "{hole:?}");
    // The far side reads from there: across the other way.
    assert_eq!((hole[0]["right"][0].as_f64(), hole[1]["right"][0].as_f64()), (Some(1.0), Some(-1.0)), "{hole:?}");
    // Seen by its own rim, just off the face.
    let seen: Vec<Vec<[f64; 3]>> = serde_json::from_value(hole[0]["seen"].clone()).unwrap();
    assert!(seen[0].iter().all(|p| ((p[0] - 45.0).hypot(p[1] - 20.0) - 5.0).abs() < 1e-6 && (12.0..12.1).contains(&p[2])), "{seen:?}");
    // The length is between the two ends, level with the higher one.
    let length = places(&mut s, "2.362");
    assert_eq!(length.len(), 2, "{length:?}");
    assert!((depth(&length[0]) - 20.0).abs() < 1e-6 && depth(&length[1]).abs() < 1e-6, "{length:?}");
    let tips: Vec<[[f64; 3]; 2]> = serde_json::from_value(length[0]["arrows"].clone()).unwrap();
    let (a, b) = (tips[0][0][0], tips[1][0][0]);
    assert!(a.min(b).abs() < 1e-6 && (a.max(b) - 60.0).abs() < 1e-6, "{tips:?}");
    // One size the part has more than once is the one its callout stands at.
    let up = places(&mut s, ".787");
    let tips: Vec<[[f64; 3]; 2]> = serde_json::from_value(up[0]["arrows"].clone()).unwrap();
    let (a, b) = (tips[0][0][1], tips[1][0][1]);
    assert!(a.min(b).abs() < 1e-6 && (a.max(b) - 20.0).abs() < 1e-6 && (tips[0][0][0] - tips[1][0][0]).abs() < 1e-6, "{tips:?}");
    // Measured by a person off the step's two ends, it is on the step, wherever its callout stands.
    let (name, ends) = {
        let st = s.world_state().unwrap();
        let b = &st.bodies[0];
        // The two faces that look along x, by an edge of each.
        let end = |x: f64| {
            let topology = b.body.topology();
            let on = |e: u32| b.body.edge_curve(e as usize).and_then(|c| c.point(c.interval()[0])).is_some_and(|p| (p.x - x).abs() < 1e-6);
            let flat = |k: &usize| matches!(solidcraft_kernel::face_surface(&b.body, *k), Some(solidcraft_kernel::FaceSurface::Plane { normal, .. }) if { let n: solidcraft_kernel::api::record::Vec3 = normal.into(); n.x > 0.999 });
            let at = |k: &usize| flat(k) && topology.face_edge_loops(*k).is_some_and(|l| l.iter().flatten().all(|(e, _)| on(*e)));
            (0..b.body.face_count()).find(at).unwrap()
        };
        (b.name.clone(), [end(40.0), end(60.0)])
    };
    let row = s.doc.manufacture.prints[0].rows.iter().find(|r| r.text.contains(".787")).unwrap().number;
    run(&mut s, "print.measure_faces", json!({"plane": plane, "row": row, "faces": ends.map(|k| json!({"body": name, "index": k}))}));
    let step = places(&mut s, ".787");
    let tips: Vec<[[f64; 3]; 2]> = serde_json::from_value(step[0]["arrows"].clone()).unwrap();
    let (a, b) = (tips[0][0][0], tips[1][0][0]);
    assert!((a.min(b) - 40.0).abs() < 1e-6 && (a.max(b) - 60.0).abs() < 1e-6, "{tips:?}");

    // A hole called out in two places has its other ends too, for whoever turns the part over.
    let two = s.doc.manufacture.prints[0].rows.iter().find(|r| r.text.contains(".394")).unwrap().number;
    let far = |s: &mut Session| {
        let rows = run(s, "print.laid_rows", json!({"plane": plane}));
        rows["rows"].as_array().unwrap().iter().find(|r| r["number"] == two).unwrap()["far_ends"].clone()
    };
    let rows = run(&mut s, "print.laid_rows", json!({"plane": plane}));
    let hole = rows["rows"].as_array().unwrap().iter().find(|r| r["number"] == two).unwrap();
    assert!(hole["faces"].as_array().is_some_and(|f| !f.is_empty()), "the faces it is for: {hole}");
    assert_eq!(far(&mut s), Value::Null, "one place has no sub-numbers");
    {
        let places = |x: f64, sub: u32, top: f64| {
            let st = s.world_state().unwrap();
            let b = &st.bodies[0];
            let wall = |k: &usize| matches!(solidcraft_kernel::face_surface(&b.body, *k), Some(solidcraft_kernel::FaceSurface::Cylinder { origin, axis, .. }) if { let n: solidcraft_kernel::api::record::Vec3 = axis.into(); n.z.abs() > 0.999 && (origin.x - x).abs() < 1e-6 });
            let faces: Vec<Value> = (0..b.body.face_count()).filter(wall).map(|k| json!({"body": b.name, "index": k})).collect();
            serde_json::from_value(json!({"sub": sub, "at": [x, 20.0, top], "out": [0.0, 0.0, 1.0], "faces": faces})).unwrap()
        };
        let places = vec![places(15.0, 1, 20.0), places(45.0, 2, 12.0)];
        let manufacture = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
        manufacture.prints[0].rows.iter_mut().find(|r| r.number == two).unwrap().places = places;
    }
    assert_eq!(far(&mut s), json!([{"sub": 1, "at": [15.0, 20.0, 0.0]}, {"sub": 2, "at": [45.0, 20.0, 0.0]}]));

    let laid = s.doc.manufacture.prints[0].laid.iter().find(|v| v.side == "top").unwrap();
    let texts = laid.texts.as_ref().unwrap();
    assert!(texts.iter().any(|t| t.number.is_some()) && texts.iter().all(|t| !t.strips.is_empty()), "{texts:?}");
    // With the print's lines on, its picture shows them all and nothing is drawn twice.
    run(&mut s, "print.edit_views", json!({"plane": plane, "print_lines": true}));
    assert!(places(&mut s, ".394").is_empty());
    run(&mut s, "print.edit_views", json!({"plane": plane, "print_lines": false, "stand_off_mm": 25.0}));
    let off = places(&mut s, ".394");
    assert!((depth(&off[0]) - 37.0).abs() < 1e-6 && (depth(&off[1]) + 25.0).abs() < 1e-6, "{off:?}");
}

/// Two equal holes and a callout midway with no leader: nothing tells which it is for, so it stays on
/// the sheet; one that says it is for both goes on one of them.
#[test]
fn a_hole_size_midway_between_two_goes_on_neither_unless_it_is_for_both() {
    for (text, ends) in [("\u{d8}.394", 0), ("2X \u{d8}.394", 2), ("\u{d8}.394 TYP", 2)] {
        let mut s = drilled_block();
        let folder = tempfile::tempdir().unwrap();
        let print = folder.path().join("2-99995_Rev_A.pdf");
        // Its middle over x = 30, the holes at 15 and 45.
        let left = 300.0 + 30.0 * PT as f32 - 2.75 * text.chars().count() as f32;
        std::fs::write(&print, block_pages_with(1, "", &[(left, 450.0 + 28.0 * PT as f32, text)])).unwrap();
        let pdf = print.to_string_lossy().to_string();
        let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
        run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
        let row = s.doc.manufacture.prints[0].rows.iter().find(|r| r.text.contains(".394")).unwrap().clone();
        assert!(row.size.as_ref().is_some_and(|z| z.status == "matched"), "{row:?}");
        let rows = run(&mut s, "print.laid_rows", json!({"plane": plane}));
        let laid = rows["rows"].as_array().unwrap().iter().find(|r| r["number"] == row.number).unwrap();
        assert_eq!(laid["on_faces"].as_array().map_or(0, Vec::len), ends, "{text}: {laid}");
    }
}

/// One size in two spots on the part: Accept puts the dimension on the spot the print's callout
/// stands at, also when a person picked the size; with the print not laid on the part there is
/// nothing to tell by, and it goes on one of them.
#[test]
fn accept_puts_a_size_in_two_spots_where_the_print_points() {
    use solidcraft_sketch::CurveKind;
    // The curves on the print's planes: plane, id, and how far left and right they reach.
    let curves = |s: &Session| -> Vec<(u64, String, f64, f64)> {
        let across = |sk: &solidcraft_sketch::Sketch, kind: &CurveKind| match kind {
            CurveKind::Line { a, b } => (sk.points[*a].pos.x.min(sk.points[*b].pos.x), sk.points[*a].pos.x.max(sk.points[*b].pos.x)),
            CurveKind::Circle { c, r } => (sk.points[*c].pos.x - r, sk.points[*c].pos.x + r),
            other => panic!("{other:?}"),
        };
        let on = |pl: &solidcraft_doc::annotations::AnnotationPlane| -> Vec<(u64, String, f64, f64)> {
            let reach = |c: &solidcraft_sketch::Curve| across(&pl.sketch, &c.kind);
            pl.sketch.curves.iter().map(|c| (pl.id, c.id.clone(), reach(c).0, reach(c).1)).collect()
        };
        s.doc.annotations.planes.iter().flat_map(on).collect()
    };
    // Two slots 20 mm wide across the block, and two holes of one size.
    let (slots, holes) = ([[10.0, 30.0], [62.0, 82.0]], [46.0, 92.0]);
    for (spot, laid) in [(0, true), (1, true), (0, false)] {
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 100, "width": 40, "height": 15}));
        for [from, _] in slots {
            run(&mut s, "solid.box", json!({"length": 20, "width": 40, "height": 5, "corner": [from, 0, 10], "operation": "cut"}));
        }
        for x in holes {
            run(&mut s, "solid.cylinder", json!({"radius": 3, "height": 15, "base": [x, 14, 0], "axis": [0, 0, 1], "operation": "cut"}));
        }
        let (x, top, front) = (|v: f64| 300.0 + v * PT, 450.0, 250.0);
        let mut drawn = format!("1 w {} {top} {} {} re S ", x(0.0), 100.0 * PT, 40.0 * PT);
        drawn += &format!("{} {front} m {} {front} l ", x(0.0), x(100.0));
        for (at, up) in [
            (100.0, 15.0),
            (82.0, 15.0),
            (82.0, 10.0),
            (62.0, 10.0),
            (62.0, 15.0),
            (30.0, 15.0),
            (30.0, 10.0),
            (10.0, 10.0),
            (10.0, 15.0),
            (0.0, 15.0),
        ] {
            drawn += &format!("{} {} l ", x(at), front + up * PT);
        }
        drawn += "h S ";
        for at in slots.concat() {
            drawn += &format!("{0} {top} m {0} {1} l S ", x(at), top + 40.0 * PT);
        }
        for at in holes {
            drawn += &circle([x(at), top + 14.0 * PT], 3.0 * PT);
        }
        // The hole's size stands over the other hole, with a leader back to its own.
        let (side, words_at, elbow) = if spot == 0 { (1.0, x(84.0), x(84.0) - 4.0) } else { (-1.0, x(38.0), x(38.0) + 58.0) };
        let on_rim = 3.0 * std::f64::consts::FRAC_1_SQRT_2;
        drawn += &format!("0.5 w {} {} m {elbow} 579 l S ", x(holes[spot] + side * on_rim), top + (14.0 + on_rim) * PT);
        // The slot's width over the front view, between its own two sides, and the hole's size by it.
        let [from, to] = slots[spot];
        let line = front + 15.0 * PT + 20.0;
        for at in [from, to] {
            drawn += &format!("0.5 w {0} {1} m {0} {2} l S ", x(at), line - 16.0, line + 4.0);
        }
        drawn += &format!("{} {line} m {} {line} l S ", x(from), x(to));
        let words = [(x(from) as f32 + 18.0, line as f32 + 5.0, ".787"), (words_at as f32, 575.0, "\u{d8}.236 THRU")];
        let folder = tempfile::tempdir().unwrap();
        let print = folder.path().join("2-99995_Rev_A.pdf");
        std::fs::write(&print, drawn_print(&words, &drawn)).unwrap();
        let pdf = print.to_string_lossy().to_string();
        let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
        if laid {
            let laid = run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
            assert_eq!(laid["views"].as_array().unwrap().len(), 2, "{laid}");
        }
        for (text, spots) in [(".787", slots), (".236", holes.map(|x| [x - 3.0, x + 3.0]))] {
            let row = s.doc.manufacture.prints[0].rows.iter().find(|r| r.text.contains(text)).unwrap().clone();
            assert_eq!(row.size.as_ref().unwrap().status, "matched", "{row:?}");
            let before = curves(&s);
            let mut ask = json!({"number": row.number, "plus_mm": 0.127, "minus_mm": 0.127});
            if !laid {
                // With another row, as "Accept all" does it, it is left with its why.
                let two = run(&mut s, "print.accept", json!({"plane": plane, "rows": [&ask, {"number": 999}]}));
                assert!(two["accepted"] == json!([]) && two["left"][0]["why"].as_str().unwrap().contains("in 2 places"), "{two}");
            }
            if spot == 1 {
                ask["pick"] = json!(0);
            }
            let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [ask]}));
            let put = &done["accepted"][0];
            assert!(put["kept_as_note"].is_null() && done["left"] == json!([]), "{done}");
            // The hole's stands at the top of the part, not at the far end of the hole.
            let on = s.doc.annotations.plane(put["plane"].as_u64().unwrap()).unwrap().on.clone();
            let solidcraft_doc::annotations::PlaneSource::Plane { plane: solidcraft_doc::PlaneRef::Custom { plane: on } } = on else {
                panic!("{on:?}")
            };
            assert!(text != ".236" || (on.origin.z - 15.0).abs() < 1e-6, "{on:?}");
            // What it was put between: the edges projected for it, from the leftmost to the rightmost.
            let ends = curves(&s).into_iter().filter(|c| !before.contains(c)).fold([f64::MAX, f64::MIN], |e, c| [e[0].min(c.2), e[1].max(c.3)]);
            let at = |w: [f64; 2]| (ends[0] - w[0]).abs() < 1e-6 && (ends[1] - w[1]).abs() < 1e-6;
            let put_right = if laid { at(spots[spot]) } else { spots.into_iter().any(at) };
            assert!(put_right, "spot {spot}, laid {laid}: {text} at {ends:?}: {put} {row:?}");
            // Not told where, it says so, in the reply and on the row.
            let said = if laid { serde_json::Value::Null } else { json!(2) };
            let rows = run(&mut s, "print.rows", json!({"plane": plane}));
            let row = rows["prints"][0]["rows"].as_array().unwrap().iter().find(|r| r["number"] == json!(row.number)).unwrap().clone();
            assert!(put["one_of"] == said && row["one_of"] == said, "laid {laid}: {text}: {put} {row}");
        }
    }
}

/// The print's own lines tell which place a size is: one of seven slots alike, a depth from the top
/// and not the same depth further in, a hole halfway along from the end it is measured from, and a
/// size that is the same across and up the way it is drawn. One with no line of its own is left, with
/// its why, and Accept all doesn't take it again.
#[test]
fn a_size_in_several_places_is_only_accepted_where_its_own_lines_end() {
    const IN: f64 = 25.4;
    const SLOTS: [f64; 7] = [0.65, 1.0, 1.35, 2.3, 2.65, 3.0, 3.35];
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 4.0 * IN, "width": 1.8 * IN, "height": 1.5 * IN}));
    // The last slot is twice as deep: the same depth again under the first.
    let depth = |x: f64| if x > 3.3 { 0.6 } else { 0.3 };
    for x in SLOTS {
        let d = depth(x);
        let corner = [x * IN, 0.0, (1.5 - d) * IN];
        run(&mut s, "solid.box", json!({"length": 0.25 * IN, "width": 1.8 * IN, "height": d * IN, "corner": corner, "operation": "cut"}));
    }
    // One hole halfway along; one as far from the end as from the front.
    let holes = [([2.0, 1.0], 0.125), ([0.5, 0.5], 0.1)];
    for ([x, y], r) in holes {
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": r * IN, "height": 1.5 * IN, "base": [x * IN, y * IN, 0.0], "axis": [0, 0, 1], "operation": "cut"}),
        );
    }
    // The front view under the top view, at 1:1.
    let (x, y, z) = (|v: f64| 200.0 + v * 72.0, |v: f64| 420.0 + v * 72.0, |v: f64| 200.0 + v * 72.0);
    let mut drawn = format!("1 w {} {} {} {} re S {} {} m ", x(0.0), y(0.0), 4.0 * 72.0, 1.8 * 72.0, x(0.0), z(0.0));
    for from in SLOTS {
        let floor = z(1.5 - depth(from));
        for (at, up) in [(from, z(1.5)), (from, floor), (from + 0.25, floor), (from + 0.25, z(1.5))] {
            if at < SLOTS[0] + 0.01 && up > floor {
                drawn += &format!("{} {up} l ", x(0.0));
            }
            drawn += &format!("{} {up} l ", x(at));
        }
    }
    drawn += &format!("{0} {1} l {0} {2} l h S ", x(4.0), z(1.5), z(0.0));
    let line = |a: [f64; 2], b: [f64; 2]| format!("0.5 w {} {} m {} {} l S ", a[0], a[1], b[0], b[1]);
    for at in SLOTS.into_iter().flat_map(|x| [x, x + 0.25]) {
        drawn += &line([x(at), y(0.0)], [x(at), y(1.8)]);
    }
    for ([cx, cy], r) in holes {
        drawn += &circle([x(cx), y(cy)], r * 72.0);
    }
    // The fifth slot's width, its number over an unbroken line.
    let over = z(1.5) + 24.0;
    for at in [2.65, 2.9] {
        drawn += &line([x(at), z(1.5) + 4.0], [x(at), over + 4.0]);
    }
    drawn += &line([x(2.65), over], [x(2.9), over]);
    // The slots' depth from the top, its number beside the line.
    let beside = x(4.0) + 30.0;
    for up in [1.5, 1.2] {
        drawn += &line([x(4.0) + 4.0, z(up)], [beside + 4.0, z(up)]);
    }
    drawn += &line([beside, z(1.5)], [beside, z(1.2)]);
    // The hole halfway along, from the right end.
    let under = y(0.0) - 24.0;
    drawn += &line([x(2.0), y(1.0)], [x(2.0), under - 4.0]);
    drawn += &line([x(4.0), y(0.0) - 4.0], [x(4.0), under - 4.0]);
    drawn += &line([x(2.0), under], [x(3.0) - 14.0, under]);
    drawn += &line([x(3.0) + 14.0, under], [x(4.0), under]);
    // The other hole up from the front.
    let left = x(0.0) - 34.0;
    drawn += &line([x(0.0) - 4.0, y(0.0)], [left - 4.0, y(0.0)]);
    drawn += &line([x(0.5), y(0.5)], [left - 4.0, y(0.5)]);
    drawn += &line([left, y(0.0)], [left, y(0.25) - 8.0]);
    drawn += &line([left, y(0.25) + 8.0], [left, y(0.5)]);
    let words = [
        (x(2.775) - 10.0, over + 4.0, ".250"),
        (beside + 6.0, z(1.35) - 3.5, ".300"),
        (x(3.0) - 12.0, under - 3.5, "2.000"),
        (left - 10.0, y(0.25) - 3.5, ".500"),
        // The slots' pitch, with no line of its own.
        (x(1.7), z(0.4), ".350"),
    ];
    let folder = tempfile::tempdir().unwrap();
    let print = folder.path().join("2-99993_Rev_A.pdf");
    std::fs::write(&print, drawn_print(&words.map(|(x, y, t)| (x as f32, y as f32, t)), &drawn)).unwrap();
    let pdf = print.to_string_lossy().to_string();
    let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
    let laid = run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
    assert_eq!(laid["views"].as_array().unwrap().len(), 2, "{laid}");

    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let number = |s: &Session, text: &str| {
        s.doc.manufacture.prints[0].rows.iter().find(|r| r.text.contains(text)).unwrap_or_else(|| panic!("no {text}")).number
    };
    let ask = |n: u32| json!({"number": n, "plus_mm": 0.127, "minus_mm": 0.127});
    for (text, side, from, to) in [(".250", 0, 2.65, 2.9), (".300", 2, 1.2, 1.5), ("2.000", 0, 1.875, 4.0), (".500", 2, 0.0, 0.6)] {
        let n = number(&s, text);
        let before = reach(&s);
        // With another, as Accept all does it.
        let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [ask(n), {"number": 999}]}));
        let row = s.doc.manufacture.prints[0].rows.iter().find(|r| r.number == n).unwrap().clone();
        assert_eq!(done["accepted"].as_array().unwrap().len(), 1, "{text}: {done} {row:?}");
        assert!(done["accepted"][0]["kept_as_note"].is_null() && done["accepted"][0]["one_of"].is_null(), "{text}: {done}");
        let put =
            reach(&s).into_iter().filter(|c| !before.contains(c)).fold([f64::MAX, f64::MIN], |e, (_, c)| [e[0].min(c[side]), e[1].max(c[side + 1])]);
        assert!(near(put[0], from) && near(put[1], to), "{text} between {put:?}: {row:?}");
    }
    let untold = number(&s, ".350");
    let two = run(&mut s, "print.accept", json!({"plane": plane, "rows": [ask(untold), {"number": 999}]}));
    let why = two["left"][0]["why"].as_str().unwrap();
    assert!(two["accepted"] == json!([]) && why.contains("the print's lines don't tell which"), "{two}");
    let listed = |s: &mut Session, n: u32| {
        let rows = run(s, "print.rows", json!({"plane": plane}));
        rows["prints"][0]["rows"].as_array().unwrap().iter().find(|r| r["number"] == n).unwrap().clone()
    };
    let row = listed(&mut s, untold);
    assert!(row["one_of"].as_u64().is_some_and(|n| n > 1) && row["confirmed"] != true && row["state"] == "waiting", "{row}");
    assert_eq!(row["on_view"], true, "{row}");
    // One whose words are on none of the views laid is not told to lay the print again.
    let area_of = |s: &mut Session, area: Option<[f64; 4]>| {
        let print = &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).prints[0];
        std::mem::replace(&mut print.rows.iter_mut().find(|r| r.number == untold).unwrap().area, area)
    };
    let area = area_of(&mut s, Some([-20.0, -20.0, -10.0, -15.0]));
    assert_eq!(listed(&mut s, untold)["on_view"], false);
    let off = run(&mut s, "print.accept", json!({"plane": plane, "rows": [ask(untold), {"number": 999}]}));
    assert!(off["left"][0]["why"].as_str().unwrap().contains("on none of the views laid on the part"), "{off}");
    area_of(&mut s, area);

    // One accepted before the print's lines were gone by stays, and says it is one of several when the
    // print is laid again; the ones told don't.
    let slot = number(&s, ".250");
    {
        let faces: Vec<_> = {
            let b = &s.model.state().bodies[0];
            let side = |k: &usize| matches!(solidcraft_kernel::face_surface(&b.body, *k), Some(solidcraft_kernel::FaceSurface::Plane { normal, .. }) if normal.x.abs() > 0.999);
            let face = |k: usize| solidcraft_doc::manufacture_print::PrintFace { body: b.name.clone(), index: k, name: None };
            (0..b.body.face_count()).filter(side).map(face).collect()
        };
        let manufacture = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
        let row = manufacture.prints[0].rows.iter_mut().find(|r| r.number == slot).unwrap();
        row.size.as_mut().unwrap().candidates[0].faces = faces;
    }
    run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
    let old = listed(&mut s, slot);
    assert!(old["state"] == "accepted" && old["one_of"] == 7, "{old}");
    for text in [".300", "2.000", ".500"] {
        let n = number(&s, text);
        let row = listed(&mut s, n);
        assert!(row["state"] == "accepted" && row["one_of"].is_null(), "{row}");
    }
    // Laid again, it is asked again.
    assert!(listed(&mut s, untold)["one_of"].is_null());
}

/// A size the part has from a round's center and from a flat face too, on a print no view of which
/// tells which: it waits for a person, and accepted by itself it says it could be another place. It
/// went on as if the round's was the only one (2026-12-25).
#[test]
fn a_size_from_a_center_and_from_a_face_waits_to_be_told_which() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 120, "width": 100, "height": 10}));
    run(&mut s, "solid.cylinder", json!({"radius": 12, "height": 15, "base": [50, 50, 10], "axis": [0, 0, 1], "operation": "join"}));
    // 30 right of the boss's center, and 30 up from the bottom edge but for a hair, so the first is
    // the one the row is matched to.
    run(&mut s, "solid.cylinder", json!({"radius": 3, "height": 10, "base": [80, 30.00005, 0], "axis": [0, 0, 1], "operation": "cut"}));
    let params = json!({
        "callouts": [
            {"number": 1, "page": 1, "kind": "tolerance_note", "place": "title_block", "lines": ["TWO PLACE DECIMAL: .13"], "defaults": [{"places": 2, "tolerance": 0.13}]},
            {"number": 2, "page": 1, "kind": "dimension", "value": 30.0, "places": 2, "lines": ["30.00"]},
        ],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99991", "revision": "A"},
        "print": {"file": "2-99991_Rev_A.pdf"},
        "units": "mm",
    });
    let plane = run(&mut s, "print.to_model", params)["plane"].as_u64().unwrap();
    let row = |s: &Session| s.doc.manufacture.prints[0].rows[0].clone();
    let kinds: Vec<String> = row(&s).size.unwrap().candidates.iter().filter(|c| (c.size - 30.0).abs() < 0.005).map(|c| c.what.clone()).collect();
    assert_eq!(kinds[0], "hole_from_axis", "{kinds:?}");
    assert!(kinds.iter().any(|k| k == "hole_to_face"), "{kinds:?}");

    let number = row(&s).number;
    let all = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": number}, {"number": 999}]}));
    assert!(all["accepted"] == json!([]) && !row(&s).accepted, "{all}");
    assert_eq!(row(&s).one_of, Some(2), "{all}");
    let alone = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": number}]}));
    assert_eq!(alone["accepted"][0]["one_of"], 2, "{alone}");
}

/// A bore as far from the end as from the bottom, dimensioned up from the bottom: the witness line
/// from its center out past the end is not the dimension's own line, so it never goes on across.
/// Seen from the side, a bore is told by its center line.
/// And a size whose line runs another way than the only place found for it waits for a person.
#[test]
fn a_bores_height_is_not_taken_for_its_distance_from_the_end() {
    const IN: f64 = 25.4;
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 3.0 * IN, "width": 1.8 * IN, "height": 2.5 * IN}));
    run(&mut s, "solid.cylinder", json!({"radius": 0.3 * IN, "height": 1.8 * IN, "base": [IN, 0.0, IN], "axis": [0, 1, 0], "operation": "cut"}));
    // Told apart from its back: a small hole from the top.
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 0.1 * IN, "height": 0.4 * IN, "base": [2.6 * IN, 0.4 * IN, 2.1 * IN], "axis": [0, 0, 1], "operation": "cut"}),
    );
    let (x, y, z) = (|v: f64| 200.0 + v * 72.0, |v: f64| 480.0 + v * 72.0, |v: f64| 180.0 + v * 72.0);
    let line = |a: [f64; 2], b: [f64; 2]| format!("0.5 w {} {} m {} {} l S ", a[0], a[1], b[0], b[1]);
    let mut drawn = format!("1 w {} {} 216 129.6 re S {} {} 216 180 re S ", x(0.0), y(0.0), x(0.0), z(0.0));
    drawn += &circle([x(2.6), y(0.4)], 7.2);
    drawn += &circle([x(1.0), z(1.0)], 21.6);
    // Up to the bore, just left of the part; its witness line comes from the bore's center.
    let left = x(0.0) - 14.0;
    drawn += &line([x(1.0), z(1.0)], [left - 3.0, z(1.0)]);
    drawn += &line([x(0.0) - 4.0, z(0.0)], [left - 3.0, z(0.0)]);
    drawn += &line([left, z(0.0)], [left, z(0.5) - 8.0]);
    drawn += &line([left, z(0.5) + 8.0], [left, z(1.0)]);
    // Across to it on the top view, where it is seen from the side.
    let under = y(0.0) - 24.0;
    for at in [0.0, 1.0] {
        drawn += &line([x(at), y(0.0) - 4.0], [x(at), under - 4.0]);
    }
    drawn += &line([x(0.0), under], [x(0.5) - 14.0, under]);
    drawn += &line([x(0.5) + 14.0, under], [x(1.0), under]);
    // As long as from the bore to the right end, and drawn up the part.
    let right = x(3.0) + 34.0;
    for up in [0.25, 2.25] {
        drawn += &line([x(3.0) + 4.0, z(up)], [right + 4.0, z(up)]);
    }
    drawn += &line([right, z(0.25)], [right, z(1.25) - 8.0]);
    drawn += &line([right, z(1.25) + 8.0], [right, z(2.25)]);
    let words = [(left - 11.0, z(0.5) - 3.5, "1.000"), (x(0.5) - 11.0, under - 3.5, "1.0000"), (right - 11.0, z(1.25) - 3.5, "2.000")];
    let folder = tempfile::tempdir().unwrap();
    let print = folder.path().join("2-99992_Rev_A.pdf");
    std::fs::write(&print, drawn_print(&words.map(|(x, y, t)| (x as f32, y as f32, t)), &drawn)).unwrap();
    let pdf = print.to_string_lossy().to_string();
    let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
    let laid = run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
    assert_eq!(laid["views"].as_array().unwrap().len(), 2, "{laid}");
    let row = |s: &Session, text: &str| {
        s.doc.manufacture.prints[0].rows.iter().find(|r| r.text.trim() == text).unwrap_or_else(|| panic!("no {text}")).clone()
    };
    let accept = |s: &mut Session, text: &str| {
        let ask = json!({"number": row(s, text).number, "plus_mm": 0.127, "minus_mm": 0.127});
        run(s, "print.accept", json!({"plane": plane, "rows": [ask, {"number": 999}]}))
    };
    // The way the flat face it was put on looks, and that it is on the bore.
    let way = |s: &Session, text: &str| {
        let row = row(s, text);
        let on = &row.size.as_ref().unwrap().candidates[0];
        assert_eq!((on.what.as_str(), on.at.len()), ("hole_to_face", 1), "{row:?}");
        match solidcraft_kernel::face_surface(&s.model.state().bodies[0].body, on.faces[0].index) {
            Some(solidcraft_kernel::FaceSurface::Plane { normal, .. }) => [normal.x.abs(), normal.y.abs(), normal.z.abs()].map(|v| v > 0.999),
            other => panic!("{other:?}"),
        }
    };
    for (text, looks) in [("1.000", [false, false, true]), ("1.0000", [true, false, false])] {
        let done = accept(&mut s, text);
        assert!(done["accepted"][0]["kept_as_note"].is_null() && done["accepted"][0]["one_of"].is_null(), "{text}: {done}");
        assert_eq!(way(&s, text), looks, "{text}");
    }
    let done = accept(&mut s, "2.000");
    assert!(done["accepted"] == json!([]) && done["left"][0]["why"].as_str().unwrap().contains("runs another way"), "{done}");
    let waits = row(&s, "2.000");
    assert!(!waits.accepted && waits.one_of == Some(2), "{waits:?}");
}

/// A size names the first sixteen of its places: with more of them on the part, a callout over
/// several is still in doubt, however many it says.
#[test]
fn a_size_with_more_places_than_it_names_is_in_doubt_whatever_its_count() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 230, "width": 40, "height": 20}));
    for k in 0..20u32 {
        let base = [15.0 + 10.5 * f64::from(k), 7.25, 0.0];
        run(&mut s, "solid.cylinder", json!({"radius": 3, "height": 20, "base": base, "axis": [0, 0, 1], "operation": "cut"}));
    }
    let up = json!([{"number": 1, "page": 1, "kind": "dimension", "value": 7.25, "places": 2, "count": 4, "deviations": [0.1, -0.1], "lines": ["4X 7.25"]}]);
    let plane = run(&mut s, "print.to_model", print_of(up, "mm"))["plane"].as_u64().unwrap();
    assert_eq!(s.doc.manufacture.prints[0].rows[0].size.as_ref().map(|z| z.count), Some(4));
    let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}, {"number": 999}]}));
    assert!(done["accepted"] == json!([]) && done["left"][0]["number"] == 1, "{done}");
    assert_eq!(s.doc.manufacture.prints[0].rows[0].one_of, Some(5), "{done}");
}

/// The size of a hole that starts on a step is drawn at the step, not floating at the part's top
/// (seen on a stepped block, 2026-12-25); one drilled from below, closed on top, stays on the top.
#[test]
fn a_holes_size_is_drawn_at_the_hole_it_is_for() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 90, "width": 40, "height": 50}));
    for (from, floor) in [(30, 25), (60, 10)] {
        run(&mut s, "solid.box", json!({"length": 30, "width": 40, "height": 50, "corner": [from, 0, floor], "operation": "cut"}));
    }
    // From the top, from each step, a second from the first step, and one from below.
    let holes = [
        (8.0, 10.0, 3.0, 0.0, 50.0),
        (45.0, 10.0, 4.0, 0.0, 25.0),
        (75.0, 20.0, 5.0, 0.0, 10.0),
        (45.0, 30.0, 2.0, 0.0, 25.0),
        (20.0, 30.0, 2.5, 0.0, 12.0),
    ];
    for (x, y, r, base, height) in holes {
        run(&mut s, "solid.cylinder", json!({"radius": r, "height": height, "base": [x, y, base], "axis": [0, 0, 1], "operation": "cut"}));
    }
    let hole = |n: u64, d: f64| json!({"number": n, "page": 1, "kind": "hole", "value": d, "places": 1, "diameter_sign": true, "deviations": [0.1, -0.1], "lines": [format!("\u{00D8}{d:.1}")]});
    let asked = json!([hole(1, 6.0), hole(2, 8.0), hole(3, 10.0), hole(4, 4.0), hole(5, 5.0)]);
    let plane = run(&mut s, "print.to_model", print_of(asked, "mm"))["plane"].as_u64().unwrap();
    // The step's first, so the top's own plane isn't taken to the step.
    let mut on = std::collections::BTreeMap::new();
    for n in [2, 1, 3, 4, 5] {
        let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": n}]}));
        assert!(done["left"] == json!([]) && done["accepted"][0]["kept_as_note"].is_null(), "{done}");
        let id = done["accepted"][0]["plane"].as_u64().unwrap();
        let at = s.doc.annotations.plane(id).unwrap().on.clone();
        let solidcraft_doc::annotations::PlaneSource::Plane { plane: solidcraft_doc::PlaneRef::Custom { plane: at } } = at else { panic!("{at:?}") };
        on.insert(n, (id, at.origin.z));
    }
    let heights: Vec<f64> = on.values().map(|(_, z)| *z).collect();
    assert_eq!(heights, [50.0, 25.0, 10.0, 25.0, 50.0], "{on:?}");
    assert!(on[&2].0 == on[&4].0 && on[&1].0 == on[&5].0, "one plane a level: {on:?}");
    // The step ones are kept beside the view's own.
    let names: std::collections::BTreeSet<&str> = s.doc.manufacture.prints[0].views.iter().map(|v| v.view.as_str()).collect();
    assert_eq!(names.into_iter().collect::<Vec<_>>(), ["top", "top step"]);
}

/// Slots across a block, inches: `[from, width]` each, .3 deep.
fn slotted(length: f64, slots: &[[f64; 2]]) -> Session {
    const IN: f64 = 25.4;
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": length * IN, "width": 1.8 * IN, "height": 1.5 * IN}));
    for [from, width] in slots {
        let cut = json!({"length": width * IN, "width": 1.8 * IN, "height": 0.3 * IN, "corner": [from * IN, 0.0, 1.2 * IN], "operation": "cut"});
        run(&mut s, "solid.box", cut);
    }
    s
}

/// 1.125 and 1.130 both read "1.13" on a print (Vera, 2026-12-25): the nearer was taken without a
/// word. Now it waits for a person, unless the print gives the places that tell them apart.
#[test]
fn a_size_that_rounds_to_the_printed_one_as_well_is_in_doubt() {
    let dim = |n: u64, text: &str, places: u64| {
        json!({"number": n, "page": 1, "kind": "dimension", "value": text.parse::<f64>().unwrap(), "places": places,
            "deviations": [0.005, -0.005], "lines": [text]})
    };
    let mut s = slotted(4.0, &[[0.2, 1.13], [2.0, 1.125]]);
    let asked = json!([dim(1, "1.13", 2), dim(2, "1.130", 3)]);
    let plane = run(&mut s, "print.to_model", print_of(asked, "in"))["plane"].as_u64().unwrap();
    let row = |s: &Session, n: usize| s.doc.manufacture.prints[0].rows[n].clone();
    assert_eq!(row(&s, 0).size.unwrap().status, "matched");
    let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}, {"number": 2}]}));
    assert_eq!((done["accepted"].as_array().unwrap().len(), &done["accepted"][0]["number"]), (1, &json!(2)), "{done}");
    assert!(done["left"][0]["why"].as_str().unwrap().contains("in 2 places"), "{done}");
    assert_eq!((row(&s, 0).one_of, row(&s, 1).one_of), (Some(2), None));
    // A person says which.
    let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1, "pick": 1}]}));
    assert!((done["accepted"][0]["model_mm"].as_f64().unwrap() - 1.125 * 25.4).abs() < 1e-6 && done["accepted"][0]["one_of"].is_null(), "{done}");

    // The other is outside the print's tolerance: only one is meant, whoever ticks it.
    let mut s = slotted(4.0, &[[0.2, 1.13], [2.0, 1.125]]);
    let mut tight = dim(1, "1.13", 2);
    tight["deviations"] = json!([0.003, -0.003]);
    let plane = run(&mut s, "print.to_model", print_of(json!([tight]), "in"))["plane"].as_u64().unwrap();
    let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}, {"number": 999}]}));
    assert!((done["accepted"][0]["model_mm"].as_f64().unwrap_or_default() - 1.13 * 25.4).abs() < 1e-6, "{done}");
    assert_eq!((row(&s, 0).one_of, row(&s, 0).size.unwrap().picked), (None, false));

    // The same for holes; "2X" says it is the size there are two of.
    for (count, waits) in [(1, true), (2, false)] {
        let mut s = slotted(4.0, &[]);
        for (x, d) in [(1.0, 0.375), (2.0, 0.375), (3.0, 0.38)] {
            let hole = json!({"radius": d * 12.7, "height": 38.1, "base": [x * 25.4, 20.0, 0.0], "axis": [0, 0, 1], "operation": "cut"});
            run(&mut s, "solid.cylinder", hole);
        }
        let asked = json!([{"number": 1, "page": 1, "kind": "hole", "value": 0.38, "places": 2, "count": count, "diameter_sign": true,
            "deviations": [0.005, -0.005], "lines": ["\u{00D8}.38"]}]);
        let plane = run(&mut s, "print.to_model", print_of(asked, "in"))["plane"].as_u64().unwrap();
        let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}, {"number": 999}]}));
        if waits {
            assert!(done["accepted"] == json!([]) && done["left"][0]["why"].as_str().unwrap().contains("in 3 places"), "{done}");
        } else {
            assert!((done["accepted"][0]["model_mm"].as_f64().unwrap_or_default() - 0.375 * 25.4).abs() < 1e-6, "{done}");
            assert!(done["accepted"][0]["one_of"].is_null(), "{done}");
        }
    }
}

/// A row lists eight sizes: full of ones that read as printed, one left out may be the one meant.
#[test]
fn a_full_list_of_sizes_that_read_as_printed_is_in_doubt() {
    let slots: Vec<[f64; 2]> = (0..9).map(|k| [0.2 + 1.3 * f64::from(k), if k == 0 { 1.13 } else { 1.1333 + 0.0002 * f64::from(k) }]).collect();
    let mut s = slotted(12.0, &slots);
    let asked = json!([{"number": 1, "page": 1, "kind": "dimension", "value": 1.13, "places": 2, "count": 8, "deviations": [0.005, -0.005], "lines": ["8X 1.13"]}]);
    let plane = run(&mut s, "print.to_model", print_of(asked, "in"))["plane"].as_u64().unwrap();
    assert_eq!(s.doc.manufacture.prints[0].rows[0].size.as_ref().map(|z| z.candidates.len()), Some(8));
    let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}, {"number": 999}]}));
    assert!(done["accepted"] == json!([]) && done["left"][0]["number"] == 1, "{done}");
    assert_eq!(s.doc.manufacture.prints[0].rows[0].one_of, Some(9), "{done}");
}

/// Its own dimension line tells which of the sizes that read the same it is for, though the other is
/// nearer to the number; and one accepted on the other before says so once the print is laid.
#[test]
fn the_prints_line_tells_two_sizes_that_read_the_same_apart() {
    // Accepted before the print was laid, by an older build or by a person who picked the size.
    for (before, picked) in [(false, false), (true, false), (true, true)] {
        let slots = [[0.2, 1.13], [2.0, 1.125]];
        let mut s = slotted(4.0, &slots);
        let (x, y, z) = (|v: f64| 200.0 + v * 72.0, |v: f64| 420.0 + v * 72.0, |v: f64| 200.0 + v * 72.0);
        let mut drawn = format!("1 w {} {} {} {} re S {} {} m ", x(0.0), y(0.0), 4.0 * 72.0, 1.8 * 72.0, x(0.0), z(0.0));
        drawn += &format!("{} {} l ", x(0.0), z(1.5));
        for [from, width] in slots {
            for (at, up) in [(from, 1.5), (from, 1.2), (from + width, 1.2), (from + width, 1.5)] {
                drawn += &format!("{} {} l ", x(at), z(up));
            }
        }
        drawn += &format!("{0} {1} l {0} {2} l h S ", x(4.0), z(1.5), z(0.0));
        let line = |a: [f64; 2], b: [f64; 2]| format!("0.5 w {} {} m {} {} l S ", a[0], a[1], b[0], b[1]);
        for [from, width] in slots {
            drawn += &line([x(from), y(0.0)], [x(from), y(1.8)]);
            drawn += &line([x(from + width), y(0.0)], [x(from + width), y(1.8)]);
        }
        // Over the second slot, the 1.125 one.
        let over = z(1.5) + 24.0;
        for at in [2.0, 3.125] {
            drawn += &line([x(at), z(1.5) + 4.0], [x(at), over + 4.0]);
        }
        drawn += &line([x(2.0), over], [x(2.5625) - 14.0, over]);
        drawn += &line([x(2.5625) + 14.0, over], [x(3.125), over]);
        let folder = tempfile::tempdir().unwrap();
        let print = folder.path().join("2-99991_Rev_A.pdf");
        std::fs::write(&print, drawn_print(&[((x(2.5625) - 9.0) as f32, (over - 3.5) as f32, "1.13")], &drawn)).unwrap();
        let pdf = print.to_string_lossy().to_string();
        let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
        let lay = |s: &mut Session| run(s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
        let row = |s: &Session| s.doc.manufacture.prints[0].rows.iter().find(|r| r.text.trim() == "1.13").expect("read").clone();
        let ask = json!({"number": row(&s).number, "plus_mm": 0.254, "minus_mm": 0.254});
        if before {
            let mut ask = ask.clone();
            ask["pick"] = json!(0);
            let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [ask]}));
            assert!((done["accepted"][0]["model_mm"].as_f64().unwrap() - 1.13 * 25.4).abs() < 1e-6, "{done}");
            assert_eq!((row(&s).one_of, row(&s).size.unwrap().picked), (None, true));
            let rows = &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).prints[0].rows;
            rows.iter_mut().find(|r| r.text.trim() == "1.13").unwrap().size.as_mut().unwrap().picked = picked;
        }
        let laid = lay(&mut s);
        assert_eq!(laid["views"].as_array().unwrap().len(), 2, "{laid}");
        if before {
            // A person's own pick isn't asked about again.
            assert_eq!(row(&s).one_of, (!picked).then_some(2), "{:?}", row(&s));
            continue;
        }
        let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [ask, {"number": 999}]}));
        assert!((done["accepted"][0]["model_mm"].as_f64().unwrap_or_default() - 1.125 * 25.4).abs() < 1e-6, "{done}");
        assert!(done["accepted"][0]["one_of"].is_null() && row(&s).one_of.is_none(), "{done}");
        // Laid again, it is still sure.
        lay(&mut s);
        assert_eq!(row(&s).one_of, None);
    }
}

/// Not told which place is meant, a size still isn't in doubt when one dimension is for all of them
/// (holes in line across it) or a person picked its faces. And a print's plane stays where it is once
/// a dimension is on it, whatever is accepted next.
#[test]
fn a_size_is_in_one_place_for_holes_in_line_and_for_faces_picked_by_hand() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 100, "width": 40, "height": 15}));
    for from in [10.0, 62.0] {
        run(&mut s, "solid.box", json!({"length": 20, "width": 40, "height": 5, "corner": [from, 0, 10], "operation": "cut"}));
    }
    // Two holes 46 from the left end, one behind the other.
    for y in [10.0, 30.0] {
        run(&mut s, "solid.cylinder", json!({"radius": 3, "height": 15, "base": [46, y, 0], "axis": [0, 0, 1], "operation": "cut"}));
    }
    let dim = |n: u64, v: f64| json!({"number": n, "page": 1, "kind": "dimension", "value": v, "places": 1, "deviations": [0.1, -0.1], "lines": [format!("{v:.1} \u{00B1}.1")]});
    let params = json!({
        "callouts": [dim(1, 46.0), dim(2, 20.0), dim(3, 100.0)],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99994", "revision": "A"},
        "print": {"file": "2-99994_Rev_A.pdf"},
        "units": "mm",
    });
    let plane = run(&mut s, "print.to_model", params)["plane"].as_u64().unwrap();
    let accept = |s: &mut Session, number: u64| {
        let done = run(s, "print.accept", json!({"plane": plane, "rows": [{"number": number}]}));
        assert!(done["left"] == json!([]) && done["accepted"][0]["kept_as_note"].is_null(), "{done}");
        done["accepted"][0].clone()
    };
    let in_line = accept(&mut s, 1);
    assert!(in_line["one_of"].is_null(), "{in_line}");

    // The second slot's two sides, picked by hand.
    let body = s.model.state().bodies[0].name.clone();
    let sides: Vec<Value> = [62.0, 82.0]
        .iter()
        .map(|x| {
            let b = &s.model.state().bodies[0].body;
            let at = |k: &usize| matches!(solidcraft_kernel::face_surface(b, *k), Some(solidcraft_kernel::FaceSurface::Plane { normal, point }) if normal.x.abs() > 0.999 && (point.x - x).abs() < 1e-6);
            json!({"body": body, "index": (0..b.face_count()).find(at).unwrap()})
        })
        .collect();
    run(&mut s, "print.measure_faces", json!({"plane": plane, "row": 2, "faces": sides}));
    let by_hand = accept(&mut s, 2);
    assert!(by_hand["one_of"].is_null(), "{by_hand}");

    let on = by_hand["plane"].as_u64().unwrap();
    let stood = s.doc.annotations.plane(on).unwrap().on.clone();
    run(&mut s, "solid.box", json!({"length": 100, "width": 10, "height": 30, "corner": [0, -10, 0], "operation": "join"}));
    let next = accept(&mut s, 3);
    assert_eq!(next["plane"].as_u64(), Some(on), "{next}");
    assert_eq!(s.doc.annotations.plane(on).unwrap().on, stood, "a plane with a dimension on it stays");
}

/// A hole is as far from the left end as the other is from the right: one size, measured on both
/// ends. The dim on the print is from the left end to its hole, so it is for those two and for no
/// other face.
#[test]
fn a_holes_place_is_for_the_hole_and_the_face_it_is_measured_from() {
    let mut s = drilled_block();
    let folder = tempfile::tempdir().unwrap();
    let print = folder.path().join("2-99997_Rev_C.pdf");
    let (hole, top) = (300.0 + 15.0 * PT, 450.0 + 40.0 * PT);
    let lines = format!(
        "0.5 w 300 {0} m 300 {1} l S {hole} {2} m {hole} {1} l S 300 {3} m {hole} {3} l S ",
        top + 5.0,
        top + 30.0,
        450.0 + 20.0 * PT,
        top + 22.0
    );
    std::fs::write(&print, block_pages_with(1, &lines, &[(311.0, (top + 25.0) as f32, ".591")])).unwrap();
    let pdf = print.to_string_lossy().to_string();
    let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
    run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
    let kept = s.doc.manufacture.prints[0].rows.iter().find(|r| r.text.contains(".591")).unwrap().clone();
    let size = kept.size.as_ref().unwrap().candidates[0].clone();
    assert_eq!((size.what.as_str(), size.faces.len(), size.at.len()), ("hole_to_face", 2, 2), "{size:?}");
    let rows = run(&mut s, "print.laid_rows", json!({"plane": plane}));
    let faces = row(&rows, u64::from(kept.number))["faces"].as_array().unwrap().clone();
    let st = s.world_state().unwrap();
    let of = |f: &Value| solidcraft_engine::kernel::face_surface(&st.bodies[0].body, f["index"].as_u64().unwrap() as usize).unwrap();
    let mut left_end = 0;
    let mut wall = 0;
    for f in &faces {
        match of(f) {
            solidcraft_engine::kernel::FaceSurface::Plane { point, normal } => {
                assert!(point.x.abs() < 1e-9 && normal.x < -0.999, "{faces:?}");
                left_end += 1;
            }
            solidcraft_engine::kernel::FaceSurface::Cylinder { origin, .. } => {
                assert!((origin.x - 15.0).abs() < 1e-9, "{faces:?}");
                wall += 1;
            }
            _ => panic!("{faces:?}"),
        }
    }
    assert!(left_end == 1 && wall >= 1, "{faces:?}");
}

/// The print's section is laid on a cut through the part where its cutting line is (George,
/// 2026-12-23): shown, it cuts the part there; hidden or taken off, the part is whole again.
#[test]
fn a_prints_section_is_laid_on_a_cut_where_its_line_is() {
    let mut s = drilled_block();
    let folder = tempfile::tempdir().unwrap();
    let print = folder.path().join("2-99997_Rev_C.pdf");
    // Through the left hole's middle, x = 15, looking left; the section right of the top view.
    let (line, left, bottom) = (300.0 + 15.0 * PT, 800.0, 500.0);
    let (w, h) = (40.0 * PT, 20.0 * PT);
    let mut more = format!("1.5 w {line} 432 m {line} 500 l S {line} 504 m {line} 508 l S {line} 512 m {line} 582 l S ");
    more += &format!("{line} 432 m {0} 432 l S {line} 582 m {0} 582 l S 1 w {left} {bottom} {w} {h} re S ", line - 22.0);
    for y in [15.0, 25.0] {
        more += &format!("{0} {bottom} m {0} {1} l S ", left + y * PT, bottom + h);
    }
    // Its width under it.
    more += &format!("0.5 w {left} 495 m {left} 465 l S {0} 495 m {0} 465 l S {left} 472 m {0} 472 l S ", left + w);
    // Its height beside it, as long as the hole is from the side.
    let side = left + w;
    more += &format!(
        "{0} {bottom} m {1} {bottom} l S {0} {2} m {1} {2} l S {3} {bottom} m {3} {2} l S ",
        side + 6.0,
        side + 36.0,
        bottom + h,
        side + 30.0
    );
    let words = [
        (line - 34.0, 428.0, "B"),
        (line - 34.0, 578.0, "B"),
        (left + 20.0, 440.0, "SECTION B-B"),
        (left + 45.0, 462.0, "1.575"),
        (side + 34.0, bottom + h / 2.0 - 3.0, ".787"),
        // Again, with no line of its own.
        (left + 10.0, bottom + h + 12.0, ".787"),
    ];
    let words = words.map(|(x, y, t)| (x as f32, y as f32, t));
    std::fs::write(&print, block_pages_with(1, &more, &words)).unwrap();
    let pdf = print.to_string_lossy().to_string();
    let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
    let laid = run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
    let views = laid["views"].as_array().unwrap();
    assert_eq!(views.len(), 3, "{laid}");
    assert_eq!(laid["left"], json!([]), "{laid}");
    let section = views.iter().find(|v| v["side"] == "section b-b").unwrap_or_else(|| panic!("{laid}"));
    // Inside the whole part, so it waits for the cut.
    assert_eq!((section["name"].as_str(), section["shown"].as_bool()), (Some("Print: Section B-B"), Some(false)), "{laid}");
    assert!(s.section.is_empty());
    let saved = &s.doc.saved_sections[0];
    assert_eq!(saved.name, "Print: Section B-B");
    // On the hole's own center, not where the sheet's rounding put the line; the far side goes.
    assert!((saved.planes[0].origin.x - 15.0).abs() < 1e-9 && saved.planes[0].normal.x > 0.999, "{saved:?}");

    let show = |s: &mut Session, on: bool| {
        run(s, "print.edit_views", json!({"plane": plane, "canvases": [section["canvas"].as_u64().unwrap()], "visible": on}));
    };
    show(&mut s, true);
    assert_eq!(s.section.len(), 1);
    let rows = run(&mut s, "print.laid_rows", json!({"plane": plane}));
    let number = s.doc.manufacture.prints[0].rows.iter().find(|r| r.text.contains("1.575")).unwrap().number;
    let row = rows["rows"].as_array().unwrap().iter().find(|r| r["number"] == number).unwrap_or_else(|| panic!("{rows}"));
    let c: [[f64; 3]; 4] = serde_json::from_value(row["corners"].clone()).unwrap();
    // On the cut, under the part.
    assert!(c.iter().all(|p| (15.0..15.1).contains(&p[0]) && p[2] < 0.0), "{c:?}");
    // The way it runs, for the app to leave out what a tool from above doesn't make.
    let runs: [f64; 3] = serde_json::from_value(row["runs"].clone()).unwrap_or_else(|e| panic!("{e}: {row}"));
    assert!(runs[1].abs() > 0.999, "{runs:?}");
    // Up the part or across to the hole, both the same size: its own line tells, and with none
    // neither is taken for the other.
    let heights: Vec<_> = s.doc.manufacture.prints[0].rows.iter().filter(|r| r.text.contains(".787")).collect();
    assert!(heights.iter().all(|r| r.size.as_ref().is_some_and(|z| z.status == "matched" && z.candidates.len() > 1)), "{heights:?}");
    let on_cut = rows["rows"].as_array().unwrap().iter().filter(|r| r["canvas"] == row["canvas"] && heights.iter().any(|h| r["number"] == h.number));
    let (told, untold): (Vec<Value>, Vec<Value>) = on_cut.map(|r| r["runs"].clone()).partition(|r| !r.is_null());
    assert_eq!((told.len(), untold.len()), (1, 1), "{heights:?}");
    let up: [f64; 3] = serde_json::from_value(told[0].clone()).unwrap();
    assert!(up[2].abs() > 0.999, "{up:?}");
    show(&mut s, false);
    assert!(s.section.is_empty());
    // A cut a person made is theirs: hiding the print's leaves it.
    run(&mut s, "inspect.section", json!({"plane": {"origin": [30, 0, 0], "normal": [1, 0, 0]}}));
    show(&mut s, false);
    assert_eq!(s.section.len(), 1);
    // Laid again it is kept once; taken off, its cut goes with it.
    run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
    assert_eq!(s.doc.saved_sections.len(), 1);
    let canvas = |s: &Session| s.doc.manufacture.prints[0].laid.iter().find(|v| v.side == "section b-b").unwrap().canvas;
    let show = |s: &mut Session, on: bool| {
        run(s, "print.edit_views", json!({"plane": plane, "canvases": [canvas(s)], "visible": on}));
    };
    // Named otherwise by a person, the canvas still cuts the part where it lies.
    let id = canvas(&s);
    s.doc_mut().canvases.iter_mut().find(|c| c.id.number() == Some(id)).unwrap().name = "Bore".into();
    show(&mut s, true);
    assert!((s.section[0].origin.x - 15.0).abs() < 1e-9);
    show(&mut s, false);
    assert!(s.section.is_empty());
    // Without its saved cut too.
    let saved = s.doc.saved_sections.clone();
    s.doc_mut().saved_sections.clear();
    show(&mut s, true);
    assert!((15.0..15.51).contains(&s.section[0].origin.x));
    show(&mut s, false);
    assert!(s.section.is_empty());
    s.doc_mut().saved_sections = saved;
    run(&mut s, "print.edit_views", json!({"plane": plane, "remove": true}));
    assert!(s.doc.saved_sections.is_empty());
    // A person's own saved section of the name a print's would take is neither written over nor
    // taken off with the print's.
    run(&mut s, "inspect.section", json!({"plane": {"origin": [30, 0, 0], "normal": [1, 0, 0]}}));
    run(&mut s, "inspect.section.save", json!({"name": "Print: Section B-B"}));
    let names = |s: &Session| s.doc.saved_sections.iter().map(|x| x.name.clone()).collect::<Vec<_>>();
    run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
    assert_eq!(names(&s), ["Print: Section B-B", "Print: Section B-B 2"]);
    run(&mut s, "print.edit_views", json!({"plane": plane, "remove": true}));
    assert_eq!(names(&s), ["Print: Section B-B"]);
    assert!((s.doc.saved_sections[0].planes[0].origin.x - 30.0).abs() < 1e-9);
    // Found ahead, the views are taken as they are after an edit elsewhere, and found again only
    // when the part itself changed.
    let ready = |s: &Session| solidcraft_engine::cmd::print_lay_is_ready(s, plane, &pdf);
    assert!(!ready(&s));
    solidcraft_engine::cmd::print_lay_ahead(solidcraft_engine::cmd::print_lay_input(&s, plane, &pdf).unwrap()).unwrap();
    assert!(ready(&s));
    run(&mut s, "inspect.section.save", json!({"name": "Mine"}));
    assert!(ready(&s));
    run(&mut s, "solid.cylinder", json!({"radius": 1, "height": 90, "base": [4, 4, -20], "axis": [0, 0, 1], "operation": "cut"}));
    assert!(!ready(&s));
    // Told to stop, the finding of the views gives up and lays nothing.
    use solidcraft_engine::cmd::print_progress::{PRINT_STOPPED, PrintProgress, PrintStep};
    let input = solidcraft_engine::cmd::print_lay_input(&s, plane, &pdf).unwrap();
    let told = PrintProgress::new(PrintStep::Laying);
    told.stop();
    assert_eq!(told.run(|| solidcraft_engine::cmd::print_lay_ahead(input)), Err(PRINT_STOPPED.to_owned()));
}

/// "When I had the dims slid out and moved the part to the print zero it moved the zero to the slid
/// out position" (George, 2026-12-23): how far the views are slid off never changes where the part
/// goes, and they go with it still slid off.
#[test]
fn slid_out_views_do_not_change_the_print_zero() {
    for slid in [0.0, 25.0] {
        let mut s = drilled_block();
        run(&mut s, "solid.cylinder", json!({"radius": 2, "height": 20, "base": [35, 20, 0], "axis": [0, 0, 1], "operation": "cut"}));
        let body = s.world_state().unwrap().bodies[0].name.clone();
        run(&mut s, "solid.move", json!({"bodies": [body], "translate": ["5 mm", "7 mm", "0 mm"]}));
        let (w, d, h) = (60.0 * PT, 40.0 * PT, 20.0 * PT);
        let mut drawn = format!("1 w 300 450 {w} {d} re S 300 250 {w} {h} re S ");
        for (x, r) in [(15.0, 5.0), (45.0, 5.0), (35.0, 2.0)] {
            drawn += &circle([300.0 + x * PT, 450.0 + 20.0 * PT], r * PT);
        }
        drawn += &circle([300.0 + 30.0 * PT, 250.0 + 10.0 * PT], 3.0 * PT);
        // The holes 15 and 35 mm along, counted from the 0 over the left side.
        let row = [(290.0, 580.0, ".000"), (332.0, 580.0, ".591"), (389.0, 580.0, "1.378")];
        let folder = tempfile::tempdir().unwrap();
        let print = folder.path().join("2-99997_Rev_C.pdf");
        std::fs::write(&print, drawn_print(&row, &drawn)).unwrap();
        let pdf = print.to_string_lossy().to_string();
        let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
        let laid = run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
        assert_eq!(laid["views"].as_array().unwrap().len(), 2, "{laid}");
        run(&mut s, "print.edit_views", json!({"plane": plane, "stand_off_mm": slid}));
        let corners = |s: &mut Session| -> [[f64; 3]; 4] {
            let rows = run(s, "print.laid_rows", json!({"plane": plane}));
            serde_json::from_value(rows["rows"][0]["corners"].clone()).unwrap_or_else(|e| panic!("{e}: {rows}"))
        };
        let before = corners(&mut s);
        let moved = run(&mut s, "print.zero_move", json!({"plane": plane}));
        assert!((moved["moved_mm"][0].as_f64().unwrap() + 5.0).abs() < 1e-6 && moved["moved_mm"][1] == 0.0, "slid {slid}: {moved}");
        assert!(s.world_state().unwrap().bodies[0].body.exact_bounds().unwrap().min.x.abs() < 1e-6);
        for (a, b) in corners(&mut s).iter().zip(&before) {
            assert!((a[0] - b[0] + 5.0).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6 && (a[2] - b[2]).abs() < 1e-6, "slid {slid}: {a:?} {b:?}");
        }
    }
}

/// The app keeps one print read ahead: the tests reading ahead take turns.
static READING_AHEAD: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn a_print_pdf_is_read_in_the_app_and_put_on_the_model_in_one_step() {
    let _alone = READING_AHEAD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut s = drilled_block();
    let folder = tempfile::tempdir().unwrap();
    // "2X Ø.394 THRU" (Ø is WinAnsi 0xD8) and "2.362" in the drawing area.
    let print = folder.path().join("2-99997_Rev_C.pdf");
    std::fs::write(&print, synthetic_print(&[(300.0, 500.0, "2X \\330.394 THRU"), (600.0, 300.0, "2.362")])).unwrap();
    let read = run(&mut s, "print.read", json!({"path": print.to_string_lossy()}));
    assert_eq!(
        (read["part"].as_str(), read["revision"].as_str(), read["file"].as_str()),
        (Some("2-99997"), Some("C"), Some("2-99997_Rev_C.pdf")),
        "{read}"
    );
    assert!(read["callouts_read"].as_u64().unwrap() >= 2, "{read}");
    assert!(read["notes"].as_u64().unwrap() >= 2, "both sizes are on the model: {read}");
    assert_eq!(read["plane_name"], "Print 2-99997 Rev C", "{read}");
    assert!(read["scan_pages"].as_array().unwrap().is_empty(), "{read}");

    // The design keeps the file name and the PDF's SHA-256, never the PDF; every row waits.
    let record = s.doc.manufacture.prints[0].clone();
    assert_eq!(record.file, "2-99997_Rev_C.pdf");
    assert_eq!(record.sha256.as_deref().map(str::len), Some(64));
    let listed = run(&mut s, "print.rows", json!({}));
    let rows = listed["prints"][0]["rows"].as_array().unwrap();
    assert!(rows.iter().any(|r| r["text"].as_str().is_some_and(|t| t.contains(".394"))), "{listed}");
    assert!(rows.iter().all(|r| r["state"] != "accepted"), "{listed}");

    // One undo takes the whole read off.
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc.manufacture.prints.is_empty());
    assert!(run(&mut s, "note.list", json!({}))["notes"].as_array().unwrap().is_empty());

    // Read ahead (as the app does on a worker thread), then put on: the same rows. A file changed
    // after it was read ahead is read again, never taken from the reading ahead.
    solidcraft_engine::cmd::print_read_ahead(&print.to_string_lossy(), None).unwrap();
    let ahead = run(&mut s, "print.read", json!({"path": print.to_string_lossy()}));
    assert_eq!((ahead["callouts_read"].clone(), ahead["notes"].clone()), (read["callouts_read"].clone(), read["notes"].clone()), "{ahead}");
    run(&mut s, "edit.undo", json!({}));
    solidcraft_engine::cmd::print_read_ahead(&print.to_string_lossy(), None).unwrap();
    std::fs::write(&print, synthetic_print(&[(600.0, 300.0, "2.362")])).unwrap();
    let changed = run(&mut s, "print.read", json!({"path": print.to_string_lossy()}));
    assert!(changed["callouts_read"].as_u64() < read["callouts_read"].as_u64(), "{changed}");
    run(&mut s, "edit.undo", json!({}));

    // A PDF with nothing to read, and no file: refused with a plain reason, nothing changed.
    let blank = folder.path().join("blank.pdf");
    std::fs::write(&blank, synthetic_print(&[])).unwrap();
    let err = s.execute("print.read", &json!({"path": blank.to_string_lossy()})).unwrap_err().to_string();
    assert!(err.contains("no text layer"), "{err}");
    let ahead = solidcraft_engine::cmd::print_read_ahead(&blank.to_string_lossy(), None).unwrap_err();
    assert!(ahead.contains("no text layer"), "{ahead}");
    assert!(s.execute("print.read", &json!({"path": folder.path().join("none.pdf").to_string_lossy()})).is_err());
    assert!(s.doc.manufacture.prints.is_empty());
}

#[test]
fn a_size_picked_outside_the_limits_is_taken_only_alone() {
    let mut s = drilled_block();
    let params = json!({
        "callouts": [
            {"number": 1, "page": 1, "kind": "tolerance_note", "place": "title_block", "lines": ["THREE PLACE DECIMAL: .005"], "defaults": [{"places": 3, "tolerance": 0.005}]},
            {"number": 2, "page": 1, "kind": "hole", "count": 2, "value": 0.394, "places": 3, "diameter_sign": true, "thru": true, "lines": ["2X \u{00D8}.394 THRU"]},
            {"number": 3, "page": 1, "kind": "dimension", "value": 1.5752, "places": 4, "deviations": [0.0001, 0.0], "lines": ["1.5752 +.0001 -.0000"]},
        ],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99996", "revision": "A"},
        "print": {"file": "2-99996_Rev_A.pdf"},
        "units": "in",
    });
    let plane = run(&mut s, "print.to_model", params)["plane"].as_u64().unwrap();
    // F2 (1.5752 +.0001/-0): the 40.000 mm block is outside. Made a several-fit row whose first
    // size is that outside one, as a print with two near sizes would give.
    {
        let row = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).prints[0].rows.iter_mut().find(|r| r.number == 2).unwrap();
        row.size.as_mut().unwrap().status = "several".into();
    }
    let batch = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}, {"number": 2, "pick": 0, "outside_ok": true}]}));
    let numbers: Vec<u64> = batch["accepted"].as_array().unwrap().iter().map(|r| r["number"].as_u64().unwrap()).collect();
    assert_eq!(numbers, [1], "{batch}");
    assert!(batch["left"][0]["why"].as_str().unwrap().contains("by itself"), "{batch}");
    let quiet = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 2, "pick": 0}]}));
    assert!(quiet["accepted"].as_array().unwrap().is_empty(), "{quiet}");
    let alone = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 2, "pick": 0, "outside_ok": true}]}));
    assert_eq!(alone["accepted"][0]["number"], 2, "{alone}");
}

/// An image-only 200 x 100 pt page drawing one gray `width` x `height` picture over the sheet.
fn scan_print(width: u32, height: u32) -> Vec<u8> {
    let pixels = vec![200u8; (width * height) as usize];
    let content = b"q 200 0 0 100 0 0 cm /Im1 Do Q".to_vec();
    let mut objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << /XObject << /Im1 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
    ];
    let mut stream = |dict: String, data: &[u8]| {
        let mut o = format!("{dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        o.extend_from_slice(data);
        o.extend_from_slice(b"\nendstream");
        objects.push(o);
    };
    stream("<<".to_owned(), &content);
    stream(format!("<< /Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace /DeviceGray /BitsPerComponent 8"), &pixels);
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (k, o) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
        pdf.extend_from_slice(o);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for at in offsets {
        pdf.extend_from_slice(format!("{at:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).as_bytes());
    pdf
}

/// A scanned print read in the app with its spans file (the numbers read off its picture): its
/// rows come on marked as read from a scan, each with a crop of the picture, never confirmed, so
/// Accept all leaves them and each is accepted by itself; a spans file for a page with text is
/// refused.
#[test]
fn a_scanned_print_is_read_in_the_app_from_its_spans_and_its_rows_wait_for_a_person() {
    let mut s = drilled_block();
    let folder = tempfile::tempdir().unwrap();
    let print = folder.path().join("2-99995_Rev_D.pdf");
    // 400 x 200 pixels over 200 x 100 pt: 2 pixels a point.
    std::fs::write(&print, scan_print(400, 200)).unwrap();
    let spans = folder.path().join("spans.json");
    let span =
        |text: &str, x: f64, y: f64, callout: u32| json!({"page": 1, "text": text, "box_px": [[x, y], [x + 80.0, y + 14.0]], "callout": callout});
    std::fs::write(&spans, json!({"spans": [span("2X \u{00D8}.394 THRU", 40.0, 40.0, 1), span("2.362", 220.0, 120.0, 2)]}).to_string()).unwrap();

    // Without the spans: the plain reason, nothing changed.
    let err = s.execute("print.read", &json!({"path": print.to_string_lossy()})).unwrap_err().to_string();
    assert!(err.contains("scanned picture"), "{err}");
    assert!(s.doc.manufacture.prints.is_empty());

    let read = run(&mut s, "print.read", json!({"path": print.to_string_lossy(), "scan_spans": spans.to_string_lossy()}));
    assert!(read["scan_pages"].as_array().unwrap().is_empty(), "the scanned page was read: {read}");
    assert!(read["callouts_read"].as_u64().unwrap() >= 2, "{read}");
    let plane = read["plane"].as_u64().unwrap();
    let listed = run(&mut s, "print.rows", json!({}));
    let print_listed = &listed["prints"][0];
    assert_eq!(print_listed["confirmed"].as_u64(), Some(0), "a scan row is never confirmed: {listed}");
    let rows = print_listed["rows"].as_array().unwrap();
    let hole = rows.iter().find(|r| r["text"].as_str().is_some_and(|t| t.contains(".394"))).unwrap_or_else(|| panic!("{listed}"));
    for row in rows.iter().filter(|r| r["state"] != "not_on_model") {
        assert_eq!((row["scan"].as_bool(), row["page"].as_u64()), (Some(true), Some(1)), "{row}");
        let rect: Vec<f64> =
            row["crop"]["rect_px"].as_array().unwrap_or_else(|| panic!("{row}")).iter().filter_map(serde_json::Value::as_f64).collect();
        assert_eq!(rect.len(), 4, "{row}");
        assert!(rect[0] < rect[2] && rect[1] < rect[3] && rect[2] <= 400.0 + 1e-6 && rect[3] <= 200.0 + 1e-6, "{row}");
        assert!(row["no_crop"].is_null(), "{row}");
    }

    // Accept all takes none of them, nor does a batch naming two; the hole by itself goes on.
    let all = run(&mut s, "print.accept", json!({"plane": plane, "confirmed": true}));
    assert!(all["accepted"].as_array().unwrap().is_empty(), "{all}");
    let sized: Vec<&serde_json::Value> = rows.iter().filter(|r| r["state"] == "waiting" && r["scan"] == true).collect();
    assert!(sized.len() >= 2, "{listed}");
    let two = json!([
        {"number": sized[0]["number"], "plus_mm": 0.127, "minus_mm": 0.127},
        {"number": sized[1]["number"], "plus_mm": 0.127, "minus_mm": 0.127}
    ]);
    let batch = run(&mut s, "print.accept", json!({"plane": plane, "rows": two}));
    assert!(batch["accepted"].as_array().unwrap().is_empty(), "{batch}");
    let why: Vec<&str> = batch["left"].as_array().unwrap().iter().filter_map(|r| r["why"].as_str()).collect();
    assert!(why.len() == 2 && why.iter().all(|w| w.contains("by itself, looking at its picture")), "{batch}");
    // The scan has no title block, so the person types the tolerance.
    let one = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": hole["number"], "plus_mm": 0.127, "minus_mm": 0.127}]}));
    assert_eq!(one["accepted"].as_array().unwrap().len(), 1, "{one}");

    // A scan row with no crop can't be checked against the print: refused.
    {
        let record = &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).prints[0];
        let row = record.rows.iter_mut().find(|r| r.scan && !r.accepted && r.size.is_some()).unwrap();
        row.crop = None;
        row.no_crop = Some("no picture on its page holds its box".into());
    }
    let other = s.doc.manufacture.prints[0].rows.iter().find(|r| r.scan && !r.accepted && r.size.is_some()).unwrap().number;
    let refused = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": other, "plus_mm": 0.127, "minus_mm": 0.127}]}));
    assert!(refused["accepted"].as_array().unwrap().is_empty(), "{refused}");
    assert!(refused["left"][0]["why"].as_str().unwrap().contains("read from a scan"), "{refused}");

    // Undo, step by step (every accept asked is a step), takes it all back to before the read.
    for _ in 0..8 {
        if s.doc.manufacture.prints.is_empty() {
            break;
        }
        run(&mut s, "edit.undo", json!({}));
    }
    assert!(s.doc.manufacture.prints.is_empty());
    assert!(run(&mut s, "note.list", json!({}))["notes"].as_array().unwrap().is_empty());

    // Spans for a page that has text: refused, nothing changed.
    let texted = folder.path().join("2-99994_Rev_A.pdf");
    std::fs::write(&texted, synthetic_print(&[(600.0, 300.0, "2.362")])).unwrap();
    let err = s.execute("print.read", &json!({"path": texted.to_string_lossy(), "scan_spans": spans.to_string_lossy()})).unwrap_err().to_string();
    assert!(err.contains("text of its own"), "{err}");
    assert!(s.doc.manufacture.prints.is_empty());
}

/// A print dimensioned from a corner of the part that is not the model's origin: `print.rows`
/// names the print's zero and `print.zero_move` moves the part (and the print's notes) there as
/// one undo step (George, 2026-12-21: a button on the print card, never by itself).
#[test]
fn the_part_moves_to_the_prints_zero_on_a_press() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20}));
    for x in [10.0, 25.0] {
        run(&mut s, "solid.cylinder", json!({"radius": 3, "height": 20, "base": [x, 20, 0], "axis": [0, 0, 1], "operation": "cut"}));
    }
    let body = s.world_state().unwrap().bodies[0].name.clone();
    run(&mut s, "solid.move", json!({"bodies": [body], "translate": ["5 mm", "7 mm", "0 mm"]}));
    // A second body with no rows on the print stays where it is, and the answer names it.
    run(&mut s, "solid.box", json!({"length": 7, "width": 7, "height": 7, "corner": [200, 0, 0], "operation": "new", "body_name": "Other"}));
    let params = json!({
        "callouts": [
            {"number": 1, "page": 1, "kind": "tolerance_note", "place": "title_block", "lines": ["THREE PLACE DECIMAL: .005"], "defaults": [{"places": 3, "tolerance": 0.005}]},
            // The holes 10 mm (.394 in) and 25 mm (.984 in) from the left face (rows F1 and F2).
            // They count from the 0 printed in line with them.
            ordinate(2, ".000", 100.0, 50.0),
            ordinate(3, ".394", 112.0, 50.0),
            ordinate(4, ".984", 125.0, 50.0),
        ],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99997", "revision": "A"},
        "print": {"file": "2-99997_Rev_A.pdf"},
        "units": "in",
    });
    let put = run(&mut s, "print.to_model", params);
    let plane = put["plane"].as_u64().unwrap();
    let listed = run(&mut s, "print.rows", json!({"plane": plane}));
    let zero = &listed["prints"][0]["zero"];
    assert!((zero["zero_mm"][0].as_f64().unwrap() - 5.0).abs() < 1e-6, "{listed}");
    assert!(zero["zero_mm"][1].is_null() && zero["zero_mm"][2].is_null(), "{zero}");
    assert_eq!(zero["at_origin"], false, "{zero}");

    // A row accepted before the move keeps its value and its tie to the moved edges.
    let accepted = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}]}));
    let dimension = accepted["accepted"][0]["dimension"].clone();
    let on = accepted["accepted"][0]["plane"].as_u64().unwrap_or_else(|| panic!("{accepted}"));
    let dimension_now = |s: &mut Session| {
        let items = run(s, "annotation.list", json!({"plane": on}));
        let found = items["items"].as_array().unwrap().iter().find(|i| i["id"] == dimension).cloned();
        found.unwrap_or_else(|| panic!("{accepted} {items}"))
    };
    let before = dimension_now(&mut s);
    // Words dragged to a spot of their own go along with the part.
    run(&mut s, "print.move_words", json!({"plane": plane, "rows": [1], "at": [20.0, 30.0, 25.0]}));

    let moved = run(&mut s, "print.zero_move", json!({"plane": plane}));
    let words = s.doc.manufacture.prints[0].rows.iter().find(|r| r.number == 1).and_then(|r| r.words_at).expect("still dragged");
    assert!((words[0] - 15.0).abs() < 1e-6 && words[1..] == [30.0, 25.0], "{words:?}");
    assert!((moved["moved_mm"][0].as_f64().unwrap() + 5.0).abs() < 1e-6 && moved["moved_mm"][1] == 0.0, "{moved}");
    assert!((moved["moved_in"][0].as_f64().unwrap() + 5.0 / 25.4).abs() < 1e-9, "{moved}");
    assert_eq!(moved["bodies"], json!([body]), "{moved}");
    assert_eq!(moved["left_in_place"], json!(["Other"]), "{moved}");
    let after_move = dimension_now(&mut s);
    assert_ne!(after_move["status"], "lost", "{after_move}");
    assert_eq!(after_move["text"], before["text"], "{after_move}");
    assert_eq!(after_move["references"], before["references"], "{after_move}");
    let after = run(&mut s, "print.rows", json!({"plane": plane}));
    assert_eq!(after["prints"][0]["zero"]["at_origin"], true, "{after}");
    let again = s.execute("print.zero_move", &json!({"plane": plane})).unwrap_err().to_string();
    assert!(again.contains("already"), "{again}");

    // One undo puts the part and the print back.
    run(&mut s, "edit.undo", json!({}));
    let back = run(&mut s, "print.rows", json!({"plane": plane}));
    assert!((back["prints"][0]["zero"]["zero_mm"][0].as_f64().unwrap() - 5.0).abs() < 1e-6, "{back}");

    // With setups made, a setup on the moved part goes with it: its zero, its picked stock
    // body and its fixture body move the same distance, and nothing refuses. A second part's
    // setup stays exactly where it was, and so does a fixture both setups use; both are named.
    // One undo puts all of it back (Vera on #593).
    for (name, x) in [("Blank", -40), ("Part2", 300), ("Shared", 400)] {
        run(&mut s, "solid.box", json!({"length": 7, "width": 7, "height": 7, "corner": [x, 0, 0], "operation": "new", "body_name": name}));
    }
    let create = |s: &mut Session, params: Value| run(s, "cam.setup.create", params)["setup"].as_str().unwrap().to_string();
    let setup = create(
        &mut s,
        json!({"op_number": 10, "part_bodies": [body], "fixture_bodies": ["Other", "Shared"], "stock": {"kind": "body", "body": "Blank"}}),
    );
    let second = create(
        &mut s,
        json!({"op_number": 20, "part_bodies": ["Part2"], "fixture_bodies": ["Shared"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}),
    );
    let origin = |s: &Session, id: &str| s.doc.manufacture.setups.iter().find(|x| x.id == id).unwrap().wcs.origin;
    let name_of = |s: &Session, id: &str| s.doc.manufacture.setups.iter().find(|x| x.id == id).unwrap().name.clone();
    let x_of = |s: &Session, name: &str| {
        let st = s.world_state().unwrap();
        let b = st.bodies.iter().find(|b| b.name == name).unwrap();
        b.body.exact_bounds().unwrap().min.x
    };
    let watched = ["Other", "Blank", "Part2", "Shared"];
    let before: Vec<f64> = watched.iter().map(|n| x_of(&s, n)).collect();
    let (zero_before, second_before) = (origin(&s, &setup), origin(&s, &second));
    let carried = run(&mut s, "print.zero_move", json!({"plane": plane}));
    assert_eq!(carried["setups"], json!([name_of(&s, &setup)]), "{carried}");
    assert_eq!(carried["setups_left"], json!([name_of(&s, &second)]), "{carried}");
    assert_eq!(carried["shared"], json!(["Shared"]), "{carried}");
    assert_eq!(carried["left_in_place"], json!(["Part2", "Shared"]), "{carried}");
    assert!((origin(&s, &setup)[0] - (zero_before[0] - 5.0)).abs() < 1e-9 && origin(&s, &setup)[1] == zero_before[1], "{:?}", origin(&s, &setup));
    assert_eq!(origin(&s, &second), second_before);
    for (n, (name, was)) in watched.iter().zip(&before).enumerate() {
        let moved = if n < 2 { 5.0 } else { 0.0 };
        assert!((x_of(&s, name) - (was - moved)).abs() < 1e-6, "{name}: {}", x_of(&s, name));
    }
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(origin(&s, &setup), zero_before);
    for (name, was) in watched.iter().zip(&before) {
        assert!((x_of(&s, name) - was).abs() < 1e-9, "{name}");
    }

    // Stock typed in a setup is a component of the design of its own: it goes along once.
    let third = create(&mut s, json!({"op_number": 30, "part_bodies": [body], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}));
    let stock_of = |s: &Session, id: &str| {
        let component = s.doc.manufacture.setup(id).unwrap().stock_piece.as_ref().unwrap().component;
        let st = s.model.state();
        let of_it = st.bodies.iter().zip(s.doc.model_body_components(&st)).find(|(_, owner)| *owner == component).unwrap().0.name.clone();
        x_of(s, &of_it)
    };
    let (its, others) = (stock_of(&s, &third), stock_of(&s, &second));
    run(&mut s, "print.zero_move", json!({"plane": plane}));
    assert!((stock_of(&s, &third) - (its - 5.0)).abs() < 1e-6, "{its} {}", stock_of(&s, &third));
    assert!((stock_of(&s, &second) - others).abs() < 1e-9);
}

/// Read print finds the part's approved print where ProShop files it, with no browsing (George,
/// 2026-12-21): by the part number in any customer's folder, or from where the design is saved;
/// the job's revision first, else the newest; a person picks only when two could be the one.
#[test]
fn read_print_finds_the_parts_approved_print_by_itself() {
    let root = std::env::temp_dir().join(format!("print-find-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let part = root.join("SOME_CUSTOMER").join("2-99999");
    let prints = part.join("Approved_Prints");
    std::fs::create_dir_all(&prints).unwrap();
    std::fs::create_dir_all(part.join("CAM_Data")).unwrap();
    std::fs::create_dir_all(root.join("OTHER_CUSTOMER")).unwrap();
    for name in ["2-99999_Rev_A.pdf", "2-99999_Rev_B.pdf", "markup.pdf", "2-99999_Rev_C.step"] {
        std::fs::write(prints.join(name), b"%PDF-1.4").unwrap();
    }
    let mut s = Session::default();
    let customers = root.to_string_lossy().into_owned();
    let find = |s: &mut Session, p: Value| run(s, "print.find", p);
    let ends = |v: &Value, tail: &str| v["path"].as_str().is_some_and(|p| p.ends_with(tail));

    let a = find(&mut s, json!({"part": "2-99999", "revision": "a", "customers_folder": customers}));
    assert!(ends(&a, "2-99999_Rev_A.pdf") && a["how"] == "revision", "{a}");
    let newest = find(&mut s, json!({"part": "2-99999", "customers_folder": customers}));
    assert!(ends(&newest, "2-99999_Rev_B.pdf") && newest["how"] == "newest" && newest["why"].is_null(), "{newest}");
    // The job's revision has no print: a person picks, another revision is never read by itself.
    let gone = find(&mut s, json!({"part": "2-99999", "revision": "D", "customers_folder": customers}));
    assert!(gone["path"].is_null() && gone["why"].as_str().unwrap().contains("revision D"), "{gone}");
    assert_eq!(gone["choices"].as_array().unwrap().len(), 3, "{gone}");
    // A part number or revision with a path in it is refused, naming the field.
    for (field, bad) in [("part", "..\\..\\x"), ("part", "a/b"), ("revision", "C:"), ("part", "..")] {
        let err = s.execute("print.find", &json!({field: bad, "customers_folder": customers})).unwrap_err().to_string();
        assert!(err.contains(if field == "part" { "part number" } else { "revision" }), "{err}");
    }
    // No customers folder named: no scan, and nothing found by number alone.
    let unscanned = find(&mut s, json!({"part": "2-99999"}));
    assert!(unscanned["path"].is_null() && unscanned["choices"].as_array().unwrap().is_empty(), "{unscanned}");

    // From where the design is saved, with no job and no part number given.
    s.path = Some(part.join("CAM_Data").join("2-99999.sc").to_string_lossy().into_owned());
    let saved = find(&mut s, json!({"customers_folder": "/nowhere"}));
    assert_eq!(saved["part"], "2-99999", "{saved}");
    assert!(ends(&saved, "2-99999_Rev_B.pdf"), "{saved}");

    // Two files of the newest revision: a person picks.
    std::fs::write(prints.join("2-99999_REV_B.pdf"), b"%PDF-1.4").unwrap();
    let two = find(&mut s, json!({}));
    // Two files only where names differ by case (not on Windows' folders).
    #[cfg(not(windows))]
    {
        assert!(two["path"].is_null(), "{two}");
        assert!(two["choices"].as_array().unwrap().len() >= 2, "{two}");
    }
    #[cfg(windows)]
    let _ = two;

    // Nothing to find: said plainly.
    s.path = None;
    let none = find(&mut s, json!({"part": "NO-SUCH-PART", "customers_folder": customers}));
    assert!(none["path"].is_null() && none["why"].as_str().unwrap().contains("NO-SUCH-PART"), "{none}");
    let _ = std::fs::remove_dir_all(&root);
}

/// The revision's print is taken when it is listed twice (the same folder reached two ways), two
/// different prints of it are said to be two, and a folder that doesn't answer is named, never
/// passed over as "no print" (a print there was "not found", then found a minute later, 2026-12-24).
#[test]
fn a_print_is_not_called_missing_when_it_is_there_twice_or_a_folder_does_not_answer() {
    let root = tempfile::tempdir().unwrap();
    let prints = |customer: &str| {
        let folder = root.path().join(customer).join("2-77777").join("Approved_Prints");
        std::fs::create_dir_all(&folder).unwrap();
        folder
    };
    let (one, two) = (prints("A_CUSTOMER").join("2-77777_Rev_B.pdf"), prints("B_CUSTOMER").join("2-77777_Rev_B.pdf"));
    let write = |path: &std::path::Path, bytes: &[u8]| {
        std::fs::write(path, bytes).unwrap();
        let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        std::fs::File::options().write(true).open(path).unwrap().set_modified(when).unwrap();
    };
    write(&one, b"%PDF-1.4");
    write(&two, b"%PDF-1.4");
    let mut s = Session::default();
    let ask = json!({"part": "2-77777", "revision": "B", "customers_folder": root.path().to_string_lossy()});
    let same = run(&mut s, "print.find", ask.clone());
    assert!(same["path"].as_str().is_some_and(|p| p.ends_with("2-77777_Rev_B.pdf")) && same["how"] == "revision", "{same}");

    write(&two, b"%PDF-1.4 another print");
    let both = run(&mut s, "print.find", ask.clone());
    assert!(both["path"].is_null() && both["why"].as_str().unwrap().contains("2 prints for revision B"), "{both}");
    assert_eq!(both["choices"].as_array().unwrap().len(), 2, "{both}");

    // A folder that can't be asked (here a link that goes round to itself).
    #[cfg(unix)]
    {
        for customer in ["A_CUSTOMER", "B_CUSTOMER"] {
            let approved = root.path().join(customer).join("2-77777").join("Approved_Prints");
            std::fs::remove_dir_all(&approved).unwrap();
            if customer == "A_CUSTOMER" {
                std::os::unix::fs::symlink(&approved, &approved).unwrap();
            }
        }
        let silent = run(&mut s, "print.find", ask);
        let why = silent["why"].as_str().unwrap();
        assert!(silent["path"].is_null() && why.contains("didn't answer") && why.contains("A_CUSTOMER"), "{silent}");
        assert_eq!(silent["unread"].as_array().unwrap().len(), 1, "{silent}");

        // No revision asked for: the only print seen is read, and a newer one may be missed.
        write(&prints("B_CUSTOMER").join("2-77777_Rev_B.pdf"), b"%PDF-1.4");
        let ask = json!({"part": "2-77777", "customers_folder": root.path().to_string_lossy()});
        let seen = run(&mut s, "print.find", ask.clone());
        let why = seen["why"].as_str().unwrap_or_default();
        assert!(seen["path"].as_str().is_some_and(|p| p.ends_with("2-77777_Rev_B.pdf")), "{seen}");
        assert!(why.contains("a newer print may be there: press Read print again"), "{seen}");
        assert_eq!((seen["how"].as_str(), seen["revision"].as_str()), (Some("only"), Some("B")), "{seen}");

        // A folder this login may not open: asking again is no help (root opens every folder).
        use std::os::unix::fs::PermissionsExt;
        let part = root.path().join("A_CUSTOMER").join("2-77777");
        std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read_dir(&part).is_err() {
            let closed = run(&mut s, "print.find", ask);
            let why = closed["why"].as_str().unwrap_or_default();
            assert!(why.contains("can't be opened with this Windows login") && !why.contains("press Read print"), "{closed}");
        }
        std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// While a print is found and read the window can say which step it is on, and Stop ends it; the
/// match made beside the window is the one `print.read` takes, until the design changes.
#[test]
fn print_work_says_its_step_and_stops() {
    use solidcraft_engine::cmd::print_progress::{PRINT_STOPPED, PrintProgress, PrintStep};

    let _alone = READING_AHEAD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let folder = tempfile::tempdir().unwrap();
    for customer in 0..20 {
        std::fs::create_dir_all(folder.path().join(format!("CUSTOMER_{customer:02}"))).unwrap();
    }
    let input = solidcraft_engine::cmd::PrintFindInput {
        part: Some("2-99997".into()),
        customers_folder: Some(folder.path().to_string_lossy().into_owned()),
        ..Default::default()
    };
    let finding = PrintProgress::new(PrintStep::Finding { done: 0, total: 0 });
    let found = finding.run(|| solidcraft_engine::cmd::print_find_ahead(&input)).unwrap();
    assert!(found.path.is_none() && found.unread.is_empty(), "{found:?}");
    assert!(matches!(finding.step(), PrintStep::Finding { total: 20, .. }), "{:?}", finding.step());
    finding.stop();
    assert_eq!(finding.run(|| solidcraft_engine::cmd::print_find_ahead(&input)).unwrap_err(), PRINT_STOPPED);

    let mut s = drilled_block();
    let print = folder.path().join("2-99997_Rev_C.pdf");
    std::fs::write(&print, synthetic_print(&[(300.0, 400.0, ".394"), (600.0, 300.0, "2.362")])).unwrap();
    let path = print.to_string_lossy().into_owned();
    let last_match = |step| matches!(step, PrintStep::Matching { done, total } if done == total && total > 0);
    let reading = PrintProgress::new(PrintStep::Opening);
    reading.run(|| solidcraft_engine::cmd::print_read_ahead_for(s.scratch(), &path, None, None)).unwrap();
    assert!(last_match(reading.step()), "{:?}", reading.step());
    // Put on the model with the match made ahead: nothing is measured or matched again.
    let placing = PrintProgress::new(PrintStep::Laying);
    let ahead = placing.run(|| run(&mut s, "print.read", json!({"path": path})));
    assert_eq!(placing.step(), PrintStep::Laying, "matched again");
    run(&mut s, "edit.undo", json!({}));
    let plain = run(&mut s, "print.read", json!({"path": path}));
    assert_eq!((&ahead["callouts_read"], &ahead["notes"]), (&plain["callouts_read"], &plain["notes"]));
    run(&mut s, "edit.undo", json!({}));

    // The design changed since: matched again on what is there now.
    reading.run(|| solidcraft_engine::cmd::print_read_ahead_for(s.scratch(), &path, None, None)).unwrap();
    let body = s.world_state().unwrap().bodies[0].name.clone();
    run(&mut s, "solid.move", json!({"bodies": [body], "translate": [5, 0, 0]}));
    placing.run(|| run(&mut s, "print.read", json!({"path": path})));
    assert!(last_match(placing.step()), "{:?}", placing.step());

    // Stop: nothing comes of it.
    reading.stop();
    let copy = s.scratch();
    assert_eq!(reading.run(|| solidcraft_engine::cmd::print_read_ahead_for(copy, &path, None, None)).unwrap_err(), PRINT_STOPPED);
}

/// The feature list saved from the model for ProShop's inspection rows (cam-plan "Feature list
/// from the model for ProShop"): accepted rows are the person's, left-off rows are not written,
/// and each row's op is the person's pick, else the last setup cutting its faces (a chamfer op on
/// a hole's edge leaves the hole on the drill's setup), else none.
#[test]
fn the_feature_list_is_saved_from_the_model_with_the_op_that_checks_each_row() {
    use solidcraft_engine::doc::naming::{edge_names, face_names};
    let mut s = drilled_block();
    let params = json!({
        "callouts": [
            {"number": 1, "page": 1, "kind": "tolerance_note", "place": "title_block", "lines": ["THREE PLACE DECIMAL: .005"], "defaults": [{"places": 3, "tolerance": 0.005}]},
            {"number": 2, "page": 1, "kind": "hole", "count": 2, "value": 0.394, "places": 3, "diameter_sign": true, "thru": true, "lines": ["2X \u{00D8}.394 THRU"]},
            {"number": 3, "page": 1, "kind": "dimension", "value": 1.5752, "places": 4, "deviations": [0.0001, 0.0], "lines": ["1.5752 +.0001 -.0000"]},
            {"number": 4, "page": 1, "kind": "dimension", "value": 2.362, "places": 3, "lines": ["2.362"]},
        ],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99999", "revision": "B"},
        "print": {"file": "2-99999_Rev_B.pdf"},
        "units": "in",
    });
    let plane = run(&mut s, "print.to_model", params)["plane"].as_u64().unwrap();
    // F1 (the holes) and F3 (the 60 mm length) accepted; F2 left off.
    run(&mut s, "print.accept", json!({"plane": plane, "confirmed": true}));
    run(&mut s, "print.leave_off", json!({"plane": plane, "rows": [2]}));
    assert_eq!(s.doc.manufacture.prints[0].units, Some(solidcraft_cam_sheet::features::PrintUnits::Inches));

    // The faces each row was measured on, as op geometry refs.
    let record = s.doc.manufacture.prints[0].clone();
    let faces_of = |s: &Session, number: u32| -> Vec<String> {
        let st = s.world_state().unwrap();
        let row = record.rows.iter().find(|r| r.number == number).unwrap();
        row.size.as_ref().unwrap().candidates[0]
            .faces
            .iter()
            .map(|f| format!("{}::{}", f.body, face_names(st.body(&f.body).unwrap())[f.index]))
            .collect()
    };
    // The hole was found by its centre: its round face of 5 mm radius through (15, 20).
    let hole = {
        let st = s.world_state().unwrap();
        let b = &st.bodies[0];
        let index = (0..b.body.face_count())
            .find(|i| {
                matches!(solidcraft_engine::kernel::face_surface(&b.body, *i), Some(solidcraft_engine::kernel::FaceSurface::Cylinder { origin, radius, .. })
                    if (radius - 5.0).abs() < 1e-6 && (origin.x - 15.0).abs() < 1e-6 && (origin.y - 20.0).abs() < 1e-6)
            })
            .unwrap();
        format!("{}::{}", b.name, face_names(b)[index])
    };
    let end = faces_of(&s, 3)[0].clone();
    let body = hole.split("::").next().unwrap().to_owned();
    // An edge of the hole (its top rim): a chamfer there must not take the hole's diameter.
    let rim = {
        let st = s.world_state().unwrap();
        let b = st.body(&body).unwrap();
        let hole_index = face_names(b).iter().position(|n| hole.ends_with(&format!("::{n}"))).unwrap();
        let names = edge_names(b);
        let e = (0..names.len()).find(|e| b.body.topology().edge_faces(*e).contains(&hole_index)).unwrap();
        format!("{body}::{}", names[e])
    };

    run(
        &mut s,
        "cam.tools.add",
        json!({"tools": [{
            "id": "T1", "number": 1, "length_offset": 1, "diameter_offset": 1,
            "kind": "flat_end_mill", "description": "10 mm 3 flute", "vendor": null, "product_id": null,
            "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
            "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0,
            "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null, "presets": []
        }]}),
    );
    let setup = |s: &mut Session, op: u32| {
        run(s, "cam.setup.create", json!({"op_number": op, "part_bodies": [body], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))["setup"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let passes = json!({"top": 20.0, "bottom": 15.0, "stepdown": 2.5, "stepover": 4.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
    let add = |s: &mut Session, setup: &str, kind: Value| {
        run(
            s,
            "cam.operation.create",
            json!({"setup": setup, "tool": "T1", "kind": kind, "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0}),
        );
    };
    let op50 = setup(&mut s, 50);
    let op60 = setup(&mut s, 60);
    // OP50 drills the holes and cuts the end face; OP60 cuts the end face again (the later
    // one checks it) and chamfers the hole's rim.
    add(&mut s, &op50, json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}}));
    add(&mut s, &op50, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [end], "passes": passes}));
    add(&mut s, &op60, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [end], "passes": passes}));
    add(&mut s, &op60, json!({"kind": "three_axis", "strategy": "chamfer2d", "edges": [rim], "width": 0.5, "tip_offset": 0.2}));

    let rows = run(&mut s, "print.rows", json!({"plane": plane}));
    let listed = |n: u64| rows["prints"][0]["rows"].as_array().unwrap().iter().find(|r| r["number"] == n).unwrap().clone();
    assert_eq!(listed(1)["suggested_op"]["words"], "OP50", "{rows}");
    assert_eq!(listed(1)["suggested_op"]["how"], "cut", "{rows}");
    assert_eq!(listed(3)["suggested_op"]["words"], "OP60", "{rows}");

    let folder = std::env::temp_dir().join(format!("print-list-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let save = |s: &mut Session, overwrite: bool| {
        s.execute("print.features.save", &json!({"plane": plane, "folder": folder.to_string_lossy(), "overwrite": overwrite}))
    };
    let read = |path: &str| solidcraft_cam_sheet::features::from_json(&std::fs::read_to_string(path).unwrap()).unwrap();
    let saved = save(&mut s, false).unwrap();
    let path = saved["path"].as_str().unwrap().to_owned();
    assert!(path.ends_with("2-99999_REVB.features.json"), "{saved}");
    assert_eq!((saved["rows"].as_u64(), saved["written"].as_u64(), saved["left_off"].as_u64()), (Some(3), Some(2), Some(1)), "{saved}");
    let list = read(&path);
    assert!(list.warnings.iter().any(|w| w == "F2: left off on the print card"), "{:?}", list.warnings);
    let numbers: Vec<u32> = list.features.iter().map(|f| f.number).collect();
    assert_eq!(numbers, [1, 3]);
    let (f1, f3) = (&list.features[0], &list.features[1]);
    assert!(f1.accepted_by_person && f3.accepted_by_person);
    assert_eq!(
        f1.operation.as_ref().map(|o| (o.setup_id.as_str(), o.op_number)),
        Some((op50.as_str(), Some(50))),
        "the chamfer on its rim leaves the hole on the drill's setup"
    );
    assert_eq!(f3.operation.as_ref().and_then(|o| o.op_number), Some(60), "the later of two setups cutting the face");
    assert!((f1.model_value.unwrap() - 10.0 / 25.4).abs() < 1e-6, "in the print's inches: {:?}", f1.model_value);
    assert_eq!(list.created.as_deref(), saved["saved_at"].as_str());

    // Never replaced unasked.
    let again = save(&mut s, false).expect_err("already there").to_string();
    assert!(again.contains("already there"), "{again}");

    // A person's pick wins: F1 to OP60, F3 to final inspection; one undo takes the last back.
    let picked = run(&mut s, "print.check_op", json!({"plane": plane, "row": 1, "op": op60}));
    assert_eq!((picked["op"]["words"].as_str(), picked["op"]["how"].as_str()), (Some("OP60"), Some("picked")), "{picked}");
    run(&mut s, "print.check_op", json!({"plane": plane, "row": 3, "op": "final"}));
    save(&mut s, true).unwrap();
    let list = read(&path);
    assert_eq!(list.features[0].operation.as_ref().and_then(|o| o.op_number), Some(60));
    assert!(list.features[1].operation.is_none() && list.features[1].final_inspection);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc.manufacture.prints[0].rows.iter().find(|r| r.number == 3).unwrap().check_op, None);

    // A picked setup that is gone reads as no pick, named in a warning.
    run(&mut s, "cam.setup.delete", json!({"setup": op60}));
    save(&mut s, true).unwrap();
    let list = read(&path);
    assert_eq!(list.features[0].operation.as_ref().and_then(|o| o.op_number), Some(50));
    assert!(list.warnings.iter().any(|w| w == &format!("F1: its op (setup {op60}) is gone; suggested OP50")), "{:?}", list.warnings);

    // Refused plainly: an unknown plane, row or setup, and a folder that is a file.
    let refused = |s: &mut Session, id: &str, p: Value| s.execute(id, &p).expect_err("refused").to_string();
    assert!(refused(&mut s, "print.features.save", json!({"plane": plane + 999})).contains("no print"));
    assert!(refused(&mut s, "print.check_op", json!({"plane": plane, "row": 99, "op": "final"})).contains("not a row"));
    assert!(refused(&mut s, "print.check_op", json!({"plane": plane, "row": 1, "op": "nope"})).contains("no setup"));
    assert!(refused(&mut s, "print.features.save", json!({"plane": plane, "folder": path, "overwrite": true})).contains("not a folder"));
    let _ = std::fs::remove_dir_all(&folder);
}

/// A metric print's "30.00" with sizes 30.004 and 30.06 on the model, both inside its ±.13: the
/// one that reads as written (rounds to 30.00) is the match, not a pick between them; a hole
/// note's count line set right-aligned is part of the note.
#[test]
fn the_size_that_reads_as_written_is_the_match() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20}));
    for x in [15.0, 45.004, 30.06] {
        run(&mut s, "solid.cylinder", json!({"radius": 5, "height": 20, "base": [x, 20, 0], "axis": [0, 0, 1], "operation": "cut"}));
    }
    let callouts = json!([
        {"number": 1, "kind": "dimension", "value": 30.0, "places": 2, "bracketed": 1.181},
        {"number": 2, "kind": "tolerance_note", "defaults": [{"places": 2, "tolerance": 0.13}]},
    ]);
    let reply = run(&mut s, "print.match", json!({"callouts": callouts.clone()}));
    let r = row(&reply, 1);
    assert_eq!(r["status"], "matched", "{r}");
    assert_eq!(r["candidates"][0]["what"], "hole_spacing", "{r}");
    assert!((r["candidates"][0]["size"].as_f64().unwrap() - 30.004).abs() < 1e-6, "{r}");
    assert!(r["candidates"].as_array().unwrap().iter().any(|c| c["what"] == "hole_to_face" && c["within"] == true), "{r}");

    // Two different sizes that both read 30.00 as written stay a person's pick (Vera).
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 80, "width": 40, "height": 20}));
    for x in [10.0, 40.004, 70.0] {
        run(&mut s, "solid.cylinder", json!({"radius": 5, "height": 20, "base": [x, 20, 0], "axis": [0, 0, 1], "operation": "cut"}));
    }
    let reply = run(&mut s, "print.match", json!({"callouts": callouts}));
    let r = row(&reply, 1);
    assert_eq!(r["status"], "several", "{r}");
}

/// A row a person kept as an OK'd note is listed with no model value and no in/out verdict (Vera:
/// it is a note, not a measured size), taken from the model now, not the copy kept at reading.
#[test]
fn a_row_kept_as_a_note_has_no_model_value_in_the_feature_list() {
    let mut s = drilled_block();
    let params = json!({
        "callouts": [
            {"number": 1, "page": 1, "kind": "dimension", "value": 2.362, "places": 3, "lines": ["2.362"]},
            {"number": 2, "page": 1, "kind": "dimension", "value": 2.362, "places": 3, "deviations": [0.005, -0.005], "lines": ["2.362 \u{00B1}.005"]},
        ],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99996", "revision": "A"},
        "print": {"file": "2-99996_Rev_A.pdf"},
        "units": "in",
    });
    let plane = run(&mut s, "print.to_model", params)["plane"].as_u64().unwrap();
    // F1 has no tolerance: accepted by itself, it is kept as a note. F2 is a dimension.
    let kept = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}]}));
    assert!(kept["accepted"][0]["kept_as_note"].is_string(), "{kept}");
    run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 2}]}));
    let dir = std::env::temp_dir().join(format!("print-note-list-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let saved = run(&mut s, "print.features.save", json!({"plane": plane, "folder": dir.to_string_lossy(), "overwrite": true}));
    let listed = |saved: &Value| {
        let text = std::fs::read_to_string(saved["path"].as_str().unwrap()).unwrap();
        solidcraft_cam_sheet::features::from_json(&text).unwrap()
    };
    let list = listed(&saved);
    // One limit alone still says when the size (60.000 mm on a 59.995 mm callout) is past it.
    let mut alone = |upper: Option<f64>, lower: Option<f64>| {
        let prints = &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).prints;
        let size = prints[0].rows.iter_mut().find(|r| r.number == 2).unwrap().size.as_mut().unwrap();
        (size.upper, size.lower) = (upper, lower);
        let saved = run(&mut s, "print.features.save", json!({"plane": plane, "folder": dir.to_string_lossy(), "overwrite": true}));
        listed(&saved).features[1].in_tolerance
    };
    assert_eq!(alone(Some(0.001), None), Some(false), "over the upper limit");
    assert_eq!(alone(Some(0.1), None), Some(true));
    assert_eq!(alone(None, Some(0.01)), Some(false), "under the lower limit");
    assert_eq!(alone(None, None), None, "no limits, no verdict");
    std::fs::remove_dir_all(&dir).ok();
    let (f1, f2) = (&list.features[0], &list.features[1]);
    assert!(f1.accepted_by_person && f1.model_value.is_none() && f1.in_tolerance.is_none(), "{f1:?}");
    assert!(f2.model_value.is_some_and(|v| (v - 2.362).abs() < 1e-3) && f2.in_tolerance == Some(true), "{f2:?}");
}

#[test]
fn a_tagged_copy_of_the_print_has_each_rows_number_beside_its_callout() {
    let mut s = drilled_block();
    let folder = tempfile::tempdir().unwrap();
    let print = folder.path().join("2-99997_Rev_C.pdf");
    let original = synthetic_print(&[(300.0, 500.0, "2X \\330.394 THRU"), (600.0, 300.0, "2.362")]);
    std::fs::write(&print, &original).unwrap();
    let plane = run(&mut s, "print.read", json!({"path": print.to_string_lossy()}))["plane"].as_u64().unwrap();
    let listed = run(&mut s, "print.rows", json!({}));
    let rows = listed["prints"][0]["rows"].as_array().unwrap().clone();
    assert!(rows.iter().all(|r| r["page"] == 1 && r["area"].as_array().is_some_and(|a| a.len() == 4)), "each row says where it is: {listed}");

    let out = folder.path().join("2-99997_Rev_C_Tagged.pdf");
    let made = run(&mut s, "print.tagged_copy", json!({"plane": plane, "pdf": print.to_string_lossy(), "out": out.to_string_lossy()}));
    assert_eq!(made["drawn"].as_u64(), Some(rows.len() as u64), "{made}");
    assert!(made["skipped"].as_array().unwrap().is_empty(), "{made}");
    assert_eq!(std::fs::read(&print).unwrap(), original, "the print itself is never written");
    let text = solidcraft_io::print_read::read_print_text(&std::fs::read(&out).unwrap()).unwrap();
    let spans = &text.pages[0].spans;
    for row in &rows {
        let number = row["number"].as_u64().unwrap().to_string();
        let left = row["area"][0].as_f64().unwrap() * text.pages[0].width_mm;
        let tag = spans.iter().find(|t| t.text == number).unwrap_or_else(|| panic!("tag {number}: {spans:?}"));
        assert!(tag.at[0] < left, "tag {number} at {:?}, left of {left} mm", tag.at);
    }

    // Never over a file, never in Approved_Prints, never from another PDF.
    let again = s.execute("print.tagged_copy", &json!({"plane": plane, "pdf": print.to_string_lossy(), "out": out.to_string_lossy()}));
    assert!(again.is_err(), "an existing file is never replaced");
    let approved = folder.path().join("Approved_Prints");
    std::fs::create_dir(&approved).unwrap();
    let err = s
        .execute("print.tagged_copy", &json!({"plane": plane, "pdf": print.to_string_lossy(), "out": approved.join("x.pdf").to_string_lossy()}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("Approved_Prints"), "{err}");
    std::fs::create_dir_all(folder.path().join("APPROVED_PRINTS")).unwrap();
    for out in [approved.join("x.pdf"), folder.path().join("APPROVED_PRINTS").join("y.pdf")] {
        let refused = s.execute("print.tagged_copy", &json!({"plane": plane, "pdf": print.to_string_lossy(), "out": out.to_string_lossy()}));
        assert!(refused.is_err(), "{}: any case", out.display());
    }
    assert!(!approved.join("x.pdf").exists() && !folder.path().join("APPROVED_PRINTS").join("y.pdf").exists());
    // Windows drops a folder name's trailing dots and spaces: these are that folder too.
    for name in ["Approved_Prints.", "Approved_Prints ", "approved_prints. ."] {
        let dir = folder.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("z.pdf");
        let refused = s.execute("print.tagged_copy", &json!({"plane": plane, "pdf": print.to_string_lossy(), "out": out.to_string_lossy()}));
        assert!(refused.is_err_and(|e| e.to_string().contains("Approved_Prints")), "{name:?}");
        assert!(!out.exists());
    }
    let other = folder.path().join("other.pdf");
    std::fs::write(&other, synthetic_print(&[(600.0, 300.0, "2.362")])).unwrap();
    let err = s
        .execute("print.tagged_copy", &json!({"plane": plane, "pdf": other.to_string_lossy(), "out": folder.path().join("y.pdf").to_string_lossy()}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("not the print the list was read from"), "{err}");
    assert!(!folder.path().join("y.pdf").exists());
}

/// Only the newest revision's sizes lie on the part: laying another print of the part hides the
/// first one's views on the same sides, and says so.
#[test]
fn a_new_revisions_views_hide_the_old_ones() {
    let mut s = drilled_block();
    let folder = tempfile::tempdir().unwrap();
    // Two files that differ, as a revision's would: a short line far from the views.
    let mut prints = Vec::new();
    for (rev, more) in [("C", ""), ("D", "1100 700 m 1130 700 l S ")] {
        let path = folder.path().join(format!("2-99997_Rev_{rev}.pdf"));
        std::fs::write(&path, block_pages(1, more)).unwrap();
        let pdf = path.to_string_lossy().to_string();
        let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
        let laid = run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
        prints.push((plane, laid));
    }
    assert_ne!(prints[0].0, prints[1].0);
    assert_eq!(prints[0].1["switched_off"], json!([]));
    let off = &prints[1].1["switched_off"];
    assert!(off.as_array().unwrap().len() == 2 && off.to_string().contains("top of 2-99997 Rev C"), "{off}");
    let shown = |s: &Session, laid: &Value| -> Vec<bool> {
        let ids = laid["views"].as_array().unwrap().iter().map(|v| v["canvas"].as_u64());
        ids.map(|id| s.doc.canvases.iter().find(|c| c.id.number() == id).unwrap().visible).collect()
    };
    assert_eq!((shown(&s, &prints[0].1), shown(&s, &prints[1].1)), (vec![false; 2], vec![true; 2]));
    // Undone with the views it came with.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(shown(&s, &prints[0].1), [true; 2]);
}

/// A long print lays no more views than the design keeps, so every one can be taken off again.
#[test]
fn a_long_print_lays_no_more_views_than_are_kept() {
    let mut s = drilled_block();
    let folder = tempfile::tempdir().unwrap();
    let print = folder.path().join("2-99997_Rev_E.pdf");
    // The right side beside the front, in line with it: three views a page.
    let (x, d, h) = (300.0 + 100.0 * PT, 40.0 * PT, 20.0 * PT);
    std::fs::write(&print, block_pages(9, &format!("1 w {x} 250 {d} {h} re S "))).unwrap();
    let pdf = print.to_string_lossy().to_string();
    let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
    let canvases = s.doc.canvases.len();
    let laid = run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
    let most = solidcraft_engine::doc::manufacture_print::MAX_LAID;
    assert_eq!(laid["views"].as_array().unwrap().len(), most, "{laid}");
    assert!(laid["left"].to_string().contains("page 9: "), "{laid}");
    assert_eq!(s.doc.canvases.len(), canvases + most);
    let off = run(&mut s, "print.edit_views", json!({"plane": plane, "remove": true}));
    assert_eq!((off["removed"].as_u64(), s.doc.canvases.len()), (Some(most as u64), canvases));
}

/// A print that never says its unit is read in the one the model's sizes fit (2026-12-23:
/// read in inches, every callout was "not found on the model").
#[test]
fn a_print_that_does_not_say_its_unit_is_read_in_the_one_the_model_fits() {
    let mut s = drilled_block();
    let metric = |stated: &[&str]| {
        json!([
            {"number": 1, "kind": "hole", "count": 2, "value": 10.0, "places": 1, "diameter_sign": true, "thru": true},
            {"number": 2, "kind": "dimension", "value": 60.0, "places": 1},
            {"number": 3, "kind": "dimension", "value": 40.0, "places": 1},
            {"number": 4, "kind": "radius", "value": 3.0, "places": 1},
            {"number": 5, "kind": "note", "lines": stated},
        ])
    };
    let reply = run(&mut s, "print.match", json!({"callouts": metric(&["LH FINGER"])}));
    assert_eq!((&reply["units"], &reply["units_from"]), (&json!("mm"), &json!("model")), "{reply}");
    for n in 1..=3 {
        assert_eq!(row(&reply, n)["status"], "matched", "{reply}");
    }
    // What the print says itself is never overruled.
    let reply = run(&mut s, "print.match", json!({"callouts": metric(&["ALL DIMENSIONS IN INCHES"])}));
    assert_eq!((&reply["units"], &reply["units_from"]), (&json!("in"), &json!("note")), "{reply}");
    // These words, and no others.
    let reply = run(&mut s, "print.match", json!({"callouts": [{"number": 1, "kind": "note", "lines": ["METRIC LIMITS"]}]}));
    assert_eq!((&reply["units"], &reply["units_from"]), (&json!("mm"), &json!("note")), "{reply}");
    // One or two sizes can fit by chance: still inches.
    let few = json!([{"number": 1, "kind": "dimension", "value": 60.0, "places": 1}, {"number": 2, "kind": "dimension", "value": 40.0, "places": 1}]);
    let reply = run(&mut s, "print.match", json!({"callouts": few}));
    assert_eq!((&reply["units"], &reply["units_from"]), (&json!("in"), &json!("default")), "{reply}");
}

#[test]
fn a_row_accepted_in_the_other_unit_keeps_its_size_in_the_saved_list() {
    let folder = tempfile::tempdir().unwrap();
    let print = folder.path().join("2-99994_Rev_A.pdf");
    // The deviations stacked beside the size, as a CAD print writes them.
    let sizes = [(300.0, 500.0, "1.575"), (327.0, 505.0, "+.005"), (327.0, 495.0, "-.002"), (600.0, 300.0, "2.362")];
    std::fs::write(&print, synthetic_print(&sizes)).unwrap();
    let path = print.to_string_lossy().into_owned();
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20}));
    let plane = run(&mut s, "print.read", json!({"path": path, "units": "in"}))["plane"].clone();
    let find = |s: &mut Session, text: &str| {
        let rows = run(s, "print.rows", json!({}))["prints"][0]["rows"].clone();
        rows.as_array().unwrap().iter().find(|r| r["text"].as_str().unwrap().contains(text)).unwrap().clone()
    };
    let number = find(&mut s, "1.575")["number"].as_u64().unwrap();
    let taken = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": number}]}));
    assert_eq!(find(&mut s, "1.575")["state"], "accepted", "{taken}");
    let list = |s: &mut Session| {
        let saved = run(s, "print.features.save", json!({"plane": plane, "folder": folder.path().to_string_lossy(), "overwrite": true}));
        solidcraft_cam_sheet::features::from_json(&std::fs::read_to_string(saved["path"].as_str().unwrap()).unwrap()).unwrap()
    };
    let near = |a: Option<f64>, b: f64| (a.unwrap() - b).abs() < 1e-6;

    let again = run(&mut s, "print.read", json!({"path": path, "units": "mm"}));
    assert_eq!(again["plane"], plane, "the same print");
    let kept = find(&mut s, "1.575");
    assert_eq!((&kept["state"], &kept["read_in"]), (&json!("accepted"), &json!("in")));
    let metric = list(&mut s);
    assert_eq!(metric.units, solidcraft_cam_sheet::features::PrintUnits::Millimetres);
    let f = metric.features.iter().find(|f| u64::from(f.number) == number).unwrap();
    // 1.575 in is 40.005 mm, +.005 is 0.127 mm and -.002 is -0.0508 mm, on the block's 40 mm.
    assert!(near(f.nominal, 40.005) && near(f.upper, 0.127) && near(f.lower, -0.0508) && near(f.model_value, 40.0) && f.places == Some(3), "{f:?}");
    assert!(metric.warnings.iter().any(|w| w.starts_with(&format!("F{number}: read in inches"))), "{:?}", metric.warnings);

    // Back in inches it is the print's own again.
    run(&mut s, "print.read", json!({"path": path, "units": "in"}));
    assert!(find(&mut s, "1.575")["read_in"].is_null());
    let inch = list(&mut s);
    let f = inch.features.iter().find(|f| u64::from(f.number) == number).unwrap();
    assert!(near(f.nominal, 1.575) && near(f.model_value, 40.0 / 25.4), "{f:?}");
}

#[test]
fn a_prints_section_moves_to_the_prints_zero_with_the_part() {
    use solidcraft_engine::doc::PlaneRef;
    use solidcraft_engine::doc::canvas::Canvas;
    use solidcraft_engine::doc::manufacture_print::LaidView;

    // Its corner at x = 5; the holes 10 and 25 mm from its left face name the print's zero.
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [5, 0, 0]}));
    for x in [15.0, 30.0] {
        run(&mut s, "solid.cylinder", json!({"radius": 3, "height": 20, "base": [x, 20, 0], "axis": [0, 0, 1], "operation": "cut"}));
    }
    let params = json!({
        "callouts": [
            {"number": 1, "page": 1, "kind": "tolerance_note", "place": "title_block", "lines": ["THREE PLACE DECIMAL: .005"], "defaults": [{"places": 3, "tolerance": 0.005}]},
            ordinate(2, ".000", 100.0, 50.0),
            ordinate(3, ".394", 112.0, 50.0),
            ordinate(4, ".984", 125.0, 50.0),
        ],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99997", "revision": "A"},
        "print": {"file": "2-99997_Rev_A.pdf"},
        "units": "in",
    });
    let plane = run(&mut s, "print.to_model", params)["plane"].as_u64().unwrap();
    // A section laid through the first hole, just off its saved cut, which is on show.
    run(&mut s, "inspect.section", json!({"plane": {"origin": [15, 0, 0], "normal": [1, 0, 0]}}));
    run(&mut s, "inspect.section.save", json!({"name": "Print: Section A-A"}));
    let stands = cad_values::Plane { origin: cad_values::Vec3::new(15.03, 0.0, 0.0), x: cad_values::Vec3::Y, y: cad_values::Vec3::Z };
    let id = s.doc_mut().new_object_id().unwrap();
    s.doc_mut().canvases.push(Canvas {
        id,
        name: "Print: Section A-A".into(),
        format: "png".into(),
        data: Vec::new().into(),
        pixels: [1, 1],
        orientation: 1,
        plane: PlaneRef::Offset { base: Box::new(PlaneRef::Custom { plane: stands }), distance: "0 mm".into() },
        center: cad_values::Vec2::new(0.0, 0.0),
        width: 40.0,
        angle: 0.0,
        opacity: 1.0,
        flip: false,
        visible: true,
        locked: false,
        component: 0,
        anchor: None,
    });
    let laid = LaidView { canvas: id.number().unwrap(), side: "section a-a".into(), page: 1, area: [0.1, 0.1, 0.4, 0.4], texts: None };
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).prints[0].laid.push(laid);

    let moved = run(&mut s, "print.zero_move", json!({"plane": plane}));
    assert!((moved["moved_mm"][0].as_f64().unwrap() + 5.0).abs() < 1e-6, "{moved}");
    assert!((s.doc.saved_sections[0].planes[0].origin.x - 10.0).abs() < 1e-6, "{:?}", s.doc.saved_sections);
    assert!(s.section.len() == 1 && (s.section[0].origin.x - 10.0).abs() < 1e-6, "{:?}", s.section);
    // Still its canvas's cut: hiding that makes the part whole.
    run(&mut s, "print.edit_views", json!({"plane": plane, "visible": false}));
    assert!(s.section.is_empty());
}

/// What each dimension was put between, on its plane, in inches: left, right, bottom and top.
fn reach(s: &Session) -> Vec<(String, [f64; 4])> {
    const IN: f64 = 25.4;
    let planes = s.doc.annotations.planes.iter();
    let of = |pl: &solidcraft_doc::annotations::AnnotationPlane| {
        let box_of = |c: &solidcraft_sketch::Curve| {
            let [x0, x1, y0, y1] = match &c.kind {
                solidcraft_sketch::CurveKind::Line { a, b } => {
                    let (a, b) = (pl.sketch.points[*a].pos, pl.sketch.points[*b].pos);
                    [a.x.min(b.x), a.x.max(b.x), a.y.min(b.y), a.y.max(b.y)]
                }
                solidcraft_sketch::CurveKind::Circle { c, r } => {
                    let c = pl.sketch.points[*c].pos;
                    [c.x - r, c.x + r, c.y - r, c.y + r]
                }
                other => panic!("{other:?}"),
            };
            (format!("{}/{}", pl.id, c.id), [x0, x1, y0, y1].map(|v| v / IN))
        };
        pl.sketch.curves.iter().map(box_of).collect::<Vec<_>>()
    };
    planes.flat_map(of).collect()
}

/// Sizes counted from a bore's center, each on one straight line to the hole it is for: a 0 is as
/// often on a bore as on a face, and the same size is on both sides of it (2026-12-25).
#[test]
fn a_size_counted_from_a_bore_goes_to_the_hole_its_line_stands_at() {
    const IN: f64 = 25.4;
    let holes = [(1.0, 0.1), (2.5, 0.1), (4.0, 0.4), (5.5, 0.1), (7.0, 0.1)];
    let (x, y) = (|v: f64| 200.0 + v * 72.0, |v: f64| 420.0 + v * 72.0);
    let under = y(0.0) - 40.0;
    let told = |lines: bool| {
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 8.0 * IN, "width": 1.8 * IN, "height": 0.5 * IN}));
        let mut drawn = format!("1 w {} {} {} {} re S ", x(0.0), y(0.0), 8.0 * 72.0, 1.8 * 72.0);
        for (at, r) in holes {
            run(
                &mut s,
                "solid.cylinder",
                json!({"radius": r * IN, "height": 0.5 * IN, "base": [at * IN, IN, 0.0], "axis": [0, 0, 1], "operation": "cut"}),
            );
            drawn += &circle([x(at), y(1.0)], r * 72.0);
            if lines {
                drawn += &format!("0.5 w {0} {1} m {0} {2} l S ", x(at), under + 10.0, y(1.0));
            }
        }
        let words = [(1.0, "3.000"), (2.5, "1.500"), (4.0, ".000"), (5.5, "1.500"), (7.0, "3.000")];
        let folder = tempfile::tempdir().unwrap();
        let print = folder.path().join("2-99992_Rev_A.pdf");
        std::fs::write(&print, drawn_print(&words.map(|(at, t)| ((x(at) - 10.0) as f32, under as f32, t)), &drawn)).unwrap();
        let pdf = print.to_string_lossy().to_string();
        let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
        run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
        let listed = run(&mut s, "print.rows", json!({"plane": plane}));
        let rows: Vec<(u64, f64)> = listed["prints"][0]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["text"].as_str().is_some_and(|t| t.contains("1.500") || t.contains("3.000")))
            .map(|r| (r["number"].as_u64().unwrap(), r["area"][0].as_f64().unwrap()))
            .collect();
        assert_eq!(rows.len(), 4, "{listed}");
        assert!((listed["prints"][0]["zero"]["zero_mm"][0].as_f64().unwrap() - 4.0 * IN).abs() < 1e-6, "{listed}");
        // What each was put between, across the part, left to right on the sheet.
        let mut rows = rows;
        rows.sort_by(|a, b| a.1.total_cmp(&b.1));
        rows.iter()
            .map(|(n, _)| {
                let before = reach(&s);
                // With another, as Accept all does it.
                let asked = json!([{"number": n, "plus_mm": 0.127, "minus_mm": 0.127}, {"number": 999}]);
                let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": asked}));
                done["accepted"].as_array().unwrap().first()?;
                let new = reach(&s).into_iter().filter(|c| !before.contains(c));
                Some(new.fold([f64::MAX, f64::MIN], |e, (_, c)| [e[0].min(c[0]), e[1].max(c[1])]))
            })
            .collect::<Vec<_>>()
    };
    let got = told(true);
    for (got, want) in got.iter().zip([[0.9, 4.4], [2.4, 4.4], [3.6, 5.6], [3.6, 7.1]]) {
        assert!(got.is_some_and(|g| (g[0] - want[0]).abs() < 1e-6 && (g[1] - want[1]).abs() < 1e-6), "{got:?} is not {want:?}");
    }
    // The holes are alike on both sides: with no line, none is told, and none is guessed.
    assert_eq!(told(false), [None, None, None, None]);
}

/// The printed 0 is on one side of the view and most of its sizes on the other: their own lines, each
/// level with its hole, tell what they are counted from (tags 6, 14 and 15 of the same print).
#[test]
fn sizes_across_the_view_from_their_zero_go_to_the_holes_their_lines_stand_at() {
    const IN: f64 = 25.4;
    // x, up and radius: a bore, and four holes .6 and .9 over and under it. The first two are .6 from
    // the edges as well.
    let bore = (4.0, 1.2, 0.3);
    let holes = [(2.0, 1.8, 0.1), (2.7, 0.3, 0.1), (6.0, 0.6, 0.1), (5.5, 2.1, 0.1)];
    let (x, y) = (|v: f64| 200.0 + v * 72.0, |v: f64| 300.0 + v * 72.0);
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 8.0 * IN, "width": 2.4 * IN, "height": 0.5 * IN}));
    let mut drawn = format!("1 w {} {} {} {} re S ", x(0.0), y(0.0), 8.0 * 72.0, 2.4 * 72.0);
    for (at, up, r) in [&[bore], &holes[..]].concat() {
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": r * IN, "height": 0.5 * IN, "base": [at * IN, up * IN, 0.0], "axis": [0, 0, 1], "operation": "cut"}),
        );
        drawn += &circle([x(at), y(up)], r * 72.0);
    }
    // The words left and right of the view, each with a level line to its hole.
    let (left, right) = (x(0.0) - 60.0, x(8.0) + 40.0);
    let mut words = Vec::new();
    for ((at, up, _), text) in [bore, holes[0], holes[1], holes[2], holes[3]].into_iter().zip([".000", ".600", ".900", ".600", ".900"]) {
        let (from, to) = if at < 5.0 { (left, left + 26.0) } else { (right, right - 4.0) };
        drawn += &format!("0.5 w {to} {0} m {1} {0} l S ", y(up), x(at));
        words.push((from as f32, (y(up) - 3.5) as f32, text));
    }
    let folder = tempfile::tempdir().unwrap();
    let print = folder.path().join("2-99991_Rev_A.pdf");
    std::fs::write(&print, drawn_print(&words, &drawn)).unwrap();
    let pdf = print.to_string_lossy().to_string();
    let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
    run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
    let listed = run(&mut s, "print.rows", json!({"plane": plane}));
    assert!(listed["prints"][0]["zero"].is_null(), "too few in line with the 0 to say: {listed}");
    // Settled together they go where each goes by itself, and it changes nothing.
    let settled = run(&mut s, "print.compare_places", json!({"plane": plane}));
    assert_eq!(settled["rows"].as_array().unwrap().iter().filter(|r| r["why"] == "counted from where its view counts").count(), 4, "{settled}");
    for row in settled["rows"].as_array().unwrap() {
        assert_eq!(row["today"], row["together"], "{settled}");
    }
    let rows = listed["prints"][0]["rows"].as_array().unwrap();
    for (on_left, text, want) in [(true, ".600", [0.9, 1.9]), (true, ".900", [0.2, 1.5]), (false, ".600", [0.5, 1.5]), (false, ".900", [0.9, 2.2])] {
        let here = |r: &&Value| r["text"].as_str().is_some_and(|t| t.contains(text)) && (r["area"][0].as_f64().unwrap() < 0.3) == on_left;
        let number = &rows.iter().find(here).unwrap_or_else(|| panic!("no {text}: {listed}"))["number"];
        let before = reach(&s);
        let asked = json!([{"number": number, "plus_mm": 0.127, "minus_mm": 0.127}, {"number": 999}]);
        let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": asked}));
        assert_eq!(done["accepted"].as_array().map(Vec::len), Some(1), "{text}: {done}");
        let new = reach(&s).into_iter().filter(|c| !before.contains(c));
        let got = new.fold([f64::MAX, f64::MIN], |e, (_, c)| [e[0].min(c[2]), e[1].max(c[3])]);
        assert!((got[0] - want[0]).abs() < 1e-6 && (got[1] - want[1]).abs() < 1e-6, "{text}: {got:?} is not {want:?}");
    }
}

/// More holes at one height than a size keeps, so today's matching can't tell and waits. Settled with
/// its view, the height counted from the 0 goes where its own line stands: a hole left out at the
/// same height is the same place. Without that line it waits, and so it does when what was left out
/// are other sizes that read the same.
#[test]
fn a_height_many_holes_share_is_settled_by_its_own_line_from_the_zero() {
    const IN: f64 = 25.4;
    let (x, y) = (|v: f64| 200.0 + v * 72.0, |v: f64| 300.0 + v * 72.0);
    // The last has two sizes as near to 1.00, .995 and 1.005, one from each edge: a person picks today.
    // Or many .995 from the far edge, which fill the list, and one of each from the 0: the 1.005 is
    // on the list, which goes by x, and the .995 its line stands at is not.
    let cases = [
        (true, 18, 0.0, 2.0, true, None),
        (false, 18, 0.0, 2.0, false, None),
        (true, 18, 0.0004, 2.0, false, None),
        (true, 1, 0.0, 1.995, true, None),
        (true, 18, 0.0, 3.005, false, None),
        // The two sizes, whichever is listed first, by itself and by Accept all.
        (true, 1, 0.0, 1.995, true, Some((0.995, false))),
        (true, 1, 0.0, 1.995, true, Some((1.005, false))),
        (true, 1, 0.0, 1.995, true, Some((0.995, true))),
        (true, 1, 0.0, 1.995, true, Some((1.005, true))),
    ];
    for (line, many, step, far, wants, first) in cases {
        let low = if far == 2.0 { 1.0 } else { 0.995 };
        let (wide, of_row, at_low, top) = if far > 2.0 { (4.0, far, 7.56, 2.35) } else { (3.0, low, 0.42, far) };
        // The highest hole is as far from the other edge as well.
        let last = if far > 2.0 { vec![(0.7, top), (at_low, low), (0.42, 1.005)] } else { vec![(0.7, top)] };
        let row = (1..=many).map(|k| (0.42 * f64::from(k), of_row + step * f64::from(k - 1)));
        let holes = row.chain([(0.7, 0.6), (0.7, 1.7)]).chain(last);
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 8.0 * IN, "width": wide * IN, "height": 0.5 * IN}));
        let mut drawn = format!("1 w {} {} {} {} re S ", x(0.0), y(0.0), 8.0 * 72.0, wide * 72.0);
        for (at, up) in holes {
            let hole = json!({"radius": 0.1 * IN, "height": 0.5 * IN, "base": [at * IN, up * IN, 0.0], "axis": [0, 0, 1], "operation": "cut"});
            run(&mut s, "solid.cylinder", hole);
            drawn += &circle([x(at), y(up)], 7.2);
        }
        let text = if step > 0.0 || far != 2.0 { "1.00" } else { "1.000" };
        let high = format!("{top:.3}");
        let mut words = Vec::new();
        for (up, text, to) in [(0.0, ".000", 0.0), (0.6, ".600", 0.7), (low, text, at_low), (1.7, "1.700", 0.7), (top, high.as_str(), 0.7)] {
            words.push(((x(0.0) - 60.0) as f32, (y(up) - 3.5) as f32, text));
            if line || up != low {
                drawn += &format!("0.5 w {} {2} m {} {2} l S ", x(0.0) - 34.0, x(to), y(up));
            }
        }
        let folder = tempfile::tempdir().unwrap();
        let print = folder.path().join("2-99994_Rev_A.pdf");
        std::fs::write(&print, drawn_print(&words, &drawn)).unwrap();
        let pdf = print.to_string_lossy().to_string();
        let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
        run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
        let settled = run(&mut s, "print.compare_places", json!({"plane": plane}));
        let of =
            |text: &str| settled["rows"].as_array().unwrap().iter().find(|r| r["text"] == text).unwrap_or_else(|| panic!("no {text}: {settled}"));
        assert!(of("1.700")["together"].is_array(), "{settled}");
        let ours = of(text);
        assert!(ours["today"].is_null(), "line {line}, {many} holes, step {step}: {ours}");
        assert_eq!(ours["together"].is_array(), wants, "line {line}, {many} holes, step {step}: {ours}");
        if let Some(id) = ours["together"][0].as_u64() {
            let place = settled["places"].as_array().unwrap().iter().find(|p| p["number"] == id).unwrap();
            let at = ["from", "to"].map(|end| place[end].as_f64().unwrap());
            assert!(at[0].abs() < 1e-6 && (at[1] - low * IN).abs() < 1e-6 && place["along"][1].as_f64().unwrap().abs() > 0.99, "{place}");
        }
        // Accepted with another, as Accept all does it, it goes on there or stays waiting.
        let before = reach(&s);
        let mut asked = json!({"plane": plane, "rows": [{"number": ours["number"], "plus_mm": 0.127, "minus_mm": 0.127}, {"number": 999}]});
        if let Some((first, all)) = first {
            let row = row_of(&mut s, ours["number"].as_u64().unwrap());
            let z = row.size.as_mut().unwrap();
            (z.upper, z.lower) = (Some(0.127), Some(-0.127));
            z.candidates.sort_by(|a, b| (a.size - first * IN).abs().total_cmp(&(b.size - first * IN).abs()));
            assert!(z.status == "several" && (z.candidates[0].size - first * IN).abs() < 1e-3, "{:?}", z.candidates);
            row.tolerance_from = Some(solidcraft_engine::doc::manufacture_print::ToleranceFrom::Print);
            asked = if all {
                json!({"plane": plane, "rows": [], "confirmed": true})
            } else {
                json!({"plane": plane, "rows": [{"number": ours["number"]}]})
            };
        }
        let done = run(&mut s, "print.accept", asked);
        assert_eq!(done["accepted"].as_array().map_or(0, Vec::len), usize::from(wants), "line {line}, {many} holes, step {step}: {done}");
        if wants {
            assert!(done["accepted"][0]["one_of"].is_null(), "{done}");
            let new = reach(&s).into_iter().filter(|c| !before.contains(c));
            let got = new.fold([f64::MAX, f64::MIN], |e, (_, c)| [e[0].min(c[2]), e[1].max(c[3])]);
            assert!(got[0].abs() < 1e-6 && (got[1] - (low + 0.1)).abs() < 1e-6, "{got:?}: {done}");
            // The views laid again don't put it in doubt.
            run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
            let listed = run(&mut s, "print.rows", json!({"plane": plane}));
            let row = listed["prints"][0]["rows"].as_array().unwrap().iter().find(|r| r["number"] == ours["number"]).unwrap();
            assert!(row["state"] == "accepted" && row["one_of"].is_null(), "{row}");
        }
    }
}

/// What the whole print told holds no longer once a waiting row is read again or other faces are
/// picked for it, and a stopped look at it accepts nothing.
#[test]
fn what_the_whole_print_told_ends_when_a_waiting_row_changes() {
    use solidcraft_engine::cmd::print_progress::{PRINT_STOPPED, PrintProgress, PrintStep};
    use solidcraft_engine::doc::manufacture_print::{PrintFace, PrintRow, ToleranceFrom};
    const IN: f64 = 25.4;
    let (x, y) = (|v: f64| 200.0 + v * 72.0, |v: f64| 300.0 + v * 72.0);
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 8.0 * IN, "width": 3.0 * IN, "height": 0.5 * IN}));
    let mut drawn = format!("1 w {} {} {} {} re S ", x(0.0), y(0.0), 8.0 * 72.0, 3.0 * 72.0);
    // As near to 1.00 are .995 from the 0 and 1.005 from the far edge.
    let mut words = vec![((x(0.0) - 60.0) as f32, (y(0.0) - 3.5) as f32, ".000")];
    drawn += &format!("0.5 w {} {2} m {} {2} l S ", x(0.0) - 34.0, x(0.0), y(0.0));
    for (at, up, text) in [(0.42, 0.995, "1.00"), (0.7, 0.6, ".600"), (0.7, 1.7, "1.700"), (0.7, 1.995, "1.995")] {
        let hole = json!({"radius": 0.1 * IN, "height": 0.5 * IN, "base": [at * IN, up * IN, 0.0], "axis": [0, 0, 1], "operation": "cut"});
        run(&mut s, "solid.cylinder", hole);
        drawn += &circle([x(at), y(up)], 7.2);
        drawn += &format!("0.5 w {} {2} m {} {2} l S ", x(0.0) - 34.0, x(at), y(up));
        words.push(((x(0.0) - 60.0) as f32, (y(up) - 3.5) as f32, text));
    }
    let folder = tempfile::tempdir().unwrap();
    let print = folder.path().join("2-99995_Rev_A.pdf");
    std::fs::write(&print, drawn_print(&words, &drawn)).unwrap();
    let pdf = print.to_string_lossy().to_string();
    let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
    let listed = run(&mut s, "print.rows", json!({"plane": plane}));
    let number = |text: &str| {
        let rows = listed["prints"][0]["rows"].as_array().unwrap();
        rows.iter().find(|r| r["text"] == text).unwrap_or_else(|| panic!("no {text}: {listed}"))["number"].as_u64().unwrap()
    };
    let (ours, other) = (number("1.00"), number(".600"));
    let row = row_of(&mut s, ours);
    row.tolerance_from = Some(ToleranceFrom::Print);
    let z = row.size.as_mut().unwrap();
    assert_eq!(z.status, "several");
    (z.upper, z.lower) = (Some(0.127), Some(-0.127));
    run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
    let ready = |s: &mut Session| {
        let listed = run(s, "print.rows", json!({"plane": plane}));
        listed["prints"][0]["rows"].as_array().unwrap().iter().find(|r| r["number"] == ours).unwrap()["confirmed"] == true
    };
    assert!(ready(&mut s), "told by the whole print");

    // Its size read again, the faces of another picked, and those picked anew.
    let was = (row_of(&mut s, ours).clone(), row_of(&mut s, other).clone());
    let other_face = |row: &mut PrintRow, index: usize| {
        let z = row.size.as_mut().unwrap();
        z.by_hand = true;
        z.candidates[0].faces = vec![PrintFace { index, ..z.candidates[0].faces[0].clone() }];
    };
    row_of(&mut s, ours).size.as_mut().unwrap().nominal = Some(1.001 * IN);
    assert!(!ready(&mut s), "read again");
    *row_of(&mut s, ours) = was.0;
    assert!(ready(&mut s), "as it was");
    other_face(row_of(&mut s, other), 0);
    assert!(!ready(&mut s), "picked by hand");
    run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
    assert!(ready(&mut s), "looked at with the pick");
    other_face(row_of(&mut s, other), 1);
    assert!(!ready(&mut s), "other faces picked");
    *row_of(&mut s, other) = was.1;

    let progress = PrintProgress::new(PrintStep::Laying);
    progress.stop();
    let before = reach(&s);
    let done = progress.run(|| s.execute("print.accept", &json!({"plane": plane, "rows": [], "confirmed": true})));
    assert!(done.as_ref().is_err_and(|e| e.to_string().contains(PRINT_STOPPED)), "{done:?}");
    assert!(reach(&s) == before && !row_of(&mut s, ours).accepted, "nothing is accepted");
    let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [], "confirmed": true}));
    assert!(done["accepted"].as_array().is_some_and(|rows| rows.iter().any(|r| r["number"] == ours)), "{done}");
}

/// The row `number` of the only print.
fn row_of(s: &mut Session, number: u64) -> &mut solidcraft_engine::doc::manufacture_print::PrintRow {
    let rows = &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).prints[0].rows;
    rows.iter_mut().find(|r| u64::from(r.number) == number).unwrap()
}

/// A cross hole beside a bore's center line, the way a hole square to the big bore was on a real
/// print (12-26): its size from that line is a place of the row's, on whichever side the hole is.
/// Today's matching never measures one, and goes on as it did.
#[test]
fn a_cross_hole_beside_a_center_line_is_among_the_places_it_could_be() {
    const IN: f64 = 25.4;
    let (x, y) = (|v: f64| 200.0 + v * 72.0, |v: f64| 300.0 + v * 72.0);
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 8.0 * IN, "width": 3.0 * IN, "height": 2.0 * IN}));
    let bore = json!({"radius": 0.7 * IN, "height": 8.0 * IN, "base": [0.0, 1.5 * IN, IN], "axis": [1, 0, 0], "operation": "cut"});
    run(&mut s, "solid.cylinder", bore);
    let mut drawn = format!("1 w {} {} {} {} re S ", x(0.0), y(0.0), 8.0 * 72.0, 3.0 * 72.0);
    // One each side of the center line, and one as far from the edge, which is what today's finds.
    for (at, up) in [(2.0, 1.9), (5.0, 1.1), (7.0, 0.4)] {
        let hole = json!({"radius": 0.1 * IN, "height": 2.0 * IN, "base": [at * IN, up * IN, 0.0], "axis": [0, 0, 1], "operation": "cut"});
        run(&mut s, "solid.cylinder", hole);
        drawn += &circle([x(at), y(up)], 7.2);
    }
    let words = [((x(3.0)) as f32, (y(1.7) - 3.5) as f32, ".400")];
    let folder = tempfile::tempdir().unwrap();
    let print = folder.path().join("2-99992_Rev_A.pdf");
    std::fs::write(&print, drawn_print(&words, &drawn)).unwrap();
    let pdf = print.to_string_lossy().to_string();
    let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
    run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
    let settled = run(&mut s, "print.compare_places", json!({"plane": plane}));
    let row = settled["rows"].as_array().unwrap().iter().find(|r| r["text"] == ".400").unwrap_or_else(|| panic!("no .400: {settled}"));
    let mut across: Vec<[f64; 2]> = settled["places"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| row["left"].as_array().unwrap().contains(&p["number"]) && p["along"][1].as_f64().is_some_and(|v| v.abs() > 0.99))
        .map(|p| ["from", "to"].map(|end| (p[end].as_f64().unwrap() / IN * 1e4).round() / 1e4))
        .collect();
    across.sort_by(|a, b| a[0].total_cmp(&b[0]));
    assert!(across.contains(&[1.1, 1.5]) && across.contains(&[1.5, 1.9]) && across.contains(&[0.0, 0.4]), "{across:?}: {settled}");
    // What its view shows of those, in letters from its words: they are all as long as each other.
    let seen: Vec<&Value> = row["seen"].as_array().unwrap().iter().filter(|p| row["left"].as_array().unwrap().contains(&p["place"])).collect();
    let up = |p: &Value| (p["ends"][0][1].as_f64().unwrap() - p["ends"][1][1].as_f64().unwrap()).abs();
    let long: Vec<f64> = seen.iter().map(|p| up(p)).filter(|v| *v > 0.1).collect();
    assert!(long.len() >= 3 && long.iter().all(|v| (v - long[0]).abs() < 1e-3), "{long:?}: {settled}");
}

/// Two equal bores seen from the side, and a diameter drawn across the walls of one, as a section
/// has it: it is at that bore. Drawn across neither, it waits with both.
#[test]
fn a_diameter_drawn_across_a_bores_walls_goes_to_that_bore() {
    const IN: f64 = 25.4;
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 3.0 * IN, "width": 1.8 * IN, "height": 2.5 * IN}));
    for (at, up) in [(0.7, 1.0), (2.2, 1.6)] {
        let bore = json!({"radius": 0.3 * IN, "height": 1.8 * IN, "base": [at * IN, 0.0, up * IN], "axis": [0, 1, 0], "operation": "cut"});
        run(&mut s, "solid.cylinder", bore);
    }
    // Told apart from its back: a small hole from the top.
    let small = json!({"radius": 0.1 * IN, "height": 0.4 * IN, "base": [2.6 * IN, 0.4 * IN, 2.1 * IN], "axis": [0, 0, 1], "operation": "cut"});
    run(&mut s, "solid.cylinder", small);
    let (x, y, z) = (|v: f64| 200.0 + v * 72.0, |v: f64| 480.0 + v * 72.0, |v: f64| 180.0 + v * 72.0);
    let line = |a: [f64; 2], b: [f64; 2]| format!("0.5 w {} {} m {} {} l S ", a[0], a[1], b[0], b[1]);
    let folder = tempfile::tempdir().unwrap();
    for (k, across, center) in [(0, 2.2, Some(2.2)), (1, 0.7, Some(0.7)), (2, 1.5, None)] {
        let mut drawn = format!("1 w {} {} 216 129.6 re S {} {} 216 180 re S ", x(0.0), y(0.0), x(0.0), z(0.0));
        drawn += &circle([x(2.6), y(0.4)], 7.2);
        for (at, up) in [(0.7, 1.0), (2.2, 1.6)] {
            drawn += &circle([x(at), z(up)], 21.6);
        }
        let under = y(0.0) - 24.0;
        for wall in [across - 0.3, across + 0.3] {
            drawn += &line([x(wall), y(0.0) - 4.0], [x(wall), under - 4.0]);
        }
        drawn += &line([x(across - 0.3), under], [x(across + 0.3), under]);
        let print = folder.path().join(format!("2-9998{k}_Rev_A.pdf"));
        std::fs::write(&print, drawn_print(&[((x(across) - 14.0) as f32, (under - 11.0) as f32, "\\330.600")], &drawn)).unwrap();
        let pdf = print.to_string_lossy().to_string();
        let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
        let laid = run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
        assert_eq!(laid["views"].as_array().unwrap().len(), 2, "{laid}");
        let settled = run(&mut s, "print.compare_places", json!({"plane": plane}));
        let row = settled["rows"].as_array().unwrap().iter().find(|r| r["text"].as_str().is_some_and(|t| t.contains(".600"))).unwrap();
        let at = row["together"][0].as_u64().map(|id| {
            let place = settled["places"].as_array().unwrap().iter().find(|p| p["number"] == id).unwrap();
            (place["center"][0].as_f64().unwrap() / IN * 1e4).round() / 1e4
        });
        assert_eq!(at, center, "drawn across {across}: {row} {settled}");
        // Accepted, its row lights that bore's wall and not the other's.
        if let Some(center) = center {
            let number = row["number"].as_u64().unwrap();
            let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": number, "plus_mm": 0.1, "minus_mm": 0.1}]}));
            assert!(done["left"] == json!([]) && done["accepted"][0]["kept_as_note"].is_null(), "{done}");
            let lit = lit_axes(&mut s, plane, number);
            assert!(!lit.is_empty() && lit.iter().all(|p| (p[0] / IN - center).abs() < 1e-6), "{center}: {lit:?}");
        }
    }
}

/// A point on the axis of each round face the row of this number lights, at the middle of its run.
fn lit_axes(s: &mut Session, plane: u64, number: u64) -> Vec<[f64; 3]> {
    let reply = run(s, "print.rows", json!({}));
    let print = reply["prints"].as_array().unwrap().iter().find(|p| p["plane"] == plane).unwrap().clone();
    let row = print["rows"].as_array().unwrap().iter().find(|r| r["number"] == number).unwrap();
    let state = s.model.state();
    let faces = row["sizes"][0]["faces"].as_array().into_iter().flatten();
    faces
        .map(|f| {
            let body = &state.bodies.iter().find(|b| b.name == f["body"].as_str().unwrap()).unwrap().body;
            let index = usize::try_from(f["index"].as_u64().unwrap()).unwrap();
            let Some(solidcraft_kernel::FaceSurface::Cylinder { origin, .. }) = solidcraft_kernel::face_surface(body, index) else {
                panic!("not round: {f}")
            };
            let loops = body.topology().face_edge_loops(index).unwrap();
            let heights: Vec<f64> = loops
                .iter()
                .flatten()
                .filter_map(|(e, _)| body.edge_curve(usize::try_from(*e).unwrap()))
                .flat_map(|c| c.interval().map(|t| c.point(t).unwrap().z))
                .collect();
            let (lo, hi) = heights.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), z| (lo.min(*z), hi.max(*z)));
            [origin.x, origin.y, 0.5 * (lo + hi)]
        })
        .collect()
}

/// Two blind bores of one size on one axis, from the top and from below: a row accepted at the top
/// one lights its wall, never the lower one's, which would read as the wrong hole.
#[test]
fn an_accepted_row_lights_its_own_bore_of_two_in_line() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 50}));
    for base in [40.0, 0.0] {
        run(&mut s, "solid.cylinder", json!({"radius": 6, "height": 10, "base": [30, 20, base], "axis": [0, 0, 1], "operation": "cut"}));
    }
    let bore = json!({"number": 1, "page": 1, "kind": "hole", "value": 12.0, "places": 1, "diameter_sign": true, "deviations": [0.1, -0.1], "lines": ["\u{00D8}12.0"]});
    let plane = run(&mut s, "print.to_model", print_of(json!([bore]), "mm"))["plane"].as_u64().unwrap();
    let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}]}));
    assert_eq!(done["left"], json!([]), "{done}");
    // As it is kept once the print's own line has told which of the two it is.
    for (from, middle) in [(50.0, 45.0), (0.0, 5.0)] {
        let first = &mut row_of(&mut s, 1).size.as_mut().unwrap().candidates[0];
        assert_eq!(first.what, "hole");
        first.at = vec![[30.0, 20.0, from]];
        let lit = lit_axes(&mut s, plane, 1);
        assert!(!lit.is_empty() && lit.iter().all(|p| (p[2] - middle).abs() < 1e-6), "from {from}: {lit:?}");
    }
}

/// Places of a 2X hole kept with the number their faces had before an edit: the list lights the
/// faces of that name, not whichever has the old number now.
#[test]
fn a_row_lights_its_places_by_name_once_the_faces_are_numbered_anew() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 10}));
    for x in [15.0, 45.0] {
        run(&mut s, "solid.cylinder", json!({"radius": 3, "height": 10, "base": [x, 20, 0], "axis": [0, 0, 1], "operation": "cut"}));
    }
    let holes = json!({"number": 1, "page": 1, "kind": "hole", "value": 6.0, "places": 1, "count": 2, "diameter_sign": true, "deviations": [0.1, -0.1], "lines": ["2X \u{00D8}6.0"]});
    let plane = run(&mut s, "print.to_model", print_of(json!([holes]), "mm"))["plane"].as_u64().unwrap();
    run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}]}));
    let before = lit_axes(&mut s, plane, 1);
    let places = &mut row_of(&mut s, 1).places;
    assert_eq!((places.len(), before.len() >= 2), (2, true), "{before:?}");
    for face in places.iter_mut().flat_map(|p| &mut p.faces) {
        assert!(face.name.is_some());
        face.index = 0;
    }
    assert_eq!(lit_axes(&mut s, plane, 1), before);
}

/// "4X Ø.200" on a part with only two such holes is at both, and says that two are missing.
#[test]
fn a_note_for_more_holes_than_the_part_has_says_how_many_were_found() {
    const IN: f64 = 25.4;
    let (x, y) = (|v: f64| 200.0 + v * 72.0, |v: f64| 300.0 + v * 72.0);
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 8.0 * IN, "width": 3.0 * IN, "height": 0.5 * IN}));
    let mut drawn = format!("1 w {} {} {} {} re S ", x(0.0), y(0.0), 8.0 * 72.0, 3.0 * 72.0);
    for (at, up) in [(2.0, 1.9), (5.0, 1.1)] {
        let hole = json!({"radius": 0.1 * IN, "height": 0.5 * IN, "base": [at * IN, up * IN, 0.0], "axis": [0, 0, 1], "operation": "cut"});
        run(&mut s, "solid.cylinder", hole);
        drawn += &circle([x(at), y(up)], 7.2);
    }
    let folder = tempfile::tempdir().unwrap();
    let cases = [
        ("4X \\330.200 THRU", json!("2 of 4 found")),
        ("2X \\330.200 THRU", Value::Null),
        ("4X \\330.207 \\261.001 THRU", json!("outside the print's limits; 2 of 4 found")),
    ];
    for (k, (words, person)) in cases.into_iter().enumerate() {
        let print = folder.path().join(format!("2-9999{k}_Rev_A.pdf"));
        std::fs::write(&print, drawn_print(&[(x(6.0) as f32, y(2.5) as f32, words)], &drawn)).unwrap();
        let pdf = print.to_string_lossy().to_string();
        let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
        run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
        let settled = run(&mut s, "print.compare_places", json!({"plane": plane}));
        let row = settled["rows"].as_array().unwrap().iter().find(|r| r["text"].as_str().is_some_and(|t| t.contains(".20"))).unwrap();
        assert_eq!((row["together"].as_array().map(Vec::len), &row["person"]), (Some(2), &person), "{row}");
    }
}

/// A size on two places of the part, accepted where its line puts it, is still there with the print's
/// views off the part, when nothing else tells which of the two it is for.
#[test]
fn an_accepted_dimension_stays_at_its_place_whatever_the_print_shows_later() {
    const IN: f64 = 25.4;
    let (x, y) = (|v: f64| 200.0 + v * 72.0, |v: f64| 300.0 + v * 72.0);
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 8.0 * IN, "width": 3.0 * IN, "height": 0.5 * IN}));
    let mut drawn = format!("1 w {} {} {} {} re S ", x(0.0), y(0.0), 8.0 * 72.0, 3.0 * 72.0);
    let mut words = vec![((x(0.0) - 60.0) as f32, (y(0.0) - 3.5) as f32, ".000")];
    drawn += &format!("0.5 w {} {1} m {2} {1} l S ", x(0.0) - 34.0, y(0.0), x(0.0));
    let mut middle = s.doc.features.last().unwrap().id;
    // The hole at 1.150 from the 0 is 1.850 from the other edge, and the one at 1.850 is 1.150 from it.
    for (up, text) in [(0.6, ".600"), (1.15, "1.150"), (1.85, "1.850"), (2.5, "2.500")] {
        let at = up * 2.5;
        let hole = json!({"radius": 0.1 * IN, "height": 0.5 * IN, "base": [at * IN, up * IN, 0.0], "axis": [0, 0, 1], "operation": "cut"});
        run(&mut s, "solid.cylinder", hole);
        if text == "1.150" {
            middle = s.doc.features.last().unwrap().id;
        }
        drawn += &circle([x(at), y(up)], 7.2);
        drawn += &format!("0.5 w {} {1} m {2} {1} l S ", x(0.0) - 34.0, y(up), x(at));
        words.push(((x(0.0) - 60.0) as f32, (y(up) - 3.5) as f32, text));
    }
    let folder = tempfile::tempdir().unwrap();
    let print = folder.path().join("2-99993_Rev_A.pdf");
    std::fs::write(&print, drawn_print(&words, &drawn)).unwrap();
    let pdf = print.to_string_lossy().to_string();
    let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
    run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
    // Its place in words, for the places are numbered anew each time.
    let of = |s: &mut Session, text: &str| {
        let settled = run(s, "print.compare_places", json!({"plane": plane}));
        let row = settled["rows"].as_array().unwrap().iter().find(|r| r["text"] == text).unwrap_or_else(|| panic!("no {text}: {settled}")).clone();
        let id = row["together"].as_array().filter(|t| t.len() == 1).map(|t| t[0].clone());
        let place = id.map(|id| settled["places"].as_array().unwrap().iter().find(|p| p["number"] == id).unwrap()["to"].as_f64().unwrap() / IN);
        (row, place)
    };
    let near = |place: Option<f64>, want: f64| place.is_some_and(|p| (p - want).abs() < 1e-6);
    let (row, place) = of(&mut s, "1.150");
    assert!(near(place, 1.15), "{row}");
    run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": row["number"], "plus_mm": 0.127, "minus_mm": 0.127}]}));
    run(&mut s, "print.edit_views", json!({"plane": plane, "remove": true}));
    let (row, place) = of(&mut s, "1.150");
    assert!(near(place, 1.15) && row["why"] == "accepted there", "{row}");
    let (row, place) = of(&mut s, "1.850");
    assert!(place.is_none(), "not accepted, and nothing tells any more: {row}");
    // A design saved before faces were kept by name opens with it where it was.
    let named = s.doc.manufacture.prints.clone();
    use std::sync::Arc;
    for row in Arc::make_mut(&mut Arc::make_mut(&mut s.doc).manufacture).prints.iter_mut().flat_map(|r| &mut r.rows) {
        for face in row.size.iter_mut().flat_map(|z| &mut z.candidates).flat_map(|c| &mut c.faces) {
            face.name = None;
        }
    }
    let (row, place) = of(&mut s, "1.150");
    assert!(near(place, 1.15) && row["why"] == "accepted there", "{row}");
    Arc::make_mut(&mut Arc::make_mut(&mut s.doc).manufacture).prints = named;
    // Its hole taken off the part: it waits, and does not go to the other hole of its size.
    run(&mut s, "timeline.delete", json!({"feature": middle}));
    let (row, place) = of(&mut s, "1.150");
    assert!(place.is_none() && row["why"] == "what it was accepted on is gone", "{row}");
}

/// A view with no 0 of its own (tags 30 and 31 of the same print) has the print's, where nothing on
/// the view speaks against it: a middle hole is as far from both edges, and the size beside it tells
/// which edge the draftsman counted from.
#[test]
fn a_view_with_no_zero_has_the_prints_unless_its_own_sizes_say_another() {
    const IN: f64 = 25.4;
    let pt = |v: f64| v * 36.0;
    // The view from the back has the middle hole's size and that of the hole .5 from the bottom.
    for (low, counted) in [(".500", Some([0.0, 1.3])), ("1.900", None)] {
        let holes = [(1.0, 0.5, 0.1), (3.0, 1.2, 0.1), (5.0, 1.8, 0.1), (6.5, 2.1, 0.1)];
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 8.0 * IN, "width": 2.4 * IN, "height": 0.5 * IN}));
        // The front view with its 0 at the bottom edge, and the back one, turned over, right of it.
        let (front, back, up) = (150.0, 650.0, 400.0);
        let mut drawn = String::from("1 w ");
        for x in [front, back] {
            drawn += &format!("{x} {up} {} {} re S ", pt(8.0), pt(2.4));
        }
        for (at, high, r) in holes {
            run(
                &mut s,
                "solid.cylinder",
                json!({"radius": r * IN, "height": 0.5 * IN, "base": [at * IN, high * IN, 0.0], "axis": [0, 0, 1], "operation": "cut"}),
            );
            drawn += &circle([front + pt(at), up + pt(high)], pt(r));
            drawn += &circle([back + pt(8.0 - at), up + pt(high)], pt(r));
        }
        let mut words = Vec::new();
        for (at, high, text) in [(0.0, 0.0, ".000"), (1.0, 0.5, ".500"), (3.0, 1.2, "1.200"), (5.0, 1.8, "1.800"), (6.5, 2.1, "2.100")] {
            words.push(((front - 60.0) as f32, (up + pt(high) - 3.5) as f32, text));
            drawn += &format!("0.5 w {} {1} m {2} {1} l S ", front - 34.0, up + pt(high), front + pt(at));
        }
        let right = back + pt(8.0) + 40.0;
        for (at, high, text) in [(1.0, 0.5, low), (3.0, 1.2, "1.200")] {
            words.push((right as f32, (up + pt(high) - 3.5) as f32, text));
            drawn += &format!("0.5 w {} {1} m {2} {1} l S ", right - 4.0, up + pt(high), back + pt(8.0 - at));
        }
        let folder = tempfile::tempdir().unwrap();
        let print = folder.path().join("2-99992_Rev_A.pdf");
        std::fs::write(&print, drawn_print(&words, &drawn)).unwrap();
        let pdf = print.to_string_lossy().to_string();
        let plane = run(&mut s, "print.read", json!({"path": &pdf}))["plane"].as_u64().unwrap();
        let laid = run(&mut s, "print.lay_views", json!({"plane": plane, "pdf": &pdf}));
        let listed = run(&mut s, "print.rows", json!({"plane": plane}));
        assert!(!listed["prints"][0]["zero"].is_null(), "{listed}");
        let rows = listed["prints"][0]["rows"].as_array().unwrap();
        let here = |r: &&Value| r["text"].as_str().is_some_and(|t| t.contains("1.200")) && r["area"][0].as_f64().unwrap() > 0.7;
        let number = &rows.iter().find(here).unwrap_or_else(|| panic!("no size on the back view: {listed}"))["number"];
        let settled = run(&mut s, "print.compare_places", json!({"plane": plane}));
        let row = settled["rows"].as_array().unwrap().iter().find(|r| r["number"] == *number).unwrap().clone();
        assert_eq!((row["today"].is_null(), row["together"].is_null()), (low == "1.900", low == "1.900"), "{low}: {settled}");
        let before = reach(&s);
        let asked = json!([{"number": number, "plus_mm": 0.127, "minus_mm": 0.127}, {"number": 999}]);
        let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": asked}));
        let new = reach(&s).into_iter().filter(|c| !before.contains(c));
        let got = new.fold([f64::MAX, f64::MIN], |e, (_, c)| [e[0].min(c[2]), e[1].max(c[3])]);
        // From the bottom edge to the far side of the hole.
        if let Some(counted) = counted {
            assert_eq!(done["accepted"].as_array().map(Vec::len), Some(1), "{low}: {done} {laid}");
            assert!((got[0] - counted[0]).abs() < 1e-6 && (got[1] - counted[1]).abs() < 1e-6, "{low}: {got:?}");
        } else {
            assert_eq!(done["accepted"].as_array().map(Vec::len), Some(0), "{low}: {done} {laid}");
        }
    }
}

/// A dimension as `print-callouts` reads it, its text around `x`, `y` on page 1 (mm).
fn ordinate(number: u32, text: &str, x: f64, y: f64) -> Value {
    json!({"number": number, "page": 1, "kind": "dimension", "value": text.parse::<f64>().unwrap(), "places": 3, "lines": [text],
        "box_mm": [[x - 2.0, y - 4.0], [x + 2.0, y + 4.0]]})
}

/// A print of the dimensions `dims`, `(text, x, y)` on the page, put on the model: its plane.
fn put_ordinates(s: &mut Session, dims: &[(&str, f64, f64)]) -> u64 {
    let mut callouts = vec![json!({"number": 1, "page": 1, "kind": "tolerance_note", "place": "title_block",
        "lines": ["THREE PLACE DECIMAL: .005"], "defaults": [{"places": 3, "tolerance": 0.005}]})];
    callouts.extend(dims.iter().zip(2..).map(|((text, x, y), n)| ordinate(n, text, *x, *y)));
    let put = run(
        s,
        "print.to_model",
        json!({"callouts": callouts, "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
            "part": {"number": "2-99996", "revision": "A"}, "print": {"file": "2-99996_Rev_A.pdf"}, "units": "in"}),
    );
    put["plane"].as_u64().unwrap()
}

/// "It moved random since the print has no zero" (George, 2026-12-23): two dimensions that share a
/// face are no zero. Only a printed 0 with its row of dimensions gives one, on that row's axis
/// alone; a row that fits both ends of the part gives none, never a guess. With none the part
/// can't move.
#[test]
fn only_a_printed_zero_with_its_row_moves_the_part() {
    // A 60 by 40 block 5 mm along X and 7 mm along Y, holes 10, 25 and 50 mm from its left face.
    let block = || {
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [5, 7, 0]}));
        for x in [15.0, 30.0, 55.0] {
            run(&mut s, "solid.cylinder", json!({"radius": 3, "height": 20, "base": [x, 27, 0], "axis": [0, 0, 1], "operation": "cut"}));
        }
        s
    };
    let left_x = |s: &Session| s.world_state().unwrap().bodies[0].body.exact_bounds().unwrap().min.x;
    let none: [(&str, &[(&str, f64, f64)]); 6] = [
        ("no 0 on the print", &[(".394", 112.0, 50.0), (".984", 125.0, 50.0)]),
        ("a 0 not in line with them", &[(".000", 100.0, 90.0), (".394", 112.0, 50.0), (".984", 125.0, 50.0)]),
        ("one dimension from the 0", &[(".000", 100.0, 50.0), (".394", 112.0, 50.0), (".984", 125.0, 90.0)]),
        ("values that don't grow away from the 0", &[(".000", 100.0, 50.0), (".984", 112.0, 50.0), (".394", 125.0, 50.0)]),
        ("counted both ways from one face", &[(".394", 88.0, 50.0), (".000", 100.0, 50.0), (".984", 125.0, 50.0)]),
        ("a row that fits from either end", &[(".000", 100.0, 50.0), (".394", 112.0, 50.0), ("1.969", 150.0, 50.0)]),
    ];
    for (why, dims) in none {
        let mut s = block();
        let plane = put_ordinates(&mut s, dims);
        let listed = run(&mut s, "print.rows", json!({"plane": plane}));
        assert!(listed["prints"][0]["zero"].is_null(), "{why}: {listed}");
        let refused = s.execute("print.zero_move", &json!({"plane": plane})).unwrap_err().to_string();
        assert!(refused.contains("no zero found"), "{why}: {refused}");
        assert!((left_x(&s) - 5.0).abs() < 1e-9, "{why}");
    }
    // A row, a column and a row counted to the left, each from its 0; only that axis moves.
    let rows: [&[(&str, f64, f64)]; 3] = [
        &[(".000", 100.0, 50.0), (".394", 112.0, 50.0), (".984", 125.0, 50.0)],
        &[(".000", 40.0, 100.0), (".394", 40.0, 112.0), (".984", 40.0, 125.0)],
        &[(".984", 75.0, 50.0), (".394", 88.0, 50.0), (".000", 100.0, 50.0)],
    ];
    for dims in rows {
        let mut s = block();
        let plane = put_ordinates(&mut s, dims);
        let moved = run(&mut s, "print.zero_move", json!({"plane": plane}));
        assert!((moved["moved_mm"][0].as_f64().unwrap() + 5.0).abs() < 1e-6, "{moved}");
        assert!(moved["moved_mm"][1] == 0.0 && moved["moved_mm"][2] == 0.0, "{moved}");
        assert!(left_x(&s).abs() < 1e-6);
        run(&mut s, "edit.undo", json!({}));
        assert!((left_x(&s) - 5.0).abs() < 1e-9, "one undo puts the part back");
    }
}

/// A 0 on a bore: the press names the bore and moves the bodies the row's sizes are on, not another
/// with a hole on the same line. Two holes that could be it, or two rows that differ, move nothing.
#[test]
fn a_zero_on_a_bore_moves_its_own_part_and_names_the_bore() {
    // Holes along two plates, the second with one distance alike.
    let plates = |holes: &[(f64, f64)]| {
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 150, "width": 40, "height": 20, "body_name": "Part"}));
        run(&mut s, "solid.box", json!({"length": 150, "width": 40, "height": 20, "corner": [0, 100, 0], "operation": "new", "body_name": "Other"}));
        let part = holes.iter().map(|(x, r)| (*x, 13.0, *r));
        for (x, y, r) in part.chain([(70.0, 113.0, 3.0), (95.0, 113.0, 3.0)]) {
            run(&mut s, "solid.cylinder", json!({"radius": r, "height": 20, "base": [x, y, 0], "axis": [0, 0, 1], "operation": "cut"}));
        }
        s
    };
    let bodies = |s: &Session| -> Vec<f64> { s.world_state().unwrap().bodies.iter().map(|b| b.body.exact_bounds().unwrap().min.x).collect() };
    // 11, 25 and 38 mm, the first two on the right of the 0.
    let row: [(&str, f64, f64); 4] = [("1.496", 62.0, 50.0), (".000", 100.0, 50.0), (".433", 111.0, 50.0), (".984", 125.0, 50.0)];
    let mut s = plates(&[(32.0, 3.0), (70.0, 8.0), (81.0, 2.0), (95.0, 3.0)]);
    let plane = put_ordinates(&mut s, &row);
    let listed = run(&mut s, "print.rows", json!({"plane": plane}));
    let zero = &listed["prints"][0]["zero"];
    assert!((zero["zero_mm"][0].as_f64().unwrap() - 70.0).abs() < 1e-6 && zero["zero_mm"][1].is_null(), "{zero}");
    let moved = run(&mut s, "print.zero_move", json!({"plane": plane}));
    assert!((moved["round_mm"][0].as_f64().unwrap() - 16.0).abs() < 1e-6 && moved["round_mm"][1].is_null(), "{moved}");
    assert_eq!((&moved["bodies"], &moved["left_in_place"]), (&json!(["Part"]), &json!(["Other"])), "{moved}");
    let at = bodies(&s);
    assert!((at[0] + 70.0).abs() < 1e-6 && at[1].abs() < 1e-6, "{at:?}");
    run(&mut s, "edit.undo", json!({}));
    assert!(bodies(&s).iter().all(|x| x.abs() < 1e-9), "one undo puts it back");

    // Two rows whose 0s are at different places: said with both, and X stays.
    let mut s = plates(&[(32.0, 3.0), (70.0, 8.0), (81.0, 2.0), (95.0, 3.0)]);
    // 32, 70 and 81 mm from the left end.
    let ends = [(".000", 60.0, 90.0), ("1.260", 92.0, 90.0), ("2.756", 130.0, 90.0), ("3.189", 141.0, 90.0)];
    let plane = put_ordinates(&mut s, &[&row[..], &ends[..]].concat());
    let listed = run(&mut s, "print.rows", json!({"plane": plane}));
    let zero = &listed["prints"][0]["zero"];
    let mut two: Vec<f64> = zero["differ_mm"][0].as_array().unwrap().iter().filter_map(Value::as_f64).collect();
    two.sort_by(f64::total_cmp);
    assert!(two[0].is_sign_positive(), "a face on the origin is at 0, not -0: {zero}");
    assert!(two.len() == 2 && two[0].abs() < 1e-6 && (two[1] - 70.0).abs() < 1e-6, "{zero}");
    assert!(zero["zero_mm"][0].is_null() && zero["at_origin"] == false, "{zero}");
    assert!(s.execute("print.zero_move", &json!({"plane": plane})).is_err());

    // The same holes again 54 mm along: two bores fit the row.
    let mut s = plates(&[(20.0, 3.0), (58.0, 8.0), (69.0, 2.0), (83.0, 3.0), (74.0, 1.0), (112.0, 8.0), (123.0, 2.0), (137.0, 3.0)]);
    let plane = put_ordinates(&mut s, &row);
    let listed = run(&mut s, "print.rows", json!({"plane": plane}));
    assert!(listed["prints"][0]["zero"].is_null(), "{listed}");
    assert!(s.execute("print.zero_move", &json!({"plane": plane})).is_err());
    assert!(bodies(&s).iter().all(|x| x.abs() < 1e-9));
}

/// The accepted dimensions measure the same after the part goes to the print's zero, also where a
/// model edge has no name and is found again by its place alone: half a part's width along, another
/// hole or side stands at the old place. A
/// dimension that did end up outside its own limits is told, to be drawn as failing.
#[test]
fn dimensions_keep_their_ends_when_the_part_moves() {
    let accepted = || {
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 20, "width": 16, "height": 12, "corner": [-10, -8, 0]}));
        for (x, y, r) in [(-5.0, -4.0, 1.5), (5.0, 4.5, 1.5), (0.0, 0.0, 1.0)] {
            run(&mut s, "solid.cylinder", json!({"radius": r, "height": 12, "base": [x, y, 0], "axis": [0, 0, 1], "operation": "cut"}));
        }
        // Along: .197, .394, .591 and the width. Off center only up the page: a 0, .157 and .492.
        let dims: [(&str, f64, f64); 6] = [
            (".197", 112.0, 50.0),
            (".591", 125.0, 50.0),
            (".787", 140.0, 50.0),
            (".000", 40.0, 100.0),
            (".157", 40.0, 112.0),
            (".492", 40.0, 125.0),
        ];
        let plane = put_ordinates(&mut s, &dims);
        for number in 1..=5 {
            let a = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": number, "pick": 0}]}));
            assert_eq!(a["accepted"].as_array().map(Vec::len), Some(1), "{a}");
        }
        for plane in &mut s.doc_mut().annotations.planes {
            for link in &mut plane.sketch.links {
                link.edge_name = None;
                link.face_name = None;
                link.curve_edges.clear();
            }
        }
        (s, plane)
    };
    let read = |s: &Session| -> (Vec<f64>, usize) {
        let now: Vec<_> = s.doc.annotations.planes.iter().map(|p| solidcraft_engine::annotation_plane_now(s, p)).collect();
        let values = now.iter().flat_map(|n| &n.sketch.constraints).filter(|c| c.kind.is_dimension()).filter_map(|c| c.kind.value()).collect();
        (values, now.iter().map(|n| n.outside.len()).sum())
    };
    let same = |a: &[f64], b: &[f64]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6);
    let (mut s, plane) = accepted();
    let body = s.world_state().unwrap().bodies[0].name.clone();
    let (before, outside) = read(&s);
    assert!(before.len() == 5 && outside == 0, "{before:?} {outside}");
    // The part moved by hand leaves the nameless ends behind: told, not drawn as fine.
    run(&mut s, "solid.move", json!({"bodies": [body], "translate": ["10 mm", "0 mm", "0 mm"]}));
    assert!(read(&s).1 > 0, "{:?}", read(&s));
    // The print's own move, up the page, carries them.
    let (mut s, _) = accepted();
    run(&mut s, "print.zero_move", json!({"plane": plane}));
    assert!(same(&read(&s).0, &before) && read(&s).1 == 0, "{:?}", read(&s));
    run(&mut s, "edit.undo", json!({}));
    assert!(same(&read(&s).0, &before) && read(&s).1 == 0, "{:?}", read(&s));
}

/// A row whose limits leave out a tolerance the print gives says so and waits for a person.
#[test]
fn a_printed_tolerance_left_out_of_the_limits_is_said() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20}));
    let callouts = json!([
        {"number": 1, "page": 1, "kind": "dimension", "value": 1.575, "places": 3, "tolerances_left": ["+.005"], "lines": ["1.575 +.005"]},
        {"number": 2, "page": 1, "kind": "dimension", "value": 2.362, "places": 3, "lines": ["2.362"]},
    ]);
    let reply = run(&mut s, "print.match", json!({"units": "in", "callouts": callouts}));
    let said =
        |r: &Value| r["notes"].as_array().is_some_and(|n| n.iter().any(|n| n.as_str().is_some_and(|n| n.starts_with("the print also gives +.005"))));
    assert!(row(&reply, 1)["status"] == "matched" && said(row(&reply, 1)), "{reply}");
    assert!(row(&reply, 2)["status"] == "matched" && !said(row(&reply, 2)), "{reply}");
    let list = run(&mut s, "print.features", json!({"callouts": callouts, "part": {"number": "2-99999"}, "print": {"file": "x.pdf"}, "units": "in"}));
    let status = |i: usize| list["list"]["features"][i]["status"].clone();
    assert_eq!((status(0), status(1)), (json!("needs_review"), json!("confirmed")), "{list}");
}

/// A callout for two bores with a tolerance frame in it is found at both, 1.1 and 1.2, and waits for a
/// person to check what the frame asks.
#[test]
fn two_bores_called_out_with_a_frame_are_numbered_and_wait() {
    let mut s = drilled_block();
    let callouts = json!([{
        "number": 1, "page": 1, "kind": "hole", "count": 2, "value": 10.0, "places": 1, "diameter_sign": true, "deviations": [0.1, -0.1],
        "tolerances_left": ["\u{27C2} 0.03 -A-"], "lines": ["\u{2300}10.0 (2) HOLES", "\u{27C2} 0.03 -A-"],
    }]);
    let plane = run(&mut s, "print.to_model", print_of(callouts, "mm"))["plane"].as_u64().unwrap();
    let row = |s: &mut Session| run(s, "print.rows", json!({}))["prints"][0]["rows"][0].clone();
    let labels =
        |r: &Value| -> Vec<String> { r["places_listed"].as_array().into_iter().flatten().map(|p| p["label"].as_str().unwrap().to_owned()).collect() };
    let waits = row(&mut s);
    assert!(waits["looked"] == "found" && waits["state"] == "waiting" && waits["confirmed"] == false, "{waits}");
    assert_eq!(waits["tolerance_left"], "\u{27C2} 0.03 -A-", "{waits}");
    // ProShop's list keeps it apart from the tolerance the limits are.
    let listed = serde_json::to_value(&s.doc.manufacture.prints[0].rows[0].listed).unwrap();
    assert_eq!((&listed["tolerance_text"], &listed["tolerance_left"]), (&Value::Null, &waits["tolerance_left"]), "{listed}");
    let all = run(&mut s, "print.accept", json!({"plane": plane, "confirmed": true}));
    assert_eq!(all["accepted"], json!([]), "Accept all leaves it: {all}");
    assert_eq!(labels(&waits), ["1.1", "1.2"], "{waits}");
    run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}]}));
    let done = row(&mut s);
    assert_eq!((&done["state"], labels(&done)), (&json!("accepted"), vec!["1.1".to_owned(), "1.2".to_owned()]), "{done}");
    assert_eq!(done["tolerance_left"], waits["tolerance_left"], "still there for whoever inspects it: {done}");
}

/// Two sets of tapped holes modelled at one size, told apart by their count: each callout says
/// only what holds of its own set, not what is wrong with the other.
#[test]
fn a_callouts_notes_are_about_the_holes_it_matched() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 80, "width": 40, "height": 20}));
    let mut hole = |x: f64, y: f64, depth: f64| {
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": 2.4585, "height": depth, "base": [x, y, 20.0 - depth], "axis": [0, 0, 1], "operation": "cut"}),
        );
    };
    for x in [10.0, 40.0, 70.0] {
        hole(x, 10.0, 20.0);
    }
    for x in [20.0, 60.0] {
        hole(x, 30.0, 12.0);
    }
    let reply = run(
        &mut s,
        "print.match",
        json!({"units": "mm", "callouts": [
            {"number": 1, "kind": "thread", "thread": "M6x1", "thru": true, "count": 3},
            {"number": 2, "kind": "thread", "thread": "M6x1", "depth": 12.0, "count": 2},
            {"number": 3, "kind": "thread", "thread": "M6x1", "depth": 15.0, "count": 2},
        ]}),
    );
    let about_holes = |r: &Value| {
        let notes = r["notes"].as_array().unwrap().iter().filter_map(Value::as_str);
        notes.filter(|n| n.contains("calls out") || n.contains("THRU") || n.contains("depth")).map(str::to_owned).collect::<Vec<_>>()
    };
    for (number, count) in [(1, 3), (2, 2)] {
        let r = row(&reply, number);
        assert_eq!(r["status"], "matched", "{r}");
        assert_eq!(r["candidates"][0]["count"], count, "{r}");
        assert!(about_holes(r).is_empty(), "{r}");
    }
    // What is wrong with the set it did match is still said.
    let r = row(&reply, 3);
    assert_eq!((&r["status"], &r["candidates"][0]["count"]), (&json!("matched"), &json!(2)), "{r}");
    let said = about_holes(r);
    assert!(said.len() == 1 && said[0].starts_with("depth on the print 15"), "{r}");
}

/// A chamfer callout is matched to the model's chamfer faces by leg and angle: a flat chamfer on
/// a block's edge and a cone on a pin's end; an angle that does not agree is no match.
#[test]
fn chamfers_are_matched_by_leg_and_angle() {
    let chamfer = |n: u64, leg: f64, deg: f64| json!({"number": n, "page": 1, "kind": "chamfer", "value": leg, "places": 1, "degrees": deg, "lines": [format!("{leg:.1} X {deg}\u{00B0}")]});
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20}));
    run(&mut s, "solid.chamfer", json!({"edges": [[30, 0, 20]], "distance": 2}));
    let reply = run(&mut s, "print.match", json!({"callouts": [chamfer(1, 2.0, 45.0), chamfer(2, 2.0, 30.0), chamfer(3, 2.5, 45.0)], "units": "mm"}));
    assert!(reply["measured"]["chamfers"].as_u64().is_some_and(|n| n >= 1), "{reply}");
    let r = row(&reply, 1);
    assert_eq!((r["status"].as_str(), r["candidates"][0]["what"].as_str()), (Some("matched"), Some("chamfer")), "{r}");
    assert!((r["candidates"][0]["size"].as_f64().unwrap() - 2.0).abs() < 1e-6, "{r}");
    assert!((r["candidates"][0]["degrees"].as_f64().unwrap() - 45.0).abs() < 1e-6, "{r}");
    assert_eq!(row(&reply, 2)["status"], "unmatched", "{reply}");
    assert_eq!(row(&reply, 3)["status"], "outside", "{reply}");

    let mut s = Session::default();
    run(&mut s, "solid.cylinder", json!({"radius": 10, "height": 50, "base": [0, 0, 0], "axis": [0, 0, 1]}));
    run(&mut s, "solid.chamfer", json!({"edges": [[10, 0, 50]], "distance": 1}));
    let reply = run(&mut s, "print.match", json!({"callouts": [chamfer(1, 1.0, 45.0)], "units": "mm"}));
    let r = row(&reply, 1);
    assert_eq!((r["status"].as_str(), r["candidates"][0]["what"].as_str()), (Some("matched"), Some("chamfer")), "{r}");
    assert!((r["candidates"][0]["size"].as_f64().unwrap() - 1.0).abs() < 1e-6, "{r}");
}

/// A depth to the step in a bore, and to where a bore's edge break starts: the faces and edges
/// there are round, with no straight edge, and the dims are real ones all the same (George's
/// section depths stayed plain notes, 2026-12-24).
#[test]
fn a_depth_to_a_step_in_a_bore_is_accepted_as_a_dimension() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 50}));
    run(&mut s, "solid.cylinder", json!({"radius": 5, "height": 50, "base": [30, 20, 0], "axis": [0, 0, 1], "operation": "cut"}));
    run(&mut s, "solid.cylinder", json!({"radius": 10, "height": 18, "base": [30, 20, 32], "axis": [0, 0, 1], "operation": "cut"}));
    run(&mut s, "solid.chamfer", json!({"edges": [[40, 20, 50]], "distance": 3}));
    let dim = |n: u64, v: f64| json!({"number": n, "page": 1, "kind": "dimension", "value": v, "places": 1, "deviations": [0.0, -0.1], "lines": [format!("{v:.1}")]});
    let params = json!({
        "callouts": [dim(1, 32.0), dim(2, 47.0)],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99997"},
        "print": {"file": "2-99997.pdf"},
        "units": "mm",
    });
    let plane = run(&mut s, "print.to_model", params)["plane"].as_u64().unwrap();
    let listed = run(&mut s, "print.rows", json!({}));
    let rows = listed["prints"][0]["rows"].as_array().unwrap();
    assert_eq!((&rows[0]["sizes"][0]["what"], &rows[1]["sizes"][0]["what"]), (&json!("distance"), &json!("edge_distance")), "{listed}");
    assert!(rows.iter().all(|r| r["makes_dimension"] == true && r["confirmed"] == true), "{listed}");
    let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [], "confirmed": true}));
    assert_eq!(done["left"], json!([]), "{done}");
    for (row, mm) in done["accepted"].as_array().unwrap().iter().zip([32.0, 47.0]) {
        assert!(row["kept_as_note"].is_null() && (row["model_mm"].as_f64().unwrap() - mm).abs() < 1e-6, "{done}");
        let (at, id) = (row["plane"].as_u64().unwrap(), row["dimension"].as_str().unwrap());
        let on = s.doc.annotations.plane(at).unwrap();
        let c = on.sketch.constraints.iter().find(|c| c.id == id).unwrap();
        assert!(c.tolerance.is_some(), "{done}");
    }
}

/// A counterbore's own diameter, "Ø20.0" with no more said, is a dimension like any other bore's.
#[test]
fn a_counterbores_diameter_is_accepted_as_a_dimension() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 50}));
    run(&mut s, "solid.cylinder", json!({"radius": 5, "height": 50, "base": [30, 20, 0], "axis": [0, 0, 1], "operation": "cut"}));
    run(&mut s, "solid.cylinder", json!({"radius": 10, "height": 18, "base": [30, 20, 32], "axis": [0, 0, 1], "operation": "cut"}));
    let params = json!({
        "callouts": [{"number": 1, "page": 1, "kind": "hole", "diameter_sign": true, "value": 20.0, "places": 1, "deviations": [0.1, -0.1], "lines": ["\u{00D8}20.0"]}],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99994"},
        "print": {"file": "2-99994.pdf"},
        "units": "mm",
    });
    let plane = run(&mut s, "print.to_model", params)["plane"].as_u64().unwrap();
    let row = run(&mut s, "print.rows", json!({}))["prints"][0]["rows"][0].clone();
    assert!(row["sizes"][0]["what"] == "counterbore" && row["makes_dimension"] == true && row["confirmed"] == true, "{row}");
    let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}]}));
    assert!(done["accepted"][0]["kept_as_note"].is_null() && done["left"] == json!([]), "{done}");
}

/// "1.0 [.04] x 45° TYP (4)" (George, 2026-12-24): each chamfer is one place, however many legs or
/// halves it has.
#[test]
fn a_chamfers_places_are_counted() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20}));
    run(&mut s, "solid.chamfer", json!({"edges": [[0, 0, 10], [60, 0, 10], [0, 40, 10], [60, 40, 10]], "distance": 1}));
    let chamfer = |n: u64, leg: f64, deg: f64, count: Option<u64>| json!({"number": n, "page": 1, "kind": "chamfer", "value": leg, "places": 1, "degrees": deg, "count": count, "lines": ["AS DRAWN"]});
    let callouts = json!([
        chamfer(1, 1.0, 45.0, Some(4)),
        chamfer(2, 1.0, 45.0, Some(3)),
        chamfer(3, 1.0, 45.0, None),
        chamfer(4, 1.0, 30.0, Some(4)),
        {"number": 5, "page": 1, "kind": "note", "lines": ["HARDEN THIS FACE ONLY"]},
    ]);
    let reply = run(&mut s, "print.match", json!({"units": "mm", "callouts": callouts}));
    let r = row(&reply, 1);
    let first = &r["candidates"][0];
    assert_eq!((&r["status"], &first["count"]), (&json!("matched"), &json!(4)), "{r}");
    let faces: Vec<u64> = first["faces"].as_array().unwrap().iter().map(|f| f["index"].as_u64().unwrap()).collect();
    let each: std::collections::BTreeSet<u64> = faces.iter().copied().collect();
    assert_eq!((faces.len(), each.len()), (4, 4), "{r}");
    // A point on each, on its own corner.
    let at: Vec<[f64; 3]> = serde_json::from_value(first["at"].clone()).unwrap();
    assert_eq!(at.len(), 4, "{r}");
    for (x, y) in [(0.0, 0.0), (60.0, 0.0), (0.0, 40.0), (60.0, 40.0)] {
        let near = |p: &&[f64; 3]| (p[0] - x).abs() < 1.1 && (p[1] - y).abs() < 1.1 && (0.0..=20.0).contains(&p[2]);
        assert_eq!(at.iter().filter(near).count(), 1, "{at:?}");
    }
    let r = row(&reply, 2);
    assert!(r["notes"].to_string().contains("the print calls out 3, the model has 4 chamfers of 1.000 mm"), "{r}");
    // Said in the design's own units.
    run(&mut s, "document.units", json!({"units": "in"}));
    let inch = run(&mut s, "print.match", json!({"units": "mm", "callouts": callouts}));
    assert!(row(&inch, 2)["notes"].to_string().contains("4 chamfers of 0.0394 in"), "{inch}");
    run(&mut s, "document.units", json!({"units": "mm"}));
}

/// A callout over several places keeps one number and gives each place its own: 24.1 to 24.4
/// (George, 2026-12-24). Each has its faces, a point and the way it faces, and keeps its number
/// when the print is read again.
#[test]
fn each_place_of_a_4x_callout_has_its_sub_number() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20}));
    let corners = [(10.0, 10.0), (50.0, 10.0), (10.0, 30.0), (50.0, 30.0)];
    for (x, y) in corners {
        run(&mut s, "solid.cylinder", json!({"radius": 3, "height": 12, "base": [x, y, 8], "axis": [0, 0, 1], "operation": "cut"}));
    }
    run(&mut s, "solid.chamfer", json!({"edges": [[0, 0, 10], [60, 0, 10], [0, 40, 10], [60, 40, 10]], "distance": 1}));
    let chamfer = |count: Option<u64>, text: &str| json!({"number": 2, "page": 1, "kind": "chamfer", "value": 1.0, "places": 1, "degrees": 45.0, "deviations": [0.1, -0.1], "count": count, "lines": [text]});
    let params = |chamfer: Value| {
        json!({
            "callouts": [
                {"number": 1, "page": 1, "kind": "hole", "value": 6.0, "places": 1, "diameter_sign": true, "count": 4, "deviations": [0.1, -0.1], "lines": ["4X \u{00D8}6.0"]},
                chamfer,
                {"number": 3, "page": 1, "kind": "chamfer", "value": 1.0, "places": 1, "degrees": 45.0, "count": 3, "lines": ["1.0 X 45\u{00B0} TYP (3)"]},
            ],
            "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
            "part": {"number": "2-99996"},
            "print": {"file": "2-99996.pdf"},
            "units": "mm",
        })
    };
    let plane = run(&mut s, "print.to_model", params(chamfer(None, "1.0 X 45\u{00B0} TYP")))["plane"].as_u64().unwrap();
    let rows = |s: &mut Session| run(s, "print.rows", json!({}))["prints"][0]["rows"].as_array().unwrap().clone();
    let listed = rows(&mut s);
    let places = listed[0]["places_listed"].as_array().unwrap_or_else(|| panic!("{:#}", listed[0]));
    let labels: Vec<&str> = places.iter().map(|p| p["label"].as_str().unwrap()).collect();
    assert_eq!(labels, ["1.1", "1.2", "1.3", "1.4"]);
    for p in places {
        let at: [f64; 3] = serde_json::from_value(p["at"].clone()).unwrap();
        assert!(corners.iter().any(|(x, y)| (at[0] - x).abs() < 1e-6 && (at[1] - y).abs() < 1e-6) && (at[2] - 20.0).abs() < 1e-6, "{p}");
        let out: [f64; 3] = serde_json::from_value(p["out"].clone()).unwrap();
        assert!(out[2] > 0.999, "out of the hole's open end: {p}");
        assert!(!p["faces"].as_array().unwrap().is_empty(), "{p}");
    }
    let faces: std::collections::BTreeSet<u64> =
        places.iter().flat_map(|p| p["faces"].as_array().unwrap()).map(|f| f["index"].as_u64().unwrap()).collect();
    assert_eq!(faces.len(), places.iter().map(|p| p["faces"].as_array().unwrap().len()).sum::<usize>(), "no face is on two places");

    // TYP with no number: nothing is numbered, and it can't be accepted, until a person says.
    assert_eq!((&listed[1]["asks_count"], &listed[1]["places"], &listed[1]["places_listed"]), (&json!(true), &json!(4), &Value::Null));
    let refused = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 2}]}));
    assert!(refused["left"][0]["why"].as_str().unwrap().contains("how many places"), "{refused}");
    // ProShop's file: a place each for the holes; no count for the TYP, and no places for the three.
    let folder = tempfile::tempdir().unwrap();
    let saved = |s: &mut Session| -> Value {
        let done = run(s, "print.features.save", json!({"plane": plane, "folder": folder.path().to_string_lossy(), "overwrite": true}));
        serde_json::from_str(&std::fs::read_to_string(done["path"].as_str().unwrap()).unwrap()).unwrap()
    };
    let file = saved(&mut s);
    let holes = &file["features"][0];
    assert_eq!(
        (&holes["count"], &holes["places_list"][3]["label"], &holes["places_list"][3]["sub"]),
        (&json!(4), &json!("1.4"), &json!(4)),
        "{holes}"
    );
    assert!(holes["places_list"].as_array().unwrap().iter().all(|p| p["model_value"] == 6.0 && p["at"] != Value::Null), "{holes}");
    assert_eq!((&file["features"][1]["count"], &file["features"][1]["places_list"]), (&Value::Null, &Value::Null), "{file}");
    assert_eq!((&file["features"][2]["count"], &file["features"][2]["places_list"]), (&json!(3), &Value::Null), "{file}");
    // Three called out of the model's four: which three is not known.
    assert_eq!((&listed[2]["asks_count"], &listed[2]["places_listed"]), (&Value::Null, &Value::Null));
    let said = run(&mut s, "print.places", json!({"plane": plane, "row": 2, "count": 4}));
    assert_eq!((&said["places"], &said["on_model"]), (&json!(4), &json!(4)), "{said}");
    let four = rows(&mut s)[1].clone();
    assert_eq!((&four["count"], &four["asks_count"]), (&json!(4), &Value::Null), "{four}");
    for p in four["places_listed"].as_array().unwrap() {
        let out: [f64; 3] = serde_json::from_value(p["out"].clone()).unwrap();
        assert!((out[0].abs() - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-6 && out[2].abs() < 1e-6, "{p}");
        // Out of the material: away from the part's middle.
        let at: [f64; 3] = serde_json::from_value(p["at"].clone()).unwrap();
        assert!((at[0] - 30.0) * out[0] > 0.0 && (at[1] - 20.0) * out[1] > 0.0, "{p}");
    }
    assert!(s.execute("print.places", &json!({"plane": plane, "row": 2, "count": 0})).is_err());

    // Read again: the answer and every sub-number stay, even with the numbers kept out of order.
    let manufacture = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    let kept = &mut manufacture.prints[0].rows[1].places;
    (kept[0].sub, kept[3].sub) = (kept[3].sub, kept[0].sub);
    let was: Vec<(u32, [f64; 3])> = kept.iter().map(|p| (p.sub, p.at)).collect();
    run(&mut s, "print.to_model", params(chamfer(None, "1.0 X 45\u{00B0} TYP")));
    let now = &s.doc.manufacture.prints[0].rows[1];
    assert_eq!((now.count_said, now.places.len()), (Some(4), 4));
    for (sub, at) in was {
        let same = now.places.iter().find(|p| p.sub == sub).unwrap();
        assert!((0..3).all(|k| (same.at[k] - at[k]).abs() < 1e-9), "{sub}: {same:?} {at:?}");
    }
    let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}, {"number": 2}]}));
    assert_eq!(done["accepted"].as_array().unwrap().len() + done["left"].as_array().unwrap().len(), 2, "{done}");
    assert_eq!(rows(&mut s)[0]["places_listed"].as_array().unwrap().len(), 4);
    // Accepted with every place listed; the three stay a person's to check even once accepted.
    // A chamfer is kept as a note, so each is accepted by itself.
    for number in [2, 3] {
        run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": number}]}));
        assert!(s.doc.manufacture.prints[0].rows[number - 1].accepted);
    }
    let file = saved(&mut s);
    let row = |i: usize| (file["features"][i]["accepted_by_person"].clone(), file["features"][i]["places_list"].as_array().map_or(0, Vec::len));
    assert_eq!((row(0), row(1), row(2)), ((json!(true), 4), (json!(true), 4), (json!(false), 0)), "{file}");
    assert!(file["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().starts_with("F3: the print calls out 3 places")), "{file}");
}

/// A chamfer or an angle the part has in several places is kept as a note, and accepted by itself it
/// says how many: it was taken for the first one without a word. One called out as often as the part
/// has it, one in a single place, and one whose face a person picked say nothing.
#[test]
fn a_chamfer_or_angle_in_several_places_says_so() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20}));
    run(&mut s, "solid.chamfer", json!({"edges": [[0, 40, 10], [60, 40, 10]], "distance": 1}));
    run(&mut s, "solid.chamfer", json!({"edges": [[30, 0, 20]], "distance": 3}));
    let chamfer = |n: u64, leg: f64, count: Option<u64>| json!({"number": n, "page": 1, "kind": "chamfer", "value": leg, "places": 1, "degrees": 45.0, "deviations": [0.1, -0.1], "count": count, "lines": [format!("{leg:.1} X 45\u{00B0}")]});
    let angle = json!({"number": 5, "page": 1, "kind": "angle", "value": 45.0, "places": 0, "deviations": [0.5, -0.5], "lines": ["45\u{00B0}"]});
    let params = json!({
        "callouts": [chamfer(1, 1.0, None), chamfer(2, 1.0, Some(2)), chamfer(3, 3.0, None), chamfer(4, 1.0, None), angle],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99996"},
        "print": {"file": "2-99996.pdf"},
        "units": "mm",
    });
    let plane = run(&mut s, "print.to_model", params)["plane"].as_u64().unwrap();
    let face = s.doc.manufacture.prints[0].rows[3].size.as_ref().unwrap().candidates[0].faces[1].clone();
    run(&mut s, "print.measure_faces", json!({"plane": plane, "row": 4, "faces": [{"body": face.body, "index": face.index}]}));
    // Accept all leaves them, for a note is OK'd by itself.
    let all = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}, {"number": 5}]}));
    assert!(all["accepted"] == json!([]) && all["left"][0]["why"].as_str().unwrap().contains("OK'd note"), "{all}");
    let mut told = Vec::new();
    for number in 1..=5 {
        let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": number}]}));
        let row = &done["accepted"][0];
        let said = row["kept_as_note"].as_str().unwrap_or_else(|| panic!("{done}"));
        assert_eq!(said.contains("more than one place on the part"), row["one_of"].is_u64(), "{done}");
        assert_eq!(json!(s.doc.manufacture.prints[0].rows[number - 1].one_of), row["one_of"], "{done}");
        told.push(row["one_of"].as_u64());
    }
    // The angle is at each chamfer, on both its sides: more than one place, and not counted.
    assert_eq!(told, [Some(2), None, None, None, Some(2)]);
}

/// A size the match didn't find is measured off the faces a person picks and accepted as a real
/// dimension: two flats, a hole and a flat, one round face (George, 2026-12-24).
#[test]
fn a_person_picks_the_faces_a_size_is_measured_between() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20}));
    run(&mut s, "solid.cylinder", json!({"radius": 5, "height": 20, "base": [18, 15, 0], "axis": [0, 0, 1], "operation": "cut"}));
    // None of them is on the model as printed; the second is inside once measured.
    let dim = |n: u64, v: f64, tol: f64| json!({"number": n, "page": 1, "kind": "dimension", "value": v, "places": 1, "deviations": [tol, -tol], "lines": [format!("{v:.1}")]});
    let params = json!({
        "callouts": [dim(1, 90.0, 0.1), dim(2, 90.0, 80.0), dim(3, 95.0, 0.1), {"number": 4, "page": 1, "kind": "note", "lines": ["DEBURR ALL EDGES"]}],
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99995"},
        "print": {"file": "2-99995.pdf"},
        "units": "mm",
    });
    let plane = run(&mut s, "print.to_model", params)["plane"].as_u64().unwrap();
    let (name, flat, wall) = {
        let st = s.world_state().unwrap();
        let b = &st.bodies[0];
        let flat = |n: [f64; 3]| {
            (0..b.body.face_count())
                .find(|k| matches!(solidcraft_kernel::face_surface(&b.body, *k), Some(solidcraft_kernel::FaceSurface::Plane { normal, .. }) if { let v: solidcraft_kernel::api::record::Vec3 = normal.into(); (v.x - n[0]).abs() + (v.y - n[1]).abs() + (v.z - n[2]).abs() < 1e-9 }))
                .unwrap()
        };
        let wall = (0..b.body.face_count())
            .find(|k| matches!(solidcraft_kernel::face_surface(&b.body, *k), Some(solidcraft_kernel::FaceSurface::Cylinder { .. })))
            .unwrap();
        (b.name.clone(), [flat([-1.0, 0.0, 0.0]), flat([1.0, 0.0, 0.0]), flat([0.0, 1.0, 0.0])], wall)
    };
    let pick = |faces: &[usize]| faces.iter().map(|k| json!({"body": name, "index": k})).collect::<Vec<_>>();
    let measure =
        |s: &mut Session, row: u64, faces: &[usize]| s.execute("print.measure_faces", &json!({"plane": plane, "row": row, "faces": pick(faces)}));
    let near = |v: &Value, want: f64| (v["model_mm"].as_f64().unwrap() - want).abs() < 1e-6;
    let across = measure(&mut s, 1, &[flat[0], flat[1]]).unwrap();
    assert!(near(&across, 60.0) && across["what"] == "distance" && across["status"] == "outside" && across["makes_dimension"] == true, "{across}");
    let note = s.doc.manufacture.prints[0].rows[0].note.unwrap();
    let text = &s.doc.notes.iter().find(|n| n.id == note).unwrap().text;
    assert!(!text.contains("not found") && text.ends_with("(not OK'd)"), "{text}");
    let hole = measure(&mut s, 2, &[wall, flat[0]]).unwrap();
    assert!(near(&hole, 18.0) && hole["what"] == "hole_to_face" && hole["status"] == "matched", "{hole}");
    let round = measure(&mut s, 3, &[wall]).unwrap();
    assert!(near(&round, 10.0) && round["what"] == "diameter", "{round}");
    // What can't be measured says why, and changes nothing.
    for (row, faces, why) in [(1, vec![flat[0], flat[2]], "not parallel"), (1, vec![flat[0]], "one flat face"), (4, vec![flat[0], flat[1]], "a note")]
    {
        let e = measure(&mut s, row, &faces).unwrap_err().to_string();
        assert!(e.contains(why), "{e}");
    }
    let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 2}]}));
    assert!(done["accepted"][0]["kept_as_note"].is_null() && near(&done["accepted"][0], 18.0), "{done}");
    let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1, "outside_ok": true}]}));
    assert!(done["accepted"][0]["kept_as_note"].is_null() && near(&done["accepted"][0], 60.0), "{done}");
}

/// The list says which rows were looked for on the model and which never are, and how many places
/// the print calls out and the model has (George, 2026-12-24).
#[test]
fn the_list_says_what_was_looked_for() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20}));
    run(&mut s, "solid.chamfer", json!({"edges": [[0, 0, 10], [60, 0, 10], [0, 40, 10], [60, 40, 10]], "distance": 1}));
    let chamfer = |n: u64, leg: f64, deg: f64, count: Option<u64>| json!({"number": n, "page": 1, "kind": "chamfer", "value": leg, "places": 1, "degrees": deg, "count": count, "lines": ["AS DRAWN"]});
    let callouts = json!([
        chamfer(1, 1.0, 45.0, Some(4)),
        chamfer(2, 1.0, 45.0, Some(3)),
        chamfer(3, 1.0, 45.0, None),
        chamfer(4, 1.0, 30.0, Some(4)),
        {"number": 5, "page": 1, "kind": "note", "lines": ["HARDEN THIS FACE ONLY"]},
    ]);
    let params = json!({
        "callouts": callouts,
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99998", "revision": "A"},
        "print": {"file": "2-99998_Rev_A.pdf"},
        "units": "mm",
    });
    let plane = run(&mut s, "print.to_model", params)["plane"].as_u64().unwrap();
    let listed = run(&mut s, "print.rows", json!({}));
    let rows = listed["prints"][0]["rows"].as_array().unwrap();
    let said = |k: usize| (rows[k]["looked"].as_str().unwrap_or("-"), rows[k]["count"].as_u64(), rows[k]["places"].as_u64());
    assert_eq!(said(0), ("found", Some(4), Some(4)), "{listed}");
    assert_eq!(said(1), ("found", Some(3), Some(4)), "{listed}");
    assert_eq!(said(2), ("found", Some(1), Some(4)), "{listed}");
    assert_eq!(said(3), ("not_found", Some(4), None), "{listed}");
    assert_eq!((said(4).0, rows[4]["kind"].as_str()), ("not_looked_for", Some("note")), "{listed}");
    assert!(rows.iter().all(|r| r["makes_dimension"].is_null()), "a chamfer is kept as its note: {listed}");

    // A chamfer row an older build put on the model, before chamfers were looked for.
    let manufacture = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    manufacture.prints[0].rows[3].why = Some("nothing on the model matched it".into());
    let listed = run(&mut s, "print.rows", json!({}));
    assert_eq!(listed["prints"][0]["rows"][3]["looked"], "read_again", "{listed}");

    // Accepted, it is an OK'd note, and still says how many places it has.
    let done = run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}]}));
    assert!(done["accepted"][0]["kept_as_note"].is_string(), "{done}");
    let listed = run(&mut s, "print.rows", json!({}));
    let first = &listed["prints"][0]["rows"][0];
    assert_eq!((&first["state"], &first["places"]), (&json!("accepted"), &json!(4)), "{listed}");
}

/// A block with two holes across it, a print of one dimension each, and a way to pick faces: the
/// faces at x = 0, x = 60 and y = 40, and the holes at (10, 10) and (40, 14).
fn two_holes(callouts: Value, units: &str) -> (Session, u64, [usize; 5]) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20}));
    for (x, y) in [(10.0, 10.0), (40.0, 14.0)] {
        run(&mut s, "solid.cylinder", json!({"radius": 3, "height": 20, "base": [x, y, 0], "axis": [0, 0, 1], "operation": "cut"}));
    }
    let plane = run(&mut s, "print.to_model", print_of(callouts, units))["plane"].as_u64().unwrap();
    let st = s.world_state().unwrap();
    let b = &st.bodies[0].body;
    let face = |is: &dyn Fn(solidcraft_kernel::FaceSurface) -> bool| {
        (0..b.face_count()).find(|k| solidcraft_kernel::face_surface(b, *k).is_some_and(is)).unwrap()
    };
    let flat = |n: [f64; 3]| {
        face(&|f| {
            let solidcraft_kernel::FaceSurface::Plane { normal, .. } = f else { return false };
            let v: solidcraft_kernel::api::record::Vec3 = normal.into();
            (v.x - n[0]).abs() + (v.y - n[1]).abs() + (v.z - n[2]).abs() < 1e-9
        })
    };
    let hole = |x: f64| face(&|f| matches!(f, solidcraft_kernel::FaceSurface::Cylinder { origin, .. } if (origin.x - x).abs() < 1e-6));
    let faces = [flat([-1.0, 0.0, 0.0]), flat([1.0, 0.0, 0.0]), flat([0.0, 1.0, 0.0]), hole(10.0), hole(40.0)];
    drop(st);
    (s, plane, faces)
}

fn print_of(callouts: Value, units: &str) -> Value {
    json!({
        "callouts": callouts,
        "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99994"},
        "print": {"file": "2-99994.pdf"},
        "units": units,
    })
}

fn measured(s: &mut Session, plane: u64, row: u64, faces: &[usize]) -> Value {
    let body = s.world_state().unwrap().bodies[0].name.clone();
    let faces: Vec<Value> = faces.iter().map(|k| json!({"body": body, "index": k})).collect();
    run(s, "print.measure_faces", json!({"plane": plane, "row": row, "faces": faces}))
}

/// A dim with no tolerance on the print still has a value: two faces of another size read as
/// outside, and a tolerance a person types is checked against the size (Verify Vera, 2026-12-24).
#[test]
fn a_dim_with_no_tolerance_is_not_matched_on_the_wrong_faces() {
    // 2.362 in is the block's 60 mm; 1.050 is on nothing; "6.0 MM" is a callout in the other unit.
    let dim =
        |n: u64, v: f64, places: u64, text: &str| json!({"number": n, "page": 1, "kind": "dimension", "value": v, "places": places, "lines": [text]});
    let callouts = json!([dim(1, 1.05, 3, "1.050"), dim(2, 90.0, 1, "90.0 MM"), dim(3, 59.96, 1, "59.96 MM")]);
    let (mut s, plane, [left, right, ..]) = two_holes(callouts, "in");
    let wrong = measured(&mut s, plane, 1, &[left, right]);
    assert_eq!((&wrong["status"], &wrong["what"]), (&json!("outside"), &json!("distance")), "{wrong}");
    // In mm, on an inch print: 60.0 is not 90.0, and is 59.96 to the place it is written to.
    let far = measured(&mut s, plane, 2, &[left, right]);
    assert!(far["status"] == "outside" && (far["print_mm"].as_f64().unwrap() - 90.0).abs() < 1e-4, "{far}");
    let near = measured(&mut s, plane, 3, &[left, right]);
    assert!(near["status"] == "matched" && (near["print_mm"].as_f64().unwrap() - 59.96).abs() < 1e-4, "{near}");

    // Typed: one that doesn't hold the size is refused, one that does makes the dimension.
    let accept = |s: &mut Session, tol: f64, ok: bool| {
        run(s, "print.accept", json!({"plane": plane, "rows": [{"number": 3, "plus_mm": tol, "minus_mm": tol, "outside_ok": ok}]}))
    };
    let refused = accept(&mut s, 0.01, false);
    assert!(refused["left"][0]["why"].as_str().unwrap().contains("outside the tolerance typed"), "{refused}");
    let done = accept(&mut s, 0.05, false);
    assert!(done["accepted"][0]["kept_as_note"].is_null() && done["accepted"][0]["tolerance_from"] == "typed", "{done}");
}

/// A design saved with a row's value and no limits: faces of another size are still outside, not
/// matched because nothing says otherwise (Verify Vera, 2026-12-24).
#[test]
fn a_row_saved_with_no_limits_is_checked_against_its_printed_value() {
    let dim = |n: u64, v: f64| json!({"number": n, "page": 1, "kind": "dimension", "value": v, "places": 1, "deviations": [0.1, -0.1], "lines": [format!("{v:.1}")]});
    let (mut s, plane, [left, right, ..]) = two_holes(json!([dim(1, 60.0), dim(2, 95.0)]), "mm");
    for row in &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).prints[0].rows {
        // As an older version kept them.
        let nominal = row.listed.as_ref().and_then(|f| f.nominal);
        row.size = Some(PrintSize { kind: "linear".into(), nominal, status: "unmatched".into(), ..PrintSize::default() });
    }
    let right_size = measured(&mut s, plane, 1, &[left, right]);
    assert_eq!(right_size["status"], "matched", "{right_size}");
    let wrong = measured(&mut s, plane, 2, &[left, right]);
    assert_eq!(wrong["status"], "outside", "{wrong}");
}

/// Two holes can be measured straight or along an axis: the row says which, and when both are
/// inside the limits it says so.
#[test]
fn a_distance_between_two_holes_says_how_it_was_measured() {
    // Straight 30.265, along X 30, along Y 4.
    let dim = |n: u64, v: f64, tol: f64| json!({"number": n, "page": 1, "kind": "dimension", "value": v, "places": 1, "deviations": [tol, -tol], "lines": [format!("{v:.1}")]});
    let (mut s, plane, [left, .., a, b]) = two_holes(json!([dim(1, 30.0, 0.1), dim(2, 30.2, 0.5), dim(3, 10.0, 0.1)]), "mm");
    let along = measured(&mut s, plane, 1, &[a, b]);
    assert_eq!((&along["how"], &along["also"], &along["status"]), (&json!("x"), &Value::Null, &json!("matched")), "{along}");
    let both = measured(&mut s, plane, 2, &[a, b]);
    assert_eq!((&both["how"], &both["also"]["how"]), (&json!("straight"), &json!("x")), "{both}");
    assert!((both["also"]["model_mm"].as_f64().unwrap() - 30.0).abs() < 1e-6, "{both}");
    assert!(measured(&mut s, plane, 3, &[left, a])["how"].is_null(), "a hole from a face has one way");
    let rows = run(&mut s, "print.rows", json!({}));
    let first = |k: usize| rows["prints"][0]["rows"][k]["sizes"][0].clone();
    assert_eq!((&first(0)["how"], &first(1)["also"]["how"], &first(2)["how"]), (&json!("x"), &json!("x"), &Value::Null), "{rows}");
}

/// A size a person measured stays when the same print is read again, on the same faces; when the
/// callout changed the person is told it was dropped.
#[test]
fn a_size_measured_by_hand_stays_when_the_print_is_read_again() {
    let dim = |n: u64, v: f64| json!({"number": n, "page": 1, "kind": "dimension", "value": v, "places": 1, "deviations": [0.1, -0.1], "lines": [format!("{v:.1}")]});
    let (mut s, plane, [left, right, ..]) = two_holes(json!([dim(1, 95.0), dim(2, 95.0)]), "mm");
    for row in [1, 2] {
        assert_eq!(measured(&mut s, plane, row, &[left, right])["status"], "outside");
    }
    let read = run(&mut s, "print.to_model", print_of(json!([dim(1, 95.0), dim(2, 96.0)]), "mm"));
    let said: Vec<&str> = read["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.contains("by hand")).collect();
    assert!(said.len() == 1 && said[0].starts_with("F2:"), "{read}");
    assert!(!read["notes"][0]["text"].as_str().unwrap().contains("not found"), "{read}");
    let rows = &s.doc.manufacture.prints[0].rows;
    let kept = rows[0].size.as_ref().unwrap();
    assert!(kept.by_hand && (kept.candidates[0].size - 60.0).abs() < 1e-6, "{kept:?}");
    assert!(rows[1].size.as_ref().is_none_or(|z| !z.by_hand), "{:?}", rows[1]);
}

/// From ten places on a sub-number has two digits, on the model and in ProShop's file, and each
/// place has its own measured size (Verify Vera, 2026-12-24).
#[test]
fn twelve_places_are_numbered_in_two_digits_each_with_its_own_size() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 130, "width": 20, "height": 10}));
    for k in 0..12u32 {
        // Within the micrometre that makes them one size, and told apart to a tenth of one.
        let radius = 3.0 + 0.0002 * f64::from(k % 2);
        let base = [10.0 + 10.0 * f64::from(k), 10.0, 0.0];
        run(&mut s, "solid.cylinder", json!({"radius": radius, "height": 10, "base": base, "axis": [0, 0, 1], "operation": "cut"}));
    }
    let hole = json!([{"number": 1, "page": 1, "kind": "hole", "value": 6.0, "places": 1, "diameter_sign": true, "count": 12, "deviations": [0.1, -0.1], "lines": ["12X \u{00D8}6.0"]}]);
    let plane = run(&mut s, "print.to_model", print_of(hole, "mm"))["plane"].as_u64().unwrap();
    let want: Vec<String> = (1..=12).map(|k| format!("1.{k:02}")).collect();
    let labels = |list: &Value| list.as_array().unwrap().iter().map(|p| p["label"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    let rows = run(&mut s, "print.rows", json!({}));
    assert_eq!(labels(&rows["prints"][0]["rows"][0]["places_listed"]), want);
    let folder = tempfile::tempdir().unwrap();
    let done = run(&mut s, "print.features.save", json!({"plane": plane, "folder": folder.path().to_string_lossy()}));
    let file: Value = serde_json::from_str(&std::fs::read_to_string(done["path"].as_str().unwrap()).unwrap()).unwrap();
    let places = &file["features"][0]["places_list"];
    assert_eq!(labels(places), want);
    let sizes: std::collections::BTreeSet<String> = places.as_array().unwrap().iter().map(|p| p["model_value"].to_string()).collect();
    assert_eq!(sizes.into_iter().collect::<Vec<_>>(), ["6.0", "6.0004"], "{places}");
}

/// A chamfer on more faces than a size names is counted, but its places aren't told apart: a list
/// cut short would leave some out.
#[test]
fn a_chamfer_on_too_many_faces_has_no_places() {
    let mut s = Session::default();
    for k in 0..17 {
        let x = 30.0 * f64::from(k);
        run(&mut s, "solid.box", json!({"length": 20, "width": 20, "height": 10, "corner": [x, 0, 0]}));
        let edges = [[x, 0.0, 5.0], [x + 20.0, 0.0, 5.0], [x, 20.0, 5.0], [x + 20.0, 20.0, 5.0]];
        run(&mut s, "solid.chamfer", json!({"edges": edges, "distance": 1}));
    }
    let chamfer = |count: u64| json!([{"number": 1, "page": 1, "kind": "chamfer", "value": 1.0, "places": 1, "degrees": 45.0, "deviations": [0.1, -0.1], "count": count, "lines": ["1.0 X 45\u{00B0}"]}]);
    for count in [64, 68] {
        run(&mut s, "print.to_model", print_of(chamfer(count), "mm"));
        let row = &s.doc.manufacture.prints[0].rows[0];
        assert!(row.size.as_ref().is_some_and(|z| z.candidates[0].places.is_empty()) && row.places.is_empty(), "{count}: {row:?}");
    }
}

/// A size from the outermost point of a round end to the edge where a taper starts: neither is a
/// flat face. It is found, but only offered, since two edges can be any distance apart by chance;
/// picked by hand, the round face and the edge measure it. An angle never takes a length.
#[test]
fn a_length_from_a_round_end_to_a_tapers_edge_is_offered_and_can_be_picked() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 20, "height": 10}));
    run(&mut s, "solid.cylinder", json!({"radius": 10, "height": 10, "base": [60, 10, 0], "axis": [0, 0, 1], "operation": "join"}));
    run(&mut s, "solid.chamfer", json!({"edges": [[0, 10, 10]], "distance": 4}));
    let callouts = json!([
        {"number": 1, "page": 1, "kind": "dimension", "value": 66.0, "places": 1, "lines": ["66.0"], "box_mm": [[100, 100], [110, 103]]},
        {"number": 2, "page": 1, "kind": "dimension", "value": 10.0, "places": 1, "lines": ["10.0"], "box_mm": [[200, 100], [210, 103]]},
        {"number": 3, "page": 1, "kind": "angle", "degrees": 7.0, "lines": ["7\u{b0}"], "box_mm": [[300, 100], [310, 103]]},
    ]);
    let reply = run(&mut s, "print.match", json!({"callouts": callouts, "units": "mm"}));
    let r = row(&reply, 1);
    assert_eq!((r["status"].as_str(), r["candidates"][0]["what"].as_str()), (Some("several"), Some("outline")), "{r}");
    assert!((r["candidates"][0]["size"].as_f64().unwrap() - 66.0).abs() < 1e-6, "{r}");
    assert_ne!(row(&reply, 2)["candidates"][0]["what"], "outline", "a face fits: {reply}");

    let plane = run(&mut s, "print.to_model", json!({"callouts": callouts, "part": {"number": "2-99994"}, "print": {"file": "a.pdf"}, "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}], "units": "mm"}))["plane"].as_u64().unwrap();
    let (name, round, taper) = {
        let b = &s.model.state().bodies[0];
        let at = |e: &usize| {
            let c = b.body.edge_curve(*e).unwrap();
            let [t0, t1] = c.interval();
            c.point(0.5 * (t0 + t1)).unwrap()
        };
        let taper = (0..b.body.edge_count())
            .find(|e| {
                let p = at(e);
                (p.x - 4.0).abs() + (p.y - 10.0).abs() + (p.z - 10.0).abs() < 1e-6
            })
            .unwrap();
        let round = |f: &usize| matches!(solidcraft_kernel::face_surface(&b.body, *f), Some(solidcraft_kernel::FaceSurface::Cylinder { .. }));
        (b.name.clone(), (0..b.body.face_count()).find(round).unwrap(), taper)
    };
    let (face, edge) = (json!([{"body": name, "index": round}]), json!([{"body": name, "index": taper}]));
    let measured = run(&mut s, "print.measure_faces", json!({"plane": plane, "row": 1, "faces": face, "edges": edge}));
    assert!((measured["model_mm"].as_f64().unwrap() - 66.0).abs() < 1e-6 && measured["status"] == "matched", "{measured}");
    assert!(s.execute("print.measure_faces", &json!({"plane": plane, "row": 3, "faces": face, "edges": edge})).is_err(), "no angle at an edge");
}

/// The weld notes and the table under them, the title block, the revision's flag and the part's own
/// number beside a view are no lines to check: the notes are one, and the rest is kept beside the
/// list. A stacked tolerance is said with its size, and the side of the paper is not.
#[test]
fn what_is_no_dimension_stays_off_the_list_and_a_size_is_said_as_printed() {
    let _alone = READING_AHEAD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut s = drilled_block();
    let folder = tempfile::tempdir().unwrap();
    let print = folder.path().join("2-99993_Rev_A.pdf");
    let mut words = vec![
        (300.0, 500.0, "2X \\330.394 THRU FARSIDE"),
        (600.0, 300.0, "2.362"),
        (420.0, 640.0, "2-99993-A"),
        (700.0, 600.0, "-ALL JOINTS SHALL HAVE A SEAL GROOVE"),
        (700.0, 588.0, "UNLESS OTHERWISE NOTED BY SHOP"),
        (700.0, 576.0, "-ALL SHOP SIZES TO BE HELD TO \\261 .05 IN"),
        (700.0, 564.0, "-CAP ALL OPEN ENDS BEFORE PAINT"),
    ];
    let mut drawn = String::from("0.5 w ");
    for r in 0..5 {
        let y = 535.0 - 20.0 * r as f32;
        words.extend([(705.0, y, "T < 1/4"), (805.0, y, "3/16")]);
    }
    for r in 0..=5 {
        let y = 550 - 20 * r;
        drawn += &format!("700 {y} m 900 {y} l S ");
    }
    for x in [700, 800, 900] {
        drawn += &format!("{x} 450 m {x} 550 l S ");
    }
    std::fs::write(&print, drawn_print(&words, &drawn)).unwrap();
    run(&mut s, "print.read", json!({"path": print.to_string_lossy()}));
    let listed = run(&mut s, "print.rows", json!({}));
    let rows = listed["prints"][0]["rows"].as_array().unwrap();
    let dims: Vec<&str> = rows.iter().filter(|r| r["general_note"] != true).map(|r| r["text"].as_str().unwrap()).collect();
    assert_eq!(dims, ["2X \u{d8}.394 THRU", "2.362"], "{listed}");
    let notes: Vec<&str> = rows.iter().filter(|r| r["general_note"] == true).map(|r| r["text"].as_str().unwrap()).collect();
    assert!(notes.len() == 1 && notes[0].contains("\u{b1} .05 IN") && notes[0].contains("3/16"), "{notes:?}");
    let aside = listed["prints"][0]["aside"].as_array().unwrap();
    assert!(aside.iter().any(|a| a["from"] == "label" && a["text"] == "2-99993-A"), "{aside:?}");
    // The print's own words stay with the row.
    assert!(s.doc.manufacture.prints[0].rows.iter().any(|r| r.text.contains("FARSIDE")));
}

/// A size that stands in a table or the title block is a dimension once a person says so: the print
/// read again matches it and gives it a balloon, and the rest of the table stays aside.
#[test]
fn a_text_of_the_title_block_said_to_be_a_dimension_gets_its_balloon() {
    let mut s = drilled_block();
    let at = |x: f64| json!([[x, 100], [x + 10.0, 103]]);
    let dim = |n: u64, v: f64, x: f64, place: &str| json!({"number": n, "page": 1, "kind": "dimension", "value": v, "places": 3, "place": place, "lines": [format!("{v}")], "box_mm": at(x)});
    let read = json!({"callouts": [dim(1, 0.787, 100.0, "drawing"), dim(2, 2.362, 200.0, "title_block"), dim(3, 2.362, 300.0, "table")], "pages": [{"number": 1, "width_mm": 431.8, "height_mm": 279.4}],
        "part": {"number": "2-99991"}, "print": {"file": "c.pdf"}, "units": "in"});
    let plane = run(&mut s, "print.to_model", read.clone())["plane"].as_u64().unwrap();
    let listed = |s: &mut Session| run(s, "print.rows", json!({}))["prints"][0].clone();
    let before = listed(&mut s);
    assert_eq!((before["rows"].as_array().unwrap().len(), before["aside"].as_array().unwrap().len()), (1, 2), "{before}");
    assert!(s.execute("print.count_in", &json!({"plane": plane, "index": 0, "text": "9.999"})).is_err(), "not what stands there");
    let index = before["aside"].as_array().unwrap().iter().position(|a| a["from"] == "title_block").unwrap();
    run(&mut s, "print.count_in", json!({"plane": plane, "index": index, "text": "2.362"}));
    assert_eq!(listed(&mut s)["aside"][index]["counted_in"], true);
    run(&mut s, "print.to_model", read.clone());
    let after = listed(&mut s);
    let rows = after["rows"].as_array().unwrap();
    assert!(rows.len() == 2 && rows[1]["text"] == "2.362" && rows[1]["status"] == "matched", "{after}");
    assert!(after["aside"].as_array().unwrap().len() == 1 && after["aside"][0]["from"] == "table", "the same words elsewhere stay: {after}");
    run(&mut s, "print.to_model", read);
    assert_eq!(listed(&mut s)["rows"].as_array().unwrap().len(), 2, "and every time after");
}

/// Read again, an OK'd row keeps its OK though the numbers round it have moved.
#[test]
fn a_print_read_again_keeps_what_was_okd_at_its_place() {
    let mut s = drilled_block();
    let at = |x: f64| json!([[x, 100], [x + 10.0, 103]]);
    let dim = |n: u64, v: f64, x: f64| json!({"number": n, "page": 1, "kind": "dimension", "value": v, "places": 3, "lines": [format!("{v}")], "box_mm": at(x)});
    let weld = json!({"number": 1, "page": 1, "kind": "note", "lines": ["SEAL ALL THE JOINTS BEFORE PAINT"], "box_mm": at(20.0)});
    let pages = json!([{"number": 1, "width_mm": 431.8, "height_mm": 279.4}]);
    let read = |callouts: Value| json!({"callouts": callouts, "pages": pages, "part": {"number": "2-99992", "revision": "A"}, "print": {"file": "b.pdf"}, "units": "in"});
    let plane = run(&mut s, "print.to_model", read(json!([weld, dim(2, 2.362, 100.0), dim(3, 0.787, 200.0), dim(4, 9.87, 300.0)])))["plane"]
        .as_u64()
        .unwrap();
    run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 2}]}));
    // A size the part doesn't have, kept as a note: its words have the row's number.
    run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 4}]}));
    let mut table = weld.clone();
    table["place"] = json!("table");
    run(&mut s, "print.to_model", read(json!([table, dim(1, 2.362, 100.0), dim(2, 0.787, 200.0), dim(3, 9.87, 300.0)])));
    let rows: Vec<(u32, String, bool)> = s.doc.manufacture.prints[0].rows.iter().map(|r| (r.number, r.text.clone(), r.accepted)).collect();
    assert_eq!(rows.len(), 3, "{rows:?}");
    for row in [(1, "2.362".to_owned(), true), (2, "0.787".to_owned(), false), (3, "9.87".to_owned(), true)] {
        assert!(rows.contains(&row), "{row:?} in {rows:?}");
    }
    let kept: Vec<&str> = s.doc.notes.iter().map(|n| n.text.as_str()).filter(|t| t.contains("9.87")).collect();
    assert!(matches!(kept.as_slice(), [t] if t.starts_with("F3 ") && t.ends_with("(OK'd)")), "{kept:?}");
}

/// Two callouts with the same words side by side, listed the other way round when the print is read
/// again: the OK stays with the one it was given to, the nearest, not the first one near enough.
#[test]
fn of_two_alike_side_by_side_the_nearest_keeps_its_ok() {
    let mut s = drilled_block();
    let dim = |n: u64, x: f64| json!({"number": n, "page": 1, "kind": "dimension", "value": 2.362, "places": 3, "lines": ["2.362"], "box_mm": [[x, 100.0], [x + 10.0, 103.0]]});
    let read = |callouts: Value| {
        json!({"callouts": callouts, "pages": [{"number": 1, "width_mm": 431.8, "height_mm": 279.4}],
        "part": {"number": "2-99990"}, "print": {"file": "d.pdf"}, "units": "in"})
    };
    let plane = run(&mut s, "print.to_model", read(json!([dim(1, 100.0), dim(2, 100.3)])))["plane"].as_u64().unwrap();
    run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 2}]}));
    run(&mut s, "print.to_model", read(json!([dim(1, 100.3), dim(2, 100.0)])));
    let ok: Vec<(u32, bool)> = s.doc.manufacture.prints[0].rows.iter().map(|r| (r.number, r.accepted)).collect();
    assert!(ok.len() == 2 && ok.contains(&(1, true)) && ok.contains(&(2, false)), "{ok:?}");
}

/// A callout's words put where a person dragged them stay there when the print is read again, go
/// back with one undo or with the command, and a place for two rows at once is refused.
#[test]
fn dragged_words_are_kept_with_the_row() {
    let mut s = drilled_block();
    let dim = |n: u64, v: f64, x: f64| {
        json!({"number": n, "page": 1, "kind": "dimension", "value": v, "places": 3, "lines": [format!("{v}")],
        "box_mm": [[x, 100.0], [x + 10.0, 103.0]]})
    };
    let read = json!({"callouts": [dim(1, 2.362, 100.0), dim(2, 0.787, 200.0)], "pages": [{"number": 1, "width_mm": 432.0, "height_mm": 279.0}],
        "part": {"number": "2-99991", "revision": "A"}, "print": {"file": "c.pdf"}, "units": "in"});
    let plane = run(&mut s, "print.to_model", read.clone())["plane"].as_u64().unwrap();
    run(&mut s, "print.accept", json!({"plane": plane, "rows": [{"number": 1}]}));
    let at = |s: &Session| s.doc.manufacture.prints[0].rows[0].words_at;
    let moved = run(&mut s, "print.move_words", json!({"plane": plane, "rows": [1], "at": [5.0, -8.0, 30.0]}));
    assert_eq!((&moved["moved"], at(&s)), (&json!([1]), Some([5.0, -8.0, 30.0])), "{moved}");
    run(&mut s, "print.to_model", read);
    assert_eq!(at(&s), Some([5.0, -8.0, 30.0]), "read again");
    assert_eq!(run(&mut s, "print.rows", json!({}))["prints"][0]["rows"][0]["words_at"], json!([5.0, -8.0, 30.0]));
    run(&mut s, "print.move_words", json!({"plane": plane}));
    assert_eq!(at(&s), None, "every row's back");
    run(&mut s, "edit.undo", json!({}));
    assert!(at(&s).is_some());
    for wrong in [json!({"plane": plane, "rows": [1, 2], "at": [0, 0, 0]}), json!({"plane": plane, "rows": [9]}), json!({"plane": 9999, "rows": [1]})]
    {
        assert!(s.execute("print.move_words", &wrong).is_err(), "{wrong}");
    }
}
