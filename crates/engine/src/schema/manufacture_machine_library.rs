//! Typed contracts for the machine library (`cam.machines.library` and what changes it) and for
//! bringing the list's machine into a program (`cam.machine.update`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Read the shop's machine list from its folder.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct MachineLibraryParams {
    /// The machines folder's path. One with no list in it yet has the built-in machines.
    pub folder: String,
}

/// The shop's machine list.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MachineLibrary {
    /// Each `{machine, name, based_on, added, changed, axes, hash, post_proved}`: `machine` as
    /// `cam.machines.save` takes it, mm and mm/min; `added` when it didn't come with the app,
    /// `changed` when the folder's file says something about it.
    #[schemars(with = "Vec<Value>")]
    pub machines: Vec<Value>,
    /// The built-in machines taken off the list, `{id, name}`.
    #[schemars(with = "Vec<Value>")]
    pub removed: Vec<Value>,
    /// The machines of the file that can't be used, `{id, why}`.
    #[schemars(with = "Vec<Value>")]
    pub problems: Vec<Value>,
    /// The file was saved by a newer version, so this one never saves over it.
    pub newer: bool,
}

/// Add a machine to the shop's list, or save a changed one.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct MachineSaveParams {
    /// The machines folder's path.
    pub folder: String,
    /// The machine: `based_on`, the built-in machine it starts from, `name`, and what is different
    /// on it. Without an `id` it is a new one.
    #[schemars(with = "Value")]
    pub machine: Value,
    /// Its `hash` as `cam.machines.library` listed it when editing began; omitted for a new
    /// machine. A save is refused when it has changed since.
    #[serde(default)]
    pub was: Option<String>,
}

/// The machine saved, whether it was in the list already, and its `hash` now.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MachineSaved {
    pub machine: String,
    pub replaced: bool,
    pub hash: String,
}

/// Take a machine off the shop's list. Designs that use it keep their own copy.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct MachineRemoveParams {
    /// The machines folder's path.
    pub folder: String,
    /// The machine's id.
    pub id: String,
    /// Its `hash` as listed; when given, the removal is refused if it changed since.
    #[serde(default)]
    pub was: Option<String>,
}

/// The machine's id, and what the file held of it, for `cam.machines.restore`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MachineRemoved {
    pub removed: String,
    #[schemars(with = "Value")]
    pub entry: Value,
}

/// Put a machine back that was taken off the list.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct MachineRestoreParams {
    /// The machines folder's path.
    pub folder: String,
    /// The machine's id.
    pub id: String,
    /// What `cam.machines.remove` gave. Without it a built-in machine is back as it came.
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub entry: Option<Value>,
}

/// The machine that is back.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MachineRestored {
    pub restored: String,
}

/// Say whether a machine's post is proved on it.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct MachineProveParams {
    /// The machines folder's path.
    pub folder: String,
    /// The machine's id.
    pub id: String,
    /// True once its first program ran right in single block.
    pub proved: bool,
    /// Who says so.
    #[serde(default)]
    pub by: String,
    /// Its `hash` as listed; when given, it is refused if the machine changed since.
    #[serde(default)]
    pub was: Option<String>,
}

/// The machine, and whether its post is proved now.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MachineProved {
    pub machine: String,
    pub proved: bool,
}

/// Bring the shop list's copy of a machine into the program, over the program's own.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct MachineUpdateParams {
    /// The id of a machine of the program.
    pub machine: String,
}

/// The machine, and whether the program's copy changed.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MachineUpdated {
    pub machine: String,
    pub updated: bool,
}
