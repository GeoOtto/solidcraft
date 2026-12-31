//! The shop's machines (`cam.machines.shop`, `cam.machine.add`): the machines SolidCraft knows for
//! the shop (from the kinematics crate's definitions), and copying one into a is never without a machine. A new setup with no machine named runs on the last setup's
//! machine, else the program's first, else the shop's first, which is then added to the program.

use serde_json::{Value, json};
use solidcraft_doc::manufacture::model::Machine;

use super::CommandSpec;
use super::manufacture_machine_library::{machines_of, newer_in_list};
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
        .params("→ machines: [{id, name, in_program, travel: [x, y] mm, null when not known, newer: true when the shop's list has it changed}] (the program's first, then the shop's not in it)"),
    CommandSpec::new("cam.machine.add", "Add Machine", crate::checked!("cam.machine.add", add))
        .icon("import")
        .contract(&ADD)
        .output(output_schema_for::<MachineAdded>)
        .params("machine: a shop machine's id → machine, added (false when the program had it)"),
];

/// What the shop calls a machine, as the screen says it (the kinematics crate's names).
pub use solidcraft_cam_kinematics::shown_name as machine_shown_name;

/// The machines that come with the app, in list order: the Haas UMC-750 first (most of the shop's work is 5-axis,
/// George 2026-12-05), the UMC-500, the Haas verticals (VF-2SS first), then the Mazak.
pub fn shop_machines() -> Vec<Machine> {
    let mut machines = vec![solidcraft_cam_kinematics::umc_750(), solidcraft_cam_kinematics::umc_500()];
    machines.extend(solidcraft_cam_kinematics::haas_verticals());
    machines.push(solidcraft_cam_kinematics::mazak_vc_ez_16x());
    machines
}

/// The machines (id and name) that are the work cell `resource` in the shop's own system, the
/// program's first, then the shop's: those whose names there (`cells` by machine id, and the
/// machine's own) hold the resource or its part before the first `_`, in any case. A group of
/// machines is no machine, so it finds none.
pub(super) fn for_resource(s: &Session, resource: &str, cells: &std::collections::BTreeMap<String, Vec<String>>) -> Vec<(String, String)> {
    let short = |r: &str| r.split('_').next().unwrap_or_default().trim().to_lowercase();
    let wanted = short(resource);
    if wanted.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<(String, String)> = Vec::new();
    for m in s.doc.manufacture.machines.iter().cloned().chain(machines_of(s)) {
        let mut named = m.proshop_resources.iter().chain(cells.get(&m.id).into_iter().flatten());
        if !out.iter().any(|(id, _)| *id == m.id) && named.any(|c| short(c) == wanted) {
            out.push((m.id, m.name));
        }
    }
    out
}

/// Whether `id` names a machine of the program or of the shop.
pub(super) fn known(s: &Session, id: &str) -> bool {
    s.doc.manufacture.machines.iter().any(|m| m.id == id) || machines_of(s).iter().any(|m| m.id == id)
}

/// Make sure the program has machine `id`, copying it from the shop's when it is one of those.
/// True when it was added.
pub(super) fn ensure(cmd: &str, s: &mut Session, id: &str) -> Result<bool> {
    if s.doc.manufacture.machines.iter().any(|m| m.id == id) {
        return Ok(false);
    }
    let Some(m) = machines_of(s).into_iter().find(|m| m.id == id) else {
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

fn listed(m: &Machine, in_program: bool, newer: bool) -> Value {
    let name = machine_shown_name(&m.id, &m.name);
    json!({ "id": m.id, "name": name, "in_program": in_program, "travel": [m.travel('X'), m.travel('Y')], "newer": newer })
}

fn list(s: &mut Session, p: &Value) -> Result<Value> {
    let _: MachinesShopParams = crate::schema::read("cam.machines.shop", p)?;
    let program = &s.doc.manufacture.machines;
    let newer = |m: &Machine| s.cam_machines.as_ref().is_some_and(|l| newer_in_list(l, m));
    let mut machines: Vec<Value> = program.iter().map(|m| listed(m, true, newer(m))).collect();
    for m in machines_of(s) {
        if !program.iter().any(|x| x.id == m.id) {
            machines.push(listed(&m, false, false));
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
