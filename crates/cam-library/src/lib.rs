//! SolidCraft CAM: tool library files.
//!
//! A tool library file is a [`ToolLibrary`] from `solidcraft-cam-model` as JSON, tagged with its
//! format (`"format": "solidcraft-tool-library/1"`) so later builds can upgrade it. This crate
//! reads one ([`read`]), checks every tool ([`check`]), writes one ([`write`]) and compares a
//! re-import with the library already in use, by tool id, before anything is replaced
//! ([`compare`], [`replace`]), and merges a save with changes someone else saved meanwhile, tool by
//! tool ([`merge`]).
//!
//! The file is SolidCraft's own: lengths in millimetres, angles in radians, feeds in mm/min,
//! speeds in rpm, whatever units the tools were made in. A shop's existing libraries reach
//! SolidCraft through the shop's own exporter writing this file; this crate reads no other CAM
//! product's format (`cam-plan/INTERFACES.md`). The file is described for exporter authors in
//! this crate's README.
//!
//! Every file is hostile input: a damaged tool is left out and reported, never a panic, and the
//! rest of the library still loads.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod check;
pub mod compare;
pub mod cusp;
pub mod feeds;
pub mod linked;
pub mod lookup;
pub mod materials;
pub mod merge;
pub mod shop_defaults;
pub mod tool_words;

use serde_json::{Map, Value};
use solidcraft_cam_model::{LoadoutStamp, Tool, ToolLibrary};
use solidcraft_format::{Family, FormatError, Formats, Newer};

pub use check::{Problem, Severity, ToolRef, check, check_tool, stamp_problem};
pub use compare::{Changed, Comparison, compare, replace};
pub use merge::{Conflict, Merged, Side, merge};

/// The largest tool library file read, in bytes. A real shop library is a few megabytes.
pub const MAX_FILE_BYTES: usize = 64 * 1024 * 1024;
/// The most tools one library may hold.
pub const MAX_TOOLS: usize = 20_000;

/// The tool library file family: its format tag and versions.
pub const FAMILY: Family<'static, LibraryError> = Family {
    app: "SolidCraft",
    noun: "tool library",
    prefix: "solidcraft-tool-library/",
    legacy_prefix: None,
    // A bare `ToolLibrary` with no tag (another SolidCraft tool's, or a hand-written one) reads as
    // format 1, which it is.
    untagged: Some(1),
    aliases: &[],
    formats: Formats { hand: &[], folded: &[], pending: &[] },
};

/// Why a tool library file was refused as a whole. A single bad tool is not a refusal: it is
/// left out and listed in [`Imported::problems`].
#[derive(Clone, Debug, PartialEq)]
pub enum LibraryError {
    /// The bytes are not JSON (or are nested too deeply to read).
    NotJson(String),
    /// The JSON is not a SolidCraft tool library, or its format can't be read.
    Format(FormatError),
    /// Larger than this build reads (bytes or tools).
    TooLarge(String),
    /// A tool library, but its name, source or tool list is damaged.
    Damaged(String),
    /// Refused on writing: these tools would not read back.
    Invalid(Vec<Problem>),
}

impl From<FormatError> for LibraryError {
    fn from(e: FormatError) -> Self {
        LibraryError::Format(e)
    }
}

impl std::fmt::Display for LibraryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LibraryError::NotJson(why) => write!(f, "not a tool library: {why}"),
            LibraryError::Format(e) => write!(f, "{e}"),
            LibraryError::TooLarge(why) => write!(f, "tool library too large: {why}"),
            LibraryError::Damaged(why) => write!(f, "damaged tool library: {why}"),
            LibraryError::Invalid(problems) => {
                write!(f, "tool library not saved: ")?;
                let errors: Vec<String> = problems.iter().filter(|p| p.severity == Severity::Error).map(|p| p.to_string()).collect();
                f.write_str(&errors.join("; "))
            }
        }
    }
}

impl std::error::Error for LibraryError {}

/// A library as read from a file, with what was found wrong in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Imported {
    /// The tools that read and passed [`check`], in file order.
    pub library: ToolLibrary,
    /// Every problem found: errors name the tools left out, warnings the tools kept.
    pub problems: Vec<Problem>,
    /// Set when a newer SolidCraft wrote the file: what it holds beyond this build was ignored.
    pub newer: Option<Newer>,
    /// The file's top-level fields this build doesn't read (a newer build's, or a `set_by` that
    /// didn't read), as they were: [`write_keeping`] puts them back, so writing the library from
    /// here never drops what another build wrote.
    pub unknown: Map<String, Value>,
}

impl Imported {
    /// The tools left out because of an error.
    pub fn left_out(&self) -> impl Iterator<Item = &Problem> {
        self.problems.iter().filter(|p| p.severity == Severity::Error)
    }
}

