//! The shop's machines: a new program's first setup runs on the shop's first machine, a later one
//! on the last setup's, a shop machine named is copied in once, and an unknown one is refused with
//! nothing changed.

use serde_json::Value;
use solidcraft_derive::json;

use super::shop_machines;
use crate::Session;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn with_part() -> Session {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    s
}

fn machine_ids(s: &Session) -> Vec<String> {
    s.doc.manufacture.machines.iter().map(|m| m.id.clone()).collect()
}

#[test]
fn the_shop_list_has_every_machine_once_and_the_program_first() {
    let shop = shop_machines();
    // The UMC-750 first, the verticals (VF-2SS first) after the UMCs, the Mazak last.
    assert_eq!(shop[0].id, solidcraft_cam_kinematics::umc_750().id);
    assert_eq!(shop[2].id, solidcraft_cam_kinematics::haas_verticals()[0].id);
    assert_eq!(shop.last().map(|m| m.id.clone()), Some(solidcraft_cam_kinematics::mazak_vc_ez_16x().id));
    let mut ids: Vec<&str> = shop.iter().map(|m| m.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), shop.len(), "no machine listed twice");
    assert!(!shop.is_empty());
    let mut ids: Vec<&str> = shop.iter().map(|m| m.id.as_str()).collect();
    ids.dedup();
    assert_eq!(ids.len(), shop.len());
    let mut s = with_part();
    let listed = run(&mut s, "cam.machines.shop", json!({}));
    assert_eq!(listed["machines"].as_array().map(Vec::len), Some(shop.len()));
    assert_eq!(listed["machines"][0]["id"], json!(shop[0].id));
    assert_eq!(listed["machines"][0]["in_program"], json!(false));
    // A machine in the program comes first, marked so, and is not listed twice.
    let last = shop[shop.len() - 1].id.clone();
    run(&mut s, "cam.machine.add", json!({"machine": last}));
    let listed = run(&mut s, "cam.machines.shop", json!({}));
    assert_eq!(listed["machines"].as_array().map(Vec::len), Some(shop.len()));
    let travel = shop[shop.len() - 1].travel('X').zip(shop[shop.len() - 1].travel('Y')).map(|(x, y)| [x, y]);
    assert!(travel.is_some());
    assert_eq!(listed["machines"][0], json!({"id": last, "name": shop[shop.len() - 1].name, "in_program": true, "travel": travel, "newer": false}));
}

#[test]
fn a_new_program_gets_no_machine_by_itself_and_later_setups_the_last_ones() {
    let shop = shop_machines();
    let mut s = with_part();
    // Never a silent default: with none in the program, a setup named no machine has none.
    run(&mut s, "cam.setup.create", json!({}));
    assert_eq!(s.doc.manufacture.setups[0].machine, None);
    assert!(s.doc.manufacture.machines.is_empty());
    run(&mut s, "cam.setup.create", json!({"machine": shop[0].id}));
    assert_eq!(s.doc.manufacture.setups[1].machine.as_deref(), Some(shop[0].id.as_str()));
    assert_eq!(machine_ids(&s), vec![shop[0].id.clone()]);
    // Another machine named: copied in once.
    run(&mut s, "cam.setup.create", json!({"machine": shop[1].id}));
    run(&mut s, "cam.setup.create", json!({}));
    assert_eq!(s.doc.manufacture.setups[3].machine.as_deref(), Some(shop[1].id.as_str()));
    assert_eq!(machine_ids(&s), vec![shop[0].id.clone(), shop[1].id.clone()]);
    // "" makes a setup with no machine; the next plain one still takes the last machine used.
    run(&mut s, "cam.setup.create", json!({"machine": ""}));
    assert_eq!(s.doc.manufacture.setups[4].machine, None);
    run(&mut s, "cam.setup.create", json!({}));
    assert_eq!(s.doc.manufacture.setups[5].machine.as_deref(), Some(shop[1].id.as_str()));
    // Moving a setup to a shop machine adds it too.
    let id = s.doc.manufacture.setups[0].id.clone();
    run(&mut s, "cam.setup.update", json!({"setup": id, "machine": shop[2].id}));
    assert_eq!(machine_ids(&s).len(), 3);
}

#[test]
fn adding_a_machine_is_one_undo_and_an_unknown_one_changes_nothing() {
    let shop = shop_machines();
    let mut s = with_part();
    assert_eq!(run(&mut s, "cam.machine.add", json!({"machine": shop[0].id})), json!({"machine": shop[0].id, "added": true}));
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc.manufacture.machines.is_empty());
    for (id, p) in [
        ("cam.machine.add", json!({"machine": "teleporter"})),
        ("cam.machine.add", json!({})),
        ("cam.setup.create", json!({"machine": "teleporter"})),
    ] {
        assert!(s.execute(id, &p).is_err(), "{id} {p}");
    }
    assert!(s.doc.manufacture.machines.is_empty());
    assert!(s.doc.manufacture.setups.is_empty());
    run(&mut s, "cam.machine.add", json!({"machine": shop[0].id}));
    assert_eq!(run(&mut s, "cam.machine.add", json!({"machine": shop[0].id})), json!({"machine": shop[0].id, "added": false}));
    assert_eq!(machine_ids(&s), vec![shop[0].id.clone()]);
}
