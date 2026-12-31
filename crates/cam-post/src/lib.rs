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
//! The second is the Mazak post ([`mazak`]) for MAZATROL Smooth controls running EIA/ISO programs:
//! 3-axis milling, canned cycles and 3+2 positioning through inclined-plane machining (G68.2 with
//! G53.1), written from Mazak's own published programming data.
//!
//! Independence (AGENTS.md ground rules): no code, layout or expected output here comes from any
//! other CAM product's posts. Every G-code and its rules come from the control builder's public
//! manuals; every test value is worked out by hand from the toolpath's own geometry.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod arc;
mod format;
pub mod haas;
mod haas_read;
mod kinematics;
pub mod mazak;
mod writer;

#[cfg(test)]
mod tests;

pub use kinematics::RotaryKinematics;
pub use solidcraft_cam_model::{ControlSmoothing, ParkAtEnd, PostOptions, Units};

use solidcraft_cam_model::{Machine, ManualAction, MoveKind, Operation, OperationKind, Setup, Tool, Toolpath};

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
    /// For [`post_programs`]: the number and name of each program it makes, in order, one entry
    /// per piece that [`plan_programs`] lists. Empty: the first takes `program_number` and
    /// `comment`, and any more the numbers after it.
    pub program_names: Vec<(u32, String)>,
    /// Set when this is not the whole of the setup but some of its toolpaths.
    pub part_file: Option<PartFile<'a>>,
}

/// What a program with only some of a setup's toolpaths has to know of the rest. It is a whole
/// program all the same: it starts from the machine's own zero and states every code itself.
#[derive(Clone, Copy, Debug)]
pub struct PartFile<'a> {
    /// The programs that have to run before it, in order, as the operator knows them.
    pub run_first: &'a [String],
    /// The setup's toolpaths that aren't in it and stand above its last one, in the setup's order.
    pub left_out: &'a [Toolpath],
    /// Set when it goes on with a part a stopped program left on the machine: from its first toolpath
    /// to the setup's end, with nothing run before it. It starts with a stop.
    pub restart: Option<Restart<'a>>,
}

/// What a program that goes on with a stopped part says of the setup's toolpaths that aren't in it,
/// by name. Whether one was cut only the design knows, so it is told here.
#[derive(Clone, Copy, Debug)]
pub struct Restart<'a> {
    /// Posted before, ahead of the one it starts at.
    pub done: &'a [String],
    /// Not cut by any program posted so far, or not known to be.
    pub not_here: &'a [String],
}

/// The lines at the top of a part file: what has to run before it, and any lines typed by hand
/// that it goes without, which nothing here can judge.
pub(crate) fn part_file_lines(job: &PostJob<'_>) -> Vec<String> {
    let Some(part) = &job.part_file else { return Vec::new() };
    let typed =
        part.left_out.iter().filter(|tp| tp.moves.iter().any(|m| matches!(&m.kind, MoveKind::Manual { action: ManualAction::PassThrough { .. } })));
    let mut out = Vec::new();
    if let Some(restart) = part.restart {
        let start = job.setups.iter().flat_map(|s| s.toolpaths).find(|tp| !tp.moves.is_empty());
        out.extend(start.map(|tp| format!("STARTS AT: {}", op_name(&job.setups, &tp.operation))));
        for (says, which) in [("ALREADY DONE", restart.done), ("NOT IN HERE", restart.not_here)] {
            if !which.is_empty() {
                out.push(format!("{says}: {}", which.join(", ")));
            }
        }
        out.push("SAME PART, NOT MOVED SINCE".into());
        // No maker's page says what a `G255` does with no `G254` on, so none is written.
        // The setup's own toolpaths, generated or not: the stopped program may have had them.
        let tilted = |o: &Operation| !matches!(o.kind, OperationKind::ThreeAxis(_));
        if job.setups.iter().flat_map(|s| &s.setup.operations).any(tilted) {
            out.push("PRESS RESET FIRST, THE TILT MAY STILL BE ON".into());
        }
        out.push("TOOL CLEAR OF THE PART BEFORE START".into());
        out.push("A TOOL CHANGED SINCE NEEDS ITS LENGTH AND DIAMETER SET".into());
    } else {
        out.extend(part.run_first.iter().map(|name| format!("RUN {name} FIRST")));
    }
    out.into_iter().chain(typed.map(|tp| format!("TYPED LINES NOT IN HERE: {}", op_name(&job.setups, &tp.operation)))).collect()
}

/// The name an operation is shown by in the program (its comment, the left-out lines): the
/// operation's own name in the setup that holds it, else the toolpath's operation as it is (a
/// toolpath posted with no operations, such as a test's, names itself).
pub(crate) fn op_name<'a>(setups: &'a [PostSetup<'a>], id: &'a str) -> &'a str {
    // A blank name would give the operation an empty comment and so no section to read back by:
    // the id stands in for it (Vera, #498).
    setups.iter().flat_map(|s| s.setup.operations.iter()).find(|o| o.id == id && !o.name.trim().is_empty()).map_or(id, |o| o.name.as_str())
}

