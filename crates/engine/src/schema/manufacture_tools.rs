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

/// Read the master of every linked job tool (George, 2026-12-09: show what differs, never apply
/// it by itself).
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ToolsDriftParams {
    /// The shared tool library folder's path.
    pub folder: String,
}

/// How each linked job tool stands against its master.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ToolsDriftListing {
    /// One entry per linked job tool, in the job's order: `{tool, number, library, master,
    /// status, job, master_changed, conflict, reason?}`. `status` is `same` (settings match the
    /// master), `job_changed`, `master_changed`, `both_changed` (different settings on each side),
    /// `conflict` (the same setting changed on both sides, named in `conflict`), `master_gone`
    /// (the library holds no tool with that id) or `unread` (the library can't be read here;
    /// `reason` says why). `job` and `master_changed` name the settings each side changed.
    #[schemars(with = "Vec<Value>")]
    pub tools: Vec<Value>,
}

/// One linked job tool and the shared library folder its master is in.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ToolMasterParams {
    /// The shared tool library folder's path.
    pub folder: String,
    /// The job tool's id.
    pub tool: String,
}

/// The master's changes taken into the job tool.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ToolMasterTaken {
    /// The job tool's id.
    pub tool: String,
    /// The settings taken from the master (a setting changed on both sides takes the master's).
    pub fields: Vec<String>,
    /// Of those, the settings the job had changed too: the job's change was replaced.
    pub replaced: Vec<String>,
    /// Settings changed in the job only, kept.
    pub kept: Vec<String>,
}

/// The job tool's changes written into its master library.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ToolMasterSent {
    /// The job tool's id.
    pub tool: String,
    /// The library written.
    pub library: String,
    /// The settings written to the master.
    pub fields: Vec<String>,
    /// The copy of the library file as it was before the write.
    pub backup: String,
}

/// Copy or move tools into a shared library, from another library or from the job.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ToolLibraryCopyParams {
    /// The shared tool library folder's path.
    pub folder: String,
    /// The library the tools are in; left out, the job's own tools (copied, never moved, and
    /// linked to their copies).
    #[serde(default)]
    pub from: Option<String>,
    /// The library they go into.
    pub to: String,
    /// The tools' ids.
    pub tools: Vec<String>,
    /// Move instead of copy: the tools keep their ids and leave `from`.
    #[serde(default)]
    pub remove: bool,
}

/// The tools written into a library.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ToolLibraryCopied {
    /// The ids they have in `to` (a copy gets a new id when the library has its id already).
    pub tools: Vec<String>,
    pub to: String,
    pub from: Option<String>,
    /// Whether they were moved.
    pub moved: bool,
    /// The copies kept of each library file written, as they were before.
    pub backups: Vec<String>,
}

/// Another job's file read as a tool library.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ToolDesignLibraryParams {
    /// The job file's path (absolute, or relative to the open job's folder).
    pub path: String,
}

/// A job file's tools.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ToolDesignLibrary {
    /// The library as a tool's link keeps it: the path relative to the open job's folder where it
    /// can be.
    pub library: String,
    /// The file's name without its extension.
    pub name: String,
    /// Its tools that pass the tool checks, unlinked.
    #[schemars(with = "Vec<Value>")]
    pub tools: Vec<Value>,
    /// How many tools were left out because they fail the tool checks.
    pub left_out: usize,
}

/// A setup whose machine has a tool library in the shared folder.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct MachineLoadoutParams {
    /// The shared tool library folder's path.
    pub folder: String,
    /// The setup's id.
    pub setup: String,
}

/// A machine's loaded tools and how each job tool stands against them.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MachineLoadout {
    /// The machine's library name.
    pub library: String,
    /// The machine's name.
    pub machine: String,
    /// Which job last made the list current, when, and what it changed.
    #[schemars(with = "Option<Value>")]
    pub set_by: Option<Value>,
    /// The machine's tools.
    #[schemars(with = "Vec<Value>")]
    pub tools: Vec<Value>,
    /// Per job tool: `{tool, number, mark: same|edited|load|swap|left_out, fields, changes, replaces?, why?}`;
    /// `changes` names each edited setting in shop words, lengths in inches.
    #[schemars(with = "Vec<Value>")]
    pub marks: Vec<Value>,
    /// Whether the job has a record of what it saw in this library.
    pub seen: bool,
}

/// What the job now remembers of a machine's list.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MachineSeen {
    pub library: String,
    /// How many loaded pockets were recorded.
    pub pockets: usize,
    /// Whether the record changed.
    pub changed: bool,
}

/// Make a posted program's tools the machine's current tool list.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct MakeMachineCurrentParams {
    /// The shared tool library folder's path.
    pub folder: String,
    /// The setup whose machine's list is written.
    pub setup: String,
    /// The posted program's tool ids.
    pub tools: Vec<String>,
    /// The job's name, for the stamp.
    pub job: String,
}

/// What was written into the machine's list and what was left out.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MachineMadeCurrent {
    pub library: String,
    /// One line per pocket changed, lengths in inches.
    pub written: Vec<String>,
    /// `{tool, number, why}` per tool not written.
    #[schemars(with = "Vec<Value>")]
    pub left_out: Vec<Value>,
    /// The copy of the library as it was before the write; none when nothing was written.
    pub backup: Option<String>,
}
