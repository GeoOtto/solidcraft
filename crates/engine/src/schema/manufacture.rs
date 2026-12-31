//! Typed contracts for the Manufacture commands (`cam.*`): setups, operations and the program's
//! tools. Stock, operation kinds and tools are the shared CAM model's JSON
//! (`solidcraft-cam-model`), which the commands read and check themselves.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A work coordinate system. Every field may be left out: the origin is the design origin, X and Z
/// the design's, and the work offset 54 (G54).
#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct WcsParams {
    /// The origin `[x, y, z]` in design coordinates (mm).
    #[serde(default)]
    pub origin: Option<[f64; 3]>,
    /// The WCS X direction in design coordinates.
    #[serde(default)]
    pub x_axis: Option<[f64; 3]>,
    /// The WCS Z direction (the spindle axis, pointing away from the part) in design coordinates;
    /// at right angles to `x_axis`.
    #[serde(default)]
    pub z_axis: Option<[f64; 3]>,
    /// The work offset posted: a number 54 to 59 for G54 to G59, or the CAM model's form
    /// `{"kind": "standard", "number": 54}` or `{"kind": "extended", "p": 1}` (G154 P1).
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub offset: Option<Value>,
    /// Where the origin goes, worked out once the axes and the stock are known and kept as a
    /// plain `origin`; not with `origin`. The stock stays where it was in the design.
    #[serde(default)]
    pub origin_at: Option<OriginAt>,
}

/// A WCS origin given by where it is rather than by coordinates.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(tag = "at", rename_all = "snake_case", deny_unknown_fields)]
pub enum OriginAt {
    /// A point of the stock's box, in the WCS axes.
    Stock { x: BoxSide, y: BoxSide, z: BoxSide },
    /// A point of the part bodies' exact box, in the WCS axes.
    Model { x: BoxSide, y: BoxSide, z: BoxSide },
    /// A vertex, the centre of a round edge, or the end of a straight edge nearer `near` (the
    /// point the edge was clicked at, design coordinates): `"<body>::<name>"`.
    Point {
        geometry: String,
        #[serde(default)]
        near: Option<[f64; 3]>,
    },
    /// The design origin.
    Design,
    /// The point pinned by picks on the part, the stock or a fixture: CAM-model zero picks
    /// (`{"on": "part" | "stock" | "fixture" | "design_fixture" | "datum", ...}`), at most 8. The
    /// setup keeps them, so they can be checked again later.
    Picks {
        #[schemars(with = "Vec<Value>")]
        picks: Vec<Value>,
    },
}

/// Which side of a box along one WCS axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoxSide {
    Min,
    Mid,
    Max,
}

/// The shape of a stock made from sizes: a box, or a cylinder or tube along the WCS Z.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StockShape {
    #[default]
    Box,
    Cylinder,
    Tube,
}

/// Stock sized around the part bodies' exact bounds in the WCS (mm). The setup remembers the rule,
/// so `cam.setup.refit_stock` can size it again after the part changes.
#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct StockAround {
    /// `box` (the default), `cylinder` or `tube`, along the WCS Z.
    #[serde(default)]
    pub shape: StockShape,
    /// Added on each side: X and Y for a box, the radius for a cylinder or tube.
    #[serde(default)]
    pub side: f64,
    /// Added above the part (WCS +Z).
    #[serde(default)]
    pub top: f64,
    /// Added below the part (WCS -Z).
    #[serde(default)]
    pub bottom: f64,
    /// A tube's inner diameter; only for a tube, which needs it.
    #[serde(default)]
    pub inner_diameter: Option<f64>,
    /// Round each size (a round stock's diameter and length) up to a whole number of this; the
    /// extra goes evenly on the sides and below the part.
    #[serde(default)]
    pub round_to: Option<f64>,
    /// More stock on one side of a box, in X and Y: above 0 on the plus side, below 0 on the minus
    /// side. The part keeps `side` everywhere.
    #[serde(default)]
    pub extra: Option<[f64; 2]>,
    /// A dovetail blank's tenon on a box: `{"width", "height", "angle" (radians), "along": "x"|"y"}`
    /// (mm), its foot at the box's bottom. "Update Stock" keeps it. Left out (or null), `width` is
    /// 2/3 of the stock across the tenon, set once when the stock is made.
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub tenon: Option<Value>,
}

