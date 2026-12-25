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

/// Show a setup's library fixtures in the design (`cam.setup.fixtures_in_design`).
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FixturesInDesignParams {
    /// The setup's id.
    pub setup: String,
    /// The fixture library folder. Default: the session's (the user's preference).
    #[serde(default)]
    pub folder: Option<String>,
    /// The stock's box `[[min x, y, z], [max x, y, z]]` in the WCS, when the stock is a body or an
    /// earlier setup's result.
    #[serde(default)]
    pub stock_box: Option<[[f64; 3]; 2]>,
}

/// One library fixture's model shown in the design.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixtureInDesign {
    /// The fixture's use in the setup.
    #[serde(rename = "use")]
    pub use_id: String,
    /// The jaw set whose own model this is; `null`: the fixture's model.
    pub jaw_set: Option<String>,
    /// The linked component that holds the model.
    pub component: u64,
    /// Its placements for this use, one per group of bodies that move together.
    pub occurrences: Vec<u64>,
}

/// A fixture the setup holds that is not shown, and why.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixtureUnshown {
    /// The fixture's use in the setup.
    pub fixture: String,
    pub reason: String,
}

/// What `cam.setup.fixtures_in_design` showed.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixturesInDesign {
    pub fixtures: Vec<FixtureInDesign>,
    pub unshown: Vec<FixtureUnshown>,
}

/// How `cam.fixtures.save_from_design` saves: a new library fixture, or a new model of the one
/// the job's copy came from.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SaveAs {
    New,
    Replace,
}

/// Save the job's own copy of a fixture (shown in the design, its link broken) to the fixture
/// library (`cam.fixtures.save_from_design`).
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FixtureSaveFromDesignParams {
    /// The setup's id.
    pub setup: String,
    /// The fixture's use id in the setup.
    #[serde(rename = "use")]
    pub use_id: String,
    /// `new`: a new fixture with its own `id`; `replace`: a new model of the fixture it came from.
    #[serde(rename = "as")]
    pub save_as: SaveAs,
    /// The new fixture's id (with `new`).
    #[serde(default)]
    pub id: Option<String>,
    /// Its name; default: the name of the fixture it came from.
    #[serde(default)]
    pub name: Option<String>,
    /// With `replace`: the entry's `hash` as `cam.fixtures.library` listed it. The save is refused
    /// when the entry has changed since.
    #[serde(default)]
    pub was: Option<String>,
    /// Its ProShop record page (`https://`); default: the replaced entry's, else the one it came
    /// from.
    #[serde(default)]
    pub proshop: Option<String>,
    /// The fixture library folder. Default: the session's (the user's preference).
    #[serde(default)]
    pub folder: Option<String>,
}

/// What `cam.fixtures.save_from_design` saved.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixtureSavedFromDesign {
    /// The library fixture's id.
    pub fixture: String,
    /// True when it replaced the model of the fixture it came from.
    pub replaced: bool,
    /// The model file written, inside the library folder.
    pub model: String,
    /// The model file's SHA-256.
    pub sha256: String,
    /// The saved entry's hash: the `was` of its next save.
    pub entry: String,
    /// The ProShop record page it keeps, if any.
    pub proshop: Option<String>,
    /// Plain lines to show beside the result (a link not kept, no ProShop record, a note for the
    /// ProShop side that could not be left).
    pub notes: Vec<String>,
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
    /// Each fixture's entry hash, in the order of `fixtures`: the `was` of a save or removal.
    pub hashes: Vec<String>,
    /// For each fixture, in the order of `fixtures`: true when a vise's fixed jaw is at the back
    /// of the machine set down unturned, false when it is toward the operator, null for a
    /// fixture with no jaws.
    pub fixed_jaw_back: Vec<Option<bool>>,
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
    /// `[{id, frame: {origin, x_axis, z_axis}, opening?, grip?, jaw_set?}]`, one per fixture.
    /// `jaw_set` is the jaw set fitted (named, or picked for the stock), null for the plain jaws.
    #[schemars(with = "Vec<Value>")]
    pub fixtures: Vec<Value>,
    /// `[{fixture, body, frame, model?}]`: every body of every fixture where it goes; `model` is
    /// the file of a fitted jaw set drawn in its own model, left out for the fixture's own.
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
    /// `[{fixture, motion: {origin, x_axis, z_axis}}]`: each other vise the setup runs in (several
    /// parts per run), set up as the one holding the stock; `motion` takes the stock and part to
    /// the copy it holds. Empty when the setup runs once.
    #[schemars(with = "Vec<Value>")]
    pub runs: Vec<Value>,
}

/// A face picked on a fixture's model: the body's name and the face's number in it.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FaceRef {
    /// The body's name in the model; it must name exactly one body.
    pub body: String,
    /// The face's number in the body.
    pub face: usize,
}