/// One setup and the toolpaths generated for it.
pub struct PostSetup<'a> {
    pub setup: &'a Setup,
    pub toolpaths: &'a [Toolpath],
}

/// Why a program could not be posted. Every message says what to change.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PostError {
    #[error("no post named `{0}`: this version posts `haas-ngc` and `mazak-smooth`")]
    UnknownPost(String),
    #[error("post options: {0}")]
    Options(String),
    #[error("program number {0} is outside 1 to 99999")]
    ProgramNumber(u32),
    #[error("{given} program numbers and names were given for {pieces} programs; give one per program")]
    ProgramNames { given: usize, pieces: usize },
    #[error("program number {0} is given to two programs of this job")]
    ProgramNumberTwice(u32),
    #[error("this job makes {0} programs (a hand-loaded tool gets its own); post it with post_programs")]
    SeveralPrograms(usize),
    #[error("tools `{0}` and `{1}` both have number T{2}; one program cannot tell them apart. Renumber one.")]
    DuplicateToolNumber(String, String, u32),
    #[error("toolpath `{operation}` uses tool `{tool}`, which is not in the document's tools")]
    MissingTool { operation: String, tool: String },
    #[error("work offset {0} does not exist on the control: use G54 to G59, or extended P1 to P99 (G154)")]
    WorkOffset(String),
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

/// The number of the post named `post`: raised when a change to what it writes is one to run in
/// single block again, so a machine it was proved on asks for that once more.
#[must_use]
pub fn revision(post: &str) -> u32 {
    match post {
        "haas-ngc" | "mazak-smooth" => 1,
        _ => 0,
    }
}

/// Something the programmer must know about a posted program (George, 2026-12-08: "I want
/// things to go through by default, the programmer takes all responsibility for what gets sent
/// out"). A post never holds a program back for it: it posts and lists it, and the caller shows
/// it with the program and on the setup sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PostWarning {
    /// The operation it is about (its toolpath's `operation`), or `None` for the whole program.
    pub operation: Option<String>,
    /// What happened, in shop words.
    pub text: String,
    /// The operation was left out of the program: the control has no correct code for one of its
    /// moves or codes. A comment `(<OPERATION> LEFT OUT: <why>)` stands where it would have been
    /// ([`PostWarning::comment`]), and the rest of the program is posted.
    pub left_out: bool,
}

impl PostWarning {
    /// A warning about operation `operation`; the operation is still posted.
    pub fn about(operation: &str, text: impl Into<String>) -> Self {
        Self { operation: Some(operation.to_string()), text: text.into(), left_out: false }
    }

    /// Operation `operation` was left out because `why`.
    pub fn left_out(operation: &str, why: impl Into<String>) -> Self {
        Self { operation: Some(operation.to_string()), text: why.into(), left_out: true }
    }

    /// The comment a post writes in the program for this warning (each post cuts it to what its
    /// control reads): `<OPERATION> LEFT OUT: <why>` for a left-out operation, else
    /// `WARNING <OPERATION>: <text>`, upper case.
    pub fn comment(&self) -> String {
        let op = self.operation.as_deref().unwrap_or("PROGRAM");
        let t = if self.left_out { format!("{op} LEFT OUT: {}", self.text) } else { format!("WARNING {op}: {}", self.text) };
        t.to_uppercase()
    }
}

/// What starts every line of a programmer's note in a program, so none can be read back as an
/// operation's own comment or as a tool loaded by hand.
pub(crate) const NOTE: &str = "NOTE: ";

