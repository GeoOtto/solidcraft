use serde_json::{Value, json};
use solidcraft_doc::manufacture::model::{FindingKind, Operation, OperationKind, PasteCheck, Setup, Stock, Strategy};

use super::*;
use crate::cmd::manufacture_toolpath::{
    key_of,
    tests::{add_op, plate},
};

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn why(s: &mut Session, id: &str, p: Value) -> String {
    s.execute(id, &p).expect_err("refused").to_string()
}

fn setup<'a>(s: &'a Session, id: &str) -> &'a Setup {
    s.doc.manufacture.setup(id).unwrap()
}

fn op<'a>(s: &'a Session, id: &str) -> &'a Operation {
    let (si, oi) = s.doc.manufacture.find_operation(id).unwrap();
    &s.doc.manufacture.setups[si].operations[oi]
}

fn face(s: &mut Session, setup: &str) -> String {
    let passes = json!({"top": 21.0, "bottom": 20.0, "stepdown": 1.0, "stepover": 4.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
           "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
    add_op(s, setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes}))
}

fn none_yet() -> Arc<Toolpath> {
    let v = json!({"operation": "x", "tool": "T1", "spindle_rpm": 1000.0, "coolant": "off", "work_plane": null, "moves": []});
    Arc::new(serde_json::from_value(v).unwrap())
}

/// Two setups on the same zero and stock, the first with two faces.
fn job() -> (Session, [String; 2], [String; 2]) {
    let (mut s, first) = plate();
    let ops = [face(&mut s, &first), face(&mut s, &first)];
    let second = run(&mut s, "cam.setup.create", json!({"name": "Second"}))["setup"].as_str().unwrap().to_string();
    change(&mut s, |m| {
        let like = m.setups[0].clone();
        let two = m.setups.iter_mut().find(|x| x.id == second).unwrap();
        (two.wcs, two.stock, two.part_bodies, two.material, two.material_text) =
            (like.wcs, like.stock, like.part_bodies, like.material, like.material_text);
    });
    (s, [first, second], ops)
}

fn change(s: &mut Session, f: impl FnOnce(&mut solidcraft_doc::manufacture::Manufacture)) {
    f(manufacture(s));
}

fn copied(s: &mut Session, ops: &[&str]) -> String {
    run(s, "cam.operation.copy", json!({"operations": ops}))["text"].as_str().unwrap().to_string()
}

fn pasted(s: &mut Session, text: &str, setup: &str, after: Option<&str>) -> (Vec<String>, Vec<String>) {
    let r = run(s, "cam.operation.paste", json!({"text": text, "setup": setup, "after": after}));
    let list = |key: &str| r[key].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
    (list("operations"), list("notes"))
}

fn checks(s: &Session, id: &str) -> Vec<PasteCheck> {
    op(s, id).pasted.as_ref().map(Pasted::checks).unwrap_or_default()
}

#[test]
fn toolpaths_paste_under_the_picked_one_in_order_and_twice_is_two_sets() {
    let (mut s, [first, _], [a, b]) = job();
    // Clicked last to first: the program's order counts.
    let text = copied(&mut s, &[&b, &a]);
    assert!(is_toolpaths(&text));
    let tools = s.doc.manufacture.tools.len();
    let (one, notes) = pasted(&mut s, &text, &first, Some(&a));
    assert!(notes.is_empty(), "{notes:?}");
    let (two, _) = pasted(&mut s, &text, &first, None);
    let order: Vec<&str> = setup(&s, &first).operations.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(order, [&a, &one[0], &one[1], &b, &two[0], &two[1]]);
    let mut names: Vec<&str> = setup(&s, &first).operations.iter().map(|o| o.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), 6, "each has its own name");
    assert_eq!(s.doc.manufacture.tools.len(), tools, "the tool is the job's own");
    assert_eq!(op(&s, &one[0]).kind, op(&s, &a).kind);
    assert!(checks(&s, &one[0]).is_empty() && checks(&s, &two[1]).is_empty());
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(setup(&s, &first).operations.len(), 4, "one undo takes one paste");
}

