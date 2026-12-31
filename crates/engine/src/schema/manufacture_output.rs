//! Typed contracts for what the Manufacture workspace makes from a setup: the simulation
//! (`cam.simulate`), the posted program and its setup sheet (`cam.post`), and the job the design
//! was opened for (`cam.job`, `cam.job.set`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Simulate one setup's toolpaths.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SimulateParams {
    /// The setup's id.
    pub setup: String,
    /// Check the cutting edges of every operation against the part, also those whose strategy
    /// made the toolpath against the part itself (3D roughing and finishing), which are otherwise
    /// left out as they cannot cut into it (George, 2026-12-10). Slow on a big 3D finish.
    #[serde(default)]
    pub check_every_operation: bool,
    /// Dimensions on the setup sheet and in the red lines in both units, the design's first:
    /// `0.4724" [12.000 mm]`. Without it: true.
    #[serde(default)]
    pub dual_units: Option<bool>,
}

/// One operation's share of a simulation.
#[derive(Clone, Debug, Default, PartialEq, Serialize, JsonSchema)]
pub struct SimulatedOperation {
    /// The operation's id.
    pub operation: String,
    pub name: String,
    /// False when the operation has no toolpath yet; its numbers are then zero.
    pub generated: bool,
    /// mm at feed.
    pub cutting_distance: f64,
    /// mm at rapid.
    pub rapid_distance: f64,
    /// Seconds at the programmed feeds.
    pub feed_time: f64,
    /// Seconds at the machine's rapid rate; `null` without a machine.
    pub rapid_time: Option<f64>,
    /// Lowest and highest tool tip, mm, in the setup's WCS.
    pub min_z: Option<f64>,
    pub max_z: Option<f64>,
}

/// Something the simulation found wrong.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct SimulationIssue {
    /// The operation it happens in.
    pub operation: String,
    /// `rapid_into_stock`, `holder_hits_stock`, `shank_rubs_stock` and `shank_hits_stock` (on a feed move: it rubs, or is driven in), `spindle_hits_stock`, `gouge` (the tool cuts into the part),
    /// `part_collision` (the shank or holder in the part, or the tool in it on a rapid),
    /// `fixture` (any part of the tool touches a fixture), `drills_into_fixture` (a hole's own
    /// toolpath feeds into the fixture under it), `plunges_into_stock` (straight down into stock
    /// with a tool that isn't center cutting), `travel`, `unreachable` or
    /// `not_generated`. The first three of the part's (`gouge`, `part_collision`, `fixture`) are
    /// the ones Post holds for.
    pub kind: String,
    /// What happened, in words.
    pub message: String,
    /// Where the tool tip was, mm, in the setup's WCS, when known.
    pub at: Option<[f64; 3]>,
    /// How deep, mm, when it is a depth.
    #[serde(default)]
    pub depth: Option<f64>,
    /// `depth` is only to the nearest face of the part or fixture: the tool may be in deeper.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub at_least: bool,
    /// Where the tool tip was in the design's coordinates (to show it in the viewport).
    #[serde(default)]
    pub design_at: Option<[f64; 3]>,
    /// The move's index in the operation's toolpath (from 0), when it happens at a move: where
    /// the playback marks it.
    #[serde(default)]
    pub move_index: Option<usize>,
    /// The other moves of the same operation this one line stands for (the stock check's "may
    /// touch" lines are folded into one per operation): each is marked like `move_index`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_at: Vec<usize>,
    /// Within what the stock check can tell apart, so it may be no hit at all: said after every
    /// plain hit, never before one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub may_touch: bool,
    /// It happens on a rapid move: said before every hit at feed, however deep that one is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rapid: bool,
}

