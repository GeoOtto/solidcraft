//! SolidCraft CAM: the setup sheet data file.
//!
//! `cam.post` writes, beside the program, one JSON file per post that says what the operator
//! needs at the machine: the job, each setup with its op number, work offset, stock and Z range,
//! the tools with their offsets, sizes and stick-out, the operations in order, and the times and
//! distances. A shop's own tooling turns it into the sheet it files (Millennium Mold & Tool's
//! ProShop helper does this); SolidCraft draws no sheet layout of its own here.
//!
//! The format is ours, versioned by [`SHEET_FORMAT`] and [`SHEET_VERSION`], and described for
//! readers outside Rust in `crates/cam-sheet/SCHEMA.md`. It copies no other CAM product's setup
//! sheet data or layout (AGENTS.md ground rules).
//!
//! Units in the file are fixed, whatever the design shows: millimetres, degrees, seconds,
//! mm/min and rpm. `display_units` says which the shop's sheet should print in.
#![forbid(unsafe_code)]

pub mod features;
pub mod filing;
pub mod job;
pub mod job_file;
pub mod motion;
pub mod naming;
pub mod open;
pub mod part_stock;
pub mod pictures;
pub mod place;
pub mod tries;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use solidcraft_cam_model::{
    Compensation, Coolant, Finding, FindingKind, FixtureUse, JawMix, JointMiss, LEAST_GRIP, Level, Machine, Move, MoveKind, NcTime, NotTimed, Operation,
    OperationKind, ProbeAxis, ProbeCycle, ProbeKind, Setup, SetupFinding, SoftJawNote, Stock, Strategy, Tool, ToolKind, Toolpath, Vec3, WorkOffset,
};
use solidcraft_math::prelude::*;

pub use job::{JobContext, PlannedMachine, PlannedOp, op_folder, take_job_args};
pub use motion::Motion;

/// The `format` every sheet file carries, so a reader can tell it from any other JSON.
pub const SHEET_FORMAT: &str = "solidcraft-setup-sheet";
/// The sheet format's version. A reader refuses a newer one; a field added without breaking old
/// readers does not bump it.
pub const SHEET_VERSION: u32 = 1;
/// The ending of a sheet file's name.
pub const SHEET_FILE_SUFFIX: &str = ".sheet.json";

/// Which units the shop's sheet should print. The file's own numbers are always millimetres.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DisplayUnits {
    #[default]
    #[serde(rename = "mm")]
    Millimetres,
    #[serde(rename = "in")]
    Inches,
}

/// How a length is written in the sheet's words: the first unit, and with `dual` the other one
/// after it in brackets, as a shop print does: `0.4724" [12.000 mm]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SheetUnits {
    pub first: DisplayUnits,
    pub dual: bool,
}

impl From<DisplayUnits> for SheetUnits {
    /// One unit alone.
    fn from(first: DisplayUnits) -> Self {
        Self { first, dual: false }
    }
}

impl SheetUnits {
    /// What `one` writes in the first unit, with the other unit's after it when `dual`.
    pub fn write(self, one: impl Fn(DisplayUnits) -> String) -> String {
        let first = one(self.first);
        if !self.dual {
            return first;
        }
        let other = match self.first {
            DisplayUnits::Millimetres => DisplayUnits::Inches,
            DisplayUnits::Inches => DisplayUnits::Millimetres,
        };
        format!("{first} [{}]", one(other))
    }

    /// `text` with the first unit's lengths alone, each length [`SheetUnits::write`] put after one
    /// in brackets left out: the screen's lines, where the sheet's have both. Any other bracket
    /// (a name's) stays.
    #[must_use]
    pub fn first_alone(self, text: &str) -> String {
        if !self.dual {
            return text.to_string();
        }
        let other: &[&str] = match self.first {
            DisplayUnits::Inches => &["mm", "cm³", "mm³"],
            DisplayUnits::Millimetres => &["\"", "in", "in³"],
        };
        let is_other = |inner: &str| other.iter().any(|u| inner.strip_suffix(u).is_some_and(|n| n.trim_end().parse::<f64>().is_ok()));
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some((before, after)) = rest.split_once(" [") {
            out.push_str(before);
            rest = match after.split_once(']') {
                Some((inner, tail)) if is_other(inner) => tail,
                _ => {
                    out.push_str(" [");
                    after
                }
            };
        }
        out.push_str(rest);
        out
    }
}

fn dual_by_default() -> bool {
    true
}

/// One setup sheet file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetupSheet {
    /// Always [`SHEET_FORMAT`].
    pub format: String,
    /// [`SHEET_VERSION`] when written.
    pub version: u32,
    /// What wrote it, such as `SolidCraft 0.9.0`.
    pub generator: String,
    pub display_units: DisplayUnits,
    /// Print each dimension in both units, `display_units` first (George: always, unless the
    /// Preferences switch is off). True in a file written before this field.
    #[serde(default = "dual_by_default")]
    pub dual_units: bool,
    #[serde(default)]
    pub job: JobContext,
    /// When the sheet was written, ISO 8601 in UTC (`2026-12-05T16:00:00Z`), as the caller gives
    /// it; this crate reads no clock.
    #[serde(default)]
    pub created: Option<String>,
    /// The design file's name (no folder), when it has been saved.
    pub design: Option<String>,
    pub program: Option<Program>,
    pub setups: Vec<SheetSetup>,
    /// Things the reader should show the programmer: an operation with no toolpath, a tool that
    /// is not in the library, a time that could not be worked out.
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// The posted program this sheet belongs to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Program {
    /// The program number (Haas `O` number), when the post gave one.
    pub number: Option<u32>,
    /// The program file's name (no folder). It is in the folder above the sheet's (the `OP<n>`
    /// folder): the sheet and its pictures sit in [`naming::SHEET_SUBFOLDER`] beside the program.
    pub file: Option<String>,
    /// The post that wrote it, such as `haas-ngc`.
    pub post: Option<String>,
    /// The program's comment (the text the post puts after the O number).
    #[serde(default)]
    pub comment: Option<String>,
    /// The try's mark (`R2`) while the program is being proven; left out on every other program.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub try_mark: Option<String>,
}

/// An axis-aligned box in a setup's WCS, mm.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoxWcs {
    pub min: Vec3,
    pub max: Vec3,
}

/// The part as the sheet needs it to describe the zero: its box, its flat faces and its round
/// features, all in the setup's WCS. Measured by the caller on the exact model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PartGeometry {
    pub bounds: Option<BoxWcs>,
    #[serde(default)]
    pub flats: Vec<Flat>,
    #[serde(default)]
    pub rounds: Vec<Round>,
}

/// A flat face: a point on it and its outward unit normal.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Flat {
    pub point: Vec3,
    pub normal: Vec3,
}

/// A cylindrical feature (a bore or a boss): a point on its axis, the unit axis and its diameter.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Round {
    pub center: Vec3,
    pub axis: Vec3,
    pub diameter: f64,
    /// True for a hole, false for a boss.
    pub internal: bool,
}

/// A fixture body (vise, riser, plate): its name, box and the heights of its faces that point up
/// the WCS Z, so a sheet can say what the part sits on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FixtureGeometry {
    pub name: String,
    pub bounds: BoxWcs,
    #[serde(default)]
    pub top_faces: Vec<f64>,
}

/// One fixture of the setup's workholding as the machinist fits it: which jaws go on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetFixture {
    /// Its id in the setup.
    pub id: String,
    /// The library's name for it ("6 in Kurt").
    pub name: String,
    /// The jaw set fitted ("gripper", "dovetail", "soft"), whether the setup names it or it was
    /// picked for the stock; `None` for the plain jaws.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jaws: Option<String>,
    /// The work offset its parts run in, as the control reads it ("G55", "G154 P3"), when the
    /// setup gives it one (three vises on one table, one offset each).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<String>,
    /// The fixture's record page in ProShop (the library's `proshop` link, `https://` only), so
    /// the sheet can open it; `None` when the library entry has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proshop: Option<String>,
}

/// What the time worked out from the toolpaths alone does not count (before a program is posted).
const TOOLPATH_TIME_LEAVES_OUT: [&str; 6] = [
    "speeding up and slowing down",
    "tool changes and spindle starts",
    "moves between home and the part",
    "table turns",
    "probing cycles and engraved text",
    "program stops",
];

/// What a caller adds to a setup that only the model or the screen knows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SetupExtras {
    pub picture: Option<String>,
    pub plan_picture: Option<String>,
    /// The stock's box when the stock is a body or an earlier setup's result.
    pub stock_box: Option<BoxWcs>,
    pub part: Option<PartGeometry>,
    pub fixtures: Vec<FixtureGeometry>,
    /// The workholding placed, with the jaws each fixture takes (the caller places it).
    pub workholding: Vec<SheetFixture>,
    /// What placing the workholding found that the machinist must know before loading (jaws
    /// picked for the stock, jaws wanted but missing); shown with the setup's own findings.
    pub placement_findings: Vec<SetupFinding>,
    /// The posted program's time on the machine, when one was posted and could be read back.
    pub program_time: Option<NcTime>,
}