/// The programmer's note to the operator on operation `id`, as the program's comment lines: each
/// typed line apart, broken between words where it is longer than a comment. Signs a control may
/// take for something else inside a comment are written as words. Empty when it has none.
pub(crate) fn note_lines(setups: &[PostSetup<'_>], id: &str) -> Vec<String> {
    let Some(op) = setups.iter().flat_map(|s| s.setup.operations.iter()).find(|o| o.id == id) else { return Vec::new() };
    let width = format::COMMENT_WIDTH - NOTE.len();
    let mut out = Vec::new();
    for typed in op.note.lines() {
        let said = typed.replace('%', " PCT").replace(';', ",").replace('\u{b0}', " DEG").replace('\u{b1}', "+/-");
        let mut line = String::new();
        for word in said.split_whitespace() {
            for piece in word.chars().collect::<Vec<_>>().chunks(width) {
                if !line.is_empty() && line.chars().count() + 1 + piece.len() > width {
                    out.push(format!("{NOTE}{line}"));
                    line.clear();
                }
                if !line.is_empty() {
                    line.push(' ');
                }
                line.extend(piece);
            }
        }
        if !line.is_empty() {
            out.push(format!("{NOTE}{line}"));
        }
    }
    out
}

/// The lines over a toolpath's moves in a program, the shop's way: its name, that it was made here
/// for one that was out of date, and the programmer's note.
pub(crate) fn header_of(setups: &[PostSetup<'_>], tp: &Toolpath) -> Vec<String> {
    let name = op_name(setups, &tp.operation);
    // The name is one comment line, cut as the reader knows it by.
    let mut out = vec![format::comment_text(name)];
    out.extend(made_here_comment(tp, name));
    out.extend(note_lines(setups, &tp.operation));
    out
}

/// The comment over an operation brought from another program whose own toolpath was out of date
/// there, so what follows was made here and nobody has seen it run.
/// `None` for any other. Post's own list says it already, so it is no [`PostWarning`].
pub(crate) fn made_here_comment(toolpath: &Toolpath, name: &str) -> Option<String> {
    let text = "its toolpath was out of date, this one was made new. Check it before it cuts";
    solidcraft_cam_model::made_without_original(&toolpath.findings).then(|| PostWarning::about(name, text).comment())
}

/// The red line for a tool that runs with an offset number that is not its own tool number, or
/// `None` when they match: T6 with H5 is cut with whatever length is stored for T5, which can
/// crash (Integrator Iggy, 2026-12-23: a library tool added at another number kept its old H and
/// D). Said for a tool set that way on purpose too: the programmer answers for it, and the
/// program is posted as it stands. `posts_d` is whether this control's post writes the tool's
/// diameter offset anywhere.
pub(crate) fn offset_warning(tool: &Tool, posts_d: bool) -> Option<PostWarning> {
    let (t, h, d) = (tool.number, tool.length_offset, tool.diameter_offset);
    let wrong = match (h != t, posts_d && d != t) {
        (false, false) => return None,
        (true, false) => format!("H{h} is not T{t}'s own offset"),
        (false, true) => format!("D{d} is not T{t}'s own offset"),
        (true, true) => format!("H{h} and D{d} are not T{t}'s own offsets"),
    };
    let runs = if posts_d { format!("H{h} and D{d}") } else { format!("H{h}") };
    let text = format!("T{t} ({}) runs with {runs}: {wrong}", tool.description);
    Some(PostWarning { operation: None, text, left_out: false })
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
    /// What the programmer must know about this program, in program order: see [`PostWarning`].
    pub warnings: Vec<PostWarning>,
}

/// One program [`post_programs`] would make: see [`plan_programs`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    /// The tool loaded by hand for this program, if it is a hand-loaded tool's program.
    pub hand_loaded_tool: Option<u32>,
    /// The tool numbers it uses, in the order they first cut.
    pub tools: Vec<u32>,
}

/// The programs [`post_programs`] would make of `job`, without posting them (see
/// [`haas::plan_programs`]).
pub fn plan_programs(job: &PostJob<'_>) -> Result<Vec<Piece>, PostError> {
    match job.machine.post.as_str() {
        // The split into programs does not depend on the control.
        "haas-ngc" | "mazak-smooth" => haas::plan_programs(job),
        other => Err(PostError::UnknownPost(other.to_string())),
    }
}

/// Post `job` as one or more programs with the post its machine names: a tool marked
/// `manual_tool_change` gets a program of its own (see [`haas::post_programs`]).
pub fn post_programs(job: &PostJob<'_>) -> Result<Vec<Program>, PostError> {
    match job.machine.post.as_str() {
        "haas-ngc" => haas::post_programs(job),
        "mazak-smooth" => mazak::post_programs(job),
        other => Err(PostError::UnknownPost(other.to_string())),
    }
}

/// Post `job` with the post its machine names (`Machine::post`), as one program; a job with a
/// hand-loaded tool needs [`post_programs`]. The warnings are left out: see
/// [`post_with_warnings`].
pub fn post(job: &PostJob<'_>) -> Result<String, PostError> {
    post_with_warnings(job).map(|(text, _)| text)
}

/// [`post`], with what the programmer must know about the program ([`PostWarning`]).
pub fn post_with_warnings(job: &PostJob<'_>) -> Result<(String, Vec<PostWarning>), PostError> {
    let (text, mut warnings) = match job.machine.post.as_str() {
        "haas-ngc" => haas::post_with_warnings(job),
        "mazak-smooth" => mazak::post_with_warnings(job),
        other => Err(PostError::UnknownPost(other.to_string())),
    }?;
    warnings.extend(shared_names(job));
    Ok((text, warnings))
}

/// Vera on #498: the program calls each operation by its name, so two posted operations with
/// the same name (as the comment writes it) get the same section, and the machine check reads
/// them back as one. Said once for each later one.
fn shared_names(job: &PostJob<'_>) -> Vec<PostWarning> {
    let posted: Vec<&str> = job.setups.iter().flat_map(|s| s.toolpaths.iter()).map(|t| t.operation.as_str()).collect();
    let mut seen: Vec<(String, &str)> = Vec::new();
    let mut out = Vec::new();
    for o in job.setups.iter().flat_map(|s| s.setup.operations.iter()).filter(|o| posted.contains(&o.id.as_str())) {
        let name = format::comment_text(op_name(&job.setups, &o.id));
        if seen.iter().any(|(n, id)| *n == name && *id != o.id) {
            out.push(PostWarning::about(
                &o.id,
                format!(
                    "another operation is also called \"{}\": the program's comments can't tell them apart, so give each its own name",
                    o.name.trim()
                ),
            ));
        } else if !seen.iter().any(|(_, id)| *id == o.id) {
            seen.push((name, &o.id));
        }
    }
    out
}
