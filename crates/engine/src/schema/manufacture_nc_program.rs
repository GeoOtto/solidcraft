//! The parameters and results of the `cam.program.*` commands: a setup's saved NC programs.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Save a program for a setup. A field left out follows the setup and the shop's standard.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ProgramCreateParams {
    /// The setup it posts.
    pub setup: String,
    /// The file's name without its ending; empty for the shop's standard name.
    #[serde(default)]
    pub name: Option<String>,
    /// The program number, 1 to 99999; 0 for the shop's rule (op x 100 + stage).
    #[serde(default)]
    pub number: Option<u32>,
    /// The id of a machine of the design; empty for the setup's own.
    #[serde(default)]
    pub machine: Option<String>,
    /// The folder it goes in; empty for the op's folder of the job.
    #[serde(default)]
    pub folder: Option<String>,
    /// The toolpaths in it, by id. Without it: all of the setup's, also those added later.
    #[serde(default)]
    pub operations: Option<Vec<String>>,
}

/// Change a saved program. A field left out keeps what it has.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ProgramUpdateParams {
    /// The program's id.
    pub program: String,
    /// The file's name without its ending; empty for the shop's standard name.
    #[serde(default)]
    pub name: Option<String>,
    /// The program number, 1 to 99999; 0 for the shop's rule (op x 100 + stage).
    #[serde(default)]
    pub number: Option<u32>,
    /// The id of a machine of the design; empty for the setup's own.
    #[serde(default)]
    pub machine: Option<String>,
    /// The folder it goes in; empty for the op's folder of the job.
    #[serde(default)]
    pub folder: Option<String>,
    /// The toolpaths in it, by id. All of the setup's: until it is posted, those added later go in too.
    #[serde(default)]
    pub operations: Option<Vec<String>>,
}

/// One saved program.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ProgramRef {
    /// The program's id.
    pub program: String,
}

/// Keep what a post wrote with its saved program.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ProgramPostedParams {
    /// The setup posted.
    pub setup: String,
    /// The program posted. Without it: the setup's first, made when it has none.
    #[serde(default)]
    pub program: Option<String>,
    /// `cam.post`'s `posted`.
    #[schemars(with = "Value")]
    pub posted: solidcraft_doc::manufacture_program::LastPost,
    /// The toolpaths the setup had when it was posted, by id; without it those it has now. A
    /// program that took all of them keeps these.
    #[serde(default)]
    pub toolpaths: Option<Vec<String>>,
}

/// The result of `cam.program.create`, `.copy`, `.update` and `.posted`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ProgramId {
    pub program: String,
}

/// The result of `cam.program.delete`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ProgramDeleted {
    pub deleted: String,
}
