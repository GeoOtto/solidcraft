use super::*;
use solidcraft_cam_model::{LoadoutStamp, MAX_LOADOUT_AT, MAX_LOADOUT_CHANGES, ToolKind};
use std::collections::HashSet;

const INCH: &str = include_str!("../tests/libraries/inch.json");
const METRIC: &str = include_str!("../tests/libraries/metric.json");
const MM_PER_INCH: f64 = 25.4;

fn read_ok(text: &str) -> Imported {
    match read(text.as_bytes()) {
        Ok(imported) => imported,
        Err(e) => panic!("did not read: {e}"),
    }
}

fn tool<'a>(lib: &'a ToolLibrary, id: &str) -> &'a Tool {
    lib.tools.iter().find(|t| t.id == id).unwrap_or_else(|| panic!("no tool {id}"))
}

#[test]
fn the_hand_made_libraries_read_whole_with_no_errors() {
    for text in [INCH, METRIC] {
        let imported = read_ok(text);
        let errors: Vec<_> = imported.left_out().collect();
        assert!(errors.is_empty(), "{errors:?}");
        assert!(imported.newer.is_none());
    }
    assert_eq!(read_ok(INCH).library.tools.len(), 9);
    assert_eq!(read_ok(METRIC).library.tools.len(), 11);
}

#[test]
fn the_test_libraries_hold_every_tool_kind() {
    let kinds: HashSet<ToolKind> = [INCH, METRIC].iter().flat_map(|t| read_ok(t).library.tools.into_iter().map(|tool| tool.kind)).collect();
    let every = [
        ToolKind::FlatEndMill,
        ToolKind::BallEndMill,
        ToolKind::BullNoseEndMill,
        ToolKind::ChamferMill,
        ToolKind::FaceMill,
        ToolKind::SlotMill,
        ToolKind::LollipopMill,
        ToolKind::TaperedMill,
        ToolKind::DovetailMill,
        ToolKind::ThreadMill,
        ToolKind::Drill,
        ToolKind::SpotDrill,
        ToolKind::CenterDrill,
        ToolKind::CounterSink,
        ToolKind::CounterBore,
        ToolKind::Reamer,
        ToolKind::BoringBar,
        ToolKind::Tap,
        ToolKind::Probe,
        ToolKind::Other,
    ];
    for kind in every {
        assert!(kinds.contains(&kind), "no {kind:?} in the test libraries");
    }
}

#[test]
fn inch_tools_are_stored_in_millimetres_and_radians() {
    let lib = read_ok(INCH).library;
    let end_mill = tool(&lib, "inch-001");
    assert!((end_mill.diameter - 0.5 * MM_PER_INCH).abs() < 1e-9);
    assert!((end_mill.overall_length - 3.0 * MM_PER_INCH).abs() < 1e-9);
    // 90 in/min.
    assert!((end_mill.presets[0].cutting_feed - 90.0 * MM_PER_INCH).abs() < 1e-6);
    let ball = tool(&lib, "inch-002");
    assert!((ball.corner_radius - ball.diameter / 2.0).abs() < 1e-9);
    let drill = tool(&lib, "inch-005");
    assert!((drill.tip_angle.unwrap_or(0.0) - 118f64.to_radians()).abs() < 1e-9);
    // 1/4-20: 20 threads per inch.
    let tap = tool(&lib, "inch-006");
    assert!((tap.thread_pitch.unwrap_or(0.0) - MM_PER_INCH / 20.0).abs() < 1e-9);
    assert!(tool(&lib, "inch-007").manual_tool_change);
    assert_eq!(end_mill.holder.as_ref().map(|h| h.segments.len()), Some(4));
    assert_eq!(tool(&lib, "inch-003").holder.as_ref().map(|h| h.segments.len()), Some(3));
}

#[test]
fn a_neck_and_a_taper_are_kept() {
    let lib = read_ok(METRIC).library;
    assert_eq!(tool(&lib, "mm-011").neck_diameter, Some(3.5));
    let dovetail = tool(&lib, "mm-013");
    assert_eq!(dovetail.tip_angle, None);
    assert!((dovetail.taper_angle.unwrap_or(0.0) - 30f64.to_radians()).abs() < 1e-9);
    assert!((tool(&lib, "mm-012").taper_angle.unwrap_or(0.0) - 3f64.to_radians()).abs() < 1e-9);
}

#[test]
fn a_written_library_reads_back_the_same() {
    for text in [INCH, METRIC] {
        let lib = read_ok(text).library;
        let written = match write(&lib) {
            Ok(w) => w,
            Err(e) => panic!("{e}"),
        };
        assert!(written.contains("\"format\": \"solidcraft-tool-library/1\""));
        assert_eq!(read_ok(&written).library, lib);
    }
}

