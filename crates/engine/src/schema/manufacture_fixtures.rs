//! Typed contracts for the fixture library commands (`cam.fixtures.*`) and a setup's placed
//! workholding (`cam.setup.placement`). Fixtures and configurations are the shared CAM model's
//! JSON (`solidcraft-cam-model`), which the commands read and check themselves.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A fixture library folder: the one that holds `library.json` and the model files it names.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FixtureLibraryParams {
    /// The folder's path.
    pub folder: String,
}

/// Add a fixture to a library folder, or replace the one with its id.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FixtureAddParams {
    /// The library folder's path.
    pub folder: String,
    /// The fixture in the CAM model's form. Its model's `sha256` is worked out from the file,
    /// which must be in the folder at `model.path`.
    #[schemars(with = "Value")]
    pub fixture: Value,
    /// Make it the fixture a new setup starts with.
    #[serde(default)]
    pub make_default: bool,
}

/// Save a named configuration on a library fixture, or replace the one with its name.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FixtureConfigSaveParams {
    /// The library folder's path.
    pub folder: String,
    /// The fixture's id.
    pub fixture: String,
    /// The configuration in the CAM model's form; its `name` must not be empty.
    #[schemars(with = "Value")]
    pub config: Value,
}

/// Where a setup's workholding goes.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SetupPlacementParams {
    /// The setup's id.
    pub setup: String,
    /// The fixture library folder: when given, each fixture's model file is looked for there and
    /// a missing or changed one is a finding.
    #[serde(default)]
    pub folder: Option<String>,
    /// The stock's box `[[min x, y, z], [max x, y, z]]` in the WCS, when the stock is a body or an
    /// earlier setup's result.
    #[serde(default)]
    pub stock_box: Option<[[f64; 3]; 2]>,
    /// Also read each fixture's model (needs `folder`) and check the part bodies against what the
    /// jaws hold: slow, a STEP read and kernel booleans.
    #[serde(default)]
    pub check_models: bool,
}

/// The bodies in a fixture model file, so a fixture's parts can be named.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FixtureModelBodiesParams {
    /// The library folder's path.
    pub folder: String,
    /// The model file's path inside the folder.
    pub path: String,
}

/// A fixture model file's bodies.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixtureModelBodies {
    /// Each body's name, in the file's order (a name can repeat).
    pub bodies: Vec<String>,
    /// The file's SHA-256.
    pub sha256: String,
}

/// A fixture library as read.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixtureLibraryListing {
    /// The library's name.
    pub name: String,
    /// Every fixture that read and passed its check, in the CAM model's form.
    #[schemars(with = "Vec<Value>")]
    pub fixtures: Vec<Value>,
    /// The fixtures left out: `{index, id?, message}`.
    #[schemars(with = "Vec<Value>")]
    pub problems: Vec<Value>,
    /// True when a newer SolidCraft wrote the file.
    pub newer: bool,
    /// The fixture a new setup starts with, by id; `None` when none is set or it was left out.
    pub default_fixture: Option<String>,
}

/// A fixture added to a library.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixtureAdded {
    /// The fixture's id.
    pub fixture: String,
    /// True when it replaced one with the same id.
    pub replaced: bool,
    /// Its model file's SHA-256.
    pub sha256: String,
}

/// A configuration saved on a library fixture.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixtureConfigSaved {
    pub fixture: String,
    pub config: String,
    /// True when it replaced one with the same name.
    pub replaced: bool,
}

/// A setup's workholding placed around its stock, in its WCS.
#[derive(Debug, Serialize, JsonSchema)]
pub struct SetupPlacement {
    /// `[{id, frame: {origin, x_axis, z_axis}, opening?, grip?}]`, one per fixture.
    #[schemars(with = "Vec<Value>")]
    pub fixtures: Vec<Value>,
    /// `[{fixture, body, frame}]`: every body of every fixture where it goes.
    #[schemars(with = "Vec<Value>")]
    pub bodies: Vec<Value>,
    /// `[{fixture, min, max}]`: parallels under the stock, boxes in the WCS.
    #[schemars(with = "Vec<Value>")]
    pub parallels: Vec<Value>,
    /// Warnings in the CAM model's form (a shallow grip, an opening past the jaws' range, a tenon
    /// that does not fit, a model file missing or changed).
    #[schemars(with = "Vec<Value>")]
    pub findings: Vec<Value>,
    /// With `check_models`: `[{fixture, reason}]`, the fixtures whose models were not read, so
    /// nothing checked them.
    #[schemars(with = "Vec<Value>")]
    pub unchecked: Vec<Value>,
}
