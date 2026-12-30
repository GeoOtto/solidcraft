//! The parameters and results of the `cam.program.*` commands: a setup's saved NC programs.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use solidcraft_doc::manufacture_program::PostTo;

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
    /// A try of a part of the setup, posted under the setup's own name and number with the try's mark:
    /// `R` rough, `S` semi-finish, `F` finish, `D` drill, `T` anything else.
    #[serde(default)]
    pub try_as: Option<String>,
    /// It goes on with the part a stopped program left on the machine: `operations` are the toolpath
    /// it starts at and every one below it. The file starts with a stop, and says what is done
    /// already.
    #[serde(default)]
    pub restart: bool,
    /// Where it is posted until it is proven: `machine` (its machine's own folder), `part` (the op's
    /// folder) or `both`. Without it: the machine's.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub try_to: Option<PostTo>,
    /// The same for a proven program or a new revision. Without it: the part's.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub proven_to: Option<PostTo>,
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
    /// A try of a part of the setup, by its letter (`R`, `S`, `F`, `D` or `T`); empty for the setup's program.
    #[serde(default)]
    pub try_as: Option<String>,
    /// Where it is posted until it is proven: `machine` (its machine's own folder), `part` (the op's
    /// folder) or `both`. Without it: the machine's.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub try_to: Option<PostTo>,
    /// The same for a proven program or a new revision. Without it: the part's.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub proven_to: Option<PostTo>,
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
    /// `cam.post`'s `archived`: a try of a part of the setup whose file is one of them has nothing
    /// left to run, and goes.
    #[serde(default)]
    pub archived: Vec<String>,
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
