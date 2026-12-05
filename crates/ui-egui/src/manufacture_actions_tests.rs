//! The Simulate and Post answers in words, and the clock a cycle time is read in.

use serde_json::json;

use super::*;

#[test]
fn a_cycle_time_reads_like_the_machines_clock() {
    assert_eq!(clock(0.0), "0:00");
    assert_eq!(clock(4.4), "0:04");
    assert_eq!(clock(754.0), "12:34");
    assert_eq!(clock(3_725.0), "1:02:05");
    assert_eq!(clock(f64::NAN), "–");
    assert_eq!(clock(-1.0), "–");
}

#[test]
fn a_checked_simulation_with_nothing_found_is_done() {
    crate::i18n::install();
    let o = simulated("setup-1", &json!({"cycle_time": 754.0, "checked": true, "issues": [], "warnings": []}));
    assert_eq!(o.tone, Tone::Done);
    assert!(o.text.contains("12:34"), "{}", o.text);
}

#[test]
fn an_unchecked_simulation_says_why_and_is_not_called_done() {
    crate::i18n::install();
    let o = simulated(
        "setup-1",
        &json!({"cycle_time": null, "feed_time": 4.0, "checked": false, "issues": [], "warnings": ["only times were worked out"]}),
    );
    assert_eq!(o.tone, Tone::Warning);
    assert!(o.text.contains("0:04") && o.text.contains("only times were worked out"), "{}", o.text);
}

#[test]
fn problems_found_make_an_error_line_with_their_count() {
    crate::i18n::install();
    let o = simulated("setup-1", &json!({"cycle_time": 60.0, "checked": true, "issues": [{}, {}], "warnings": []}));
    assert_eq!(o.tone, Tone::Error);
    assert!(o.text.contains('2'), "{}", o.text);
}

#[test]
fn a_post_names_its_files_and_a_sheet_alone_is_a_warning() {
    crate::i18n::install();
    let o = posted("setup-1", &json!({"program": "K:/p/G-Code/OP20/OP20 A.nc", "sheet": "K:/p/G-Code/OP20/OP20 A.sheet.json", "warnings": []}));
    assert_eq!(o.tone, Tone::Done);
    assert!(o.text.contains("OP20 A.nc") && o.text.contains("OP20 A.sheet.json"), "{}", o.text);
    let o = posted("setup-1", &json!({"program": null, "sheet": "x.sheet.json", "warnings": ["no program yet"]}));
    assert_eq!(o.tone, Tone::Warning);
    assert!(o.text.contains("x.sheet.json") && o.text.contains("no program yet"), "{}", o.text);
}

#[test]
fn hostile_answers_never_panic() {
    crate::i18n::install();
    for v in [json!(null), json!([]), json!({"issues": "x", "cycle_time": "y", "warnings": [1]}), json!({"program": 3})] {
        let _ = simulated("s", &v);
        let _ = posted("s", &v);
    }
}

#[test]
fn a_refused_post_shows_the_refusal_itself_as_an_error() {
    let why = "Haas VF-2SS has no rotary axes, so it cannot tilt the tool for Face 1 (3+2 or 5-axis): post this setup for a 5-axis machine";
    let o = failed("setup-1", why.to_string());
    assert_eq!((o.text.as_str(), o.tone), (why, Tone::Error));
}