/// Stock of fixed sizes, centred on the part bodies in X and Y (or `off_center` from there) with
/// its top `top` above theirs (mm, WCS).
#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct StockFixed {
    /// `box` (the default), `cylinder` or `tube`, along the WCS Z.
    #[serde(default)]
    pub shape: StockShape,
    /// A box's X, Y and Z sizes.
    #[serde(default)]
    pub size: Option<[f64; 3]>,
    /// A cylinder's or tube's outer diameter.
    #[serde(default)]
    pub diameter: Option<f64>,
    /// A cylinder's or tube's length along Z.
    #[serde(default)]
    pub length: Option<f64>,
    /// A tube's inner diameter.
    #[serde(default)]
    pub inner_diameter: Option<f64>,
    /// How far the stock's top is above the part's top (may be 0).
    #[serde(default)]
    pub top: f64,
    /// How far the stock's middle is from the part's, in X and Y.
    #[serde(default)]
    pub off_center: Option<[f64; 2]>,
    /// A dovetail blank's tenon on a box (see `stock_around`).
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub tenon: Option<Value>,
}

/// Make a setup: one clamping of the part.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SetupCreateParams {
    /// The setup's name. Without it: `OP<n>` when `op_number` is given, else `Setup <n>`.
    #[serde(default)]
    pub name: Option<String>,
    /// The shop's op number for this setup (the `n` of `OP<n>`), so setup sheets and ProShop line up.
    #[serde(default)]
    pub op_number: Option<u32>,
    /// The id of a machine in the program's machine list, or of one of the shop's (copied into the
    /// program). Left out: the last setup's machine, else the program's first, else the shop's
    /// first. An empty string: no machine.
    #[serde(default)]
    pub machine: Option<String>,
    /// The work material: the id of a material in the shop's materials file.
    #[serde(default)]
    pub material: Option<String>,
    /// The material as the job states it (ProShop's Material and Grade), for the setup sheet.
    #[serde(default)]
    pub material_text: Option<String>,
    /// The work coordinate system; the design origin and G54 when left out.
    #[serde(default)]
    pub wcs: Option<WcsParams>,
    /// The bodies to cut, by name. Without it: every visible body that is not a fixture.
    #[serde(default)]
    pub part_bodies: Option<Vec<String>>,
    /// Fixture bodies (vise jaws, plates), by name, for collision checks.
    #[serde(default)]
    pub fixture_bodies: Option<Vec<String>>,
    /// The stock, in the CAM model's form: `{"kind": "box", "min": [x,y,z], "max": [x,y,z]}`
    /// (WCS, mm; a dovetail blank adds `"tenon": {"width", "height", "angle" (radians), "along":
    /// "x"|"y"}`), `{"kind": "cylinder", "center", "radius", "z_min", "z_max"}`,
    /// `{"kind": "tube", "center", "outer_radius", "inner_radius", "z_min", "z_max"}`,
    /// `{"kind": "body", "body", "also": [...]}` (a design body, such as a casting, and any more
    /// bodies that make up the stock with it) or
    /// `{"kind": "from_setup", "setup"}`. Give one of `stock`, `stock_around` and `stock_fixed`.
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub stock: Option<Value>,
    /// Stock sized around the part bodies: a box, cylinder or tube grown by these amounts (mm).
    /// Without `stock`, `stock_around` or `stock_fixed`: a box around the part bodies.
    #[serde(default)]
    pub stock_around: Option<StockAround>,
    /// Stock of fixed sizes placed on the part bodies.
    #[serde(default)]
    pub stock_fixed: Option<StockFixed>,
    /// Fixtures from a fixture library and how each is set up, in the CAM model's form
    /// (`[{def, config, at?}]`, see `cam.fixtures.library`). They are placed around the stock.
    #[serde(default)]
    #[schemars(with = "Option<Vec<Value>>")]
    pub workholding: Option<Vec<Value>>,
    /// Where the setup's work offset sits on the machine: `{"at": [x, y, z]}`, the register's
    /// machine X Y Z of the work zero in mm (rotaries at zero, Z at the spindle gauge line), as
    /// typed; `{"at": null}` clears it (not known). Left out: not known.
    #[serde(default)]
    pub offset_place: Option<OffsetPlaceParams>,
    /// How far the setup's toolpaths keep off its fixtures: `{"set": {"radial": mm, "axial": mm}}`.
    /// Left out or `{"set": null}`: the shop default, .100" (2.54 mm) both ways.
    #[serde(default)]
    pub fixture_avoid: Option<FixtureAvoidParams>,
    /// The other vises the same part is cut in, by their ids in `workholding`, each in its own work
    /// offset: the part is programmed once, and one program runs it in each. Each is set up as the
    /// vise holding the stock is; one that can't be is left out and named. `[]`: only that one.
    #[serde(default)]
    pub run_on: Option<Vec<String>>,
    /// The order they are cut in: `by_tool` (each toolpath in every vise before the next, the
    /// default) or `by_part` (one part finished before the next).
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub run_order: Option<solidcraft_doc::manufacture::model::RunOrder>,
}