/// The result of `cam.simulate`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, JsonSchema)]
pub struct SimulateResult {
    pub setup: String,
    /// The setup's operations that are not suppressed, in program order.
    pub operations: Vec<SimulatedOperation>,
    /// Totals over the operations, in every vise the setup is cut in; so are the operations' own.
    pub cutting_distance: f64,
    pub rapid_distance: f64,
    pub feed_time: f64,
    pub rapid_time: Option<f64>,
    /// Feed time plus rapid time, seconds; `null` without a machine. Shown with
    /// `cycle_time_leaves_out`.
    pub cycle_time: Option<f64>,
    /// What `cycle_time` does not count, in plain words.
    pub cycle_time_leaves_out: Vec<String>,
    /// True once the toolpaths were checked against the stock, the part and the fixtures. False
    /// means only the times and distances were worked out; `warnings` says why.
    pub checked: bool,
    /// What the checks found; empty when nothing was found (or nothing was checked).
    pub issues: Vec<SimulationIssue>,
    pub warnings: Vec<String>,
    /// What the part and fixture check could not check, and why (as in `cam.post`). Empty when
    /// every operation was checked against the part.
    pub unchecked: Vec<String>,
    /// The lines shown in red at the top: hits on the part, a fixture or the stock, what was not
    /// checked, operations left out. They hold nothing back (George, 2026-12-08).
    pub alerts: Vec<String>,
    /// The yellow lines of a tool's shank rubbing stock on a feed move, one for each operation.
    pub rubs: Vec<String>,
    /// Each operation an `unchecked` line is about, with that line: not clear in the tree's
    /// marks (Verify Vera on #575).
    pub unchecked_operations: Vec<UncheckedOperation>,
    /// Something was left unchecked that is no one operation's (the check failed or stopped, the
    /// stock, the setup's own findings): no operation reads as clear.
    pub unchecked_whole: bool,
    /// The shortest each toolpath's tool can stick out and still clear, for those whose tool has a
    /// holder and that were checked against the stock.
    pub stick_outs: Vec<ShortestStickOut>,
}

/// How far a toolpath's tool sticks out of its holder, and the shortest it could.
#[derive(Clone, Debug, Default, PartialEq, Serialize, JsonSchema)]
pub struct ShortestStickOut {
    pub operation: String,
    pub tool: String,
    /// What it sticks out now, mm.
    pub now: f64,
    /// The shortest at which the holder and the machine's spindle clear the stock left, the part
    /// in it and the fixtures, mm; `null` where it couldn't be told, or where the holder meets
    /// something and no longer one is known to clear it. For a tool used by several toolpaths take
    /// the longest of them, and none where one of them has none.
    pub shortest: Option<f64>,
    /// The holder or the spindle meets something as it sticks out now.
    pub too_short: bool,
}

/// An operation `cam.simulate` could not wholly check, and the line that says why.
#[derive(Clone, Debug, Default, PartialEq, Serialize, JsonSchema)]
pub struct UncheckedOperation {
    pub operation: String,
    pub why: String,
    /// The toolpath says it itself, in its own findings: not something this check found.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub own: bool,
}

/// What a post is for (the shop's program-name standard, rev F; George, 2026-12-23).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PostAsParam {
    /// The program at its revision now (`OP50`), over the one there, which goes to the archive.
    #[default]
    Program,
    /// A rough try, `OP50R1`, then `R2` ...; the one before it goes to the archive when it holds the same
    /// toolpaths.
    TryRough,
    /// A semi-finish try, `OP50S1`.
    TrySemiFinish,
    /// A finish try, `OP50F1`.
    TryFinish,
    /// A drill try, `OP50D1`.
    TryDrill,
    /// A try of anything else, `OP50T1`.
    TryOther,
    /// The tries are done: `OP50`, and every try goes to the archive. Said in red when the
    /// program is not the same as the last try.
    Proven,
    /// The next revision, `OP50B`; the earlier one goes to the archive.
    NextRevision,
}

