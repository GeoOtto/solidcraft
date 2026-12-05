//! SolidCraft CAM: posts.
//!
//! A post turns the machine-independent [`Toolpath`]s of `solidcraft-cam-model` into the program
//! text one control runs. Input: the toolpaths of each setup, the document's tools, the
//! [`Machine`] and, for a machine with rotary axes, its [`RotaryKinematics`]. Output: the program
//! as text. Nothing here touches the kernel.
//!
//! The first post is the Haas Next Generation Control mill post ([`haas`]), written from Haas's
//! published mill programming documentation: 3-axis milling, canned drilling cycles, 3+2
//! positioning through Dynamic Work Offset (G254) and simultaneous 5-axis through Tool Center
//! Point Control (G234) on B/C trunnion machines.
//!
//! Independence (AGENTS.md ground rules): no code, layout or expected output here comes from any
//! other CAM product's posts. Every G-code and its rules come from the control builder's public
//! manuals; every test value is worked out by hand from the toolpath's own geometry.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod arc;
mod format;
pub mod haas;
mod kinematics;
mod writer;

#[cfg(test)]
mod tests;

pub use kinematics::RotaryKinematics;

use solidcraft_cam_model::{Machine, Setup, Tool, Toolpath};

/// Everything one program is made from.
pub struct PostJob<'a> {
    /// The program number (Haas: `O00001` to `O99999`).
    pub program_number: u32,
    /// The program's name, posted as a comment on the program number line.
    pub comment: String,
    pub machine: &'a Machine,
    /// The document's tools; each toolpath names one by id.
    pub tools: &'a [Tool],
    /// The setups in machining order, each with its toolpaths in order.
    pub setups: Vec<PostSetup<'a>>,
    /// The machine's rotary kinematics; required when a toolpath tilts the tool.
    pub kinematics: Option<&'a dyn RotaryKinematics>,
    pub options: PostOptions,
}

/// One setup and the toolpaths generated for it.
pub struct PostSetup<'a> {
    pub setup: &'a Setup,
    pub toolpaths: &'a [Toolpath],
}

/// Output units. The model is millimetres; the program may be either.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Units {
    /// G20; the shop's default.
    #[default]
    Inch,
    /// G21.
    Millimetre,
}

/// The control's contour smoothing (Haas G187): a level for roughing and one for finishing,
/// chosen per toolpath section by `MoveKind::Section { finishing }`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Smoothing {
    /// G187 P level (1 rough, 2 medium, 3 finish on Haas) for sections not marked finishing.
    pub rough: u8,
    /// G187 P level for finishing sections.
    pub finish: u8,
    /// Optional corner tolerance (G187 E), mm.
    pub tolerance: Option<f64>,
}

/// Choices a programmer makes per program; none changes what the toolpath cuts.
#[derive(Clone, Debug, PartialEq)]
pub struct PostOptions {
    pub units: Units,
    /// Block numbers: `Some(step)` writes `N` words counting up by `step`.
    pub sequence_numbers: Option<u32>,
    /// Contour smoothing; `None` leaves the control's setting alone.
    pub smoothing: Option<Smoothing>,
    /// After a tool change, call the next tool to the ready position (`T<n>` on its own).
    pub prestage_next_tool: bool,
    /// At the end, bring the table to the front (`G53 Y0.`) for unloading.
    pub park_table_forward: bool,
    /// Split arcs so no block turns through more than this many radians; `None` posts a whole
    /// arc (a full circle included) in one block, which the Haas control takes.
    pub max_arc_sweep: Option<f64>,
    /// Chord tolerance, mm, for arcs the control cannot take as G02/G03 (not in the XY, ZX or
    /// YZ plane, or in a simultaneous 5-axis toolpath), which are posted as short lines.
    pub chord_tolerance: f64,
}

impl Default for PostOptions {
    fn default() -> Self {
        Self {
            units: Units::Inch,
            sequence_numbers: None,
            smoothing: None,
            prestage_next_tool: true,
            park_table_forward: false,
            max_arc_sweep: None,
            chord_tolerance: 0.002,
        }
    }
}

/// Why a program could not be posted. Every message says what to change.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PostError {
    #[error("no post named `{0}`: this version posts `haas-ngc`")]
    UnknownPost(String),
    #[error("program number {0} is outside 1 to 99999")]
    ProgramNumber(u32),
    #[error("this job makes {0} programs (a hand-loaded tool gets its own); post it with post_programs")]
    SeveralPrograms(usize),
    #[error("tools `{0}` and `{1}` both have number T{2}; one program cannot tell them apart. Renumber one.")]
    DuplicateToolNumber(String, String, u32),
    #[error("toolpath `{operation}` uses tool `{tool}`, which is not in the document's tools")]
    MissingTool { operation: String, tool: String },
    #[error("work offset {0} does not exist on the control: use G54 to G59, or extended P1 to P99 (G154)")]
    WorkOffset(String),
    #[error(
        "operation `{0}` asks for cutter compensation `{1}` at the control (G41/G42); its toolpath is already offset by the computer, so posting it would cut a whole tool radius too much. Set it to Computer."
    )]
    Compensation(String, String),
    #[error("toolpath `{0}`: {1}")]
    Toolpath(String, String),
    #[error("toolpath `{0}` tilts the tool, and no rotary kinematics was given for machine `{1}`")]
    NoKinematics(String, String),
    #[error("toolpath `{0}`: the machine cannot reach this tool axis: {1}")]
    Unreachable(String, String),
}

/// Whether the post named `post` has a text engraving cycle of the control's own (Haas G47), so
/// serial numbers can be engraved; a post without one can only cut fixed text from its strokes.
pub fn supports_text_engraving(post: &str) -> bool {
    post == "haas-ngc"
}

/// One program of a job: what [`post_programs`] returns for each file to send to the machine.
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    /// The program number (`O` word).
    pub number: u32,
    /// The name on its `O` line.
    pub name: String,
    pub text: String,
    /// The tool the operator loads by hand before running it, for a hand-loaded tool's program.
    pub hand_loaded_tool: Option<u32>,
}

/// Post `job` as one or more programs with the post its machine names: a tool marked
/// `manual_tool_change` gets a program of its own (see [`haas::post_programs`]).
pub fn post_programs(job: &PostJob<'_>) -> Result<Vec<Program>, PostError> {
    match job.machine.post.as_str() {
        "haas-ngc" => haas::post_programs(job),
        other => Err(PostError::UnknownPost(other.to_string())),
    }
}

/// Post `job` with the post its machine names (`Machine::post`), as one program; a job with a
/// hand-loaded tool needs [`post_programs`].
pub fn post(job: &PostJob<'_>) -> Result<String, PostError> {
    match job.machine.post.as_str() {
        "haas-ngc" => haas::post(job),
        other => Err(PostError::UnknownPost(other.to_string())),
    }
}