#[test]
fn typed_heights_stay_red_in_a_setup_with_another_zero_until_the_form_is_saved() {
    let (mut s, [_, second], [a, _]) = job();
    let text = copied(&mut s, &[&a]);
    let (same, _) = pasted(&mut s, &text, &second, None);
    assert!(checks(&s, &same[0]).is_empty(), "the same zero and stock: {:?}", checks(&s, &same[0]));
    change(&mut s, |m| m.setups[1].wcs.origin[2] += 5.0);
    let (ops, _) = pasted(&mut s, &text, &second, None);
    let id = &ops[0];
    let found = checks(&s, id);
    let [PasteCheck::Heights { typed, stands: None }] = &found[..] else { panic!("heights") };
    let named = [("Top", 21.0), ("Bottom", 20.0), ("Clearance", 35.0), ("Retract", 25.0)].map(|(n, z)| (n.to_string(), z));
    assert_eq!(*typed, named, "the numbers are kept as typed");
    assert_eq!(op(&s, id).kind, op(&s, &a).kind);
    // Its Retract is under what stands there now: said in the same line, with how high that is.
    change(&mut s, |m| match &mut m.setups[1].stock {
        Stock::Box { max, .. } => max[2] += 45.0,
        other => panic!("{other:?}"),
    });
    let (low, _) = pasted(&mut s, &text, &second, None);
    let found = checks(&s, &low[0]);
    let [PasteCheck::Heights { stands: Some(top), .. }] = &found[..] else { panic!("the stock is over them") };
    assert!(*top > 25.0, "{top}");
    // A feed or a tick changed from the list isn't a look at it.
    run(&mut s, "cam.operation.update", json!({"operation": id, "cutting_feed": 321.0}));
    assert_eq!(checks(&s, id).len(), 1);
    // Saved with nothing changed: that is the look.
    let kind = serde_json::to_value(&op(&s, id).kind).unwrap();
    run(&mut s, "cam.operation.update", json!({"operation": id, "kind": kind, "looked_at": true}));
    assert!(op(&s, id).pasted.is_none());
}

#[test]
fn what_is_left_to_look_at_is_red_on_the_toolpath_and_makes_none_of_it_again() {
    let (mut s, [_, second], [a, _]) = job();
    let text = copied(&mut s, &[&a]);
    change(&mut s, |m| m.setups[1].wcs.origin[2] += 5.0);
    let (ops, _) = pasted(&mut s, &text, &second, None);
    let red = with_paste_findings(&s, &ops[0], none_yet());
    assert!(matches!(red.findings.as_slice(), [f] if matches!(f.kind, FindingKind::Pasted { .. }) && f.kind.holds_post()), "{:?}", red.findings);
    let key = key_of(&s, &ops[0]);
    change(&mut s, |m| m.setups[1].operations.last_mut().unwrap().pasted = None);
    assert_eq!(key_of(&s, &ops[0]), key);
    assert!(with_paste_findings(&s, &ops[0], none_yet()).findings.is_empty());
}

#[test]
fn a_changed_tool_comes_along_under_a_free_number_and_says_so() {
    let (mut s, [first, _], [a, _]) = job();
    let text = copied(&mut s, &[&a]);
    let tool = op(&s, &a).tool.clone();
    // Only its number changed: still the same tool.
    change(&mut s, |m| m.tools.iter_mut().find(|t| t.id == tool).unwrap().number = 40);
    let (ops, notes) = pasted(&mut s, &text, &first, None);
    assert!(notes.is_empty() && op(&s, &ops[0]).tool == tool, "{notes:?}");
    // Another corner: the one copied comes in beside it, on a number of its own.
    change(&mut s, |m| {
        let t = m.tools.iter_mut().find(|t| t.id == tool).unwrap();
        (t.number, t.flutes) = (1, t.flutes + 1);
    });
    let was: Tool = serde_json::from_value(serde_json::from_str::<Value>(&text).unwrap()["tools"][0].clone()).unwrap();
    change(&mut s, |m| m.tools.iter_mut().find(|t| t.id == tool).unwrap().number = was.number);
    let (ops, notes) = pasted(&mut s, &text, &first, None);
    let new = s.doc.manufacture.tool(&op(&s, &ops[0]).tool).unwrap();
    assert_ne!(new.id, tool);
    assert_eq!(new.flutes, was.flutes);
    assert_eq!(s.doc.manufacture.tools.iter().filter(|t| t.number == new.number).count(), 1);
    assert_eq!(notes, [format!("Added T{}, it was T{} where it was copied", new.number, was.number)]);
    // The tool it made is there for the next.
    assert!(pasted(&mut s, &text, &first, None).1.is_empty());
}

#[test]
fn typed_lines_are_red_in_another_setup_and_never_changed() {
    let (mut s, [first, second], _) = job();
    let kind = json!({"kind": "three_axis", "strategy": "manual_nc", "action": "pass_through", "lines": ["T7 M06", "G43 H7 Z1."]});
    let typed = run(&mut s, "cam.operation.create", json!({"setup": first, "kind": kind}))["operation"].as_str().unwrap().to_string();
    let text = copied(&mut s, &[&typed]);
    let (there, _) = pasted(&mut s, &text, &second, None);
    assert_eq!(checks(&s, &there[0]), [PasteCheck::TypedLines]);
    assert_eq!(op(&s, &there[0]).kind, op(&s, &typed).kind);
    let (here, _) = pasted(&mut s, &text, &first, None);
    assert!(checks(&s, &here[0]).is_empty());
}

