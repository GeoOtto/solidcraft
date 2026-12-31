//! Which findings stand out, and which are only there for whoever looks.

use std::path::Path;

use solidcraft_cam_model::level::QUIET_NOTES;
use solidcraft_cam_model::{Finding, FindingKind, LOCKED_WHY, Level};

fn note(text: &str, lengths: &[f64]) -> Level {
    FindingKind::note(text, lengths).level()
}

fn wide(angle: f64, limit: f64, slowed: bool) -> Level {
    let by = |v: f64| slowed.then_some(v);
    FindingKind::EngagementOverLimit { angle, limit, length: 40.0, mean: by(angle), load: by(38.1), spots: 29, longest: 3.0 }.level()
}

/// The words of every source file under `dir`, as the compiler reads their strings: a line that
/// goes on after a `\` in one piece, and the `{{}}` of a `format!` as the `{}` it writes.
fn sources(dir: &Path, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
            let mut parts = text.split("\\\n");
            let mut whole = parts.next().unwrap_or_default().to_string();
            for part in parts {
                whole.push_str(part.trim_start());
            }
            out.push(whole.replace("{{}}", "{}"));
        }
    }
}

#[test]
fn every_quiet_sentence_is_still_written_somewhere() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for dir in ["cam-toolpath", "cam-surface", "engine"] {
        sources(&crates.join(dir).join("src"), &mut files);
    }
    for q in QUIET_NOTES {
        // A whole sentence stands alone in its quotes: a longer one that begins the same is another.
        let pieces: Vec<String> = match q.text.contains('*') {
            true => q.text.split('*').map(str::to_string).collect(),
            false => vec![format!("\"{}\"", q.text)],
        };
        assert!(files.iter().any(|f| pieces.iter().all(|p| f.contains(p))), "nothing writes this any more: {}", q.text);
    }
}

#[test]
fn what_a_roughing_leaves_for_a_later_tool_is_quiet() {
    for (text, lengths) in [
        ("kurt-dx6 keeps the tool off some of the stock, which is left there from height {} to {}", vec![0.0, -20.0]),
        ("Vise 2 is in the way of all there is to cut at height {}", vec![-5.0]),
        ("The tool doesn't fit down to the flat floor at height {}, so the stock over it stays. A smaller tool has to rough it", vec![-12.0]),
        (
            "The tool doesn't fit down to 3 flat floors, the widest at height {}, so the stock over them stays. A smaller tool has to rough them",
            vec![-12.0],
        ),
        ("9 holes not drilled yet were passed over (the widest {})", vec![16.05]),
        ("1 hole not drilled yet was passed over ({} wide)", vec![16.05]),
        ("The tool runs full width down a narrow gap here, with the feed slowed to as little as 45%", vec![]),
    ] {
        assert_eq!(note(text, &lengths), Level::Quiet, "{text}");
    }
    assert_eq!(note(&format!("{LOCKED_WHY}no way to make it here"), &[]), Level::Quiet);
}

#[test]
fn a_sentence_that_only_looks_like_a_quiet_one_is_yellow() {
    for text in [
        // A finish that rode over them: the hole's edge is not finished.
        "9 holes not drilled yet were passed over (the widest {}). Drill them first to finish the part with them open.",
        "Retract raised to {}, over the raw stock's top: what the toolpaths before left could not be read here. Run Simulate to check the way down",
        "The new Adaptive passes went wrong at height {}, and today's passes are used there: please report this, it is a fault in the new ones",
        "The holder could not be checked against the stock still standing from height {} down: watch for it in Simulate",
        "The holder would hit stock still standing, so some stock is left from height {} down. At least {} of tool below the holder clears that stock",
        "Cutter comp is off on passes that lift over tabs or round fixtures: they are cut as Computer",
        "Something a later build says",
        "",
    ] {
        assert_eq!(note(text, &[1.0, 1.0]), Level::Yellow, "{text}");
    }
}

