use serde_json::{Value, json};
use solidcraft_doc::manufacture::model::{Setup, Stock, ZeroPick};

use crate::Session;
use crate::cmd::manufacture_toolpath::tests::{add_op, plate};

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn made(s: &mut Session, id: &str, p: Value) -> String {
    run(s, id, p)["setup"].as_str().unwrap().to_string()
}

fn setups(s: &Session) -> &[Setup] {
    &s.doc.manufacture.setups
}

fn of<'a>(s: &'a Session, id: &str) -> &'a Setup {
    s.doc.manufacture.setup(id).unwrap()
}

/// `plate` as OP50 on machine "one", with machine "two" in the program and a pass over the top.
fn job() -> (Session, String, String) {
    let (mut s, first) = plate();
    let mut machines = solidcraft_cam_kinematics::haas_verticals();
    machines.truncate(2);
    for (m, id) in machines.iter_mut().zip(["one", "two"]) {
        m.id = id.into();
        m.name = id.into();
    }
    crate::cmd::manufacture::manufacture(&mut s).machines = machines;
    run(&mut s, "cam.setup.update", json!({"setup": first, "name": "OP50", "op_number": 50, "machine": "one"}));
    let op = face(&mut s, &first);
    (s, first, op)
}

fn face(s: &mut Session, setup: &str) -> String {
    add_op(s, setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(1.0)}))
}