/// A model of an operation's own; `set: null` goes back to the setup's part.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct OwnModelParams {
    pub set: Option<OwnModelBodies>,
}

/// Bodies an operation machines besides, or in place of, the setup's part.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct OwnModelBodies {
    /// Solid bodies of the design, by name.
    pub bodies: Vec<String>,
    /// They stand in place of the setup's part. Left out: they are added to it.
    #[serde(default)]
    pub in_place: bool,
}

/// Fixture avoid distances, typed; `set: null` clears them (the setup's, then the shop default).
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FixtureAvoidParams {
    pub set: Option<FixtureAvoidDistances>,
}

/// How far toolpaths keep off fixtures, mm.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FixtureAvoidDistances {
    /// Sideways from the tool's side.
    pub radial: f64,
    /// Up and down from the tool's tip.
    pub axial: f64,
}

/// A setup's work offset place on the machine: typed (`at`), or worked out from where one of its
/// fixtures stands on the machine's table (`fixture` and `mount`).
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct OffsetPlaceParams {
    /// The register's machine X, Y and Z of the work zero, mm; `null` clears the place.
    #[serde(default)]
    pub at: Option<[f64; 3]>,
    /// The fixture that stands on the table, by its id in the setup. With `mount`, instead of `at`.
    #[serde(default)]
    pub fixture: Option<String>,
    /// The machine X, Y and Z of that fixture's mount, mm, with every rotary at zero.
    #[serde(default)]
    pub mount: Option<[f64; 3]>,
}

/// Change a setup. Only the fields given change.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SetupUpdateParams {
    /// The setup's id.
    pub setup: String,
    #[serde(default)]
    pub name: Option<String>,
    /// The shop's op number; 0 clears it.
    #[serde(default)]
    pub op_number: Option<u32>,
    /// A machine id; an empty string clears it.
    #[serde(default)]
    pub machine: Option<String>,
    /// The work material's id in the shop's materials file; an empty string clears it.
    #[serde(default)]
    pub material: Option<String>,
    /// The material as the job states it; an empty string clears it.
    #[serde(default)]
    pub material_text: Option<String>,
    /// The folder holding the shop's speeds and feeds (`shop-feeds.json`). Given, a changed
    /// material or machine fills afresh every value the table filled in this setup's operations.
    #[serde(default)]
    pub feeds_folder: Option<String>,
    /// `feeds_folder` can't be reached now: don't look in it. A changed material then fills from the
    /// tool's own speeds or the built-in ones, marked so; a changed machine alone changes none.
    #[serde(default)]
    pub feeds_folder_away: bool,
    /// Fill from `feeds_folder` as it was last read, without looking whether its files changed: for
    /// a form that keeps it read beside its window. Not read yet, it is read now.
    #[serde(default)]
    pub feeds_folder_as_read: bool,
    /// The work coordinate system; fields left out keep their value.
    #[serde(default)]
    pub wcs: Option<WcsParams>,
    #[serde(default)]
    pub part_bodies: Option<Vec<String>>,
    #[serde(default)]
    pub fixture_bodies: Option<Vec<String>>,
    /// The stock, in the CAM model's form (see `cam.setup.create`).
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub stock: Option<Value>,
    /// Remake the stock around the part bodies (see `cam.setup.create`).
    #[serde(default)]
    pub stock_around: Option<StockAround>,
    /// Make the stock of fixed sizes, placed on the part bodies.
    #[serde(default)]
    pub stock_fixed: Option<StockFixed>,
    /// The setup's workholding, whole (see `cam.setup.create`); `[]` clears it.
    #[serde(default)]
    #[schemars(with = "Option<Vec<Value>>")]
    pub workholding: Option<Vec<Value>>,
    /// Where the setup's work offset sits on the machine: `{"at": [x, y, z]}`, the register's
    /// machine X Y Z of the work zero in mm (rotaries at zero, Z at the spindle gauge line), as
    /// typed; `{"at": null}` clears it (not known). Left out: kept (a zero move carries it).
    #[serde(default)]
    pub offset_place: Option<OffsetPlaceParams>,
    /// How far the setup's toolpaths keep off its fixtures (see `cam.setup.create`); `{"set":
    /// null}` goes back to the shop default. Left out: kept.
    #[serde(default)]
    pub fixture_avoid: Option<FixtureAvoidParams>,
    /// The other vises the same part is cut in, by their ids in `workholding`, each in its own work
    /// offset: the part is programmed once, and one program runs it in each. Each is set up as the
    /// vise holding the stock is; one that can't be is left out and named. `[]`: only that one.
    /// Left out: kept.
    #[serde(default)]
    pub run_on: Option<Vec<String>>,
    /// The order they are cut in: `by_tool` (each toolpath in every vise before the next, the
    /// default) or `by_part` (one part finished before the next). Left out:
    /// kept.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub run_order: Option<solidcraft_doc::manufacture::model::RunOrder>,
}

