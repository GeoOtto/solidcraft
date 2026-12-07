//! The shop's machines (`cam.machines.shop`, `cam.machine.add`): the machines SolidCraft knows for
//! the shop (from the kinematics crate's definitions), and copying one into a is never without a machine. A new setup with no machine named runs on the last setup's
//! machine, else the program's first, else the shop's first, which is then added to the program.

use serde_json::{Value, json};
use solidcraft_doc::manufacture::model::Machine;

use super::CommandSpec;
use crate::params::bad;
use crate::schema::manufacture_machines::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const SHOP: TypedContract<MachinesShopParams> = TypedContract::new();
const ADD: TypedContract<MachineAddParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.machines.shop", "Shop Machines", crate::checked!("cam.machines.shop", list))
        .icon("list")
        .contract(&SHOP)
        .output(output_schema_for::<MachinesShop>)
        .noundo()
        .read_only()
        .doc_only()
        .params("→ machines: [{id, name, in_program}] (the program's first, then the shop's not in it)"),
    CommandSpec::new("cam.machine.add", "Add Machine", crate::checked!("cam.machine.add", add))
        .icon("import")
        .contract(&ADD)
        .output(output_schema_for::<MachineAdded>)
        .params("machine: a shop machine's id → machine, added (false when the program had it)"),
];

/// The shop's machines in list order: the Haas UMC-750 first (most of the shop's work is 5-axis,
/// George 2026-12-05), the UMC-500, the Haas verticals (VF-2SS first), then the Mazak.
pub fn shop_machines() -> Vec<Machine> {
    let mut machines = vec![solidcraft_cam_kinematics::umc_750(), solidcraft_cam_kinematics::umc_500()];
    machines.extend(solidcraft_cam_kinematics::haas_verticals());
    machines.push(solidcraft_cam_kinematics::mazak_vc_ez_16x());
    machines
}

/// Whether `id` names a machine of the program or of the shop.
pub(super) fn known(s: &Session, id: &str) -> bool {
    s.doc.manufacture.machines.iter().any(|m| m.id == id) || shop_machines().iter().any(|m| m.id == id)
}

/// Make sure the program has machine `id`, copying it from the shop's when it is one of those.
/// True when it was added.
pub(super) fn ensure(cmd: &str, s: &mut Session, id: &str) -> Result<bool> {
    if s.doc.manufacture.machines.iter().any(|m| m.id == id) {
        return Ok(false);
    }
    let Some(m) = shop_machines().into_iter().find(|m| m.id == id) else {
        return Err(bad(cmd, format!("`machine`: no machine {id:?} in the program or the shop's machines")));
    };
    if s.doc.manufacture.machines.len() >= solidcraft_doc::manufacture::MAX_MACHINES {
        return Err(bad(cmd, "too many machines"));
    }
    super::manufacture::manufacture(s).machines.push(m);
    Ok(true)
}

/// The machine a new setup runs on when none is named: the last setup's, else the program's first;
/// `None` when the program has no machine (never the shop's first: the person picks).
pub(super) fn default_for_new_setup(s: &Session) -> Option<String> {
    let m = &s.doc.manufacture;
    m.setups.iter().rev().find_map(|x| x.machine.clone()).or_else(|| m.machines.first().map(|x| x.id.clone()))
}

fn list(s: &mut Session, p: &Value) -> Result<Value> {
    let _: MachinesShopParams = crate::schema::read("cam.machines.shop", p)?;
    let program = &s.doc.manufacture.machines;
    let mut machines: Vec<Value> = program.iter().map(|m| json!({ "id": m.id, "name": m.name, "in_program": true })).collect();
    for m in shop_machines() {
        if !program.iter().any(|x| x.id == m.id) {
            machines.push(json!({ "id": m.id, "name": m.name, "in_program": false }));
        }
    }
    Ok(json!({ "machines": machines }))
}

fn add(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.machine.add";
    let r: MachineAddParams = crate::schema::read(CMD, p)?;
    let added = ensure(CMD, s, &r.machine)?;
    Ok(json!({ "machine": r.machine, "added": added }))
}

#[cfg(test)]
#[path = "manufacture_machines_tests.rs"]
mod tests;