#[test]
fn a_length_over_its_limit_is_yellow() {
    let skin = "Walls and floors an earlier tool already cut are not gone over again: up to {} may be left beside them";
    let gap = "Two of the faces picked for Blend don't quite meet here (a gap of {}): the passes follow it as an edge";
    for (text, most) in [(skin, 0.020 * 25.4), (gap, 0.001 * 25.4)] {
        assert_eq!(note(text, &[most]), Level::Quiet, "{text}");
        assert_eq!(note(text, &[most * 1.01]), Level::Yellow, "{text}");
        assert_eq!(note(text, &[f64::NAN]), Level::Yellow, "{text}");
        assert_eq!(note(text, &[]), Level::Yellow, "no number to go by: {text}");
    }
}

#[test]
fn a_feed_at_its_slowest_and_a_width_that_found_no_opening_stay_yellow() {
    for text in [
        "The tool runs full width down a narrow gap here, with the feed slowed to as little as 20%, the slowest it is made. \
         The cut may still be heavier there than asked: a smaller tool or stepdown makes it lighter",
        "No closed openings up to {} wide were found to ride over",
    ] {
        assert_eq!(note(text, &[12.7]), Level::Yellow, "{text}");
    }
}

#[test]
fn a_heavy_bite_is_quiet_only_where_the_feed_comes_down_enough() {
    let full = std::f64::consts::PI;
    // 1.5 in typed on a 2 in tool, full width at the worst: the feed goes down to 2/3.
    assert_eq!(wide(full, 2.0944, true), Level::Quiet);
    assert_eq!(wide(full, 0.2 * full, true), Level::Quiet);
    // A light load that meets full width: a fifth of the feed is still too much.
    assert_eq!(wide(full, 0.19 * full, true), Level::Yellow);
    // A bore's ring and a contour's pass keep their feed.
    assert_eq!(wide(full, 2.0944, false), Level::Yellow);
    assert_eq!(wide(full, 0.0, true), Level::Yellow);
    assert_eq!(wide(f64::NAN, 2.0, true), Level::Yellow);
    assert_eq!([0.508, 0.51].map(|cell| FindingKind::ImportCompareCoarse { cell }.level()), [Level::Yellow, Level::Red]);
    let corner = |limit: Option<f64>| FindingKind::CornerEngagement { angle: full, area: 2.0, bound_area: 1.0, limit }.level();
    assert_eq!(corner(None), Level::Yellow, "nothing says how far its feed is slowed");
    assert_eq!([corner(Some(0.21 * full)), corner(Some(0.19 * full)), corner(Some(f64::NAN))], [Level::Quiet, Level::Yellow, Level::Yellow]);
}

#[test]
fn stock_left_uncut_stays_yellow_until_a_toolpath_says_it_is_a_roughing() {
    for kind in [
        FindingKind::Unreached,
        FindingKind::TooNarrow { needs: 6.0 },
        FindingKind::NoEntry { helix_diameter: 12.0 },
        FindingKind::FixtureBlocked { fixture: "clamp".into(), length: 40.0 },
        FindingKind::HolderLimited { lift: 3.0 },
        FindingKind::ManualPassThrough { lines: 1, moves: false },
    ] {
        assert_eq!(kind.level(), Level::Yellow, "{kind:?}");
    }
    assert_eq!(FindingKind::EditLeftUncut { edit: "e1".into(), length: 3.0 }.level(), Level::Quiet, "the person trimmed it");
}

/// The level is worked out as it is shown: nothing of it is in the file, so a saved toolpath is the
/// same one, whichever build made it.
#[test]
fn a_saved_toolpath_reads_the_same_findings_and_takes_its_level_from_them() {
    let json = r#"[{"at":[1.0,2.0,3.0],"kind":"note","text":"Retract raised to {}, over the stock left","lengths":[7.5]},
        {"at":[0.0,0.0,0.0],"kind":"unreached"},{"at":[0.0,0.0,0.0],"kind":"from_a_newer_build"}]"#;
    let read: Vec<Finding> = serde_json::from_str(json).unwrap();
    assert_eq!(read[0], Finding { at: [1.0, 2.0, 3.0], kind: FindingKind::note("Retract raised to {}, over the stock left", &[7.5]) });
    assert_eq!(read.iter().map(|f| f.kind.level()).collect::<Vec<_>>(), [Level::Quiet, Level::Yellow, Level::Red]);
    assert!(!serde_json::to_string(&read[0]).unwrap().contains("quiet"));
}