/// One setup (one clamping of the part).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetSetup {
    pub id: String,
    pub name: String,
    /// This setup's place among all the design's setups, from 0. The first setup's zero is
    /// described against the stock, later ones against the part.
    #[serde(default)]
    pub index: u32,
    #[serde(default)]
    pub first: bool,
    /// The shop's op number: the setup's own, else the `OP<n>` in its name.
    pub op_number: Option<u32>,
    /// The machine's name, when the setup names one in the document.
    pub machine: Option<String>,
    /// The work offset register.
    pub work_offset: WorkOffset,
    /// How the register reads on the sheet: `G54` to `G59`, or `G154 P1` to `G154 P99` for an
    /// extended one; `None` for a register no control has.
    pub work_offset_code: Option<String>,
    pub stock: Stock,
    /// The stock's size along the WCS X, Y and Z, mm.
    pub stock_size: Option<[f64; 3]>,
    /// The stock's bounding box in this setup's WCS, for every kind of stock: worked out for a
    /// box or cylinder (their coordinates are WCS already), given by the caller for a body or what
    /// an earlier setup left.
    #[serde(default)]
    pub stock_box: Option<BoxWcs>,
    /// The part and the fixtures, in this setup's WCS, when the caller measured them.
    #[serde(default)]
    pub part: Option<PartGeometry>,
    #[serde(default)]
    pub fixtures: Vec<FixtureGeometry>,
    /// The workholding in the setup's order, each with the jaws it takes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workholding: Vec<SheetFixture>,
    /// Lowest and highest tool tip, mm, in this setup's WCS.
    pub min_z: Option<f64>,
    pub max_z: Option<f64>,
    /// In every vise the setup is cut in, as the times are; so are the operations' and the tools' own.
    pub cutting_distance: f64,
    pub rapid_distance: f64,
    /// Time at the programmed feeds, s.
    pub feed_time: f64,
    /// Time at rapid, s, from the machine's rapid rate; `None` when no machine is known.
    pub rapid_time: Option<f64>,
    /// The posted program's time on the machine (`program_time`) when there is one, else
    /// `feed_time + rapid_time`, `None` without a rapid time. Never the whole time: what it does
    /// not count is in `cycle_time_leaves_out`, to be shown with it.
    pub cycle_time: Option<f64>,
    /// What `cycle_time` does not count, in plain words. Never empty.
    #[serde(default)]
    pub cycle_time_leaves_out: Vec<String>,
    /// The posted program's time by operation and by what the machine is doing. Left out before
    /// a program is posted, or for a control whose programs are not read back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program_time: Option<NcTime>,
    pub tool_changes: u32,
    /// A picture of the setup written beside this file (a file name, no folder), when there is one.
    pub picture: Option<String>,
    /// A second picture straight down the WCS Z (plan view), when there is one.
    #[serde(default)]
    pub plan_picture: Option<String>,
    /// The tools in the order they are first used.
    pub tools: Vec<SheetTool>,
    /// The operations in machining order (suppressed ones left out).
    pub operations: Vec<SheetOperation>,
    /// What the person at the machine should know about how the setup itself was made (a
    /// fixture the library did not have, a grip too shallow), from `Setup.findings`. `at` is
    /// always `None`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<SheetFinding>,
    /// Steps done by hand off the machine before this setup is loaded, in order (saw cuts made
    /// after the earlier setup this one takes its stock from), worded for the machinist.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before_loading: Vec<String>,
}

/// One tool, as used in one setup.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetTool {
    pub id: String,
    pub number: u32,
    pub length_offset: u32,
    pub diameter_offset: u32,
    pub kind: ToolKind,
    pub description: String,
    pub vendor: Option<String>,
    pub product_id: Option<String>,
    pub diameter: Option<f64>,
    pub corner_radius: Option<f64>,
    /// Included tip angle, degrees.
    pub tip_angle: Option<f64>,
    pub flutes: u32,
    pub flute_length: Option<f64>,
    /// Stick-out from the holder face, mm.
    pub stick_out: Option<f64>,
    pub overall_length: Option<f64>,
    pub holder: Option<String>,
    pub holder_product_id: Option<String>,
    /// The operator loads this tool by hand (it has no pocket in the changer).
    #[serde(default)]
    pub manual_tool_change: bool,
    /// A picture of the tool written beside this file, when there is one.
    #[serde(default)]
    pub picture: Option<String>,
    /// Lowest tool tip over this setup, mm, WCS.
    pub min_z: Option<f64>,
    /// Highest spindle speed and cutting feed its operations ask for.
    pub max_spindle_rpm: Option<f64>,
    pub max_feed: Option<f64>,
    pub cutting_distance: f64,
    pub rapid_distance: f64,
    /// The names of the operations that use it, in order.
    pub operations: Vec<String>,
}

/// One operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetOperation {
    pub id: String,
    pub name: String,
    /// The strategy in plain words, such as `2D pocket` or `Drill (peck)`.
    pub strategy: String,
    /// `3-axis`, `3+2` or `simultaneous`.
    pub orientation: String,
    pub tool_number: Option<u32>,
    pub tool_id: String,
    /// Where cutter radius compensation is done: `computer`, `control`, `wear` or `inverse_wear`.
    #[serde(default)]
    pub compensation: Compensation,
    pub spindle_rpm: Option<f64>,
    pub cutting_feed: Option<f64>,
    pub coolant: Coolant,
    pub min_z: Option<f64>,
    pub max_z: Option<f64>,
    pub cutting_distance: f64,
    pub rapid_distance: f64,
    pub feed_time: f64,
    pub rapid_time: Option<f64>,
    /// False when the operation has no toolpath yet; its numbers are then zero.
    pub generated: bool,
    /// What the programmer typed for the person at the machine; left out when there is none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// How many problem spots the strategy reported (the length of `findings`).
    #[serde(default)]
    pub finding_count: u32,
    /// Each place the toolpath could not hold a limit or left uncut, in the strategy's order.
    #[serde(default)]
    pub findings: Vec<SheetFinding>,
    /// A 2D contour's holding tabs in plain shop words, in the sheet's display units, ready to
    /// print, since the operator must know the part stays held: `4 tabs on each loop,
    /// 0.2500" wide, 0.0400" tall, ramped over at 45°`. Left out with no tabs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tabs: Option<String>,
}

/// One problem spot a strategy reported about its toolpath, for the person at the machine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetFinding {
    /// The strategy's kind (`corner_engagement`, `engagement_over_limit`, `no_entry`,
    /// `unreached`, `too_narrow`), or `other` for a kind this build does not know.
    pub kind: String,
    /// Where, in the setup's WCS, mm; `None` when the strategy gave no usable point.
    pub at: Option<Vec3>,
    /// The spot in plain shop words, in the sheet's display units, ready to print:
    /// `Heavier bite in corner at X12.700 Y3.175 Z-6.350 (94°)`.
    pub text: String,
}

/// Everything a sheet is built from.
#[derive(Clone, Copy, Debug)]
pub struct SheetInput<'a> {
    /// What wrote it, such as `SolidCraft 0.9.0`.
    pub generator: &'a str,
    pub display_units: DisplayUnits,
    /// Dimensions in both units, `display_units` first.
    pub dual_units: bool,
    pub job: &'a JobContext,
    pub design: Option<&'a str>,
    pub program: Option<&'a Program>,
    /// The setups to put on this sheet, in order.
    pub setups: &'a [Setup],
    /// The document's tools.
    pub tools: &'a [Tool],
    /// The generated toolpaths (any order; matched to operations by id).
    pub toolpaths: &'a [Toolpath],
    /// The document's machines.
    pub machines: &'a [Machine],
    /// When the sheet is written, ISO 8601 UTC, from the caller's clock.
    pub created: Option<&'a str>,
    /// Ids of every setup in the design, in order, so each sheet setup knows its place; empty
    /// means the order of `setups`.
    pub setup_order: &'a [String],
    /// Per setup id: pictures, stock box and geometry the caller measured.
    pub extras: &'a BTreeMap<String, SetupExtras>,
    /// Per tool id: a picture already written beside the sheet.
    pub tool_pictures: &'a BTreeMap<String, String>,
}

impl SheetInput<'_> {
    fn units(&self) -> SheetUnits {
        SheetUnits { first: self.display_units, dual: self.dual_units }
    }
}

/// Builds a sheet. Nothing in the input makes it fail: what cannot be worked out is left empty
/// and said in `warnings`.
pub fn build(input: &SheetInput<'_>) -> SetupSheet {
    let mut warnings = Vec::new();
    let setups = input.setups.iter().enumerate().map(|(i, s)| build_setup(input, i, s, &mut warnings)).collect();
    SetupSheet {
        format: SHEET_FORMAT.to_string(),
        version: SHEET_VERSION,
        generator: input.generator.to_string(),
        display_units: input.display_units,
        dual_units: input.dual_units,
        job: input.job.clone(),
        created: input.created.map(str::to_string),
        design: input.design.map(str::to_string),
        program: input.program.cloned(),
        setups,
        warnings,
    }
}