/// Name one setup.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SetupRef {
    /// The setup's id.
    pub setup: String,
}

/// Math typed for one of a toolpath's numbers.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FieldFormulaParam {
    /// Which number: `top`, `bottom`, `clearance`, `retract`, `stepdown`, `stepover`, `radial_stock`,
    /// `axial_stock`, `optimal_load`, ... (`FIELDS` in cam-model's `formula`).
    pub field: String,
    /// The math, such as `-flute + .02`: the toolpath's own tool's sizes and the design's parameters.
    pub text: String,
    /// The length unit a bare number in `text` is in. Left out: the design's.
    #[serde(default)]
    pub unit: Option<String>,
}

/// Programs a setup's op for another machine too.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct CopyForMachineParams {
    /// The setup's id.
    pub setup: String,
    /// The other machine's id: one of the program's or the shop's.
    pub machine: String,
    /// The folder holding the shop's speeds and feeds: what it filled is filled afresh for the
    /// other machine. Typed values stay.
    #[serde(default)]
    pub feeds_folder: Option<String>,
    /// `feeds_folder` can't be reached now: don't look in it.
    #[serde(default)]
    pub feeds_folder_away: bool,
    /// Fill from `feeds_folder` as it was last read.
    #[serde(default)]
    pub feeds_folder_as_read: bool,
}

/// Two versions of one op, for two machines.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct VersionsDifferParams {
    /// The setup's id.
    pub setup: String,
    /// The id of the same op's setup for another machine.
    pub with: String,
}

/// Brings what was changed on one version of an op over to another.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct BringOverParams {
    /// The id of the setup the changes are in.
    pub from: String,
    /// The id of the setup they go to: the same op for another machine.
    pub to: String,
    /// Toolpaths of `from` whose cut is brought: geometry, depths, steps and hand edits. One that
    /// `to` doesn't have comes over whole.
    #[serde(default)]
    pub cuts: Vec<String>,
    /// Toolpaths of `from` whose tool, speeds, feeds and coolant are brought.
    #[serde(default)]
    pub feeds: Vec<String>,
    /// Toolpaths of `to` that `from` doesn't have, to be taken out.
    #[serde(default)]
    pub remove: Vec<String>,
}

/// Name one fixture of one setup.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SetupFixtureRef {
    /// The setup's id.
    pub setup: String,
    /// Which of its fixtures: the use's id, or the library fixture's where the use has none.
    pub fixture: String,
}

/// The result of `cam.setup.fixture_in_design`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct SetupFixtureInDesign {
    pub setup: String,
    /// The fixture's component, now the active one.
    pub component: u64,
}

/// Every hole of some diameters, but for those taken out by hand.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SameSizeParam {
    /// The diameters, mm. Empty: only what was picked.
    pub sizes: Vec<f64>,
    /// Holes of those diameters left out, as picks are named.
    #[serde(default)]
    pub left_out: Vec<String>,
}