/// Post one setup: write its program and, beside it, its setup sheet.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct PostParams {
    /// The setup's id.
    pub setup: String,
    /// One of the setup's saved programs, by id: its toolpaths, machine, name, number and folder.
    /// Without it: all of the setup's toolpaths, as the setup says.
    #[serde(default)]
    pub program: Option<String>,
    /// The program file to write. Without it: `<sheet folder>/OP<n>/<part>_OP<n>-1A.nc` (the shop's
    /// program name, proshop-project #14: the part is the K: part folder's name, stage and revision
    /// from the setup's name), from the job's sheet folder (`cam.job`) and the setup's op number.
    /// The setup sheet and its pictures go in a `Setup sheet` folder beside the program.
    #[serde(default)]
    pub path: Option<String>,
    /// With `path`: a different program already there goes to the archive first, as in the op's
    /// folder, and is not written over.
    #[serde(default)]
    pub keep_earlier: bool,
    /// The id of a machine in the program's machine list to post for, instead of the setup's own.
    #[serde(default)]
    pub machine: Option<String>,
    /// The control's program number (Haas `O` number, 1 to 99999). Without it: op x 100 + stage
    /// (`OP50` is 5001), the shop's rule; ops 90 to 99 are 8000 + op x 10 + stage (`OP98-1` is
    /// 8981). Never in the 9000s, and never one another setup of the job posts under.
    #[serde(default)]
    pub program_number: Option<u32>,
    /// What the post is for, which picks the program's ending and what happens to the earlier ones
    /// in the op's folder. Only for a post into the job's sheet folder (not with `path`).
    #[serde(default)]
    pub post_as: PostAsParam,
    /// The folder the machine reads its programs from: the program is written there. One of the same
    /// name that is there already may be running, so nothing is written then and `in_the_way` says so.
    #[serde(default)]
    pub machine_folder: Option<String>,
    /// With `machine_folder`: write the program into the op's folder of the part too. The setup
    /// sheet goes there either way.
    #[serde(default)]
    pub part_too: bool,
    /// With `machine_folder`: write over the program of the same name there. The part's archive keeps
    /// the old one.
    #[serde(default)]
    pub replace: bool,
    /// The try's number, for a `try_...` post. Without it: one more than the highest used.
    #[serde(default)]
    pub try_number: Option<u32>,
    /// Ignored: a post is always written now, whatever the checks find (George, 2026-12-08); what
    /// they find is in `alerts`. Kept so older callers are still read.
    #[serde(default)]
    pub anyway: bool,
    /// As `cam.simulate`'s `check_every_operation`.
    #[serde(default)]
    pub check_every_operation: bool,
    /// Post without running the part and stock checks (George, 2026-12-22: "why cant i post
    /// without checking the stock"). With `found` the lines are what a check already found on
    /// these same toolpaths (the Manufacture panel's background check); without it nothing was
    /// checked, which is said in red. Either way the program is written at once.
    #[serde(default)]
    pub skip_checks: bool,
    /// With `skip_checks`: the red lines the part and stock checks found on these toolpaths
    /// (`cam.simulate`'s `alerts`), put first in `alerts` and on the sheet. Empty: checked and
    /// nothing found.
    #[serde(default)]
    pub found: Option<Vec<String>>,
    /// With `skip_checks`: the `rubs` of the same `cam.simulate`, said again and put on the sheet.
    #[serde(default)]
    pub rubs: Vec<String>,
    /// Dimensions on the setup sheet and in the red lines in both units, the design's first:
    /// `0.4724" [12.000 mm]`. Without it: true.
    #[serde(default)]
    pub dual_units: Option<bool>,
}

/// One operation's time in the posted program, seconds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, JsonSchema)]
pub struct OperationTime {
    pub operation: String,
    /// Moves at a feed.
    pub feed: f64,
    /// Rapids, homes and the moves to and from a tool change.
    pub rapid: f64,
    /// Table turns.
    pub rotary: f64,
    pub tool_change: f64,
    pub dwell: f64,
}

/// A program in the machine's folder that a post did not write over.
#[derive(Clone, Debug, Default, PartialEq, Serialize, JsonSchema)]
pub struct InTheWay {
    /// Its name without the ending.
    pub name: String,
    /// The next try that is free there, and its number (`cam.post`'s `try_number`); `null` for a program
    /// that isn't a try.
    pub next: Option<String>,
    pub next_number: Option<u32>,
}