fn build_setup(input: &SheetInput<'_>, position: usize, setup: &Setup, warnings: &mut Vec<String>) -> SheetSetup {
    let index = if input.setup_order.is_empty() { Some(position) } else { input.setup_order.iter().position(|id| *id == setup.id) };
    if index.is_none() {
        warnings.push(format!("{}: not in the design's list of setups", setup.name));
    }
    let index = u32::try_from(index.unwrap_or(position)).unwrap_or(u32::MAX);
    let extras = clean_extras(&setup.name, input.extras.get(&setup.id).cloned().unwrap_or_default(), warnings);
    let machine = setup.machine.as_ref().and_then(|id| input.machines.iter().find(|m| &m.id == id));
    if let (Some(id), None) = (&setup.machine, machine) {
        warnings.push(format!("{}: machine {id:?} is not in the document", setup.name));
    }
    let rapid = machine.map(|m| m.rapid_feed);
    // In every vise the setup is cut in: the machinist runs them all.
    let runs = setup.runs().len();
    let mut total = Motion::default();
    let mut operations = Vec::new();
    let mut tools: Vec<SheetTool> = Vec::new();
    let mut last_tool: Option<String> = None;
    let mut tool_changes = 0u32;
    for op in setup.operations.iter().filter(|o| !o.suppressed) {
        let path = input.toolpaths.iter().find(|t| t.operation == op.id);
        if path.is_none() {
            warnings.push(format!("{}: {} has no toolpath yet", setup.name, op.name));
        }
        let tool_id = path.map_or(op.tool.as_str(), |t| t.tool.as_str());
        let tool = input.tools.iter().find(|t| t.id == tool_id);
        // A Manual NC entry has no tool of its own, and changes none.
        let manual =
            matches!(&op.kind, OperationKind::ThreeAxis(Strategy::ManualNc(_)) | OperationKind::Positional { strategy: Strategy::ManualNc(_), .. });
        if tool.is_none() && !manual {
            warnings.push(format!("{}: {} uses tool {tool_id:?}, which is not in the document", setup.name, op.name));
        }
        // The tools its typed lines call go in the list the machinist loads from.
        let typed = typed_tools(op);
        for n in &typed {
            match input.tools.iter().find(|t| t.number == *n) {
                Some(t) => {
                    if let Some(entry) = tool_entry(&mut tools, t, input, &setup.name, warnings) {
                        entry.operations.push(op.name.clone());
                    }
                    if last_tool.as_deref().is_some_and(|l| l != t.id) {
                        tool_changes += 1;
                    }
                    last_tool = Some(t.id.clone());
                }
                None => warnings.push(format!("{}: {} calls T{n}, which is not in the tool list", setup.name, op.name)),
            }
        }
        let m = path.map(motion::of_toolpath).unwrap_or_default().times(runs);
        total.add(&m);
        let spindle = path.map_or(op.spindle_rpm, |t| t.spindle_rpm);
        let spindle = finite(spindle).filter(|v| *v > 0.0);
        let feed = finite(op.cutting_feed).filter(|v| *v > 0.0);
        if path.is_some() && !manual && last_tool.as_deref() != Some(tool_id) {
            if last_tool.is_some() {
                tool_changes += 1;
            }
            last_tool = Some(tool_id.to_string());
        }
        if let Some(t) = tool {
            if let Some(entry) = tool_entry(&mut tools, t, input, &setup.name, warnings) {
                entry.operations.push(op.name.clone());
                entry.cutting_distance += m.cutting_distance;
                entry.rapid_distance += m.rapid_distance;
                entry.min_z = min_opt(entry.min_z, m.z_range.map(|r| r.0));
                entry.max_spindle_rpm = max_opt(entry.max_spindle_rpm, spindle);
                entry.max_feed = max_opt(entry.max_feed, feed);
            }
        }
        operations.push(SheetOperation {
            id: op.id.clone(),
            name: op.name.clone(),
            strategy: if sets_z_first(op, path) { format!("{}, top first", strategy_words(op)) } else { strategy_words(op) },
            orientation: orientation_words(op).to_string(),
            tool_number: tool.map(|t| t.number).or(typed.first().copied()),
            tool_id: tool_id.to_string(),
            compensation: op.compensation,
            spindle_rpm: spindle,
            cutting_feed: feed,
            coolant: path.map_or(op.coolant, |t| t.coolant),
            min_z: m.z_range.map(|r| r.0),
            max_z: m.z_range.map(|r| r.1),
            cutting_distance: m.cutting_distance,
            rapid_distance: m.rapid_distance,
            feed_time: m.feed_time,
            rapid_time: m.rapid_time(rapid),
            generated: path.is_some(),
            note: op.note.trim().to_string(),
            finding_count: path.map_or(0, |t| u32::try_from(for_the_sheet(t).count()).unwrap_or(u32::MAX)),
            findings: path.map(|t| for_the_sheet(t).map(|f| sheet_finding(t, f, input.units())).collect()).unwrap_or_default(),
            tabs: tabs_words(op, input.units()),
        });
    }
    let rapid_time = total.rapid_time(rapid);
    if machine.is_some() && rapid_time.is_none() {
        warnings.push(format!("{}: the machine has no rapid rate, so there is no cycle time", setup.name));
    }
    SheetSetup {
        id: setup.id.clone(),
        name: setup.name.clone(),
        index,
        first: index == 0,
        op_number: setup.op_number.or_else(|| op_number_in(&setup.name)),
        machine: machine.map(|m| m.name.clone()),
        work_offset: setup.wcs.offset,
        work_offset_code: work_offset_code(setup.wcs.offset),
        // As it is sawn: what a person then cut off it in Design is a step before loading.
        stock: setup.typed_stock().clone(),
        stock_size: stock_size(setup.typed_stock()).or_else(|| extras.stock_box.and_then(box_size)),
        stock_box: stock_box(setup.typed_stock()).or(extras.stock_box.filter(|b| box_size(*b).is_some())),
        part: extras.part,
        fixtures: extras.fixtures,
        workholding: extras.workholding,
        min_z: total.z_range.map(|r| r.0),
        max_z: total.z_range.map(|r| r.1),
        cutting_distance: total.cutting_distance,
        rapid_distance: total.rapid_distance,
        feed_time: total.feed_time,
        rapid_time,
        cycle_time: match &extras.program_time {
            Some(t) => Some(t.total.total_s()),
            None => rapid_time.map(|r| r + total.feed_time),
        },
        cycle_time_leaves_out: match &extras.program_time {
            Some(t) => t.not_timed.iter().map(NotTimed::words).collect(),
            None => TOOLPATH_TIME_LEAVES_OUT.iter().copied().chain((runs > 1).then_some("moves between vises")).map(str::to_string).collect(),
        },
        program_time: extras.program_time,
        tool_changes,
        picture: extras.picture,
        plan_picture: extras.plan_picture,
        tools,
        operations,
        findings: setup_findings(setup, &extras.placement_findings, input.units()),
        before_loading: changed_step(setup).into_iter().chain(saw_steps(input, setup)).collect(),
    }
}

/// What to do to stock whose shape was changed in Design after its size was given.
fn changed_step(setup: &Setup) -> Option<String> {
    setup.stock_typed.as_ref().map(|_| "Stock changed in Design: cut it to the shape in the picture first".to_string())
}

/// Each saw cut made between the earlier setup and this one, as the machinist reads it: in the
/// earlier setup's WCS when the sheet has that setup (the part was last held that way), else in
/// the design's coordinates. A cut square to an axis reads "Saw off at X 2.750 in ... keep the
/// −X side"; any other reads as a plane through a point.
fn saw_steps(input: &SheetInput<'_>, setup: &Setup) -> Vec<String> {
    let Stock::FromSetup { setup: earlier, cuts, .. } = &setup.stock else { return Vec::new() };
    let units = input.units();
    let from = input.setups.iter().find(|s| s.id == *earlier);
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    cuts.iter()
        .map(|c| {
            let (p, n, frame) = match from {
                Some(f) => {
                    let (o, x, z) = (f.wcs.origin, f.wcs.x_axis, f.wcs.z_axis);
                    let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
                    let d = [c.point[0] - o[0], c.point[1] - o[1], c.point[2] - o[2]];
                    let name = f.op_number.or_else(|| op_number_in(&f.name)).map_or_else(|| f.name.clone(), |n| format!("OP{n}"));
                    let offset = work_offset_code(f.wcs.offset).unwrap_or_default();
                    (
                        [dot(d, x), dot(d, y), dot(d, z)],
                        [dot(c.normal, x), dot(c.normal, y), dot(c.normal, z)],
                        format!("{name} {offset}").trim().to_string(),
                    )
                }
                None => (c.point, c.normal, "design coordinates".to_string()),
            };
            let len = dot(n, n).sqrt();
            let axis = (0..3).find(|&i| len > 0.0 && (n[i].abs() / len) > 1.0 - 1e-9);
            let step = match axis {
                Some(i) => {
                    let letter = ['X', 'Y', 'Z'][i];
                    let keep = if n[i] > 0.0 { '−' } else { '+' };
                    format!("Saw off at {letter} {} ({frame}); keep the {keep}{letter} side", length(p[i], units, true))
                }
                None => format!(
                    "Saw off along the plane through X {} Y {} Z {} ({frame}); keep the side away from ({:.3}, {:.3}, {:.3})",
                    length(p[0], units, true),
                    length(p[1], units, true),
                    length(p[2], units, true),
                    n[0] / len.max(1e-300),
                    n[1] / len.max(1e-300),
                    n[2] / len.max(1e-300)
                ),
            };
            if c.note.trim().is_empty() { step } else { format!("{step}. {}", c.note.trim()) }
        })
        .collect()
}

/// The setup's own findings, then what placing its workholding found, each said once.
fn setup_findings(setup: &Setup, placed: &[SetupFinding], units: SheetUnits) -> Vec<SheetFinding> {
    let mut out: Vec<SheetFinding> = Vec::new();
    for f in setup.findings.iter().chain(placed) {
        let line = setup_finding(&by_name(f, &setup.workholding), units);
        if !out.contains(&line) {
            out.push(line);
        }
    }
    out
}

/// What is said about soft jaws cut to the part, in shop words.
fn soft_jaws(what: &SoftJawNote, units: SheetUnits) -> String {
    let len = |mm: f64| length(mm, units, true);
    match what {
        SoftJawNote::FinishedPart => "cut to the finished part; leave room for any material still on it in this setup".into(),
        SoftJawNote::NotStraightDown { why } => {
            format!("the pocket follows the part's own shape and may be undercut; it could not be carried straight up ({why})")
        }
        SoftJawNote::PartChanged => "the part changed since these jaws were set; check the real jaws".into(),
        SoftJawNote::ChangedInDesign => "changed in this design, so they are used as they are here and not cut again".into(),
        SoftJawNote::HoldsNothing => "not cut here: this fixture holds no stock in this setup".into(),
        SoftJawNote::ThinBehind { jaw, left } if *left <= 0.0 => format!("the pocket goes right through {jaw}: use a thicker blank"),
        SoftJawNote::ThinBehind { jaw, left } => format!("only {} of {jaw} is left behind the pocket", len(*left)),
        SoftJawNote::TooFarIn { into, width } => {
            format!("the part goes {} into each jaw, but it is only {} wide: the jaws meet", len(*into), len(*width))
        }
        SoftJawNote::NotReached { jaw } => format!("the part does not reach {jaw}, so nothing is cut out of it"),
    }
}

/// What to call the fixture of `workholding` with the use id `id` for a person to read: its own
/// name, two of one name with their work offsets, where they have them. An id not there as it is.
#[must_use]
pub fn fixture_name(id: &str, workholding: &[FixtureUse]) -> String {
    let Some(u) = workholding.iter().find(|u| u.use_id() == id) else { return id.to_string() };
    let twice = workholding.iter().filter(|o| o.def.name == u.def.name).count() > 1;
    let offset = u.offset.filter(|_| twice).and_then(work_offset_code);
    offset.map_or_else(|| u.def.name.clone(), |code| format!("{} ({code})", u.def.name))
}