/// Add an operation to a setup.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct OperationCreateParams {
    /// The setup's id.
    pub setup: String,
    /// The operation's name; the strategy's name and a number when left out.
    #[serde(default)]
    pub name: Option<String>,
    /// The id of a tool in the program's tool list (`cam.tools.add`). Left out (or empty) for a
    /// Manual NC entry, which has no tool; every other operation needs one.
    #[serde(default)]
    pub tool: String,
    /// Which of the tool's presets gives the speeds and feeds (index); the first when left out.
    #[serde(default)]
    pub preset: Option<usize>,
    /// Spindle speed, rpm; the preset's when left out. Giving any speed, feed or coolant makes
    /// the operation's own values count instead of the preset's (the others copied from it).
    #[serde(default)]
    pub spindle_rpm: Option<f64>,
    /// Cutting feed, mm/min; the preset's when left out.
    #[serde(default)]
    pub cutting_feed: Option<f64>,
    /// Plunge feed, mm/min; the preset's when left out.
    #[serde(default)]
    pub plunge_feed: Option<f64>,
    /// Coolant: off, flood, mist, through_tool, air or air_through_tool; the preset's when left out.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub coolant: Option<Value>,
    /// Cutter compensation: computer (the path allows for the tool, no G41/G42), wear (G41/G42,
    /// D holds the difference from the tool's size), inverse_wear, or control (G41/G42 on the
    /// part's edge, D holds the tool's size). Computer when left out.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub compensation: Option<Value>,
    /// What to cut, in the CAM model's form, for example
    /// `{"kind": "three_axis", "strategy": "face", "passes": {...}}`.
    #[schemars(with = "Value")]
    pub kind: Value,
    /// Insert before this operation of the same setup; at the end when left out.
    #[serde(default)]
    pub before: Option<String>,
    /// How far this operation keeps off the setup's fixtures: `{"set": {"radial": mm, "axial":
    /// mm}}`. Left out: the setup's distances.
    #[serde(default)]
    pub fixture_avoid: Option<FixtureAvoidParams>,
    /// Fixtures (their names in the setup) this operation does not keep off; a yellow note says so.
    #[serde(default)]
    pub fixtures_ignored: Vec<String>,
    /// The bodies this operation machines: `{"set": {"bodies": [...], "in_place": false}}`. Left
    /// out: the setup's part.
    #[serde(default)]
    pub model: Option<OwnModelParams>,
    /// 2D and 3D Adaptive: cuts lighter than the side load asked run up to 1.5 times the cutting
    /// feed. Left out: on. `false`: nothing cuts faster than the cutting feed.
    #[serde(default)]
    pub speed_up_light_cuts: Option<bool>,
    /// 2D and 3D Adaptive: `true` cuts the open passes climb and conventional in turn, so the tool
    /// goes back less; a pass along a wall still climbs. Left out: off.
    #[serde(default)]
    pub both_ways: Option<bool>,
    /// 2D and 3D Adaptive: the feed when not cutting, mm/min, for the moves between cuts over floor
    /// already cut. Left out or 0: worked out from the cutting feed, three times it and at most
    /// 5080.
    #[serde(default)]
    pub free_feed: Option<f64>,
    /// What the person at the machine should know about this toolpath, such as "check the bore
    /// here": over its moves in the program and on the setup sheet, at most 300 characters. Left
    /// out: none.
    #[serde(default)]
    pub note: Option<String>,
    /// The math typed for the numbers in `kind`, each kept beside its number, which then follows the
    /// tool and the design's parameters.
    #[serde(default)]
    pub formulas: Vec<FieldFormulaParam>,
    /// The numbers in `kind` that the window worked out and nobody typed, by the names of `formulas`
    /// and `rough_passes`: they follow the tool, the stock and the picks.
    #[serde(default)]
    pub auto: Vec<String>,
    /// The holes are every one of these diameters: the window adds those the picks in `kind` miss
    /// whenever the toolpath is opened. It changes no cut by itself.
    #[serde(default)]
    pub same_size: Option<SameSizeParam>,
    /// The folder holding the shop's speeds and feeds (`shop-feeds.json`). Given, the speeds and
    /// feeds this call leaves out are filled in from it, never left blank; a named `preset` wins.
    #[serde(default)]
    pub feeds_folder: Option<String>,
    /// `feeds_folder` can't be reached now: don't look in it, fill from the tool's own speeds or the
    /// built-in ones, marked so.
    #[serde(default)]
    pub feeds_folder_away: bool,
    /// Fill from `feeds_folder` as it was last read, without looking whether its files changed: for
    /// a form that saves the values it shows. Not read yet, it is read now.
    #[serde(default)]
    pub feeds_folder_as_read: bool,
    /// With `feeds_folder`: values given in this call that nobody typed (a form's own starting
    /// steps), so the table may fill them too.
    #[serde(default)]
    pub fill: Vec<FillField>,
    /// Toolpaths before this one in its setup, each with the stock (mm) it now leaves on its walls,
    /// on its floors, for this one to finish. Saved with this one, or not at all.
    #[serde(default)]
    pub leave_on: Vec<LeaveOn>,
}