/// The result of `cam.post`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, JsonSchema)]
pub struct PostResult {
    pub setup: String,
    /// The folder the files went into.
    pub folder: String,
    /// The program file written; `null` when no program could be written yet (`warnings` says why).
    pub program: Option<String>,
    /// Every program file written, `program` first: a tool loaded by hand gets a program of its
    /// own, named with its program number.
    pub programs: Vec<String>,
    /// The setup sheet file written in the `Setup sheet` folder beside it (`crates/cam-sheet/SCHEMA.md`).
    pub sheet: String,
    /// Lines in the program.
    pub lines: usize,
    /// The posted program's time on the machine, seconds, tool changes included: never the whole
    /// time, so shown with `cycle_time_leaves_out`. `null` when nothing was posted; feed time
    /// plus rapid time for a control whose programs are not read back.
    pub cycle_time: Option<f64>,
    /// What `cycle_time` does not count, in plain words.
    pub cycle_time_leaves_out: Vec<String>,
    /// The posted time split by operation, in program order; an operation left out of the program
    /// is not in it. Empty when the program could not be read back.
    pub operation_times: Vec<OperationTime>,
    /// The yellow lines of a tool's shank rubbing stock on a feed move, as in `cam.simulate`.
    pub rubs: Vec<String>,
    pub warnings: Vec<String>,
    /// What the checks take as given or leave out every time, and what is taken care of already:
    /// nothing to look into or to do, so shown apart from `warnings`.
    pub details: Vec<String>,
    /// True only when Stop was pressed before the program was written: nothing was written.
    pub held: bool,
    /// Where a tool cuts into the part or touches a fixture (`gouge`, `part_collision`, `fixture`),
    /// deepest first. Said in `alerts`; the program is written all the same.
    pub part_hits: Vec<SimulationIssue>,
    /// Where a rapid takes the tool through material, or the shank or holder rubs material on a
    /// feed move (`rapid_into_stock`, `holder_hits_stock`, `shank_rubs_stock`), on the job's conservative in-process
    /// stock; one within the check's margin says "may touch". Said in `alerts`.
    pub stock_hits: Vec<SimulationIssue>,
    /// What the part check could not check, and why (an error, an operation left unchecked, the
    /// check stopped). Said in `alerts`.
    pub unchecked: Vec<String>,
    /// The lines shown in red at the top of the result, and first on the setup sheet: hits, what
    /// was not checked, operations left out of the program. They hold nothing back.
    pub alerts: Vec<String>,
    /// What to keep with the setup's saved program (`cam.program.posted`); `null` when no program
    /// was written.
    #[schemars(with = "Option<Value>")]
    pub posted: Option<solidcraft_doc::manufacture_program::LastPost>,
    /// The setup's toolpaths when it was posted, by id (`cam.program.posted`'s `toolpaths`): one
    /// made while the program was being written is not in it.
    pub toolpaths: Vec<String>,
    /// The programs of the op's folder that went to the archive for this one, by file name: the
    /// tries it was proven from, the try or revision before (`cam.program.posted`'s `archived`).
    pub archived: Vec<String>,
    /// Set when nothing was written because the machine's folder has a program of that name already.
    pub in_the_way: Option<InTheWay>,
}

/// Set the job the design is being programmed for. Every field left out is cleared.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct JobSetParams {
    /// The shop's Work Order, such as `26-1177`.
    #[serde(default)]
    pub work_order: Option<String>,
    /// The part number.
    #[serde(default)]
    pub part: Option<String>,
    /// The part's revision.
    #[serde(default)]
    pub rev: Option<String>,
    /// The shop's op number (the `n` of `OP<n>`).
    #[serde(default)]
    pub op: Option<u32>,
    /// The folder programs and sheets are filed under: each setup's files go in its `OP<n>` folder
    /// inside it.
    #[serde(default)]
    pub sheet_folder: Option<String>,
}

/// Set the short part name for a control that can't take the shop's whole program name.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ShortPartParams {
    /// 1 to 8 letters, digits or `+ - _ .`, such as `11D6`. Left out or empty: cleared, and the end
    /// of the part number is used.
    #[serde(default)]
    pub name: Option<String>,
}

/// The result of `cam.short_part.set`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ShortPart {
    pub name: Option<String>,
}

/// Read the job (takes nothing).
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct JobParams {}

/// The result of `cam.job` and `cam.job.set`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Job {
    /// `{work_order, part_number, revision, op_number, sheet_folder}`, each `null` when not given.
    #[schemars(with = "Value")]
    pub job: Value,
    /// A short line such as `WO 26-1177 · ACME-1234 rev B · OP50`; `null` when nothing was given.
    pub title: Option<String>,
}