#[test]
fn a_library_with_an_unusable_tool_is_not_written() {
    let mut lib = read_ok(INCH).library;
    lib.tools[0].diameter = f64::NAN;
    match write(&lib) {
        Err(LibraryError::Invalid(problems)) => assert!(problems.iter().any(|p| p.field == "diameter")),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_tool_that_does_not_read_is_left_out_and_the_rest_load() {
    let mut json: Value = serde_json::from_str(INCH).unwrap_or_default();
    json["tools"][1]["diameter"] = Value::String("a quarter".into());
    json["tools"][2]["diameter"] = serde_json::json!(-3.0);
    json["tools"][3] = serde_json::json!(42);
    let imported = read_ok(&json.to_string());
    assert_eq!(imported.library.tools.len(), 6);
    let out: Vec<_> = imported.left_out().filter_map(|p| p.tool.as_ref().map(|t| t.index)).collect();
    assert_eq!(out, vec![1, 3, 2]);
    assert!(imported.problems.iter().any(|p| p.to_string().starts_with("T2 (inch-002): does not read")));
    assert!(imported.problems.iter().any(|p| p.to_string() == "T3 (inch-003): diameter is negative (-3)"));
}

#[test]
fn an_exporter_may_leave_out_what_a_tool_does_not_have() {
    let text = r#"{"format":"solidcraft-tool-library/1","name":"Small","tools":[{
        "id":"a","number":1,"length_offset":1,"diameter_offset":1,"kind":"flat_end_mill","description":"",
        "diameter":6,"corner_radius":0,"flute_length":12,"shoulder_length":12,"body_length":20,"overall_length":50,
        "shaft_diameter":6,"flutes":2,"coolant":"off","presets":[]}]}"#;
    let imported = read_ok(text);
    assert_eq!(imported.library.source, None);
    let t = &imported.library.tools[0];
    assert_eq!((t.vendor.as_deref(), t.tip_angle, t.holder.as_ref()), (None, None, None));
    assert!(t.extra.is_empty());
}

#[test]
fn a_tool_id_used_twice_keeps_the_first() {
    let mut json: Value = serde_json::from_str(METRIC).unwrap_or_default();
    json["tools"][4]["id"] = json["tools"][0]["id"].clone();
    let imported = read_ok(&json.to_string());
    assert_eq!(imported.library.tools.len(), 10);
    assert_eq!(imported.library.tools[0].number, 10);
    assert!(!imported.library.tools.iter().any(|t| t.number == 14));
}

#[test]
fn a_file_from_a_newer_build_still_reads() {
    let text = INCH.replacen("solidcraft-tool-library/1", "solidcraft-tool-library/7", 1);
    let imported = read_ok(&text);
    assert_eq!(imported.newer.as_ref().map(|n| n.format), Some(7));
    assert_eq!(imported.library.tools.len(), 9);
}

