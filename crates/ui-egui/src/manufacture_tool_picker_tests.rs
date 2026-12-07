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
    assert_eq!(offered_pocket(&job, &tool("x", 3, "BM 1/8")), 3);
    assert_eq!(offered_pocket(&job, &tool("x", 2, "BM 1/8")), 3);
    assert_eq!(offered_pocket(&job, &tool("x", 4, "BM 1/8")), 5);
    // The same tool already in the job keeps its own pocket.
    assert_eq!(offered_pocket(&job, &tool("b", 2, "EM 1/4")), 2);
    assert_eq!(free_number(&BTreeSet::new(), 0), 1);
}

#[test]
fn ticked_tools_go_in_at_their_typed_pockets_and_clashes_are_refused() {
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
fn the_filter_finds_by_description_type_or_number() {
    let t = tool("x", 12, "EM 1/2 (LN 4F)");
    assert!(matches(&t, ""));
    assert!(matches(&t, "em 1/2"));
    assert!(matches(&t, "T12"));
    assert!(matches(&t, "end mill 4f"));
    assert!(!matches(&t, "drill"));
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