#[test]
fn picks_on_a_part_the_setup_does_not_cut_are_red_with_how_many() {
    let kind = |target: &[&str]| -> OperationKind {
        serde_json::from_value(
            json!({"kind": "three_axis", "strategy": "probe", "probe": "bore", "target": target, "update": {"set": "work_offset"}}),
        )
        .unwrap()
    };
    let part = ["Plate".to_string()];
    assert_eq!(picks_elsewhere(&kind(&["Plate::F1", "Clamp::F2"]), &part), (1, 2));
    assert_eq!(picks_elsewhere(&kind(&["Plate::F1"]), &part), (0, 1));
}

#[test]
fn a_tilted_plane_stays_where_it_is_in_the_design() {
    let (s, [first, _], _) = job();
    let from = setup(&s, &first).wcs.clone();
    let mut to = from.clone();
    to.origin = [to.origin[0] + 3.0, to.origin[1] - 7.0, to.origin[2] + 11.0];
    // Turned a quarter round the tool.
    to.x_axis = {
        let end = from_wcs(&from, [0.0, 1.0, 0.0]);
        std::array::from_fn(|i| end[i] - from.origin[i])
    };
    let strategy: Strategy =
        serde_json::from_value(json!({"strategy": "drill", "holes": [], "cycle": {"cycle": "drill", "dwell_s": 0.0}, "through": 0.0}))
            .unwrap_or_else(|_| Strategy::ManualNc(serde_json::from_value(json!({"action": "optional_stop"})).unwrap()));
    let mut kind = OperationKind::Positional { origin: [1.0, 2.0, 3.0], x_axis: [0.0, 1.0, 0.0], z_axis: [1.0, 0.0, 0.0], strategy };
    carry_plane(&mut kind, &from, &to);
    let OperationKind::Positional { origin, x_axis, z_axis, .. } = &kind else { panic!() };
    let close = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9);
    assert!(close(from_wcs(&to, *origin), from_wcs(&from, [1.0, 2.0, 3.0])));
    let tip = |w: &Wcs, o: [f64; 3], v: [f64; 3]| from_wcs(w, std::array::from_fn(|i| o[i] + v[i]));
    assert!(close(tip(&to, *origin, *x_axis), tip(&from, [1.0, 2.0, 3.0], [0.0, 1.0, 0.0])));
    assert!(close(tip(&to, *origin, *z_axis), tip(&from, [1.0, 2.0, 3.0], [1.0, 0.0, 0.0])));
}

#[test]
fn what_is_not_this_designs_toolpaths_is_refused_whole_and_never_repeated() {
    let (mut s, [first, _], [a, _]) = job();
    let text = copied(&mut s, &[&a]);
    let before = s.doc.manufacture.clone();
    let mut v: Value = serde_json::from_str(&text).unwrap();
    v["version"] = json!(2);
    let newer = v.to_string();
    v["version"] = json!(1);
    v["design"] = json!("another");
    let other = v.to_string();
    v["design"] = serde_json::from_str::<Value>(&text).unwrap()["design"].clone();
    v["toolpaths"][0]["setup"] = json!(9);
    let broken = v.to_string();
    for (text, says) in [
        ("SECRET 1.234", "holds no toolpaths"),
        ("", "holds no toolpaths"),
        (newer.as_str(), "another version"),
        (other.as_str(), "another design"),
        (broken.as_str(), "copy them again"),
    ] {
        let e = why(&mut s, "cam.operation.paste", json!({"text": text, "setup": first}));
        assert!(e.contains(says) && !e.contains("1.234"), "{e}");
    }
    assert!(why(&mut s, "cam.operation.paste", json!({"text": text, "setup": first, "after": "op-999"})).contains("op-999"));
    assert_eq!(s.doc.manufacture, before, "nothing changed");
}

/// Moving a toolpath out of a setup changes the stock of one that starts from what that setup leaves.
#[test]
fn a_move_says_which_later_setup_starts_from_other_stock_now() {
    let (mut s, [first, second], [one, _]) = job();
    let moved = |s: &mut Session, id: &str, to: &str| {
        run(s, "cam.operation.move", json!({"operation": id, "setup": to}))["notes"].as_array().cloned().unwrap_or_default()
    };
    assert_eq!(moved(&mut s, &one, &second), Vec::<Value>::new());
    run(&mut s, "cam.setup.create", json!({"name": "Third", "stock": {"kind": "from_setup", "setup": first}}));
    let name = setup(&s, &first).name.clone();
    assert_eq!(moved(&mut s, &one, &first), [json!(format!("Third's stock changes: it starts from what {name} leaves"))]);
    assert_eq!(moved(&mut s, &one, &first), Vec::<Value>::new(), "within one setup nothing is said");
}