#[test]
fn files_that_are_not_tool_libraries_are_refused() {
    let cases: &[(&str, &str)] = &[
        ("", "not a tool library"),
        ("[1,2]", "not a SolidCraft tool library"),
        ("{}", "no `name`"),
        (r#"{"format":"solidcraft/3","name":"x","tools":[]}"#, "format `solidcraft/3`"),
        (r#"{"format":"solidcraft-tool-library/0","name":"x","tools":[]}"#, "format 0"),
        (r#"{"format":"solidcraft-tool-library/1","tools":[]}"#, "no `name`"),
        (r#"{"format":"solidcraft-tool-library/1","name":3,"tools":[]}"#, "`name` is not text"),
        (r#"{"format":"solidcraft-tool-library/1","name":"x","source":[],"tools":[]}"#, "`source` is not text"),
        (r#"{"format":"solidcraft-tool-library/1","name":"x","tools":{}}"#, "`tools` is not a list"),
        (r#"{"format":"solidcraft-tool-library/1","name":"x"}"#, "no `tools`"),
    ];
    for (text, why) in cases {
        match read(text.as_bytes()) {
            Err(e) => assert!(e.to_string().contains(why), "{text}: {e}"),
            Ok(_) => panic!("{text} read"),
        }
    }
}

#[test]
fn a_library_with_no_format_tag_reads_as_format_1() {
    let text = INCH.replacen(r#""format": "solidcraft-tool-library/1","#, "", 1);
    assert!(!text.contains("\"format\""));
    let imported = read_ok(&text);
    assert_eq!(imported.library, read_ok(INCH).library);
    assert!(imported.newer.is_none());
}

#[test]
fn too_many_tools_is_refused() {
    let tools = vec!["{}"; MAX_TOOLS + 1].join(",");
    let text = format!(r#"{{"format":"solidcraft-tool-library/1","name":"x","tools":[{tools}]}}"#);
    assert!(matches!(read(text.as_bytes()), Err(LibraryError::TooLarge(_))));
}

#[test]
fn deep_nesting_is_refused_not_a_stack_overflow() {
    let text = format!(r#"{{"format":"solidcraft-tool-library/1","name":"x","tools":[{}{}]}}"#, "[".repeat(100_000), "]".repeat(100_000));
    assert!(matches!(read(text.as_bytes()), Err(LibraryError::NotJson(_))));
}

#[test]
fn hostile_bytes_never_panic() {
    let bytes = INCH.as_bytes();
    // Every cut of the file.
    for end in (0..bytes.len()).step_by(37) {
        let _ = read(&bytes[..end]);
    }
    // Bytes changed at random (a fixed sequence, so a failure repeats).
    let mut seed: u64 = 0x5eed;
    let mut next = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize
    };
    for _ in 0..2000 {
        let mut damaged = bytes.to_vec();
        for _ in 0..4 {
            let at = next() % damaged.len();
            damaged[at] = b"0-.e9\"{}[],:x \xff"[next() % 15];
        }
        if let Ok(imported) = read(&damaged) {
            // Whatever reads must write, or be refused cleanly.
            let _ = write(&imported.library);
        }
    }
}

fn stamp() -> LoadoutStamp {
    LoadoutStamp { job: "2-10865 OP50.solidcraft".into(), at: "2026-12-21T19:04:00Z".into(), changes: vec!["T5: loaded EM .5".into()] }
}

/// A machine list's stamp (who made it current, when, what changed) reads back as written, and a
/// library no job made current writes no `set_by` at all (plan #587).
#[test]
fn a_machine_lists_stamp_reads_back_and_an_unstamped_library_writes_none() {
    let mut lib = read_ok(INCH).library;
    assert!(lib.set_by.is_none());
    let plain = write(&lib).unwrap_or_else(|e| panic!("{e}"));
    assert!(!plain.contains("set_by"), "{plain}");
    lib.set_by = Some(stamp());
    let text = write(&lib).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(read_ok(&text).library.set_by, Some(stamp()));
}

/// A top-level field this build doesn't know (a newer build's) survives a write from here, and a
/// field the library has wins over a kept one of the same name (Verify Vera on #587).
#[test]
fn a_field_this_build_does_not_know_survives_a_write() {
    let mut json: Value = serde_json::from_str(INCH).unwrap_or_else(|e| panic!("{e}"));
    json["machine_notes"] = serde_json::json!({"pockets": 30});
    let imported = read_ok(&json.to_string());
    assert_eq!(imported.unknown.get("machine_notes"), Some(&serde_json::json!({"pockets": 30})));
    let text = write_keeping(&imported.library, &imported.unknown).unwrap_or_else(|e| panic!("{e}"));
    let again = read_ok(&text);
    assert_eq!(again.unknown.get("machine_notes"), Some(&serde_json::json!({"pockets": 30})));
    assert_eq!(again.library, imported.library);
    let mut clash = Map::new();
    clash.insert("name".into(), Value::String("not this".into()));
    let text = write_keeping(&imported.library, &clash).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(read_ok(&text).library.name, imported.library.name);
}

/// A stamp that doesn't read, or is past its limits, never refuses the library: it is named, kept
/// as it was through a write, and replaced when a job stamps the list again. A stamp past its
/// limits is never written.
#[test]
fn a_stamp_that_does_not_read_is_kept_as_it_was_and_named() {
    for bad in [serde_json::json!("yesterday"), serde_json::json!({"job": "x", "at": "x".repeat(MAX_LOADOUT_AT + 1)})] {
        let mut json: Value = serde_json::from_str(INCH).unwrap_or_else(|e| panic!("{e}"));
        json["set_by"] = bad.clone();
        let imported = read_ok(&json.to_string());
        assert!(imported.library.set_by.is_none());
        assert_eq!(imported.left_out().count(), 0, "{:?}", imported.problems);
        assert!(imported.problems.iter().any(|p| p.field == "set_by" && p.severity == Severity::Warning), "{:?}", imported.problems);
        let text = write_keeping(&imported.library, &imported.unknown).unwrap_or_else(|e| panic!("{e}"));
        let kept: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(kept["set_by"], bad);
        let mut stamped = imported.library.clone();
        stamped.set_by = Some(stamp());
        let text = write_keeping(&stamped, &imported.unknown).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(read_ok(&text).library.set_by, Some(stamp()));
    }
    let mut lib = read_ok(INCH).library;
    lib.set_by = Some(LoadoutStamp { changes: vec![String::new(); MAX_LOADOUT_CHANGES + 1], ..stamp() });
    assert!(matches!(write(&lib), Err(LibraryError::Invalid(_))));
}
