//! Adding library tools to the job: pocket numbers offered, clashes refused, filter words.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::*;

fn tool(id: &str, n: u32, text: &str) -> Value {
    json!({ "id": id, "number": n, "kind": "flat_end_mill", "diameter": 12.7, "description": text })
}

/// The first library's tools ticked, by id.
fn ticked(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|id| in_library("VF-2SS", id)).collect()
}

fn in_library(library: &str, id: &str) -> String {
    format!("{library}\n{id}")
}

/// One library with the named tools ticked at the pockets typed.
fn picker(tools: &[Value], typed: &[(&str, &str)]) -> LibraryPicker {
    LibraryPicker {
        libraries: vec!["VF-2SS".into()],
        tools: tools.to_vec(),
        tool_library: vec![0; tools.len()],
        ticked: typed.iter().map(|(id, _)| in_library("VF-2SS", id)).collect(),
        pockets: typed.iter().map(|(id, t)| (in_library("VF-2SS", id), t.to_string())).collect(),
        ..Default::default()
    }
}

fn pockets(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

#[test]
fn a_library_tool_is_offered_at_its_own_number_unless_the_job_holds_it() {
    let job = [tool("a", 1, "EM 1/2"), tool("b", 2, "EM 1/4"), tool("c", 4, "DR #7")];
    assert_eq!(offered_among(&job, &tool("x", 3, "BM 1/8"), &pockets(&[])), 3);
    assert_eq!(offered_among(&job, &tool("x", 2, "BM 1/8"), &pockets(&[])), 3);
    assert_eq!(offered_among(&job, &tool("x", 4, "BM 1/8"), &pockets(&[])), 5);
    // The same tool already in the job keeps the job's pocket, not the library's.
    assert_eq!(offered_among(&job, &tool("b", 9, "EM 1/4"), &pockets(&[])), 2);
    assert_eq!(free_number(&BTreeSet::new(), 0), 1);
}

#[test]
fn ticked_tools_go_in_at_their_typed_pockets_and_clashes_are_refused() {
    // The refusal names the tool through the message catalog.
    crate::i18n::install();
    let job = [tool("a", 1, "EM 1/2")];
    let library = [tool("x", 1, "BM 1/8"), tool("y", 7, "DR #7"), tool("z", 9, "CH .5 90")];
    let added = picker(&library, &[("x", "T5"), ("y", "7")]).additions(&job);
    let added = added.unwrap_or_default();
    assert_eq!(added.len(), 2);
    assert_eq!(added[0]["id"], "x");
    assert_eq!(added[0]["number"], 5);
    assert_eq!(added[0]["description"], "BM 1/8");
    assert_eq!(added[1]["number"], 7);
    // A pocket another job tool holds.
    let e = picker(&library, &[("x", "1")]).additions(&job);
    assert!(e.as_ref().is_err_and(|e| e.contains("EM 1/2")), "{e:?}");
    // Two ticked tools at one pocket.
    let e = picker(&library, &[("x", "7"), ("y", "7")]).additions(&job);
    assert!(e.is_err());
    // Not a number, zero, or nothing ticked.
    for bad in ["", "0", "T", "-3", "2.5"] {
        assert!(picker(&library, &[("x", bad)]).additions(&job).is_err(), "{bad:?}");
    }
    assert!(picker(&library, &[]).additions(&job).is_err());
    // A tool already in the job is brought up to the library's record at its pocket.
    let library = [tool("a", 1, "EM 1/2 new grind")];
    let added = picker(&library, &[("a", "1")]).additions(&job).unwrap_or_default();
    assert_eq!(added[0]["description"], "EM 1/2 new grind");
}

#[test]
fn the_picker_narrows_by_type_and_diameter_in_inches() {
    let doc = solidcraft_engine::doc::Document::default();
    let sized = |id: &str, n: u32, kind: &str, d: f64| json!({"id": id, "number": n, "kind": kind, "description": id, "diameter": d});
    let mut p = LibraryPicker {
        libraries: vec!["VF-2SS".into()],
        tools: vec![
            sized("quarter", 1, "flat_end_mill", 6.35),
            sized("half", 2, "bull_nose_end_mill", 12.7),
            sized("ball", 3, "ball_end_mill", 6.35),
            sized("drill", 4, "drill", 8.1),
        ],
        tool_library: vec![0; 4],
        ..Default::default()
    };
    let ids = |p: &LibraryPicker| p.found(&doc).iter().map(|i| p.tools[*i]["id"].as_str().unwrap_or_default().to_string()).collect::<Vec<_>>();
    assert_eq!(ids(&p).len(), 4);
    p.group = Some(Group::EndMill);
    assert_eq!(ids(&p), ["quarter", "half"], "square and corner radius end mills are one type");
    p.group = None;
    (p.from, p.to) = ("1/4 in".into(), "0.32 in".into());
    assert_eq!(ids(&p), ["quarter", "ball", "drill"], "both ends count");
    p.to = "not a size".into();
    assert_eq!(ids(&p).len(), 4, "an end that can't be read is open");
    p.filter = "t2".into();
    assert_eq!(ids(&p), ["half"]);
}

#[test]
fn two_ticked_tools_are_not_offered_the_same_pocket() {
    let job = [tool("a", 1, "EM 1/4")];
    assert_eq!(offered_among(&job, &tool("b", 5, "DR"), &pockets(&[])), 5);
    assert_eq!(offered_among(&job, &tool("b", 5, "DR"), &pockets(&[("c", "T5")])), 6);
    assert_eq!(offered_among(&job, &tool("b", 1, "DR"), &pockets(&[("c", "2")])), 3);
}

#[test]
fn every_library_shows_together_or_one_at_a_time() {
    let p = LibraryPicker {
        libraries: vec!["VF-2SS".into(), "UMC-750".into()],
        tools: vec![tool("a", 5, "EM 1/2"), tool("b", 1, "DR #7"), tool("c", 3, "BM 1/8")],
        tool_library: vec![0, 1, 0],
        ..Default::default()
    };
    let ids = |p: &LibraryPicker| p.shown().into_iter().map(|i| p.key(i).replace('\n', "/")).collect::<Vec<_>>();
    assert_eq!(ids(&p), ["UMC-750/b", "VF-2SS/c", "VF-2SS/a"]);
    let p = LibraryPicker { library: 1, ..p };
    assert_eq!(ids(&p), ["VF-2SS/c", "VF-2SS/a"]);
    let p = LibraryPicker { library: 2, ..p };
    assert_eq!(ids(&p), ["UMC-750/b"]);
}

#[test]
fn tools_taken_from_a_library_stay_linked_to_it() {
    let p = LibraryPicker {
        libraries: vec!["VF-2SS".into(), "UMC-750".into()],
        tools: vec![tool("a", 5, "EM 1/2"), tool("b", 1, "DR #7")],
        tool_library: vec![0, 1],
        ..Default::default()
    };
    let b = in_library("UMC-750", "b");
    let p = LibraryPicker { ticked: [b.clone()].into(), pockets: [(b, "9".to_string())].into(), ..p };
    let linked = p.additions(&[]).unwrap();
    assert_eq!(linked.len(), 1);
    let t = &linked[0];
    assert_eq!(t["number"], json!(9), "the job's pocket");
    assert_eq!(t["source"]["library"], json!("UMC-750"));
    assert_eq!(t["source"]["tool"], json!("b"));
    assert_eq!(t["source"]["synced"]["number"], json!(1), "the copy is the library's record as read");
    assert!(t["source"]["synced"].get("source").is_none(), "the copy is never linked itself");
}

#[test]
fn ticked_tools_are_copied_or_moved_from_one_library_at_a_time() {
    let mut p = LibraryPicker {
        folder: Some("K:/tools".into()),
        libraries: vec!["VF-2SS".into(), "UMC-750".into()],
        tools: vec![tool("a", 5, "EM 1/2"), tool("b", 1, "DR #7"), tool("c", 3, "BM 1/8")],
        tool_library: vec![0, 1, 0],
        copy_to: 1,
        shared: 2,
        ..Default::default()
    };
    assert!(p.copy_command(false).is_err(), "nothing ticked");
    p.ticked = ticked(&["a", "c"]);
    assert_eq!(p.ticked_library(), Some("VF-2SS"));
    let c = p.copy_command(true).unwrap();
    assert_eq!(c, json!({"folder": "K:/tools", "from": "VF-2SS", "to": "UMC-750", "tools": ["a", "c"], "remove": true}));
    p.copy_to = 0;
    assert!(p.copy_command(false).is_err(), "into the library they are in");
    p.ticked = [in_library("VF-2SS", "a"), in_library("UMC-750", "b")].into();
    assert_eq!(p.ticked_library(), None);
    assert!(p.copy_command(false).is_err(), "from two libraries");
}

#[test]
fn a_job_files_tools_are_copied_into_a_shared_library_never_moved() {
    let p = LibraryPicker {
        folder: Some("K:/tools".into()),
        libraries: vec!["VF-2SS".into(), "jobs/plate.sc".into()],
        names: vec!["VF-2SS".into(), "plate (job)".into()],
        shared: 1,
        tools: vec![tool("a", 5, "EM 1/2"), tool("j", 2, "BM .25")],
        tool_library: vec![0, 1],
        ticked: [in_library("jobs/plate.sc", "j")].into(),
        ..Default::default()
    };
    assert_eq!(p.copy_command(false).unwrap()["from"], json!("jobs/plate.sc"));
    assert!(p.copy_command(true).is_err());
    let shown: Vec<String> = p.shown().into_iter().map(|i| p.names[p.tool_library[i]].clone()).collect();
    assert_eq!(shown, ["plate (job)", "VF-2SS"]);
    // A job file is never a place to copy to.
    let p = LibraryPicker { copy_to: 1, ..p };
    assert!(p.copy_command(false).is_err());
}

/// A copy keeps the tool's id, so two libraries can hold the same one.
#[test]
fn a_tool_copied_to_a_second_library_shows_in_both_and_links_to_the_one_ticked() {
    let mut p = LibraryPicker {
        folder: Some("K:/tools".into()),
        libraries: vec!["VF-2SS".into(), "UMC-750".into()],
        shared: 2,
        tools: vec![tool("a", 5, "EM 1/2"), tool("a", 8, "EM 1/2"), tool("b", 1, "DR #7")],
        tool_library: vec![0, 1, 1],
        ..Default::default()
    };
    let shown = |p: &LibraryPicker| p.shown();
    p.library = 1;
    assert_eq!(shown(&p), [0]);
    p.library = 2;
    assert_eq!(shown(&p), [2, 1], "the copy is in its own library's list");
    p.library = 0;
    assert_eq!(shown(&p), [2, 0], "once when every library shows");
    // Ticked in the second library: linked to that one, and that copy is the one shown.
    p.tick(&[], 1, true);
    assert_eq!(shown(&p), [2, 1]);
    assert_eq!(p.ticked_library(), Some("UMC-750"));
    let added = p.additions(&[]).unwrap();
    assert_eq!(added.len(), 1);
    assert_eq!((&added[0]["source"]["library"], &added[0]["number"]), (&json!("UMC-750"), &json!(8)));
    assert_eq!(p.copy_command(false).unwrap()["from"], json!("UMC-750"));
    // A job holds a tool once, so ticking the other copy moves the tick.
    p.tick(&[], 0, true);
    assert_eq!(p.additions(&[]).unwrap()[0]["source"]["library"], json!("VF-2SS"));
    assert_eq!(p.ticked.len(), 1);
    p.tick(&[], 0, false);
    assert!(p.ticked.is_empty() && p.pockets.is_empty());
}

/// A wrong H number would run the tool at another tool's length.
#[test]
fn length_and_diameter_offsets_follow_the_t_number_a_library_tool_takes() {
    let offsets = |id: &str, n: u32, h: u32, d: u32| json!({"id": id, "number": n, "length_offset": h, "diameter_offset": d, "description": id});
    let library = [offsets("a", 5, 5, 5), offsets("b", 6, 6, 56)];
    let of = |t: &Value| (t["number"].clone(), t["length_offset"].clone(), t["diameter_offset"].clone());
    let added = picker(&library, &[("a", "9"), ("b", "10")]).additions(&[]).unwrap();
    assert_eq!(of(&added[0]), (json!(9), json!(9), json!(9)));
    assert_eq!(of(&added[1]), (json!(10), json!(10), json!(56)), "an offset set apart from the T number is kept");
    assert_eq!(added[0]["source"]["synced"]["length_offset"], json!(5), "the copy is the library's record as read");
    // Already in the job at another pocket, with an H of its own.
    let job = [offsets("a", 12, 40, 12)];
    let mut p = picker(&library, &[]);
    p.tick(&job, 0, true);
    assert_eq!(of(&p.additions(&job).unwrap()[0]), (json!(12), json!(40), json!(12)));
}

#[test]
fn a_ticked_tool_says_which_of_the_jobs_settings_add_replaces() {
    let doc = solidcraft_engine::doc::Document::default();
    let mut form = crate::manufacture_tools::ToolForm::new(&doc, &json!({"tools": []}));
    (form.diameter, form.flute_length, form.stick_out) = ("12".into(), "25".into(), "40".into());
    let mut library = form.command(&doc, &json!({"tools": []})).unwrap().1["tools"][0].clone();
    library["id"] = json!("a");
    let mut here = library.clone();
    (here["number"], here["length_offset"]) = (json!(30), json!(30));
    assert!(replaced_settings(&[here.clone()], &library).is_empty(), "the T number is the job's own");
    here["body_length"] = json!(41.0);
    assert_eq!(replaced_settings(&[here], &library), ["body_length"]);
    assert!(replaced_settings(&[], &library).is_empty());
}