fn passes(stepdown: f64) -> Value {
    json!({"top": 21.0, "bottom": 20.0, "stepdown": stepdown, "stepover": 4.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
           "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0})
}

fn step(s: &mut Session, op: &str, stepdown: f64) {
    run(s, "cam.operation.update", json!({"operation": op, "kind": {"kind": "three_axis", "strategy": "face", "passes": passes(stepdown)}}));
}

fn copy(s: &mut Session, setup: &str) -> String {
    made(s, "cam.setup.copy_for_machine", json!({"setup": setup, "machine": "two"}))
}

#[test]
fn the_copy_is_the_same_op_on_the_other_machine_and_op60_goes_on_from_the_first() {
    let (mut s, first, op) = job();
    let after = made(&mut s, "cam.setup.create", json!({"name": "OP60", "stock": {"kind": "from_setup", "setup": first}}));
    let was = of(&s, &first).clone();
    let second = copy(&mut s, &first);
    assert_eq!(setups(&s).iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), [&first, &second, &after]);
    assert_eq!(*of(&s, &first), was, "the first is as it was");
    let two = of(&s, &second);
    assert_eq!((two.name.as_str(), two.op_number, two.machine.as_deref()), ("OP50", Some(50), Some("two")));
    assert_eq!((&two.copy_of, &two.wcs, &two.stock), (&Some(first.clone()), &was.wcs, &was.stock));
    let [o] = two.operations.as_slice() else { panic!("{:?}", two.operations) };
    assert_eq!((o.copy_of.as_deref(), &o.kind, &o.tool), (Some(op.as_str()), &was.operations[0].kind, &was.operations[0].tool));
    assert_ne!(o.id, op);
    assert_eq!(of(&s, &after).stock, Stock::FromSetup { setup: first.clone(), cuts: Vec::new(), tenon: None });
    // One version for each machine, also asked of the copy, and none may be moved onto another's.
    for id in [&first, &second] {
        for machine in ["one", "two", "no such"] {
            assert!(s.execute("cam.setup.copy_for_machine", &json!({"setup": id, "machine": machine})).is_err(), "{machine}");
        }
    }
    assert!(s.execute("cam.setup.update", &json!({"setup": second, "machine": "one"})).is_err());
    // One step back.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(setups(&s).len(), 2);
}

#[test]
fn a_change_stays_on_its_own_version_until_it_is_brought_over() {
    let (mut s, first, op) = job();
    let second = copy(&mut s, &first);
    let other = of(&s, &second).operations[0].id.clone();
    let differ = |s: &mut Session| run(s, "cam.setup.versions_differ", json!({"setup": second, "with": first}))["toolpaths"].clone();
    assert_eq!(differ(&mut s), json!([]));
    step(&mut s, &other, 0.5);
    run(&mut s, "cam.operation.update", json!({"operation": other, "spindle_rpm": 4321.0}));
    let name = of(&s, &second).operations[0].name.clone();
    assert_eq!(differ(&mut s), json!([{"operation": other, "with": op, "name": name, "cut": true, "feeds": true}]));
    let rpm = of(&s, &first).operations[0].spindle_rpm;
    assert_ne!(rpm, 4321.0);
    // The cut alone: the machine keeps its own speed.
    let r = run(&mut s, "cam.setup.bring_over", json!({"from": second, "to": first, "cuts": [other]}));
    assert_eq!(r, json!({"setup": first, "changed": [op]}));
    let there = &of(&s, &first).operations[0];
    assert_eq!((&there.id, &there.kind, there.spindle_rpm), (&op, &of(&s, &second).operations[0].kind, rpm));
    assert_eq!(differ(&mut s)[0]["cut"], json!(false));
    run(&mut s, "cam.setup.bring_over", json!({"from": second, "to": first, "feeds": [other]}));
    assert_eq!(of(&s, &first).operations[0].spindle_rpm, 4321.0);
    assert_eq!(differ(&mut s), json!([]));
    // Nothing named, or a toolpath of the wrong one, brings nothing.
    for p in [json!({}), json!({"cuts": [op]}), json!({"remove": [op]})] {
        let mut p = p;
        p["from"] = json!(second);
        p["to"] = json!(first);
        assert!(s.execute("cam.setup.bring_over", &p).is_err(), "{p}");
    }
}

#[test]
fn a_new_toolpath_comes_over_where_it_runs_and_a_deleted_one_goes() {
    let (mut s, first, op) = job();
    let last = face(&mut s, &first);
    let second = copy(&mut s, &first);
    let theirs: Vec<String> = of(&s, &second).operations.iter().map(|o| o.id.clone()).collect();
    // Between the two of the copy.
    let new = face(&mut s, &second);
    run(&mut s, "cam.operation.move", json!({"operation": new, "before": theirs[1]}));
    let r = run(&mut s, "cam.setup.bring_over", json!({"from": second, "to": first, "cuts": [new]}));
    let came = r["changed"][0].as_str().unwrap().to_string();
    assert_eq!(of(&s, &first).operations.iter().map(|o| o.id.clone()).collect::<Vec<_>>(), [op, came.clone(), last.clone()]);
    assert_eq!(run(&mut s, "cam.setup.versions_differ", json!({"setup": second, "with": first}))["toolpaths"], json!([]));
    // Taken out of the copy, it is taken out here when ticked.
    run(&mut s, "cam.operation.delete", json!({"operation": new}));
    assert!(s.execute("cam.setup.bring_over", &json!({"from": second, "to": first, "remove": [last]})).is_err(), "both have it");
    run(&mut s, "cam.setup.bring_over", json!({"from": second, "to": first, "remove": [came]}));
    assert_eq!(of(&s, &first).operations.len(), 2);
}

#[test]
fn a_duplicate_is_a_toolpath_more_on_its_own_version() {
    let (mut s, first, _) = job();
    let second = copy(&mut s, &first);
    let other = of(&s, &second).operations[0].id.clone();
    let more = run(&mut s, "cam.operation.duplicate", json!({"operation": other}))["operation"].clone();
    let d = run(&mut s, "cam.setup.versions_differ", json!({"setup": second, "with": first}))["toolpaths"].clone();
    assert_eq!((d.as_array().unwrap().len(), &d[0]["operation"], &d[0]["with"]), (1, &more, &Value::Null));
}

#[test]
fn the_next_op_goes_on_from_the_other_machines_version_when_the_first_is_deleted() {
    let (mut s, first, _) = job();
    let after = made(&mut s, "cam.setup.create", json!({"name": "OP60", "stock": {"kind": "from_setup", "setup": first}}));
    run(&mut s, "cam.setup.update", json!({"setup": after, "wcs": {"origin_at": {"at": "picks", "picks": [{"on": "setup", "setup": first}]}}}));
    let second = copy(&mut s, &first);
    let r = run(&mut s, "cam.setup.delete", json!({"setup": first}));
    assert_eq!(r["now_from"], json!(second));
    let next = of(&s, &after);
    assert_eq!(next.stock, Stock::FromSetup { setup: second.clone(), cuts: Vec::new(), tenon: None });
    assert_eq!(next.zero_from, Some(vec![ZeroPick::Setup { setup: second.clone() }]));
    // Still a copy, so its programs stay where they went, and a new one for the other machine is
    // tied to it.
    assert_eq!(of(&s, &second).copy_of.as_deref(), Some(first.as_str()));
    let back = made(&mut s, "cam.setup.copy_for_machine", json!({"setup": second, "machine": "one"}));
    assert_eq!(of(&s, &back).op_id(), of(&s, &second).op_id());
    // With no other version left it is refused, as it was.
    run(&mut s, "cam.setup.delete", json!({"setup": back}));
    assert!(s.execute("cam.setup.delete", &json!({"setup": second})).is_err());
}

#[test]
fn the_versions_are_one_op_to_make_part_2_and_to_a_new_name() {
    let (mut s, first, _) = job();
    let second = copy(&mut s, &first);
    run(&mut s, "cam.setup.update", json!({"setup": second, "name": "OP55", "op_number": 55}));
    let named = |s: &Session| setups(s).iter().map(|x| (x.name.clone(), x.op_number)).collect::<Vec<_>>();
    assert_eq!(named(&s), [("OP55".to_string(), Some(55)), ("OP55".to_string(), Some(55))]);
    let r = run(&mut s, "cam.setup.next_part", json!({"setup": first}));
    assert_eq!((&r["name"], &r["renamed"], &r["after"]), (&json!("OP55-2"), &json!("OP55-1"), &json!(first)));
    assert_eq!(named(&s).iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["OP55-1", "OP55-1", "OP55-2"]);
    // The part is part 2, not another machine's version of part 1.
    assert_eq!(setups(&s)[2].copy_of, None);
    // Asked of the copy, the part goes on from the copy.
    let (mut s, first, _) = job();
    let second = copy(&mut s, &first);
    let r = run(&mut s, "cam.setup.next_part", json!({"setup": second}));
    assert_eq!(r["after"], json!(second));
    assert_eq!(setups(&s)[2].stock, Stock::FromSetup { setup: second, cuts: Vec::new(), tenon: None });
    assert_eq!(setups(&s)[2].machine.as_deref(), Some("two"));
}
