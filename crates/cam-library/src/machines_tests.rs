//! The shop's machine list: what a typed machine becomes, hostile files, and saves that keep the
//! rest of the file.

use super::*;
use serde_json::json;
use solidcraft_cam_model::Vec3;

fn axis(address: char, travel: f64) -> Value {
    json!({"address": address, "kind": "linear", "direction": [1.0, 0.0, 0.0], "pivot": [0.0, 0.0, 0.0], "limits": {"min": -travel, "max": 0.0}})
}

/// A made-up mill, X 500, Y 400, Z 300 mm; with `turns`, a C axis and a round table.
fn mill(id: &str, post: &str, turns: bool) -> Machine {
    let mut table_axes = vec![axis('Y', 400.0), axis('X', 500.0)];
    if turns {
        table_axes.push(json!({"address": "C", "kind": "rotary", "direction": [0.0, 0.0, -1.0], "pivot": [-250.0, -200.0, -200.0], "limits": {"min": null, "max": null}}));
    }
    serde_json::from_value(json!({
        "id": id, "name": format!("Mill {id}"), "post": post,
        "head_axes": [axis('Z', 300.0)], "table_axes": table_axes,
        "max_spindle_rpm": 9000.0, "max_feed": 10_000.0, "rapid_feed": 20_000.0,
        "tool_change_position": [-10.0, 0.0, 0.0], "tcpc": turns, "dynamic_work_offset": turns, "models": [],
        "pivot_measured": turns, "home_centre": [-5.0, -6.0, 0.0], "proshop_resources": ["CELL-1"], "tool_setter": true,
        "table": {"middle": [-250.0, -200.0, -400.0], "size": [600.0, 350.0], "round": turns, "measured": false, "source": ""},
    }))
    .unwrap()
}

fn built_in() -> Vec<Machine> {
    vec![mill("a", "one", false), mill("b", "two", true)]
}

fn added() -> Entry {
    Entry { id: "new".into(), based_on: "a".into(), name: "New mill".into(), ..Entry::default() }
}

const MIDDLE: Vec3 = [-250.0, -200.0, -400.0];

#[test]
fn a_copy_brings_everything_but_the_places_on_the_first_machine() {
    let m = machine(&added(), &built_in()).unwrap();
    let a = mill("a", "one", false);
    assert_eq!((m.id.as_str(), m.name.as_str(), m.post.as_str()), ("new", "New mill", "one"));
    assert_eq!((m.head_axes.clone(), m.table_axes.clone(), m.tool_setter), (a.head_axes, a.table_axes, Some(true)));
    assert_eq!((m.home_centre, m.tool_change_position), (None, None));
    assert!(m.proshop_resources.is_empty());
    let turning = machine(&Entry { based_on: "b".into(), ..added() }, &built_in()).unwrap();
    assert!(!turning.pivot_measured && turning.tcpc);
}

#[test]
fn a_changed_built_in_keeps_its_own_places() {
    let e = Entry { id: "a".into(), based_on: "a".into(), name: "The old mill".into(), max_spindle_rpm: Some(8000.0), ..Entry::default() };
    let want = Machine { name: "The old mill".into(), max_spindle_rpm: 8000.0, ..mill("a", "one", false) };
    assert_eq!(machine(&e, &built_in()).unwrap(), want);
}

#[test]
fn typed_travels_and_table_move_the_far_ends_and_the_middle_of_the_table() {
    let e = Entry {
        travel: Some([1000.0, 500.0, 600.0]),
        table: Some(Table { size: [1200.0, 450.0], below_spindle: 700.0 }),
        tool_library: Some("NEW".into()),
        proshop_resources: Some(vec!["CELL-9".into()]),
        ..added()
    };
    let m = machine(&e, &built_in()).unwrap();
    assert_eq!(['X', 'Y', 'Z'].map(|a| m.travel(a)), [Some(1000.0), Some(500.0), Some(600.0)]);
    assert!(m.head_axes.iter().chain(&m.table_axes).all(|a| a.limits.max == Some(0.0)));
    let top = m.table.clone().unwrap();
    assert_eq!((top.middle, top.size), ([-500.0, -250.0, -700.0], [1200.0, 450.0]));
    assert_eq!((m.tool_library.as_deref(), m.proshop_resources.clone()), (Some("NEW"), vec!["CELL-9".to_string()]));
    // Only what was changed is kept, and it says the same machine.
    let typed = Entry { id: "new".into(), ..entry_of(&m, "a") };
    let kept = lean(&typed, &built_in());
    assert_eq!((kept.max_feed, &kept.post, kept.travel), (None, &None, Some([1000.0, 500.0, 600.0])));
    assert_eq!(machine(&kept, &built_in()).unwrap(), m);
    // What the form then shows is what was typed, and says the same machine.
    assert_eq!(machine(&entry_of(&m, "a"), &built_in()).unwrap(), m);
    // A round table turns about the pivots: it stays.
    let round = machine(&Entry { based_on: "b".into(), ..e }, &built_in()).unwrap();
    assert_eq!(round.table.unwrap().middle, MIDDLE);
}

#[test]
fn another_control_brings_its_own_post_options() {
    let mut all = built_in();
    all[1].post_defaults.optional_stop = !all[0].post_defaults.optional_stop;
    let m = machine(&Entry { post: Some("two".into()), ..added() }, &all).unwrap();
    assert_eq!((m.post.as_str(), &m.post_defaults), ("two", &all[1].post_defaults));
    assert!(!m.tcpc, "a mill that doesn't turn has none");
    assert!(machine(&Entry { post: Some("three".into()), ..added() }, &all).is_err());
}

