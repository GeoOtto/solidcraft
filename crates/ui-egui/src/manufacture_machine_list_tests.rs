use serde_json::json;

use super::*;

fn words(id: &str) -> String {
    match id {
        "em6" => "1/4 EM".to_string(),
        other => other.to_string(),
    }
}

fn posted_outcome() -> Outcome {
    Outcome { setup: "s1".into(), text: "Posted".into(), tone: Tone::Done, hits: Vec::new(), held: false, alerts: Vec::new(), notes: Vec::new() }
}

#[test]
fn the_box_lists_load_swap_and_edited_and_what_stays_and_says_nothing_of_the_same() {
    crate::i18n::install();
    let loadout = json!({"tools": [{"id": "dr12", "description": "1/2 drill"}], "marks": [
        {"tool": "em10", "number": 1, "mark": "same", "fields": []},
        {"tool": "em6", "number": 14, "mark": "load", "fields": []},
        {"tool": "dr5", "number": 12, "mark": "swap", "fields": [], "replaces": "dr12"},
        {"tool": "bm3", "number": 3, "mark": "edited", "fields": ["stick-out", "aluminum rpm"]},
        {"tool": "hand", "number": 20, "mark": "left_out", "fields": [], "why": "it is loaded by hand"},
    ]});
    let lines = change_lines(&loadout, &words);
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert!(lines[0].contains("Load T14") && lines[0].contains("1/4 EM"), "{lines:?}");
    assert!(lines[1].contains("Swap T12") && lines[1].contains("replaces 1/2 drill"), "{lines:?}");
    assert!(lines[2].contains("Edited T3") && lines[2].contains("stick-out, aluminum rpm"), "{lines:?}");
    assert!(lines[3].contains("T20") && lines[3].contains("loaded by hand"), "{lines:?}");
    assert!(changes_something(&loadout));
    // Only Same and left-out pockets: nothing to make current, so no box.
    let nothing = json!({"marks": [{"tool": "em10", "number": 1, "mark": "same"}, {"tool": "x", "number": 0, "mark": "left_out", "why": "T0"}]});
    assert!(!changes_something(&nothing));
}

#[test]
fn only_a_post_that_wrote_a_program_gives_its_tools_to_the_machine_list() {
    crate::i18n::install();
    let wrote = json!({"program": "a.nc", "held": false, "tools": ["em10", "em6"], "job": "OP20 ACME-1234 26-1177"});
    assert_eq!(posted_tools(&wrote), Some((vec!["em10".to_string(), "em6".to_string()], "OP20 ACME-1234 26-1177".to_string())));
    let stopped = json!({"program": null, "held": true, "tools": [], "job": ""});
    assert_eq!(posted_tools(&stopped), None);
    let sheet_only = json!({"program": null, "held": false, "tools": [], "job": "OP20"});
    assert_eq!(posted_tools(&sheet_only), None);
}

#[test]
fn a_write_that_fails_or_leaves_a_pocket_out_is_red_and_the_post_stands() {
    crate::i18n::install();
    let hand = |id: &str| id == "hand";
    let mut last = posted_outcome();
    let lines = fold_into(&mut last, "VF-2SS", Err("the library \"VF-2SS\" kept changing while it was being written".into()), &hand);
    assert!(lines.is_empty());
    assert_eq!(last.tone, Tone::Error);
    assert!(last.alerts[0].contains("VF-2SS's tool list was not changed") && last.alerts[0].contains("kept changing"), "{:?}", last.alerts);
    assert!(last.alerts[0].contains("program is written all the same"), "{:?}", last.alerts);
    assert_eq!(last.text, "Posted", "the post's own words are kept");

    let mut last = posted_outcome();
    let answer = json!({
        "library": "VF-2SS",
        "written": ["Load T14 1/4 EM", "T3: stick-out 1.250 → 1.375 in"],
        "left_out": [
            {"tool": "dr5", "number": 5, "why": "T5 changed on the machine's list since this job read it"},
            {"tool": "hand", "number": 20, "why": "loaded by hand, so it is not in a pocket"},
        ],
        "backup": "K:/Tools/backups/VF-2SS 1797814830.json",
    });
    let lines = fold_into(&mut last, "VF-2SS", Ok(answer), &hand);
    assert_eq!(last.tone, Tone::Error);
    assert!(
        last.alerts[0].contains("T5 was left out of the VF-2SS's tool list") && last.alerts[0].contains("since this job read it"),
        "{:?}",
        last.alerts
    );
    // A tool loaded by hand is a plain line, never red.
    assert_eq!(last.alerts.len(), 1, "{:?}", last.alerts);
    assert!(lines.iter().any(|l| l.contains("T20 is loaded by hand")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("now holds this job's tools")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("T3: stick-out 1.250 → 1.375 in")), "{lines:?}");
    assert!(lines.last().is_some_and(|l| l.contains("before this post is kept as K:/Tools/backups/VF-2SS 1797814830.json")), "{lines:?}");

    // Nothing needed writing: no backup, no lines, nothing red.
    let mut last = posted_outcome();
    let lines = fold_into(&mut last, "VF-2SS", Ok(json!({"library": "VF-2SS", "written": [], "left_out": [], "backup": null})), &hand);
    assert!(lines.is_empty() && last.alerts.is_empty() && last.tone == Tone::Done);
}
