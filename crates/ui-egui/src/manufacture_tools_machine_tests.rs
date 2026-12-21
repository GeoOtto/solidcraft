use serde_json::json;

use super::*;

/// One section per machine library: setups on the same machine share it, a machine without a
/// library or a setup without a machine has none.
#[test]
fn each_machine_with_a_library_gets_one_section() {
    let program = json!({
        "machines": [{"id": "vf2", "name": "VF-2SS", "tool_library": "_VF2ss"}, {"id": "mill", "name": "Manual mill", "tool_library": null}],
        "setups": [{"id": "s1", "machine": "vf2"}, {"id": "s2", "machine": "vf2"}, {"id": "s3", "machine": "mill"}, {"id": "s4", "machine": null}]
    });
    assert_eq!(machine_setups(&program), vec![("s1".to_string(), "VF-2SS".to_string())]);
}

#[test]
fn the_stamp_says_who_set_the_list_and_when() {
    let stamp = json!({"job": "2-10865 OP50", "at": "2026-12-21T19:04:31Z", "changes": []});
    // Shown in the shop's own time (Eastern, 5 hours behind UTC in December), the date rolling back
    // past midnight when it has to; UTC, said so, only when the zone can't be read.
    let eastern = |_: i64| Some(-5 * 3600);
    assert_eq!(stamp_line_in(&stamp, eastern), tr!("ui.cam_tools_machine_set_by", job = "2-10865 OP50", when = "2026-12-21 14:04").to_string());
    let late = json!({"job": "J", "at": "2026-01-01T02:30:00Z"});
    assert_eq!(stamp_line_in(&late, eastern), tr!("ui.cam_tools_machine_set_by", job = "J", when = "2025-12-31 21:30").to_string());
    assert_eq!(stamp_line_in(&stamp, |_| None), tr!("ui.cam_tools_machine_set_by", job = "2-10865 OP50", when = "2026-12-21 19:04 UTC").to_string());
    assert_eq!(stamp_line(&serde_json::Value::Null), tr!("ui.cam_tools_machine_never_set").to_string());
}

/// The job's changes on the machine in shop words: what goes in, what comes out, what was edited
/// and what won't be written and why. Tools the same as the machine's say nothing.
#[test]
fn the_jobs_changes_on_the_machine_are_listed_in_shop_words() {
    let read = json!({
        "tools": [{"id": "b", "number": 2, "description": "EM .25"}],
        "marks": [
            {"tool": "j1", "number": 1, "mark": "edited", "fields": ["body_length"], "changes": ["stick-out 1.2500 -> 1.3750 in"]},
            {"tool": "j4", "number": 4, "mark": "edited", "fields": ["flute_length"]},
            {"tool": "j2", "number": 2, "mark": "swap", "replaces": "b", "fields": []},
            {"tool": "j3", "number": 3, "mark": "same", "fields": []},
            {"tool": "j5", "number": 5, "mark": "load", "fields": []},
            {"tool": "j6", "number": 6, "mark": "left_out", "fields": [], "why": "loaded by hand"}
        ]
    });
    let job = vec![
        json!({"id": "j1", "description": "EM .5"}),
        json!({"id": "j2", "description": "EM .375"}),
        json!({"id": "j5", "description": "SPOT .5"}),
        json!({"id": "j6", "description": ""}),
    ];
    assert_eq!(
        change_lines(&read, &job),
        vec![
            tr!("ui.cam_tools_mark_edited", number = "1", fields = "stick-out 1.2500 -> 1.3750 in").to_string(),
            tr!("ui.cam_tools_mark_edited", number = "4", fields = "flute length").to_string(),
            tr!("ui.cam_tools_mark_swap", number = "2", old = "EM .25", tool = "EM .375").to_string(),
            tr!("ui.cam_tools_mark_load", number = "5", tool = "SPOT .5").to_string(),
            tr!("ui.cam_tools_mark_left_out", number = "6", tool = "j6", why = "loaded by hand").to_string(),
        ]
    );
}

/// "Use in this job" takes the machine's tool linked to the machine's copy, in its own pocket
/// when the job has it free, and never with an id the job already uses.
#[test]
fn a_machine_tool_joins_the_job_linked_in_its_pocket_when_free() {
    let machine_tool = json!({"id": "a", "number": 4, "length_offset": 4, "diameter_offset": 4, "description": "EM .5"});
    let t = taken(&json!({"tools": []}), "_VF2ss", &machine_tool);
    assert_eq!((t["id"].clone(), t["number"].clone(), t["length_offset"].clone()), (json!("a"), json!(4), json!(4)));
    assert_eq!(t["source"]["library"], json!("_VF2ss"));
    assert_eq!(t["source"]["tool"], json!("a"));
    assert_eq!(t["source"]["synced"]["number"], json!(4));
    let busy = json!({"tools": [{"id": "a", "number": 4}]});
    let t = taken(&busy, "_VF2ss", &machine_tool);
    assert_eq!((t["id"].clone(), t["number"].clone()), (json!("a-2"), json!(5)));
    assert_eq!(t["source"]["tool"], json!("a"), "still linked to the machine's tool");
}

/// The machines' lists are read again only when the job's tools, setups, machines or the folder
/// change, on Refresh, or after READ_AGAIN: typing in an operation never reads the shared folder
/// (Verify Vera on #595).
#[test]
fn the_machine_lists_are_read_again_only_when_what_they_show_changes() {
    let program = json!({
        "machines": [{"id": "vf2", "name": "VF-2SS", "tool_library": "_VF2ss"}],
        "setups": [{"id": "s1", "machine": "vf2", "name": "OP50", "operations": [{"id": "o1", "name": "EM .5 Face"}]}],
        "tools": [{"id": "t1", "number": 1}]
    });
    let now = web_time::Instant::now();
    let key = read_key(&program, "K:/Tools");
    let mut sections = Sections::default();
    assert!(due(&sections, key, now, false), "never read");
    sections.key = Some(key);
    sections.read_at = Some(now);
    assert!(!due(&sections, key, now, false));
    let mut op_edit = program.clone();
    op_edit["setups"][0]["operations"][0]["name"] = json!("EM .5 Face 1");
    op_edit["setups"][0]["name"] = json!("OP 50");
    assert_eq!(read_key(&op_edit, "K:/Tools"), key, "an operation or setup name edit doesn't read again");
    let mut tool_edit = program.clone();
    tool_edit["tools"][0]["number"] = json!(2);
    assert_ne!(read_key(&tool_edit, "K:/Tools"), key);
    let mut machine_edit = program.clone();
    machine_edit["setups"][0]["machine"] = json!("umc");
    assert_ne!(read_key(&machine_edit, "K:/Tools"), key);
    assert_ne!(read_key(&program, "K:/Other"), key);
    assert!(due(&sections, key, now, true), "Refresh");
    assert!(due(&sections, key, now + READ_AGAIN, false), "another PC's Post shows up within READ_AGAIN");
}
