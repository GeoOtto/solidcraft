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
    /// What was left out or needs attention, in plain words (an operation or tool that was
    /// refused, a tool with no holder, a setup with no stock).
    pub notes: Vec<String>,
}