/// The same finding with the fixtures of `workholding` called as [`fixture_name`] has them.
#[must_use]
pub fn by_name(f: &SetupFinding, workholding: &[FixtureUse]) -> SetupFinding {
    let call = |id: &mut String| *id = fixture_name(id, workholding);
    let mut out = f.clone();
    match &mut out {
        SetupFinding::StockHeldTwice { fixture, first: other } | SetupFinding::JointOffStation { fixture, on: other, .. } => {
            call(fixture);
            call(other);
        }
        SetupFinding::GripTooShallow { fixture, .. }
        | SetupFinding::JointTiltsTable { fixture }
        | SetupFinding::JointOnFirstPart { fixture }
        | SetupFinding::GripTooDeep { fixture, .. }
        | SetupFinding::ParallelsAboveJaws { fixture, .. }
        | SetupFinding::OpeningOutOfRange { fixture, .. }
        | SetupFinding::OpeningTooSmall { fixture, .. }
        | SetupFinding::JawsNotReversed { fixture }
        | SetupFinding::TenonDoesNotFit { fixture, .. }
        | SetupFinding::ModelMissing { fixture, .. }
        | SetupFinding::ModelFromDesign { fixture, .. }
        | SetupFinding::ModelChanged { fixture, .. }
        | SetupFinding::PartInWorkholding { fixture, .. }
        | SetupFinding::PlaceGuessed { fixture }
        | SetupFinding::JawSetMissing { fixture, .. }
        | SetupFinding::JawSetPicked { fixture, .. }
        | SetupFinding::JawsMixed { fixture, .. }
        | SetupFinding::OpeningNotOnStock { fixture, .. }
        | SetupFinding::ParallelsLeftOut { fixture }
        | SetupFinding::JointMisses { fixture, .. }
        | SetupFinding::JointLost { fixture, .. }
        | SetupFinding::PieceEdited { fixture }
        | SetupFinding::PieceBodyGone { fixture, .. }
        | SetupFinding::PieceBodyStays { fixture, .. }
        | SetupFinding::PieceElsewhere { fixture }
        | SetupFinding::LibraryDiffers { fixture, .. }
        | SetupFinding::LinkedChangeNotUsed { fixture }
        | SetupFinding::PieceNotCopied { fixture, .. }
        | SetupFinding::TenonCut { fixture }
        | SetupFinding::PieceFaceGone { fixture, .. }
        | SetupFinding::PieceGripMoved { fixture, .. }
        | SetupFinding::PieceDatumMoved { fixture, .. }
        | SetupFinding::JawsAboveStock { fixture, .. }
        | SetupFinding::JawsAbovePart { fixture, .. }
        | SetupFinding::JawsAbovePartBottom { fixture, .. }
        | SetupFinding::JawsOnPartSides { fixture, .. }
        | SetupFinding::StockLeftWhereHeld { fixture, .. }
        | SetupFinding::JawsNotOnStockLeft { fixture }
        | SetupFinding::StockAboveBed { fixture, .. }
        | SetupFinding::OffsetDiffersFromFixture { fixture, .. }
        | SetupFinding::SoftJaws { fixture, .. } => call(fixture),
        // Its words name the vise and the one holding the stock by their ids.
        SetupFinding::RunLeftOut { fixture, why } => {
            *why = why
                .split(' ')
                .map(|word| {
                    let (id, end) = word.strip_suffix([':', ',']).map_or((word, ""), |id| (id, &word[id.len()..]));
                    format!("{}{end}", fixture_name(id, workholding))
                })
                .collect::<Vec<_>>()
                .join(" ");
            call(fixture);
        }
        // These name fixtures the setup does not hold, or none.
        SetupFinding::FixtureMissing { .. }
        | SetupFinding::FixtureTwiceInTemplate { .. }
        | SetupFinding::ZeroNotFromTemplate { .. }
        | SetupFinding::PreOpMissing { .. }
        | SetupFinding::PreOpDiffers { .. }
        | SetupFinding::OperationsNotFollowed { .. }
        | SetupFinding::ZeroFollowed { .. }
        | SetupFinding::OffsetPlaceDropped { .. }
        | SetupFinding::PartPastStock { .. }
        | SetupFinding::StockBehind { .. }
        | SetupFinding::StockCaughtUp { .. }
        | SetupFinding::ZeroWentWithStock { .. }
        | SetupFinding::ChangedStockGone
        | SetupFinding::ChangedTenon
        | SetupFinding::Other => {}
    }
    out
}