/// A value the shop's speeds-and-feeds table fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FillField {
    SpindleRpm,
    CuttingFeed,
    PlungeFeed,
    Stepover,
    Stepdown,
}

/// Change an operation. Only the fields given change.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct OperationUpdateParams {
    /// The operation's id.
    pub operation: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub preset: Option<usize>,
    #[serde(default)]
    pub spindle_rpm: Option<f64>,
    #[serde(default)]
    pub cutting_feed: Option<f64>,
    #[serde(default)]
    pub plunge_feed: Option<f64>,
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub coolant: Option<Value>,
    /// Cutter compensation: computer, wear, inverse_wear or control. Left out: kept.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub compensation: Option<Value>,
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub kind: Option<Value>,
    /// Suppressed operations stay in the program but make no toolpath and are not posted.
    #[serde(default)]
    pub suppressed: Option<bool>,
    /// With `suppressed` alone: more operations suppressed or not in the same step (one undo).
    #[serde(default)]
    pub also: Vec<String>,
    /// For an operation rebuilt from an imported job: lines of what did not carry over that the
    /// programmer has dealt with, each exactly as the operation holds it. They are taken off, so
    /// their red findings go. Only lines it holds can be taken off; none can be added.
    #[serde(default)]
    pub clear_import_gaps: Vec<String>,
    /// A person opened this pasted operation and saved it: what the paste left to look at is settled.
    #[serde(default)]
    pub looked_at: bool,
    /// How far this operation keeps off the setup's fixtures; `{"set": null}` follows the setup
    /// again. Left out: kept.
    #[serde(default)]
    pub fixture_avoid: Option<FixtureAvoidParams>,
    /// The fixtures this operation does not keep off, whole; `[]` clears. Left out: kept.
    #[serde(default)]
    pub fixtures_ignored: Option<Vec<String>>,
    /// The bodies this operation machines (see `cam.operation.create`); `{"set": null}` goes back to
    /// the setup's part. Left out: kept.
    #[serde(default)]
    pub model: Option<OwnModelParams>,
    /// 2D and 3D Adaptive: whether cuts lighter than the side load asked run up to 1.5 times the
    /// cutting feed. Left out: kept.
    #[serde(default)]
    pub speed_up_light_cuts: Option<bool>,
    /// 2D and 3D Adaptive: whether the open passes are cut climb and conventional in turn. Left out:
    /// kept.
    #[serde(default)]
    pub both_ways: Option<bool>,
    /// 2D and 3D Adaptive: the feed when not cutting, mm/min; 0 works it out from the cutting feed
    /// again. Left out: kept.
    #[serde(default)]
    pub free_feed: Option<f64>,
    /// What the person at the machine should know about this toolpath: over its moves in the
    /// program and on the setup sheet, at most 300 characters; `""` takes it off. No move changes.
    /// Left out: kept.
    #[serde(default)]
    pub note: Option<String>,
    /// The math typed for the numbers in `kind`, all of it: one left out is dropped. Left out
    /// altogether: kept where it still makes its number.
    #[serde(default)]
    pub formulas: Option<Vec<FieldFormulaParam>>,
    /// The numbers in `kind` that nobody typed (see `cam.operation.create`), all of them. Left out:
    /// those kept that this doesn't change.
    #[serde(default)]
    pub auto: Option<Vec<String>>,
    /// The holes are every one of these diameters (see `cam.operation.create`). No sizes: only what
    /// is picked. Left out: kept.
    #[serde(default)]
    pub same_size: Option<SameSizeParam>,
    /// The folder holding the shop's speeds and feeds (`shop-feeds.json`). Given, a changed tool or
    /// kind of cut fills afresh every value that was filled before; typed values stay.
    #[serde(default)]
    pub feeds_folder: Option<String>,
    /// `feeds_folder` can't be reached now: don't look in it, fill from the tool's own speeds or the
    /// built-in ones, marked so.
    #[serde(default)]
    pub feeds_folder_away: bool,
    /// Fill from `feeds_folder` as it was last read, without looking whether its files changed: for
    /// a form that saves the values it shows. Not read yet, it is read now.
    #[serde(default)]
    pub feeds_folder_as_read: bool,
    /// With `feeds_folder`: values to take from the shop's table again, typed or not.
    #[serde(default)]
    pub fill: Vec<FillField>,
    /// Toolpaths before this one in its setup, each with the stock (mm) it now leaves on its walls,
    /// on its floors, for this one to finish. Saved with this one, or not at all.
    #[serde(default)]
    pub leave_on: Vec<LeaveOn>,
}