/// Add a fixture to a library folder or change one, re-reading the library and changing only
/// this fixture.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FixtureSaveParams {
    /// The library folder's path.
    pub folder: String,
    /// The fixture in the CAM model's form. Its model's `sha256` is worked out from the file,
    /// which must be a STEP file in the folder at `model.path`; every body it names must be the
    /// name of exactly one body in it.
    #[schemars(with = "Value")]
    pub fixture: Value,
    /// The entry's `hash` as `cam.fixtures.library` listed it when editing began; omitted for a
    /// new fixture. A save is refused when the entry has changed since.
    #[serde(default)]
    pub was: Option<String>,
    /// Make it the fixture a new setup starts with.
    #[serde(default)]
    pub make_default: bool,
}

/// Remove a fixture from a library folder. Its model file stays.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FixtureRemoveParams {
    /// The library folder's path.
    pub folder: String,
    /// The fixture's id.
    pub id: String,
    /// The entry's `hash` as listed; when given, the removal is refused if it changed since.
    #[serde(default)]
    pub was: Option<String>,
}

/// Copy a STEP file into the library folder, under a folder for its kind.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FixtureImportModelParams {
    /// The library folder's path.
    pub folder: String,
    /// The STEP file's path. A file already inside the folder is not copied.
    pub from: String,
    /// The fixture's kind: `vise`, `plate`, `dovetail` or `custom`.
    #[schemars(with = "String")]
    pub kind: solidcraft_doc::manufacture::model::FixtureKind,
}

/// Work out a fixture's seat from two flat faces of its model.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FixtureSeatFromFacesParams {
    /// The library folder's path.
    pub folder: String,
    /// The model file's path inside the folder.
    pub path: String,
    /// The fixed jaw's clamping face (the one toward the stock).
    pub jaw: FaceRef,
    /// The floor the stock sits on (the jaw floor or the parallel rest).
    pub floor: FaceRef,
    /// A vise's moving jaw's clamping face: when given, the opening the model is drawn at is
    /// measured too.
    #[serde(default)]
    pub moving: Option<FaceRef>,
}

/// Work out a station (where another fixture is fastened) from a top face and the holes or
/// studs of one spot.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FixtureStationFromHolesParams {
    /// The library folder's path.
    pub folder: String,
    /// The model file's path inside the folder.
    pub path: String,
    /// The flat face the other fixture stands on.
    pub top: FaceRef,
    /// 1 to 4 round faces of holes or studs.
    pub holes: Vec<FaceRef>,
}

/// A fixture saved in a library.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixtureSaved {
    /// The fixture's id.
    pub fixture: String,
    /// True when it replaced one with the same id.
    pub replaced: bool,
    /// Its model file's SHA-256.
    pub sha256: String,
    /// The saved entry's hash: the `was` of its next save.
    pub entry: String,
}

/// A fixture removed from a library.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixtureRemoved {
    pub removed: String,
}

/// A model file in the library folder.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixtureModelImported {
    /// Its path inside the folder, as a fixture names it.
    pub path: String,
    /// The file's SHA-256.
    pub sha256: String,
    /// Each body's name, in the file's order (a name can repeat).
    pub bodies: Vec<String>,
    /// False when the file was already in the folder (the same bytes) and nothing was copied.
    pub copied: bool,
}

/// A seat worked out from faces.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixtureSeatFound {
    /// The CAM model's seat: frame, jaw height, jaw width.
    #[schemars(with = "Value")]
    pub seat: Value,
    /// The way the moving jaw opens: the seat's +Y.
    pub slide_axis: [f64; 3],
    /// With `moving`: the gap between the jaw faces as the model is drawn, mm.
    pub model_opening: Option<f64>,
}

/// A station worked out from holes.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixtureStationFound {
    /// The CAM model's frame: origin, x_axis, z_axis.
    #[schemars(with = "Value")]
    pub frame: Value,
    /// Each hole's centre on the top face, in the order picked.
    pub centres: Vec<[f64; 3]>,
    /// What to look at: 4 holes that are not a rectangle, two holes with one centre.
    pub warnings: Vec<String>,
}

/// A ray fired at a fixture's model, to pick a face in the editor.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FixturePickParams {
    /// The library folder's path.
    pub folder: String,
    /// The model file's path inside the folder.
    pub path: String,
    /// Where the ray starts, in the model's coordinates.
    pub origin: [f64; 3],
    /// Which way it goes.
    pub direction: [f64; 3],
}

/// What a ray met on a fixture's model.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixturePicked {
    /// `{body, face, surface: plane|round|other, point}`, or null when it met nothing.
    #[schemars(with = "Option<Value>")]
    pub hit: Option<Value>,
}