/// A setup finding in shop words, for the sheet and the simulation summary. Every kind is shown,
/// an unknown one as a plain warning.
pub fn setup_finding(f: &SetupFinding, units: impl Into<SheetUnits>) -> SheetFinding {
    let units = units.into();
    let (kind, text) = match f {
        SetupFinding::GripTooShallow { fixture, grip, min } if *grip < LEAST_GRIP => (
            "grip_too_shallow",
            format!(
                "{fixture}: grip {}, too little to hold anything: {} at the very least, and the library's guide is {} or more",
                length(*grip, units, true),
                length(LEAST_GRIP, units, true),
                length(*min, units, true)
            ),
        ),
        SetupFinding::GripTooShallow { fixture, grip, min } => (
            "grip_too_shallow",
            format!("{fixture}: grip {}, the library's guide is {} or more", length(*grip, units, true), length(*min, units, true)),
        ),
        SetupFinding::GripTooDeep { fixture, grip, max } => (
            "grip_too_deep",
            format!(
                "{fixture}: the grip asked for is {}, but the jaws are only {} high: the stock is held that deep",
                length(*grip, units, true),
                length(*max, units, true)
            ),
        ),
        SetupFinding::ParallelsAboveJaws { fixture, by } if *by < 0.001 => {
            ("parallels_above_jaws", format!("{fixture}: the parallels are as high as the jaws, so nothing grips the stock"))
        }
        SetupFinding::ParallelsAboveJaws { fixture, by } => (
            "parallels_above_jaws",
            format!("{fixture}: the parallels stand {} above the jaws, so nothing grips the stock", length(*by, units, true)),
        ),
        SetupFinding::OpeningOutOfRange { fixture, needed, max } => (
            "opening_out_of_range",
            format!("{fixture}: opened to {}, more than the {} it is listed to open", length(*needed, units, true), length(*max, units, true)),
        ),
        SetupFinding::OpeningTooSmall { fixture, needed, least } => (
            "opening_too_small",
            format!(
                "{fixture}: the stock is {} across the jaws, and with its jaws reversed it only closes to {}",
                length(*needed, units, true),
                length(*least, units, true)
            ),
        ),
        SetupFinding::JawsNotReversed { fixture } => (
            "jaws_not_reversed",
            format!("{fixture}: its jaws are set to be reversed, but its model doesn't show how they go back on, so they are drawn as made"),
        ),
        SetupFinding::TenonDoesNotFit { fixture, reason } => ("tenon_does_not_fit", format!("{fixture}: the tenon does not fit ({reason})")),
        SetupFinding::ModelMissing { fixture, path } => {
            ("model_missing", format!("{fixture}: model file {path} is not in the fixture library, so it is not checked"))
        }
        SetupFinding::ModelFromDesign { fixture, path } => (
            "model_from_design",
            format!("{fixture}: model file {path} is no longer in the fixture library, so the copy of it in the design is used"),
        ),
        SetupFinding::ModelChanged { fixture, path } => ("model_changed", format!("{fixture}: model file {path} changed since the setup was made")),
        SetupFinding::PartInWorkholding { fixture, body, volume } => {
            let cube = units.write(|u| match u {
                DisplayUnits::Inches => format!("{:.4} cu in", volume / (25.4 * 25.4 * 25.4)),
                DisplayUnits::Millimetres => format!("{volume:.1} mm³"),
            });
            ("part_in_workholding", format!("{fixture}: part {body} reaches into the grip ({cube})"))
        }
        SetupFinding::FixtureMissing { fixture } => (
            "fixture_missing",
            format!("Fixture {fixture} is not in the fixture library: the setup was made without it, so nothing checks the stock against it"),
        ),
        SetupFinding::StockHeldTwice { fixture, first } => {
            ("stock_held_twice", format!("Fixture {fixture} holds the same stock as {first}: give it a place on the table, or take it out"))
        }
        SetupFinding::PlaceGuessed { fixture } => (
            "place_guessed",
            format!("Nothing on {fixture} holds the stock yet: its place is a guess until a vise is on it or its place is typed"),
        ),
        SetupFinding::FixtureTwiceInTemplate { fixture } => {
            ("fixture_twice_in_template", format!("The setup's template named fixture {fixture} twice: the setup was made with the first only"))
        }
        SetupFinding::ZeroNotFromTemplate { why } => {
            ("zero_not_from_template", format!("The zero was not set from the setup's template ({why}): set the zero for this job"))
        }
        SetupFinding::OffsetPlaceDropped { why } => (
            "offset_place_dropped",
            format!("Where the work offset sits on the machine was cleared ({why}): set it again if you want it checked there"),
        ),
        SetupFinding::PreOpMissing { pre_op } => {
            ("pre_op_missing", format!("The setup that makes this stock ({pre_op}) is not in the design: the tenon is not made in this program"))
        }
        SetupFinding::PreOpDiffers { other, what } => {
            ("pre_op_differs", format!("This setup and {other} do not agree on the dovetail blank: {what}"))
        }
        SetupFinding::JawSetMissing { fixture, wanted, why } if why.is_empty() => (
            "jaw_set_missing",
            format!("Fixture {fixture} has no {wanted} jaws with their height set: it is shown with its plain jaws, so the stock may not sit as cut"),
        ),
        SetupFinding::JawSetMissing { fixture, wanted, why } => (
            "jaw_set_missing",
            format!("Fixture {fixture}: {why}, so its {wanted} jaws can't be used: it is shown with its plain jaws, so the stock may not sit as cut"),
        ),
        SetupFinding::JawsMixed { fixture, what } => (
            "jaws_mixed",
            match what {
                JawMix::LipOnOneSide => format!("{fixture}: gripper jaw on one side only, the other is flat"),
                JawMix::Floors { by } => format!("{fixture}: one jaw's floor is {} higher, the stock sits on that one", length(*by, units, true)),
                JawMix::DovetailOnOneSide => format!("{fixture}: dovetail jaw on one side only"),
                JawMix::DovetailsDiffer => format!("{fixture}: its two dovetail jaws don't match"),
                JawMix::NoneHeld => format!("{fixture}: one jaw's floor is above the other's top, they can't hold the stock"),
            },
        ),
        SetupFinding::JointMisses { fixture, miss } => (
            "joint_misses",
            match miss {
                JointMiss::PastEnd { by } => format!("{fixture}: joined past the end of the stock, its jaws are {} clear of it", length(*by, units, true)),
                JointMiss::Above { by } => format!("{fixture}: joined too low, the stock is {} above its jaws", length(*by, units, true)),
                JointMiss::OffJaw { by } => format!("{fixture}: joined off the stock, a jaw is {} from it", length(*by, units, true)),
                JointMiss::InStock { by } => format!("{fixture}: joined too far across, a jaw is {} inside the stock", length(*by, units, true)),
                JointMiss::UnderFloor { by } => {
                    format!("{fixture}: joined too high, the stock would go {} into the floor of the vise", length(*by, units, true))
                }
            },
        ),
        SetupFinding::JawsAboveStock { fixture, by } => {
            ("jaws_above_stock", format!("{fixture}: its jaws stand {} above the top of the stock", length(*by, units, true)))
        }
        SetupFinding::JawsAbovePart { fixture, by } => {
            ("jaws_above_part", format!("{fixture}: its jaws stand {} above the top of the finished part", length(*by, units, true)))
        }
        SetupFinding::JawsOnPartSides { fixture, by } => (
            "jaws_on_part_sides",
            format!("{fixture}: the jaws hold {} of the part's own sides, so that much of them can't be cut in this setup", length(*by, units, true)),
        ),
        SetupFinding::StockLeftWhereHeld { fixture, on_bed, by } => {
            let (kind, placed, it) = if *on_bed {
                ("stock_left_on_bottom", "the vise is placed at the part's finished bottom", "it")
            } else {
                ("stock_left_on_sides", "the jaws are placed on the part's finished sides", "them")
            };
            let left = by.map_or_else(
                || format!("no toolpath of the last setup that is up to date cuts {it} to size"),
                |by| format!("the last setup leaves {} on {it}", length(by, units, true)),
            );
            (kind, format!("{fixture}: {placed}, but {left}"))
        }
        SetupFinding::JawsNotOnStockLeft { fixture } => (
            "jaws_not_on_stock_left",
            format!("{fixture}: the jaws are not closed on the width the last setup leaves now. Edit this setup and press Save, and they close on it"),
        ),
        SetupFinding::JawsAbovePartBottom { fixture, by } => (
            "jaws_above_part_bottom",
            format!("{fixture}: its jaws stand {} above the bottom of the finished part, where its sides get cut", length(*by, units, true)),
        ),
        SetupFinding::StockAboveBed { fixture, by } => (
            "stock_above_bed",
            format!("{fixture}: the stock sits {} above the vise bed: put parallels that high under it", length(*by, units, true)),
        ),
        SetupFinding::JointLost { fixture, why } => {
            ("joint_lost", format!("{fixture}: what it is joined to can't be found ({why}), so it is where it last was: join it again"))
        }
        SetupFinding::PieceEdited { fixture } => {
            ("piece_edited", format!("{fixture}: it was changed in this design, so it is used as it is here, not as the fixture library has it"))
        }
        SetupFinding::PieceBodyGone { fixture, body } => {
            ("piece_body_gone", format!("{fixture}: {body} was taken off it in this design, so nothing keeps a tool off where it was"))
        }
        SetupFinding::PieceBodyStays { fixture, body } => {
            ("piece_body_stays", format!("{fixture}: {body} doesn't move with the jaws. Put it in the jaw's component in Design if it should"))
        }
        SetupFinding::PieceElsewhere { fixture } => {
            ("piece_elsewhere", format!("{fixture}: its component stands somewhere else in the design than in this setup. The setup's place is used"))
        }
        SetupFinding::PieceNotCopied { fixture, jaws, from, .. } => (
            "piece_not_copied",
            if *jaws {
                format!("{fixture}: the change made by hand to its soft jaws in {from} is not in this setup's jaws: make it here too")
            } else {
                format!("{fixture}: the change made to it by hand in {from} is not in this setup's copy: make it here too")
            },
        ),
        SetupFinding::TenonCut { fixture } => {
            ("tenon_cut", format!("{fixture}: it holds the dovetail, but a toolpath before this setup cuts into the dovetail: check how the part is held"))
        }
        SetupFinding::LibraryDiffers { fixture, by: Some(by) } if !f.is_red() => (
            "library_differs",
            format!(
                "{fixture}: the fixture library's sizes were corrected by up to {} since this setup was made. The setup still has the old ones; to take the new ones, open the setup and press \"Use the library's copy\" on it",
                length(*by, units, true)
            ),
        ),
        SetupFinding::LibraryDiffers { fixture, .. } => (
            "library_differs",
            format!("{fixture}: the fixture library was changed since this setup was made, and the setup still has the old numbers. Open the setup and press \"Use the library's copy\" on it"),
        ),
        SetupFinding::LinkedChangeNotUsed { fixture } => (
            "linked_change_not_used",
            format!("{fixture}: it was changed in this design, but the setup and its toolpaths still use the fixture library's: check the change against them"),
        ),
        SetupFinding::PieceFaceGone { fixture, point } => (
            "piece_face_gone",
            match point {
                Some(_) => format!("{fixture}: it was changed in this design, and there is no flat face left where a fixture stands on it: check that place"),
                None => format!("{fixture}: it was changed in this design, and the flat face it stands on is gone: check how it stands"),
            },
        ),
        SetupFinding::PieceGripMoved { fixture, floor, by } => {
            let what = if *floor { "what the part sits on" } else { "a jaw face" };
            let moved = match by {
                Some(by) if *by > 0.0 => format!("{what} is {} away from the stock now", length(*by, units, true)),
                Some(by) => format!("{what} is {} into the stock now", length(-by, units, true)),
                None => format!("{what} is gone where it holds the stock"),
            };
            ("piece_grip_moved", format!("{fixture}: it was changed in this design, and {moved}: check how the part is held"))
        }
        SetupFinding::PieceDatumMoved { fixture, datum, by } => {
            let moved = match by {
                Some(by) if *by > 0.0 => format!("is {} back from where it was", length(*by, units, true)),
                Some(by) => format!("stands {} out from where it was", length(-by, units, true)),
                None => "is gone".to_string(),
            };
            ("piece_datum_moved", format!("{fixture}: it was changed in this design, and {datum}, which this setup's zero is taken from, {moved}: check the zero"))
        }
        SetupFinding::JointOffStation { fixture, on, by } => (
            "joint_off_station",
            format!("{fixture}: joined to the part {} off its spot on {on}: move the joint, or stand it on something else", length(*by, units, true)),
        ),
        SetupFinding::JointTiltsTable { fixture } => (
            "joint_tilts_table",
            format!("{fixture}: a joint under the vise leaves it tilted, or turned an odd angle, on the machine: check the joints under the vise"),
        ),
        SetupFinding::JointOnFirstPart { fixture } => {
            ("joint_on_first_part", format!("{fixture}: it is joined to the first part only, not to the ones in the other vises"))
        }
        SetupFinding::OpeningNotOnStock { fixture, opening, stock } => (
            "opening_not_on_stock",
            format!(
                "{fixture}: the jaws are opened to {}, but what they hold is {} across them{}: set the opening to it",
                length(*opening, units, true),
                length(*stock, units, true),
                if opening > stock { format!(", so it is loose by {}", length(opening - stock, units, true)) } else { String::new() }
            ),
        ),
        SetupFinding::SoftJaws { fixture, what } => ("soft_jaws", format!("{fixture}, soft jaws: {}", soft_jaws(what, units))),
        SetupFinding::OffsetDiffersFromFixture { fixture, fixture_offset, setup_offset } => (
            "offset_differs_from_fixture",
            format!(
                "Fixture {fixture} holds the stock and runs in {}, but this setup's program uses {}",
                work_offset_code(*fixture_offset).unwrap_or_else(|| "an offset that does not exist".into()),
                work_offset_code(*setup_offset).unwrap_or_else(|| "an offset that does not exist".into())
            ),
        ),
        SetupFinding::JawSetPicked { fixture, set } => ("jaw_set_picked", format!("Fixture {fixture}: {set} jaws, picked for this stock")),
        SetupFinding::ParallelsLeftOut { fixture } => {
            ("parallels_left_out", format!("Fixture {fixture}: parallels left out, the dovetail stock sits on its step"))
        }
        SetupFinding::OperationsNotFollowed { operations, why } => {
            ("operations_not_followed", format!("{} toolpath(s) kept their old numbers ({why}): check each and save it again", operations.len()))
        }
        SetupFinding::ZeroFollowed { from, by } => ("zero_followed", format!("Zero followed {from}'s (moved {})", length(*by, units, true))),
        SetupFinding::PartPastStock { by } => {
            ("part_past_stock", format!("The part sticks out of the stock by {}: check the stock's size", length(*by, units, true)))
        }
        SetupFinding::StockBehind { has, wants, why } => {
            let why = if why.is_empty() { "update the stock".to_string() } else { why.clone() };
            ("stock_behind", format!("The stock is {}, the part now wants {}: {why}", size(has, units), size(wants, units)))
        }
        SetupFinding::StockCaughtUp { from, to } => {
            ("stock_caught_up", format!("Stock sized again to the part: {} to {}", size(from, units), size(to, units)))
        }
        SetupFinding::ZeroWentWithStock { by } => {
            let way = |(d, axis): (&f64, &str)| {
                (d.abs() > 1e-6).then(|| format!("{axis} {}{}", if *d < 0.0 { "-" } else { "+" }, length(d.abs(), units, true)))
            };
            let moved: Vec<String> = by.iter().zip(["X", "Y", "Z"]).filter_map(way).collect();
            ("zero_went_with_stock", format!("The stock was changed in Design, and zero went with it: {}", moved.join(", ")))
        }
        SetupFinding::ChangedStockGone => {
            ("changed_stock_gone", "The stock changed in Design was deleted there: the setup is back on its typed size".to_string())
        }
        SetupFinding::ChangedTenon => (
            "changed_tenon",
            "The stock was changed in Design, and its dovetail is no longer as typed or under its middle, so the vise is placed as on a plain blank: check how the part is held".to_string(),
        ),
        SetupFinding::RunLeftOut { fixture: _, why } => ("run_left_out", format!("Not cut in another vise: {why}")),
        SetupFinding::Other => ("other", "Setup warning".to_string()),
    };
    SheetFinding { kind: kind.to_string(), at: None, text }
}

/// The longest picture file name kept, in characters.
pub const MAX_PICTURE_NAME_LEN: usize = 128;

/// A picture's name as given, kept only when it is a plain file name beside the sheet: no folder
/// separators, no drive, not `.` or `..`, no control characters, not over the length limit. The
/// reader opens it beside the sheet, so anything else could reach outside the job's folder.
fn plain_file_name(setup: &str, name: &str, warnings: &mut Vec<String>) -> Option<String> {
    let ok = is_plain_file_name(name);
    if !ok {
        warnings.push(format!("{setup}: picture {name:?} is not a plain file name, so it was left out"));
    }
    ok.then(|| name.to_string())
}

/// Whether `name` is a plain file name a reader may open beside the sheet (see
/// [`plain_file_name`]).
pub(crate) fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_PICTURE_NAME_LEN
        && name != "."
        && name != ".."
        && !name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
}

fn finite3(v: &Vec3) -> bool {
    v.iter().all(|c| c.is_finite())
}

fn finite_box(b: &BoxWcs) -> bool {
    finite3(&b.min) && finite3(&b.max)
}

