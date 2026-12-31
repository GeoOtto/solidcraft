//! Typed contracts for the shop's machines (`cam.machines.shop`, `cam.machine.add`): the machines
//! SolidCraft knows for the shop, and copying one into the program.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// List the machines a program can use.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct MachinesShopParams {}

/// The program's machines first, then the shop's machines not in it yet, each
/// `{id, name, in_program, travel, newer}`: how far its X and Y travel, mm, null when not known;
/// `newer` when the shop's list has the program's machine changed (`cam.machine.update`). A new setup with no machine named gets the first.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MachinesShop {
    #[schemars(with = "Vec<Value>")]
    pub machines: Vec<Value>,
}

/// Copy one of the shop's machines into the program.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct MachineAddParams {
    /// The shop machine's id, as `cam.machines.shop` lists it.
    pub machine: String,
}

/// The machine's id, and whether it was added (false: the program had it already).
#[derive(Debug, Serialize, JsonSchema)]
pub struct MachineAdded {
    pub machine: String,
    pub added: bool,
}