/// Read a tool library file. The file as a whole is refused only when it is not a tool library
/// at all, is too large, or its tool list is damaged; any tool that does not read or fails
/// [`check_tool`] is left out and reported, and the others load.
pub fn read(bytes: &[u8]) -> Result<Imported, LibraryError> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(LibraryError::TooLarge(format!("{} bytes, the limit is {MAX_FILE_BYTES}", bytes.len())));
    }
    let mut json: Value = serde_json::from_slice(bytes).map_err(|e| LibraryError::NotJson(e.to_string()))?;
    let (version, applied) = FAMILY.take_version(&mut json)?;
    let newer = FAMILY.newer(version, applied.as_deref());
    FAMILY.upgrade(&mut json, version, applied.as_deref())?;
    let Value::Object(mut obj) = json else {
        return Err(LibraryError::Damaged("expected a JSON object".into()));
    };
    let name = match obj.remove("name") {
        Some(Value::String(s)) => s,
        Some(_) => return Err(LibraryError::Damaged("`name` is not text".into())),
        None => return Err(LibraryError::Damaged("no `name`".into())),
    };
    let source = match obj.remove("source") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s),
        Some(_) => return Err(LibraryError::Damaged("`source` is not text".into())),
    };
    let entries = match obj.remove("tools") {
        Some(Value::Array(list)) => list,
        Some(_) => return Err(LibraryError::Damaged("`tools` is not a list".into())),
        None => return Err(LibraryError::Damaged("no `tools`".into())),
    };
    let mut problems = Vec::new();
    // The machine-list stamp: one that doesn't read is kept as it was (with the unknown fields)
    // and named, never a reason to refuse the library.
    let set_by = match obj.remove("set_by") {
        None | Some(Value::Null) => None,
        Some(raw) => match serde_json::from_value::<LoadoutStamp>(raw.clone()) {
            Ok(stamp) => match check::stamp_problem(&stamp) {
                None => Some(stamp),
                Some(why) => {
                    problems.push(Problem::warning(None, "set_by", format!("{why}; kept as it was, not read")));
                    obj.insert("set_by".into(), raw);
                    None
                }
            },
            Err(e) => {
                problems.push(Problem::warning(None, "set_by", format!("does not read ({e}); kept as it was")));
                obj.insert("set_by".into(), raw);
                None
            }
        },
    };
    if entries.len() > MAX_TOOLS {
        return Err(LibraryError::TooLarge(format!("{} tools, the limit is {MAX_TOOLS}", entries.len())));
    }
    let mut tools = Vec::with_capacity(entries.len());
    // Each read tool's place in the file, so a problem names the tool where the file has it.
    let mut file_index = Vec::with_capacity(entries.len());
    for (index, entry) in entries.into_iter().enumerate() {
        let tool_ref = ToolRef::from_json(index, &entry);
        match serde_json::from_value::<Tool>(entry) {
            Ok(tool) => {
                tools.push(tool);
                file_index.push(index);
            }
            Err(e) => problems.push(Problem::error(Some(tool_ref), "", format!("does not read: {e}"))),
        }
    }
    let library = ToolLibrary { name, source, tools, set_by };
    let (library, mut found) = check::keep_valid(library);
    for problem in &mut found {
        if let Some(tool) = problem.tool.as_mut() {
            tool.index = file_index.get(tool.index).copied().unwrap_or(tool.index);
        }
    }
    problems.extend(found);
    Ok(Imported { library, problems, newer, unknown: obj })
}

/// Write a tool library file: pretty JSON with its format tag. A library holding a tool that
/// would not read back (an [`Severity::Error`] from [`check`]) is refused, so a saved file
/// always opens.
pub fn write(library: &ToolLibrary) -> Result<String, LibraryError> {
    write_keeping(library, &Map::new())
}

/// [`write`], putting back the top-level fields a read found but didn't know
/// ([`Imported::unknown`]) where the library has no field of that name, so a write from this
/// build keeps what a newer build stored.
pub fn write_keeping(library: &ToolLibrary, unknown: &Map<String, Value>) -> Result<String, LibraryError> {
    let problems = check(library);
    if problems.iter().any(|p| p.severity == Severity::Error) {
        return Err(LibraryError::Invalid(problems));
    }
    let body = serde_json::to_value(library).map_err(|e| LibraryError::Damaged(e.to_string()))?;
    let mut out = Map::new();
    out.insert("format".into(), Value::String(FAMILY.format_string(FAMILY.current())));
    if let Value::Object(fields) = body {
        out.extend(fields);
    }
    for (key, value) in unknown {
        if !out.contains_key(key) {
            out.insert(key.clone(), value.clone());
        }
    }
    serde_json::to_string_pretty(&Value::Object(out)).map_err(|e| LibraryError::Damaged(e.to_string()))
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