/// Drops whatever the caller measured that is not all finite numbers (a NaN would be written as
/// `null` and make the whole sheet unreadable) and any picture that is not a plain file name,
/// each with a warning.
fn clean_extras(setup: &str, mut e: SetupExtras, warnings: &mut Vec<String>) -> SetupExtras {
    let dropped = |what: &str, warnings: &mut Vec<String>| warnings.push(format!("{setup}: a {what} with a number that is not finite was left out"));
    if e.stock_box.is_some_and(|b| !finite_box(&b)) {
        e.stock_box = None;
        dropped("stock box", warnings);
    }
    if let Some(part) = e.part.as_mut() {
        if part.bounds.is_some_and(|b| !finite_box(&b)) {
            part.bounds = None;
            dropped("part box", warnings);
        }
        let n = part.flats.len();
        part.flats.retain(|f| finite3(&f.point) && finite3(&f.normal));
        if part.flats.len() != n {
            dropped("flat face", warnings);
        }
        let n = part.rounds.len();
        part.rounds.retain(|r| finite3(&r.center) && finite3(&r.axis) && r.diameter.is_finite());
        if part.rounds.len() != n {
            dropped("round feature", warnings);
        }
    }
    let n = e.fixtures.len();
    e.fixtures.retain(|f| finite_box(&f.bounds));
    if e.fixtures.len() != n {
        dropped("fixture", warnings);
    }
    for f in &mut e.fixtures {
        let n = f.top_faces.len();
        f.top_faces.retain(|z| z.is_finite());
        if f.top_faces.len() != n {
            dropped("fixture top face", warnings);
        }
    }
    e.picture = e.picture.and_then(|n| plain_file_name(setup, &n, warnings));
    e.plan_picture = e.plan_picture.and_then(|n| plain_file_name(setup, &n, warnings));
    e
}

/// A work offset as the control reads it ("G55", "G154 P3"); `None` for one that does not exist.
pub fn work_offset_code(offset: WorkOffset) -> Option<String> {
    if !offset.is_valid() {
        return None;
    }
    Some(match offset {
        WorkOffset::Standard { number } => format!("G{number}"),
        WorkOffset::Extended { p } => format!("G154 P{p}"),
    })
}

/// The findings the setup sheet names: all but what is normal for a toolpath, which is no use to the
/// person at the machine. Passes the programmer trimmed away are: they change what is left to cut.
fn for_the_sheet(toolpath: &Toolpath) -> impl Iterator<Item = &Finding> {
    let on_paper = |k: &FindingKind| k.level() != Level::Quiet || matches!(k, FindingKind::EditLeftUncut { .. });
    toolpath.findings.iter().filter(move |f| on_paper(&f.kind))
}

/// A finding in shop words. Every kind is shown, an unknown one as a plain warning, and a point
/// that is not finite is said to be unknown rather than the finding being dropped.
fn sheet_finding(toolpath: &Toolpath, f: &Finding, units: SheetUnits) -> SheetFinding {
    let at = motion::to_wcs(toolpath, f.at);
    let place = match at {
        Some(p) => format!("at X{} Y{} Z{}", length(p[0], units, false), length(p[1], units, false), length(p[2], units, false)),
        None => "(place not known)".to_string(),
    };
    let deg = |a: f64| if a.is_finite() { format!("{:.0}°", a.to_degrees()) } else { "?°".to_string() };
    let (kind, text) = match &f.kind {
        FindingKind::CornerEngagement { angle, .. } => ("corner_engagement", format!("Heavier bite in corner {place} ({})", deg(*angle))),
        FindingKind::EngagementOverLimit { angle, limit, length: run, mean: Some(mean), load: Some(load), spots, longest } if *limit > 0.0 => {
            let wide = |a: f64| length(load * (1.0 - a.det_cos()) / (1.0 - limit.det_cos()), units, true);
            let (mean, worst, load) = (wide(*mean), wide(*angle), length(*load, units, true));
            let along = match spots {
                0 | 1 => format!("along {}", length(*run, units, true)),
                n => format!("at {n} short spots (longest {}, {} in all)", length(*longest, units, true), length(*run, units, true)),
            };
            ("engagement_over_limit", format!("Cut {mean} wide {along}, {worst} at the worst, {load} set, {place}"))
        }
        FindingKind::EngagementOverLimit { angle, limit, length: run, .. } => {
            ("engagement_over_limit", format!("Heavier bite for {} {place} ({}, limit {})", length(*run, units, true), deg(*angle), deg(*limit)))
        }
        FindingKind::NoEntry { helix_diameter } => {
            ("no_entry", format!("Not cut: no room to helix in {place} (needs a {} hole)", length(*helix_diameter, units, true)))
        }
        FindingKind::Unreached => ("unreached", format!("Not cut: the tool could not reach this floor {place}")),
        FindingKind::TooNarrow { needs } => {
            ("too_narrow", format!("Not cut: too narrow for the tool {place} (needs {})", length(*needs, units, true)))
        }
        FindingKind::CoreLeft { diameter, loose } => {
            // Both units, whatever the sheet shows: read beside the 3D view, which says both.
            let across = length(*diameter, SheetUnits { dual: true, ..units }, true);
            let then = if *loose { ": it can come loose" } else { "" };
            ("core_left", format!("A core {across} across is left standing in the middle of the bore {place}{then}"))
        }
        FindingKind::HolderLimited { lift } => {
            ("holder_limited", format!("Left high: the holder, shank or spindle kept the tool up {place} (up to {})", length(*lift, units, true)))
        }
        FindingKind::EditSkipped { edit, why } => {
            use solidcraft_cam_model::SkipReason;
            let why = match why {
                SkipReason::PassNotFound => "its pass is no longer in the toolpath",
                SkipReason::LeftNothing => "the trim would leave nothing",
                SkipReason::WouldGouge => "the motion it adds would gouge or collide",
                SkipReason::NotEditableHere => "this toolpath cannot be edited that way",
                SkipReason::CutsUnclearedLevel => "it would cut a level before the one above it is cleared",
                SkipReason::BoundaryUnreadable => "its boundary could not be read from the model",
                SkipReason::Other => "a reason this version does not know",
            };
            ("edit_skipped", format!("Hand edit {edit} not applied {place}: {why}"))
        }
        FindingKind::EditLeftUncut { length: run, .. } => {
            ("edit_left_uncut", format!("Not cut: removed by a hand edit for {} {place}", length(*run, units, true)))
        }
        FindingKind::ProbeCycleLeftOut { cycle, feature, why } => {
            use solidcraft_cam_model::ProbeLeftOut;
            let why = match why {
                ProbeLeftOut::NoClearApproach => "no clear way to it",
                ProbeLeftOut::WallTooShort => "the wall is too short for the stylus",
                ProbeLeftOut::FixtureUnder => "a fixture is too close under the ball",
                ProbeLeftOut::Collision => "the probe would hit something on the way",
                ProbeLeftOut::TooNarrow => "too narrow for the stylus",
                ProbeLeftOut::NotSupported => "this probe cycle is not posted yet",
            };
            (
                "probe_cycle_left_out",
                format!("Probe cycle not posted: {} at {feature} {place} ({why}). The work offset is not checked there.", probe_name(*cycle)),
            )
        }
        FindingKind::ScribeLineLeftOut { line, why } if line.is_empty() => ("scribe_line_left_out", format!("Nothing scribed: {why}")),
        FindingKind::ScribeLineLeftOut { line, why } => ("scribe_line_left_out", format!("Scribe line {line} not marked: {why}")),
        FindingKind::Note { text, lengths } => {
            ("note", format!("Warning {place}: {}", solidcraft_cam_model::note_text(text, lengths, |mm| length(mm, units, true))))
        }
        FindingKind::NotMade { why, lengths } => {
            ("not_made", format!("Not made {place}: {}", solidcraft_cam_model::note_text(why, lengths, |mm| length(mm, units, true))))
        }
        FindingKind::LeftUncut { why, lengths } => {
            ("left_uncut", format!("Not all cut {place}: {}", solidcraft_cam_model::note_text(why, lengths, |mm| length(mm, units, true))))
        }
        FindingKind::ProbeWarning { why, lengths } => {
            ("probe_warning", format!("Check {place}: {}", solidcraft_cam_model::note_text(why, lengths, |mm| length(mm, units, true))))
        }
        FindingKind::ProbeEmptyFixture => {
            ("probe_empty_fixture", "Probes the fixture where the stock sits: run it with the fixture empty, or the probe comes down on the stock".into())
        }
        FindingKind::ProbeTurnedJaw { jaw } => {
            ("probe_turned_jaw", format!("Probes the back of {jaw}: that jaw is reversed, so another face holds the stock"))
        }
        FindingKind::ProbeNearFixture { fixture, gap } => {
            ("probe_near_fixture", format!("The probe's tip passes only {} above {fixture}", length(*gap, units, true)))
        }
        FindingKind::PickLeftOut { why, .. } => ("pick_left_out", format!("Pick left out, not cut: {why}")),
        FindingKind::ChamferWidthUnconfirmed { width, modelled } => (
            "chamfer_width_unconfirmed",
            format!(
                "Check Width: saved before it meant the extra past a modeled chamfer, so cut {} from the sharp edge over the model's {} chamfer",
                length(*width, units, true),
                length(*modelled, units, true)
            ),
        ),
        FindingKind::HoleNotOpen { stands } => (
            "hole_not_open",
            format!("Hole not open {place}: {} of material may still stand in it where the tool comes down. Drill it first", length(*stands, units, true)),
        ),
        FindingKind::RapidsIntoStock { into } => (
            "rapids_into_stock",
            format!("Rapid into stock {place}: {} of stock still stands over a hole below where the feed starts. Raise the Top, or cut that stock away first", length(*into, units, true)),
        ),
        FindingKind::DeeperThanFlutes { cut, flutes } => (
            "deeper_than_flutes",
            format!(
                "Deeper than the flutes: each pass is {} deep and the tool has {} of flute. Cut less deep, or use a tool with longer flutes",
                length(*cut, units, true),
                length(*flutes, units, true)
            ),
        ),
        FindingKind::StockNotRoughed { depth, length: run } => (
            "stock_not_roughed",
            format!(
                "Cuts stock no roughing took {place}: {} deep, over {} of cut. Rough here first",
                length(*depth, units, true),
                length(*run, units, true)
            ),
        ),
        FindingKind::StraightIntoStock { depth, no_ramp: true } => (
            "straight_into_stock",
            format!(
                "Comes straight down into stock {place}, {} deep: no ramp is set. Drill there first or set a ramp angle",
                length(*depth, units, true)
            ),
        ),
        FindingKind::StraightIntoStock { depth, no_ramp: false } => (
            "straight_into_stock",
            format!("Comes straight down into stock {place}, {} deep: drill there first, don't run it as it is", length(*depth, units, true)),
        ),
        FindingKind::ModelBodyLeftOut { why, .. } => ("model_body_left_out", format!("This toolpath's own model: {why}")),
        FindingKind::PartNotKept { why, .. } => ("part_not_kept", format!("Part not kept off, check the cut: {why}")),
        FindingKind::DrillsIntoFixture { fixture, depth } => (
            "drills_into_fixture",
            format!("The tool goes {} into {fixture} {place}: stop it higher or move the fixture", length(*depth, units, true)),
        ),
        FindingKind::DrillsIntoPart { body, depth } => {
            ("drills_into_part", format!("The tool goes {} into {body}, another body of the part, {place}", length(*depth, units, true)))
        }
        FindingKind::WiderThanHole { tool, hole, drill, cut } => (
            "wider_than_hole",
            format!(
                "{} {} tool{} is too big for the {} hole {place}",
                if *cut { "The" } else { "Not drilled: the" },
                length(*tool, units, true),
                if *drill { "" } else { ", not a drill," },
                length(*hole, units, true)
            ),
        ),
        FindingKind::PartBlocked { body, length: run } if *run <= 0.0 => {
            ("part_blocked", format!("Not cut: the tool would hit {body}, another body of the part, {place}"))
        }
        FindingKind::FixtureBlocked { fixture, length: run } if *run <= 0.0 => {
            ("fixture_blocked", format!("Not cut: fixture {fixture} is in the way {place}"))
        }
        FindingKind::FixtureBlocked { fixture, length: run } => {
            ("fixture_blocked", format!("Not cut: fixture {fixture} is in the way {place} ({} left out)", length(*run, units, true)))
        }
        FindingKind::PartBlocked { body, length: run } => {
            ("part_blocked", format!("Not cut: part body {body} is in the way {place} ({} left out)", length(*run, units, true)))
        }
        FindingKind::FixtureUnchecked { fixture, reason } if solidcraft_cam_model::kept_off_as_drawn(reason) => {
            ("fixture_unchecked", format!("The toolpath keeps off {fixture} where it is drawn, but {reason}"))
        }
        FindingKind::FixtureUnchecked { fixture, reason } => {
            ("fixture_unchecked", format!("Fixture {fixture} not checked ({reason}): the toolpath may reach it"))
        }
        FindingKind::RestSkipped { operation, why } => {
            ("rest_skipped", format!("Rest roughing does not count what {operation} cuts ({why}): it may cut air {place}"))
        }
        FindingKind::HeightUnresolved { height, why } => {
            ("height_unresolved", format!("The {height} height was not updated ({why}): its last height was used"))
        }
        FindingKind::EngraveCharsLeftOut { cut, left_out } => {
            ("engrave_chars_left_out", format!("{} {place}", solidcraft_cam_model::engrave_left_out_text(cut, left_out)))
        }
        FindingKind::ZeroPicksMoved { by, why } if why.is_empty() => {
            ("zero_picks_moved", format!("Zero not confirmed: the faces it was picked from have moved {} since it was set", length(*by, units, true)))
        }
        FindingKind::ZeroPicksMoved { why, .. } => ("zero_picks_moved", format!("Zero not confirmed: {why}")),
        FindingKind::StockChangeBroken { setup, change } => ("stock_change_broken", solidcraft_cam_model::stock_change_broken_text(setup, change)),
        FindingKind::LockedNotChecked => {
            ("locked_not_checked", "Imported toolpath not checked against the part, fixtures and stock: check it before posting".to_string())
        }
        FindingKind::LockedModelChanged { import } => {
            ("locked_model_changed", format!("Imported toolpath made for an older version of model {import}: not checked against this model"))
        }
        FindingKind::LockedMovesMissing => {
            ("locked_moves_missing", "Imported toolpath's moves are missing or damaged: import the job again".to_string())
        }
        FindingKind::LockedHolderUnproved { reason } => ("locked_holder_unproved", format!("Holder clearance not proved ({reason})")),
        FindingKind::ManualPassThrough { lines, moves } => (
            "manual_pass_through",
            if *moves {
                format!(
                    "{lines} typed NC lines posted as typed, not checked or simulated. They can move the machine or change the tool: run them single block the first time"
                )
            } else {
                format!("{lines} typed NC lines posted as typed, not checked or simulated")
            },
        ),
        FindingKind::ImportGap { text } => ("import_gap", format!("Not carried over from the imported job: {text}")),
        FindingKind::Pasted { check } => ("pasted", check.words(&|mm| length(mm, units, true))),
        FindingKind::ImportNotCompared => {
            ("import_not_compared", "Rebuilt from an imported job, not yet compared with its original toolpath".to_string())
        }
        FindingKind::ImportOriginalActive { original } => {
            ("import_original_active", format!("The original imported toolpath {original} is also on: both would cut"))
        }
        FindingKind::DeepFirstCut { over, depth } => (
            "deep_first_cut",
            format!("The first pass cuts {} deep: {} of stock still stands over its top", length(*depth, units, true), length(*over, units, true)),
        ),
        FindingKind::ImportCutsDeeper { by, cell, at_least } => (
            "import_cuts_deeper",
            format!(
                "Cuts {} {} deeper or wider than the original imported toolpath ({} grid)",
                if *at_least { "at least" } else { "up to" },
                length(*by, units, true),
                length(*cell, units, true)
            ),
        ),
        FindingKind::ImportLeavesMore { by, cell, at_least } => (
            "import_leaves_more",
            format!(
                "Leaves {} {} more than the original imported toolpath ({} grid)",
                if *at_least { "at least" } else { "up to" },
                length(*by, units, true),
                length(*cell, units, true)
            ),
        ),
        FindingKind::ImportCompareCoarse { cell } => (
            "import_compare_coarse",
            format!("Matches the original imported toolpath, but only checked on a {} grid, coarser than the tolerance", length(*cell, units, true)),
        ),
        FindingKind::AngleProbeNotFirst { before } => (
            "angle_probe_not_first",
            format!("Angle probe not first in its setup: {before} runs before it, on the part before its angle is corrected"),
        ),
        FindingKind::Other => ("other", format!("Warning {place}")),
    };
    SheetFinding { kind: kind.to_string(), at, text }
}