#[test]
fn a_file_that_is_not_there_or_damaged_or_newer() {
    assert_eq!(read(br#"{"format": "solidcraft-machines/1"}"#).unwrap(), Machines::default());
    for bad in ["", "[]", "{}", r#"{"format": "solidcraft-tool-library/1"}"#, r#"{"format": "solidcraft-machines/1", "machines": 3}"#] {
        assert!(read(bad.as_bytes()).is_err(), "{bad}");
        assert!(write(Some(bad.as_bytes()), Change::Put(&added())).is_err(), "{bad}");
    }
    let newer = br#"{"format": "solidcraft-machines/2", "machines": []}"#;
    assert!(read(newer).unwrap().newer);
    assert!(write(Some(newer), Change::Put(&added())).is_err());
}

#[test]
fn a_bad_machine_is_named_and_the_rest_stay() {
    let good = |id: &str| json!({"id": id, "based_on": "a", "name": "Good"});
    let bad = [
        json!({"id": "x1", "based_on": "a", "name": " "}),
        json!({"id": "x2", "based_on": "a", "name": "X", "travel": [1.0, -2.0, 3.0]}),
        json!({"id": "x3", "based_on": "a", "name": "X", "max_spindle_rpm": 1.0e300}),
        json!({"id": "x4", "based_on": "a", "name": "X", "tool_library": "../up"}),
        json!({"id": "x5", "based_on": "a", "name": "X", "model": {"path": "../up.step"}}),
        json!({"id": "x6", "based_on": "a", "name": "X", "travel": "long"}),
        json!({"id": "x7", "based_on": "gone", "name": "X"}),
        json!({"id": "g1", "based_on": "a", "name": "Again"}),
        json!(7),
    ];
    let mut machines = vec![good("g1")];
    machines.extend(bad.clone());
    machines.push(good("g2"));
    let file = json!({"format": "solidcraft-machines/1", "machines": machines, "removed": ["b", 4]}).to_string();
    let (list, problems) = list(&read(file.as_bytes()).unwrap(), &built_in());
    assert_eq!(list.iter().map(|l| l.machine.id.as_str()).collect::<Vec<_>>(), ["a", "g1", "g2"]);
    assert_eq!(problems.len(), bad.len(), "{problems:?}");
    // One can't pass for another machine that comes with the app.
    assert!(machine(&Entry { id: "b".into(), ..added() }, &built_in()).is_err());
}

#[test]
fn a_save_changes_one_machine_and_keeps_the_rest_of_the_file() {
    let was = json!({
        "format": "solidcraft-machines/1", "note": "by hand",
        "machines": [{"id": "new", "based_on": "a", "name": "Old name", "max_feed": 5.0, "coolant": "through"}, {"id": "odd", "later": true}],
        "removed": ["b"],
    })
    .to_string();
    let now: Value = serde_json::from_str(&write(Some(was.as_bytes()), Change::Put(&added())).unwrap()).unwrap();
    assert_eq!(now["machines"], json!([{"id": "new", "based_on": "a", "name": "New mill", "coolant": "through"}, {"id": "odd", "later": true}]));
    assert_eq!((&now["note"], &now["removed"]), (&json!("by hand"), &json!(["b"])));
    let gone: Value = serde_json::from_str(&write(Some(was.as_bytes()), Change::Remove { id: "new", built_in: false }).unwrap()).unwrap();
    assert_eq!((&gone["machines"], &gone["removed"]), (&json!([{"id": "odd", "later": true}]), &json!(["b"])));
}

#[test]
fn a_built_in_can_be_taken_off_and_put_back() {
    let off = write(None, Change::Remove { id: "a", built_in: true }).unwrap();
    let ids = |text: &str| list(&read(text.as_bytes()).unwrap(), &built_in()).0.into_iter().map(|l| l.machine.id).collect::<Vec<_>>();
    assert_eq!(ids(&off), ["b"]);
    assert_eq!(ids(&write(Some(off.as_bytes()), Change::Restore("a")).unwrap()), ["a", "b"]);
    let changed = Entry { id: "a".into(), based_on: "a".into(), name: "Back".into(), ..Entry::default() };
    assert_eq!(ids(&write(Some(off.as_bytes()), Change::Put(&changed)).unwrap()), ["a", "b"]);
}

#[test]
fn a_post_stays_proved_through_a_new_name_but_not_a_new_setter() {
    let m = mill("a", "one", true);
    let basis = post_basis(&m, 1);
    let mut same = Machine { name: "Other".into(), max_spindle_rpm: 1.0, ..m.clone() };
    same.head_axes[0].limits.min = Some(-1.0);
    assert_eq!(post_basis(&same, 1), basis);
    let mut turned = m.clone();
    turned.table_axes[2].pivot[2] += 1.0;
    let mut stop = m.clone();
    stop.post_defaults.optional_stop = !stop.post_defaults.optional_stop;
    for other in [Machine { tool_setter: Some(false), ..m.clone() }, Machine { post: "two".into(), ..m.clone() }, turned, stop] {
        assert_ne!(post_basis(&other, 1), basis);
    }
    assert_ne!(post_basis(&m, 2), basis);
}

#[test]
fn ids_come_from_the_name_and_are_never_used_twice() {
    assert_eq!(new_id("Haas VF-4SS (new)", &[]), "haas-vf-4ss-new");
    assert_eq!(new_id("Haas VF-4SS", &["haas-vf-4ss", "haas-vf-4ss-2"]), "haas-vf-4ss-3");
    assert_eq!(new_id("  ", &[]), "machine");
}
