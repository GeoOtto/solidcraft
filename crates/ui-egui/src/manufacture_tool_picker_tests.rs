//! Adding library tools to the job: pocket numbers offered, clashes refused, filter words.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::*;

fn tool(id: &str, n: u32, text: &str) -> Value {
    json!({ "id": id, "number": n, "kind": "flat_end_mill", "diameter": 12.7, "description": text })
}

fn ticked(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|s| s.to_string()).collect()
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
    // The same tool already in the job keeps its own pocket.
    assert_eq!(offered_among(&job, &tool("b", 2, "EM 1/4"), &pockets(&[])), 2);
    assert_eq!(free_number(&BTreeSet::new(), 0), 1);
}

#[test]
fn ticked_tools_go_in_at_their_typed_pockets_and_clashes_are_refused() {
    // The refusal names the tool through the message catalog.
    crate::i18n::install();
    let job = [tool("a", 1, "EM 1/2")];
    let library = [tool("x", 1, "BM 1/8"), tool("y", 7, "DR #7"), tool("z", 9, "CH .5 90")];
    let added = additions(&job, &library, &ticked(&["x", "y"]), &pockets(&[("x", "T5"), ("y", "7")]));
    let added = added.unwrap_or_default();
    assert_eq!(added.len(), 2);
    assert_eq!(added[0]["id"], "x");
    assert_eq!(added[0]["number"], 5);
    assert_eq!(added[0]["description"], "BM 1/8");
    assert_eq!(added[1]["number"], 7);
    // A pocket another job tool holds.
    let e = additions(&job, &library, &ticked(&["x"]), &pockets(&[("x", "1")]));
    assert!(e.as_ref().is_err_and(|e| e.contains("EM 1/2")), "{e:?}");
    // Two ticked tools at one pocket.
    let e = additions(&job, &library, &ticked(&["x", "y"]), &pockets(&[("x", "7"), ("y", "7")]));
    assert!(e.is_err());
    // Not a number, zero, or nothing ticked.
    for bad in ["", "0", "T", "-3", "2.5"] {
        assert!(additions(&job, &library, &ticked(&["x"]), &pockets(&[("x", bad)])).is_err(), "{bad:?}");
    }
    assert!(additions(&job, &library, &ticked(&[]), &pockets(&[])).is_err());
    // A tool already in the job is brought up to the library's record at its pocket.
    let library = [tool("a", 1, "EM 1/2 new grind")];
    let added = additions(&job, &library, &ticked(&["a"]), &pockets(&[("a", "1")])).unwrap_or_default();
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
    let ids = |p: &LibraryPicker| p.found(&doc).iter().map(|(t, _)| t["id"].as_str().unwrap_or_default().to_string()).collect::<Vec<_>>();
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
    let ids = |p: &LibraryPicker| p.shown().into_iter().map(|(t, l)| format!("{}@{l}", t["id"].as_str().unwrap_or_default())).collect::<Vec<_>>();
    assert_eq!(ids(&p), ["b@UMC-750", "c@VF-2SS", "a@VF-2SS"]);
    let p = LibraryPicker { library: 1, ..p };
    assert_eq!(ids(&p), ["c@VF-2SS", "a@VF-2SS"]);
    let p = LibraryPicker { library: 2, ..p };
    assert_eq!(ids(&p), ["b@UMC-750"]);
}

#[test]
fn tools_taken_from_a_library_stay_linked_to_it() {
    let p = LibraryPicker {
        libraries: vec!["VF-2SS".into(), "UMC-750".into()],
        tools: vec![tool("a", 5, "EM 1/2"), tool("b", 1, "DR #7")],
        tool_library: vec![0, 1],
        ..Default::default()
    };
    let added = additions(&[], &p.tools, &ticked(&["b"]), &pockets(&[("b", "9")])).unwrap();
    let linked = p.linked(added);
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
    p.ticked = ticked(&["a", "b"]);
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
        ticked: ticked(&["j"]),
        ..Default::default()
    };
    assert_eq!(p.copy_command(false).unwrap()["from"], json!("jobs/plate.sc"));
    assert!(p.copy_command(true).is_err());
    let shown: Vec<String> = p.shown().into_iter().map(|(_, l)| l.to_string()).collect();
    assert_eq!(shown, ["plate (job)", "VF-2SS"]);
    // A job file is never a place to copy to.
    let p = LibraryPicker { copy_to: 1, ..p };
    assert!(p.copy_command(false).is_err());
}
