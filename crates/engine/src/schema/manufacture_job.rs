//! Typed contracts for the shop-job commands of the Manufacture workspace: Open Work Order
//! (`cam.job.work_order`), opening a job's part by its number (`cam.job.find_part`), naming the
//! setups from the job's ops (`cam.setups.name.preview`, `cam.setups.name`) and making the setups
//! its ops need (`cam.setups.from_job.preview`, `cam.setups.from_job`).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Where to look for the open design's part: the shop's customers folder and its system's address,
/// both from Preferences. A whole address to open is never taken from a caller.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkOrderParams {
    /// The shop system's address, https and one host, such as `https://proshop.example.com`. Used
    /// for a job that came without its own link.
    #[serde(default)]
    pub site: String,
    /// The folder with a folder for each customer. Empty: the shop's usual one.
    #[serde(default)]
    pub customers_folder: String,
}

/// Show the names the setups would take.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetupNamesPreviewParams {
    /// The folder with a folder for each customer, to read the part from the design's place in it.
    /// Empty: the shop's usual one.
    #[serde(default)]
    pub customers_folder: String,
}

/// The result of `cam.job.work_order`.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct WorkOrderLink {
    /// The Work Order's page, exactly as the job was given it (`--job-link`), else the page of the
    /// shop's system that looks up the part and goes on to its Active Work Order. The command only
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
    /// The folder the preview was given.
    #[serde(default)]
    pub customers_folder: String,
}

/// Show the setups the job's ops need.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct JobSetupsPreviewParams {
    /// The names the shop's own system has for its machines: a machine's id, and the work cells
    /// that are that machine (`machine_resources` in the shop defaults file).
    #[serde(default)]
    pub machine_resources: BTreeMap<String, Vec<String>>,
}

/// An op of the job that has no setup yet.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct JobSetupRow {
    /// The op as the shop writes it: `50`, or `50.a`.
    pub number: String,
    pub op: u32,
    /// The op's letter in lower case, when it has one: it cuts a separate piece of the job.
    pub piece: Option<String>,
    pub description: Option<String>,
    /// The machine or group of machines the Work Order plans, as written.
    pub resource: Option<String>,
    /// The name its setup gets, `<part>_OP<op>-1A`, an op's letter on the part. None for an op
    /// with a letter on a part number that already ends in one.
    pub name: Option<String>,
    /// The machine that is exactly the planned one; none when no machine is, or several are.
    pub machine: Option<String>,
    /// The names of the machines that are all the planned one, when several are.
    pub same_machines: Vec<String>,
    /// Why no setup can be made for it here: `lettered` (no name can be made, as `name` says),
    /// `before` (it comes before the setup `hold_setup` of its piece) or `unnamed` (the setup
    /// `hold_setup` has no op number, and by the job's order it is this op's).
    pub hold: Option<String>,
    pub hold_setup: Option<String>,
    /// The setup there now, by id, that leaves its stock: the last one of its piece, fixture
    /// setups (soft jaws) left out. None: this would be its piece's first.
    pub before: Option<String>,
}

/// The result of `cam.setups.from_job.preview`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, JsonSchema)]
pub struct JobSetupsPreview {
    /// The ops with no setup yet, in op order.
    pub rows: Vec<JobSetupRow>,
    /// The setups there now of the part itself, by id: no fixture setups (soft jaws), and none of
    /// a separate piece.
    pub setups: Vec<String>,
}

/// One setup to make, as `cam.setups.from_job.preview` showed it.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct JobSetupPick {
    pub op: u32,
    /// The name shown for it.
    pub name: String,
    /// The id of a machine of the program or of the shop. Left out or empty: no machine.
    #[serde(default)]
    pub machine: String,
}

/// Make the setups the job's ops need, all in one step.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct JobSetupsParams {
    /// The setups to make. They are made in op order.
    pub setups: Vec<JobSetupPick>,
    /// What the part's first setup starts with, as `cam.setup.create` takes it; its name, op
    /// number and machine come from `setups`. Not used when the part has setups already.
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub first: Option<Value>,
    /// The same for the first setup of a separate piece (an op with a letter).
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub piece_first: Option<Value>,
    /// What every later setup starts with, the same way. Its stock is always what the setup
    /// before it leaves, of the same piece.
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub next: Option<Value>,
}

/// The setups made, by id, in op order.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct JobSetupsMade {
    pub setups: Vec<String>,
}