/// Stock an earlier contour or pocket is to leave.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct LeaveOn {
    /// The earlier operation's id.
    pub operation: String,
    /// What it leaves on its walls (mm). Left out: kept.
    #[serde(default)]
    pub walls: Option<f64>,
    /// What it leaves on its floors (mm). Left out: kept.
    #[serde(default)]
    pub floors: Option<f64>,
}

/// Delete an operation, or several in one step.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct OperationDeleteParams {
    /// The operation's id.
    pub operation: String,
    /// More operations deleted with it in the same step (one undo), from any setup.
    #[serde(default)]
    pub also: Vec<String>,
}

/// Copy an operation, with everything set on it, to right after it.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct OperationDuplicateParams {
    /// The operation's id.
    pub operation: String,
}

/// Move an operation within its setup or to another setup.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct OperationMoveParams {
    /// The operation's id.
    pub operation: String,
    /// The setup to move it to; its own when left out.
    #[serde(default)]
    pub setup: Option<String>,
    /// Put it before this operation; at the end of the setup when left out.
    #[serde(default)]
    pub before: Option<String>,
    /// More operations moved with it in the same step (one undo), from any setup. All of them
    /// land together, in the program's order.
    #[serde(default)]
    pub also: Vec<String>,
}

/// Add tools to the program, or replace tools with the same id.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ToolsAddParams {
    /// Tools in the CAM model's form, for example a `ToolLibrary`'s `tools`.
    #[schemars(with = "Vec<Value>")]
    pub tools: Vec<Value>,
}

/// Read a tool library file in the CAM model's JSON (`{name, source, tools}`) into the program.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ToolsImportParams {
    /// The file's path.
    pub path: String,
}

/// Remove a tool no operation uses.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ToolRef {
    /// The tool's id.
    pub tool: String,
}

/// Read the program (takes nothing).
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ProgramParams {}

/// The result of `cam.setup.create` and `cam.setup.update`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct SetupId {
    pub setup: String,
    /// Said when the call changed the setup's work offset to follow the fixture holding the stock
    /// ("work offset changed from G57 to G55: kurt-2 holds the stock"); left out otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_changed: Option<String>,
    /// The fixtures picked that aren't in the design yet, because the library couldn't be read;
    /// `cam.setup.fixture_in_design` brings one in later.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_in_design: Vec<String>,
}

/// The result of `cam.setup.next_part`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct NextPart {
    /// The new setup's id.
    pub setup: String,
    pub name: String,
    /// The id of the setup it follows and takes its stock from.
    pub after: String,
    /// That setup's new name, when its part number was put in (a second "OP50" is "OP50-2").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renamed: Option<String>,
    /// The fixtures whose plate or soft jaws were changed by hand in the design: the new setup has
    /// them as they were made, without those changes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub without_hand_changes: Vec<String>,
}

/// The result of `cam.setup.copy_for_machine`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MachineCopy {
    /// The new setup's id.
    pub setup: String,
    pub name: String,
    /// The id that ties the versions of the op together: the first one's.
    pub copy_of: String,
    /// The operations whose speeds and feeds were filled afresh for the other machine.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub feeds_filled: Vec<String>,
    /// As [`NextPart::without_hand_changes`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub without_hand_changes: Vec<String>,
}