/// A length in mm written in the sheet's units (3 places in mm, 4 in inches). With `unit` it names
/// its unit, and says both when the sheet does; without, it is a position (`X0.5000`) in the first
/// unit alone, as the control shows it.
fn length(mm: f64, units: SheetUnits, unit: bool) -> String {
    if !mm.is_finite() {
        return "?".to_string();
    }
    if unit { units.write(|u| length_one(mm, u, true)) } else { length_one(mm, units.first, false) }
}

/// Sizes as the shop writes them: `4.5" x 2.25" x 1"`.
fn size(mm: &[f64], units: SheetUnits) -> String {
    mm.iter().map(|v| length(*v, units, true)).collect::<Vec<_>>().join(" x ")
}

fn length_one(mm: f64, units: DisplayUnits, unit: bool) -> String {
    let (v, places, name) = match units {
        DisplayUnits::Millimetres => (mm, 3, " mm"),
        DisplayUnits::Inches => (mm / 25.4, 4, "\""),
    };
    // No "-0.000".
    let v = if (v * 10f64.powi(places)).round() == 0.0 { 0.0 } else { v };
    format!("{v:.prec$}{}", if unit { name } else { "" }, prec = places as usize)
}

/// `t`'s row in a setup's tool list, added when it is not there yet.
fn tool_entry<'a>(
    tools: &'a mut Vec<SheetTool>,
    t: &Tool,
    input: &SheetInput<'_>,
    setup: &str,
    warnings: &mut Vec<String>,
) -> Option<&'a mut SheetTool> {
    match tools.iter().position(|x| x.id == t.id) {
        Some(i) => tools.get_mut(i),
        None => {
            let mut entry = sheet_tool(t);
            entry.picture = input.tool_pictures.get(&t.id).and_then(|n| plain_file_name(setup, n, warnings));
            tools.push(entry);
            tools.last_mut()
        }
    }
}

/// The numbers of the tools a Manual NC entry's typed lines call; none for any other operation.
fn typed_tools(op: &Operation) -> Vec<u32> {
    match &op.kind {
        OperationKind::ThreeAxis(Strategy::ManualNc(m)) | OperationKind::Positional { strategy: Strategy::ManualNc(m), .. } => m.tools_called(),
        _ => Vec::new(),
    }
}

fn sheet_tool(t: &Tool) -> SheetTool {
    SheetTool {
        id: t.id.clone(),
        number: t.number,
        length_offset: t.length_offset,
        diameter_offset: t.diameter_offset,
        kind: t.kind,
        description: t.description.clone(),
        vendor: t.vendor.clone(),
        product_id: t.product_id.clone(),
        diameter: finite(t.diameter),
        corner_radius: finite(t.corner_radius),
        tip_angle: t.tip_angle.and_then(finite).map(f64::to_degrees),
        flutes: t.flutes,
        flute_length: finite(t.flute_length),
        stick_out: finite(t.body_length),
        overall_length: finite(t.overall_length),
        holder: t.holder.as_ref().map(|h| h.description.clone()),
        holder_product_id: t.holder.as_ref().and_then(|h| h.product_id.clone()),
        manual_tool_change: t.manual_tool_change,
        picture: None,
        min_z: None,
        max_spindle_rpm: None,
        max_feed: None,
        cutting_distance: 0.0,
        rapid_distance: 0.0,
        operations: Vec::new(),
    }
}

fn finite(v: f64) -> Option<f64> {
    v.is_finite().then_some(v)
}
fn min_opt(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (x, None) | (None, x) => x,
    }
}
fn max_opt(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (x, None) | (None, x) => x,
    }
}

fn stock_size(stock: &Stock) -> Option<[f64; 3]> {
    stock_box(stock).and_then(box_size)
}

/// A box, cylinder or tube stock's bounding box; its coordinates are the setup's WCS already.
fn stock_box(stock: &Stock) -> Option<BoxWcs> {
    let b = match stock {
        Stock::Box { min, max, .. } => BoxWcs { min: *min, max: *max },
        Stock::Cylinder { center, radius, z_min, z_max } | Stock::Tube { center, outer_radius: radius, z_min, z_max, .. } => {
            BoxWcs { min: [center[0] - radius, center[1] - radius, *z_min], max: [center[0] + radius, center[1] + radius, *z_max] }
        }
        Stock::Body { .. } | Stock::FromSetup { .. } => return None,
    };
    box_size(b).map(|_| b)
}

