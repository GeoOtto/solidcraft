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

/// One library fixture that still lacks something (`cam.fixtures.check`).
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixtureGaps {
    pub id: String,
    pub name: String,
    /// What it lacks, one plain line each.
    pub gaps: Vec<String>,
}

/// What `cam.fixtures.check` found.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixtureLibraryCheck {
    /// Only the fixtures that lack something, in library order.
    pub fixtures: Vec<FixtureGaps>,
    /// How many lack nothing.
    pub complete: usize,
    /// Entries this build can't read.
    pub problems: Vec<Value>,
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

/// Make a fixture plate with the shop's pull stud holes in its bottom, in the library or, with
/// `in_design`, for the setup it is made in only.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FixtureNewPlateParams {
    /// The library folder's path.
    pub folder: String,
    /// Its name in the library, which no other fixture has.
    pub name: String,
    /// Along X, mm.
    pub length: f64,
    /// Along Y, mm.
    pub width: f64,
    /// Its height, mm: more than the pull stud counterbores, 6.35.
    pub thickness: f64,
    /// Pull studs along X, 96 mm apart: 2 to 12. Default: 2.
    #[serde(default)]
    pub studs_along: Option<u32>,
    /// Pull studs along Y, 96 mm apart: 2 to 12. Default: 2.
    #[serde(default)]
    pub studs_across: Option<u32>,
    /// Nothing is written to the library: the plate is the design's own until
    /// `cam.fixtures.plate_to_library` puts it there. Default: false.
    #[serde(default)]
    pub in_design: bool,
}

/// Put a plate made for one design (`cam.fixtures.new_plate` with `in_design`) in the library.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FixturePlateToLibraryParams {
    /// The library folder's path.
    pub folder: String,
    /// The plate, as the setup has it.
    #[schemars(with = "Value")]
    pub fixture: Value,
    /// Its component in the design: the plate goes in as it is there now. Left out: as it was made.
    #[serde(default)]
    pub component: Option<u64>,
}

/// One soft jaw's size, mm; 0 is the usual one for the vise.
#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SoftJawSize {
    #[serde(default)]
    pub thickness: f64,
    #[serde(default)]
    pub height: f64,
    /// Along the jaw.
    #[serde(default)]
    pub width: f64,
}

/// Save a pair of soft jaws of the shop's own size with a vise of the library, uncut: they are then
/// one more pair of jaws every job can pick for it.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SoftJawsSaveParams {
    /// The library folder's path.
    pub folder: String,
    /// The vise's id in the library.
    pub fixture: String,
    /// What the jaws are called.
    pub name: String,
    #[serde(default)]
    pub fixed: SoftJawSize,
    #[serde(default)]
    pub moving: SoftJawSize,
}

/// What `cam.fixtures.soft_jaws.save` answers.
#[derive(Debug, Serialize, JsonSchema)]
pub struct SoftJawsSaved {
    /// The vise as the library has it now.
    #[schemars(with = "Value")]
    pub fixture: Value,
}

/// Put a library fixture that was changed in the design in the library: as a new one, or for the one
/// it was.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FixtureChangedToLibraryParams {
    /// The library folder's path.
    pub folder: String,
    /// The setup's id.
    pub setup: String,
    /// The fixture's own id in the setup.
    pub fixture: String,
    /// A new fixture of this name, numbered when the name is taken. Left out with `replace`.
    #[serde(default)]
    pub name: Option<String>,
    /// It takes the place of the library's fixture for every job. Default: false.
    #[serde(default)]
    pub replace: bool,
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

/// The plate made.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixtureNewPlateMade {
    /// The library's new fixture.
    #[schemars(with = "Value")]
    pub fixture: Value,
}

/// The plate put in the library.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixturePlateInLibrary {
    /// The library's new fixture, numbered when its name was taken.
    #[schemars(with = "Value")]
    pub fixture: Value,
    /// With a component: a digest of its shapes, which are the library's now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub made: Option<String>,
}

/// The changed fixture put in the library.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixtureChangedInLibrary {
    /// The library's fixture as it is now.
    #[schemars(with = "Value")]
    pub fixture: Value,
    /// It took the place of the one it was.
    pub replaced: bool,
    /// Its bottom has no flat face to stand by any more.
    pub bottom_gone: bool,
    /// Its joint points, counted from 1, with no flat face there any more.
    pub points_gone: Vec<u32>,
    /// Saved as a new one while the library's own of the same fixture is another by now: its numbers are
    /// those of the setup's copy.
    pub made_from_older: bool,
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

/// Save fixtures standing in a setup as one built fixture.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct BuiltFixtureSaveParams {
    /// The library folder's path.
    pub folder: String,
    /// The setup they stand in: its id, or the parameters of `cam.setup.create` or
    /// `cam.setup.update` that would make it.
    #[schemars(with = "Value")]
    pub setup: Value,
    /// The fixtures to save together, by what the setup knows each one by.
    pub uses: Vec<String>,
    pub name: String,
    /// The built fixture to replace (with `was`), or a new one's id; made from the name if left out.
    #[serde(default)]
    pub id: Option<String>,
    /// The replaced one's hash, as `cam.fixtures.built` listed it.
    #[serde(default)]
    pub was: Option<String>,
    /// Its record page in ProShop (`https://`). Left out, a replaced one keeps its own.
    #[serde(default)]
    pub proshop: Option<String>,
    /// Ask ProShop for its fixture number: it answers later, and `cam.fixtures.built.numbers`
    /// reads the answer.
    #[serde(default)]
    pub number: Option<BuiltFixtureNumber>,
}

/// The ProShop fixture number a built fixture is to have.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(tag = "ask", rename_all = "snake_case")]
pub enum BuiltFixtureNumber {
    /// The next one, on a new record.
    New,
    /// The number of a fixture ProShop already has.
    Existing { fixture_number: String },
}

/// Bring a built fixture's pieces out of the library.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct BuiltFixtureExpandParams {
    /// The library folder's path.
    pub folder: String,
    /// The built fixture's id.
    pub id: String,
    /// What the setup will know this one by, different for every one in it.
    pub group: String,
}

/// A library folder's built fixtures.
#[derive(Debug, Serialize, JsonSchema)]
pub struct BuiltFixtureList {
    /// By name.
    pub fixtures: Vec<Value>,
    /// Each one's file hash, in the same order: `was` for replacing it.
    pub hashes: Vec<String>,
    /// Files that don't read: `file` and `message`.
    pub problems: Vec<Value>,
}

/// The built fixture as saved.
#[derive(Debug, Serialize, JsonSchema)]
pub struct BuiltFixtureSaved {
    pub id: String,
    pub fixture: Value,
    pub sha256: String,
    pub replaced: bool,
    /// ProShop was asked for its number with this save.
    pub asked: bool,
    /// Why ProShop could not be asked; the fixture itself is saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask_problem: Option<String>,
}

/// What ProShop has answered so far.
#[derive(Debug, Serialize, JsonSchema)]
pub struct BuiltFixtureNumbers {
    /// One per fixture that has a number or asked for one: `id`, `name`, its `number` with
    /// `proshop`, whether it `waits` for an answer, and the `problem` ProShop answered.
    pub fixtures: Vec<Value>,
    /// Answer files that don't read.
    pub problems: Vec<String>,
}

/// A built fixture's pieces.
#[derive(Debug, Serialize, JsonSchema)]
pub struct BuiltFixturePieces {
    /// Entries for a setup's `workholding`, the bottom one first; none holds the stock yet.
    pub uses: Vec<Value>,
    /// What came in differently from how it was saved.
    pub notes: Vec<String>,
}