/// One toolpath that two versions of an op don't have alike.
#[derive(Debug, Serialize, JsonSchema)]
pub struct VersionDifference {
    /// Its id in the setup asked about; left out when only the other one has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    /// Its id in the other one; left out when only the setup asked about has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with: Option<String>,
    pub name: String,
    /// What it cuts, or how, differs.
    pub cut: bool,
    /// Its tool, speeds, feeds or coolant differ.
    pub feeds: bool,
}

/// The result of `cam.setup.versions_differ`: empty when both cut the same way.
#[derive(Debug, Serialize, JsonSchema)]
pub struct VersionsDiffer {
    pub toolpaths: Vec<VersionDifference>,
}

/// The result of `cam.setup.bring_over`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct BroughtOver {
    /// The setup the changes went to.
    pub setup: String,
    /// Its toolpaths that changed or are new: generated and posted again before they are right.
    pub changed: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<String>,
}

/// The result of `cam.setup.update`: the setup, and the later setups whose zero was taken from
/// this one's and followed it (George, 2026-12-21: "i would like it to follow").
#[derive(Debug, Serialize, JsonSchema)]
pub struct SetupUpdated {
    pub setup: String,
    /// As [`SetupId::offset_changed`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_changed: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub followed: Vec<FollowedZero>,
    /// The operations whose speeds and feeds were filled afresh for the changed material.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub feeds_filled: Vec<String>,
    /// The operations that kept the old material's speeds and feeds, because the new ones did not
    /// fit the operation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub feeds_kept: Vec<String>,
    /// As [`SetupId::not_in_design`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_in_design: Vec<String>,
}

/// A setup whose zero followed an earlier setup's zero it was taken from.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FollowedZero {
    pub setup: String,
    /// How far its zero moved, mm (0 when it could not follow).
    pub by: f64,
    /// Why it could not follow, in words; its zero then stayed where it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// The result of the operation commands that make or change one.
#[derive(Debug, Serialize, JsonSchema)]
pub struct OperationId {
    pub operation: String,
}

/// Copy operations, with their tools, as text.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct OperationCopyParams {
    /// The operations' ids, in any order: they are copied in the program's.
    pub operations: Vec<String>,
}

/// The result of `cam.operation.copy`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct OperationsCopied {
    /// The text `cam.operation.paste` takes.
    pub text: String,
    /// How many operations it holds.
    pub count: usize,
}

/// Paste copied operations into a setup.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct OperationPasteParams {
    /// What `cam.operation.copy` gave.
    pub text: String,
    /// The setup's id.
    pub setup: String,
    /// The id of the operation of that setup they go under; the end by default.
    #[serde(default)]
    pub after: Option<String>,
    /// The id of the one they go over instead.
    #[serde(default)]
    pub before: Option<String>,
    /// Copied in another design: where its picks are in this one, when that was looked for before.
    /// Left out, it is looked for now.
    #[serde(default)]
    pub found: Option<PicksFound>,
}

/// Where the picks of toolpaths copied in another design are in this one.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct PicksFound {
    /// The design's revision that was looked at: at any other they are looked for again.
    pub revision: u64,
    /// By the pick's name there, its name here; null: not on this part.
    pub picks: std::collections::BTreeMap<String, Option<String>>,
}

/// The result of `cam.operation.paste`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct OperationsPasted {
    /// The new operations' ids, in the program's order.
    pub operations: Vec<String>,
    /// What is worth knowing about them, a line each. What has to be looked at is not here but red
    /// on each toolpath.
    pub notes: Vec<String>,
}

/// The result of `cam.operation.move`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct OperationMoved {
    pub operation: String,
    /// What is worth knowing after a move to a setup turned another way, a line each.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// The result of `cam.setup.delete`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct SetupDeleted {
    pub deleted: String,
    /// The same op's setup for another machine, which the setups that took their stock or zero from
    /// the deleted one take it from now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now_from: Option<String>,
}

/// The result of a delete: the id that was removed.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Deleted {
    pub deleted: String,
}

/// The result of `cam.tools.add`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ToolsAdded {
    /// Tools added.
    pub added: usize,
    /// Tools replaced (same id).
    pub replaced: usize,
}

/// The result of `cam.program`: the whole program in the CAM model's form.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Program {
    /// `{model_version, tools, machines, setups}`.
    #[schemars(with = "Value")]
    pub program: Value,
}