fn box_size(b: BoxWcs) -> Option<[f64; 3]> {
    let size = [b.max[0] - b.min[0], b.max[1] - b.min[1], b.max[2] - b.min[2]];
    size.iter().all(|v| v.is_finite() && *v >= 0.0).then_some(size)
}

fn orientation_words(op: &Operation) -> &'static str {
    match op.kind {
        OperationKind::ThreeAxis(_) => "3-axis",
        OperationKind::Positional { .. } => "3+2",
        OperationKind::MultiAxis(_) => "simultaneous",
    }
}

/// Whether a probing of walls touches a top before them, which its type does not say.
fn sets_z_first(op: &Operation, path: Option<&Toolpath>) -> bool {
    let (OperationKind::ThreeAxis(Strategy::Probe(p)) | OperationKind::Positional { strategy: Strategy::Probe(p), .. }) = &op.kind else {
        return false;
    };
    let on_top = |m: &Move| matches!(m.kind, MoveKind::Probe { cycle: ProbeCycle::Surface { axis: ProbeAxis::Z, .. }, .. });
    p.probe != ProbeKind::SurfaceZ && path.is_some_and(|t| t.moves.iter().any(on_top))
}

/// A contour's tabs in shop words, `None` without tabs.
fn tabs_words(op: &Operation, units: SheetUnits) -> Option<String> {
    use solidcraft_cam_model::TabPlacement;
    let (OperationKind::ThreeAxis(Strategy::Contour2d { tabs: Some(t), .. })
    | OperationKind::Positional { strategy: Strategy::Contour2d { tabs: Some(t), .. }, .. }) = &op.kind
    else {
        return None;
    };
    let where_ = match &t.placement {
        TabPlacement::Even { count: 1 } => "1 tab on each loop".to_string(),
        TabPlacement::Even { count } => format!("{count} tabs on each loop"),
        TabPlacement::At { points } if points.len() == 1 => "1 tab at a picked spot".to_string(),
        TabPlacement::At { points } => format!("{} tabs at picked spots", points.len()),
    };
    let over = if t.ramp { "ramped over at 45°" } else { "square (straight up and down)" };
    Some(format!("{where_}, {} wide, {} tall, {over}", length(t.width, units, true), length(t.height, units, true)))
}

fn strategy_words(op: &Operation) -> String {
    use solidcraft_cam_model::{DrillCycle, MultiAxisStrategy};
    let s = match &op.kind {
        OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => s,
        OperationKind::MultiAxis(m) => {
            return match m {
                MultiAxisStrategy::Swarf { .. } => "Swarf",
                MultiAxisStrategy::MultiAxisContour { .. } => "Multi-axis contour",
                MultiAxisStrategy::Flow { .. } => "Flow",
                MultiAxisStrategy::Locked(_) => "Imported toolpath (multi-axis)",
            }
            .to_string();
        }
    };
    match s {
        Strategy::Face { .. } => "Face",
        Strategy::Contour2d { .. } => "2D contour",
        Strategy::Pocket2d { .. } => "2D pocket",
        Strategy::Adaptive2d { .. } => "2D adaptive",
        Strategy::Slot { .. } => "Slot",
        Strategy::Chamfer2d { .. } => "2D chamfer",
        Strategy::Drill { cycle, .. } => match cycle {
            DrillCycle::Drill { .. } => "Drill",
            DrillCycle::Peck { .. } => "Drill (peck)",
            DrillCycle::ChipBreak { .. } => "Drill (chip break)",
            DrillCycle::Tap { .. } => "Tap",
            DrillCycle::Bore { .. } => "Bore",
        },
        Strategy::ThreadMill { .. } => "Thread mill",
        Strategy::Bore { .. } => "Helical bore",
        Strategy::Trace { .. } => "Trace",
        Strategy::Adaptive3d { .. } => "3D adaptive",
        Strategy::Parallel3d { .. } => "Parallel",
        Strategy::Flow3d { .. } => "Flow",
        Strategy::Blend3d { .. } => "Blend",
        Strategy::Scallop3d { .. } => "Scallop",
        Strategy::Pencil3d { .. } => "Pencil",
        Strategy::Contour3d { .. } => "3D contour",
        Strategy::SteepShallow3d { .. } => "Steep and shallow",
        Strategy::Engrave(_) => "Engrave",
        Strategy::Probe(p) => return format!("Probe: {}", probe_name(p.probe)),
        Strategy::Scribe { .. } => "Scribe",
        Strategy::DovetailFlanks { .. } => "Dovetail flanks",
        Strategy::Locked(_) => "Imported toolpath",
        Strategy::ManualNc(m) => return manual_name(&m.action),
    }
    .to_string()
}

/// A Manual NC entry in shop words: "Stop: FLIP PART", "Optional stop", "Dwell 2 s",
/// "Comment: ...", "Typed NC lines (3)", "Tool break check".
fn manual_name(a: &solidcraft_cam_model::ManualAction) -> String {
    use solidcraft_cam_model::ManualAction as A;
    match a {
        A::Comment { text } => format!("Comment: {}", text.trim().to_uppercase()),
        A::Stop { text } if text.trim().is_empty() => "Stop".to_string(),
        A::Stop { text } => format!("Stop: {}", text.trim().to_uppercase()),
        A::OptionalStop => "Optional stop".to_string(),
        A::Dwell { seconds } => format!("Dwell {} s", trim_number(*seconds)),
        A::PassThrough { lines } => format!("Typed NC lines ({})", lines.len()),
        A::BreakCheck { .. } => "Tool break check".to_string(),
    }
}

/// A number with at most three decimals and no trailing zeros ("2", "0.5").
fn trim_number(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0');
    s.trim_end_matches('.').to_string()
}

/// A probe type in the words the shop's probing forms use.
pub fn probe_name(k: solidcraft_cam_model::ProbeKind) -> &'static str {
    use solidcraft_cam_model::ProbeKind as K;
    match k {
        K::SurfaceZ => "single surface Z",
        K::SurfaceX => "single surface X",
        K::SurfaceY => "single surface Y",
        K::RectBoss => "rectangular boss",
        K::RectPocket => "rectangular hole",
        K::WebX => "X web",
        K::WebY => "Y web",
        K::PocketX => "X channel",
        K::PocketY => "Y channel",
        K::Bore => "bore",
        K::Boss => "circular boss",
        K::AngleX => "X-plane angle",
        K::AngleY => "Y-plane angle",
        K::CornerExternal => "outside corner",
        K::CornerInternal => "inside corner",
    }
}

/// The shop's op number in a setup's name: `OP` (any case), then an optional space, `_` or `-`,
/// then digits, with no letter or digit glued on either side. `Op50 rough`, `OP 30`, `op-30`
/// and `OP010` (10) read; `Top 10` and `K4743OP50` do not.
pub fn op_number_in(name: &str) -> Option<u32> {
    let chars: Vec<char> = name.chars().collect();
    let mut i = 0;
    while i + 1 < chars.len() {
        let here = chars.get(i).copied().unwrap_or(' ');
        let next = chars.get(i + 1).copied().unwrap_or(' ');
        let before_ok = i == 0 || !chars.get(i - 1).is_some_and(|c| c.is_ascii_alphanumeric());
        if here.eq_ignore_ascii_case(&'o') && next.eq_ignore_ascii_case(&'p') && before_ok {
            let mut j = i + 2;
            if chars.get(j).is_some_and(|c| matches!(c, ' ' | '_' | '-')) {
                j += 1;
            }
            let start = j;
            while chars.get(j).is_some_and(char::is_ascii_digit) {
                j += 1;
            }
            if j > start && !chars.get(j).is_some_and(char::is_ascii_digit) {
                let digits: String = chars.get(start..j).map(|d| d.iter().collect()).unwrap_or_default();
                if let Ok(n) = digits.parse::<u32>() {
                    return Some(n);
                }
            }
        }
        i += 1;
    }
    None
}

/// The sheet as pretty-printed JSON.
pub fn to_json(sheet: &SetupSheet) -> Result<String, String> {
    serde_json::to_string_pretty(sheet).map_err(|e| format!("could not write the setup sheet: {e}"))
}

/// Reads a sheet, refusing anything that is not one or is newer than this reader.
pub fn from_json(text: &str) -> Result<SetupSheet, String> {
    #[derive(Deserialize)]
    struct Head {
        format: Option<String>,
        version: Option<u32>,
    }
    let head: Head = serde_json::from_str(text).map_err(|e| format!("not a setup sheet: {e}"))?;
    if head.format.as_deref() != Some(SHEET_FORMAT) {
        return Err(format!("not a setup sheet (format is not {SHEET_FORMAT:?})"));
    }
    match head.version {
        Some(v) if v <= SHEET_VERSION => {}
        Some(v) => return Err(format!("this setup sheet is version {v}; this SolidCraft reads up to {SHEET_VERSION}")),
        None => return Err("the setup sheet has no version".to_string()),
    }
    serde_json::from_str(text).map_err(|e| format!("the setup sheet is damaged: {e}"))
}

/// Names Windows keeps for devices, with or without an extension (`CON`, `nul.txt`, `COM1`).
pub(crate) fn windows_reserved(stem: &str) -> bool {
    let base = stem.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((base.starts_with("COM") || base.starts_with("LPT")) && base.len() == 4 && base.chars().last().is_some_and(|c| c.is_ascii_digit()))
}

/// The file name for a sheet: `OP50 ACME-1234 26-1177.sheet.json` from what is known, falling
/// back to the first setup's name, then `setup`. Characters Windows refuses in a name become `-`.
pub fn file_name(sheet: &SetupSheet) -> String {
    let op = sheet.job.op_number.or_else(|| sheet.setups.first().and_then(|s| s.op_number));
    let mut parts: Vec<String> = Vec::new();
    if let Some(op) = op {
        parts.push(format!("OP{op}"));
    }
    parts.extend(sheet.job.part_number.iter().cloned());
    parts.extend(sheet.job.work_order.iter().cloned());
    if parts.is_empty() {
        parts.extend(sheet.setups.first().map(|s| s.name.clone()));
    }
    let stem: String = parts.join(" ").chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '-' } else { c }).collect();
    let stem = stem.trim().trim_end_matches('.').chars().take(120).collect::<String>();
    let stem = if stem.is_empty() || windows_reserved(&stem) { format!("setup {stem}").trim().to_string() } else { stem };
    format!("{stem}{SHEET_FILE_SUFFIX}")
}
