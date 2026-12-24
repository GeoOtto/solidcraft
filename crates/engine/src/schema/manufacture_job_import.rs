//! Typed contract for `cam.job.import`: a job exported from another CAM program (a
//! `solidcraft-cam-job/1` bundle folder) brought into the design's machining program.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Read a job bundle into the program: its setups, tools and operations, each operation an
/// imported (locked) toolpath that is shown, checked and posted but never regenerated.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct JobImportParams {
    /// The bundle's folder (the one holding `job.json`).
    pub path: String,
}

/// Open an exported job as a new, unsaved design: the job's own model, then its setups, tools and
/// operations.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct JobOpenParams {
    /// The export's folder (the one holding `job.json`), or a folder holding exports: a `Fusion
    /// export` folder, or a part's folder. The newest finished export in it is opened then.
    pub path: String,
}

/// The new design `cam.job.open` made.
#[derive(Debug, Serialize, JsonSchema)]
pub struct JobOpened {
    /// The export folder that was opened.
    pub path: String,
    /// The new design's name: the export folder's.
    pub name: String,
    /// The part whose folder holds the export (`<part>/CAM_Data/Fusion export/...`), by that
    /// folder's name; null for an export kept anywhere else.
    pub part: Option<String>,
    /// That part's `G-Code` folder, when it has one.
    pub sheet_folder: Option<String>,
    /// The bodies the model brought, by name.
    pub bodies: Vec<String>,
    /// What came in of the job.
    pub job: JobImported,
    /// What reading the model put right or left out.
    pub warnings: Vec<String>,
}

/// What `cam.job.import` brought in.
#[derive(Debug, Serialize, JsonSchema)]
pub struct JobImported {
    /// The new setups' ids, in the job's order.
    pub setups: Vec<String>,
    /// The new operations' ids, in the job's order. A rebuilt operation comes first, its imported
    /// original (suppressed) directly after it.
    pub operations: Vec<String>,
    /// Of those, the operations rebuilt as live ones from the exporter's description; each
    /// shows red until compared with its original.
    pub rebuilt: Vec<String>,
    /// Tools added to the program (a tool the program already holds unchanged is reused).
    pub tools_added: usize,
    /// The model file the bundle names, relative to its folder, when it has one. It is not
    /// imported here.
    pub model: Option<String>,
    /// The names of the operations that came in live, to be edited and generated here.
    pub editable: Vec<String>,
    /// The names of those that came in as an imported toolpath only: shown, checked and posted as
    /// they are.
    pub locked: Vec<String>,
    /// The operations that did not come in, each with why (these lines are in `notes` too).
    pub left_out: Vec<String>,
    /// What was left out or needs attention, in plain words (an operation or tool that was
    /// refused, a tool with no holder, a setup with no stock).
    pub notes: Vec<String>,
}
