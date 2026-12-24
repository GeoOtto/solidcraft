//! Typed contracts for the shop-job commands of the Manufacture workspace: Open Work Order
//! (`cam.job.work_order`), opening a job's part by its number (`cam.job.find_part`) and naming the
//! setups from the job's ops (`cam.setups.name.preview`, `cam.setups.name`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Takes nothing: anything given is refused, so no caller can hand over an address to open.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoParams {}

/// The result of `cam.job.work_order`.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct WorkOrderLink {
    /// The Work Order's page, exactly as the job was given it (`--job-link`). The command only
    /// answers it: the app opens it in the browser on a press, never by itself.
    pub url: String,
    /// The link's host, shown before it is opened.
    pub host: String,
}

/// Find a part's folder in the jobs folder by its number.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FindPartParams {
    /// The part number, as typed. Only compared with the listed folder names; never part of a path.
    pub part: String,
    /// The jobs folder: one folder per customer, and in each a folder per part.
    pub jobs_folder: String,
    /// The customer folder to look in, when an earlier answer found the part under several.
    #[serde(default)]
    pub customer: Option<String>,
}

/// A part folder found.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct FoundFolder {
    pub customer: String,
    pub folder: String,
    pub path: String,
}

/// A file found in a part folder.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct FoundFile {
    pub file: String,
    pub path: String,
    /// Last changed, seconds since 1970 (UTC).
    pub modified: u64,
}

/// The result of `cam.job.find_part`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, JsonSchema)]
pub struct FindPartResult {
    /// `one`, `several` (listed in `folders` for the person to pick; nothing is guessed) or `none`.
    pub found: String,
    pub folders: Vec<FoundFolder>,
    /// With one folder: the newest design in its `CAM_Data` folder.
    pub design: Option<FoundFile>,
    /// With one folder: the part's models (STEP), newest first, to open when there is no design.
    pub models: Vec<FoundFile>,
    /// With one folder: its `G-Code` folder, where Post files the programs, when it is there.
    pub sheet_folder: Option<String>,
    pub warnings: Vec<String>,
}

/// One setup Name Setups would rename.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SetupRename {
    /// The setup's id.
    pub setup: String,
    /// Its name now (answered; not read back).
    #[serde(default)]
    pub from: String,
    /// The new name, `<part>_OP<op>-1A`.
    pub to: String,
    /// The op the setup is set for with it.
    pub op: u32,
}

/// A setup Name Setups leaves as it is.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct SetupLeftAlone {
    pub name: String,
    /// Why, in shop words.
    pub why: String,
}

/// The result of `cam.setups.name.preview` and `cam.setups.name`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, JsonSchema)]
pub struct SetupNamesResult {
    pub renames: Vec<SetupRename>,
    pub left_alone: Vec<SetupLeftAlone>,
}

/// Rename the setups as `cam.setups.name.preview` showed them.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SetupNamesParams {
    /// The renames shown, each `{setup, to, op}`. Refused unless every one is still what the
    /// preview would show now.
    pub renames: Vec<SetupRename>,
}
