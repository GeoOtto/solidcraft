//! Typed contracts for the shop's shared tool libraries (`cam.tools.library`, `cam.tools.check`):
//! one `<name>.json` per machine in a folder every PC reads, in the tool library format of
//! `solidcraft-cam-library`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A shared tool library folder, and optionally one library in it.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ToolLibraryParams {
    /// The folder's path (the shop's is `K:\SolidCraft Tool Library`).
    pub folder: String,
    /// A library's name: its file name without `.json`, as a machine's `tool_library` gives it.
    /// Left out, only the folder's list is read.
    #[serde(default)]
    pub name: Option<String>,
}

/// The libraries in a folder, and the one asked for.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ToolLibraryListing {
    /// Every library in the folder by name, in name order.
    pub libraries: Vec<String>,
    /// The library asked for: `{name, source, tools, problems, newer, age_seconds}`; `None`
    /// when no name was given.
    #[schemars(with = "Option<Value>")]
    pub library: Option<Value>,
}

/// Compare a program's tools with a machine's library.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ToolsCheckParams {
    /// The shared tool library folder's path.
    pub folder: String,
    /// A machine in the program; its `tool_library` names the library.
    pub machine: String,
}

/// How each program tool compares with the machine's library.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ToolsChecked {
    /// The library compared with.
    pub library: String,
    /// Seconds since the library file was last saved; `None` when that can't be read.
    pub age_seconds: Option<u64>,
    /// One entry per program tool: `{tool, number, status, fields, library_number?, candidates?}`,
    /// `status` one of `same`, `missing`, `ambiguous`, `differs`, `renumbered`.
    #[schemars(with = "Vec<Value>")]
    pub tools: Vec<Value>,
    /// T numbers the library holds more than once.
    pub clashes: Vec<u32>,
    /// Tools left out of the library because of an error, as text.
    pub left_out: Vec<String>,
}
