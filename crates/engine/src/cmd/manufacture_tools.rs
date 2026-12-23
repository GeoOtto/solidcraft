//! The shop's shared tool libraries (`cam.tools.library`, `cam.tools.check`). A machine's tools
//! are one `<name>.json` in a folder every PC reads (George, 2026-12-06: per machine, like the
//! Fusion hub folders), named by the machine's `tool_library`. These commands only read it; the
//! program's own tool list changes through `cam.tools.add` / `cam.tools.import`.
//!
//! Called from a script or the MCP server they open nothing.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use solidcraft_cam_library::lookup::{self, ToolCheck};
use solidcraft_cam_library::{self as library, Imported};
use solidcraft_doc::manufacture as mfg;

use super::CommandSpec;
use crate::params::bad;
use crate::schema::manufacture_tools::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

/// Most library files listed from one folder.
pub(super) const MAX_LISTED: usize = 10_000;

const LIBRARY: TypedContract<ToolLibraryParams> = TypedContract::new();
const CHECK: TypedContract<ToolsCheckParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.tools.library", "Tools", crate::checked!("cam.tools.library", library_cmd))
        .icon("cam_tool")
        .contract(&LIBRARY)
        .output(output_schema_for::<ToolLibraryListing>)
        .noundo()
        .read_only()
        .doc_only()
        .params("folder: the shared tool library folder; name?: a library (a machine's tool_library) → libraries: [name], library?: {name, source, tools, problems, left_out: [why, one per tool not listed], newer, age_seconds}"),
    CommandSpec::new("cam.tools.check", "Check Tools Against Machine", crate::checked!("cam.tools.check", check_cmd))
        .icon("cam_tool")
        .contract(&CHECK)
        .output(output_schema_for::<ToolsChecked>)
        .noundo()
        .read_only()
        .doc_only()
        .params("folder; machine: id (its tool_library is read) → library, age_seconds, tools: [{tool, number, status, fields, library_number?}], clashes, left_out"),
];

pub(super) fn folder_path(cmd: &str, folder: &str) -> Result<PathBuf> {
    let dir = Path::new(folder);
    if folder.trim().is_empty() || !dir.is_dir() {
        return Err(bad(cmd, format!("{folder:?} is not a folder")));
    }
    Ok(dir.to_path_buf())
}

/// The shop's other files kept beside the libraries, never libraries themselves: the export's
/// record, and the shop's materials, starting values, and speeds and feeds.
const NOT_LIBRARIES: [&str; 4] = ["manifest", "materials", "shop-defaults", "shop-feeds"];

/// How much of a file says what it is: the folder is on a shared drive, and a library is megabytes.
const HEAD: usize = 4096;

/// Whether `name` (without `.json`) is one of the shop's other files beside the libraries.
pub(super) fn is_other_file(name: &str) -> bool {
    NOT_LIBRARIES.iter().any(|other| name.eq_ignore_ascii_case(other))
}

/// Whether a file that starts with `head` is a library by what it says it is; one that says
/// nothing (a damaged one) is, so that its fault is shown.
pub(super) fn names_a_library(head: &[u8]) -> bool {
    said_format(head).is_none_or(|f| f.starts_with(library::FAMILY.prefix) || !f.starts_with("solidcraft-"))
}

/// The `format` a file in the library folder says it has in its first [`HEAD`] bytes; `None` when
/// it says none there.
fn said_format(head: &[u8]) -> Option<String> {
    let head = String::from_utf8_lossy(head.get(..HEAD).unwrap_or(head));
    let (_, after) = head.split_once("\"format\"")?;
    let (word, _) = after.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?.split_once('"')?;
    Some(word.to_string())
}

/// Whether a `*.json` in the library folder is one of its libraries: never the shop's other files
/// (the export's record says a library's own format), else what the file says it is. A damaged
/// library is still one, so it is listed and its fault is shown.
fn is_library(dir: &Path, name: &str) -> bool {
    use std::io::Read;
    if is_other_file(name) {
        return false;
    }
    let mut head = Vec::new();
    let read = std::fs::File::open(dir.join(format!("{name}.json"))).and_then(|f| f.take(HEAD as u64).read_to_end(&mut head));
    read.is_err() || names_a_library(&head)
}

/// A library's tools as the commands give them.
pub(super) fn tools_json(imported: &Imported) -> Value {
    imported.library.tools.iter().map(|t| serde_json::to_value(t).unwrap_or(Value::Null)).collect()
}

/// One line for each tool left out of a library, however many things are wrong with it; a warning
/// leaves none out.
pub(super) fn left_out_lines(imported: &Imported) -> Vec<String> {
    let mut left_out: std::collections::BTreeMap<usize, String> = std::collections::BTreeMap::new();
    for p in imported.left_out() {
        if let Some(t) = &p.tool {
            left_out.entry(t.index).or_insert_with(|| p.to_string());
        }
    }
    left_out.into_values().collect()
}

/// The library names in a folder: each `*.json` whose name passes the library name check.
fn list(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".json")).map(str::to_string))
        .filter(|n| mfg::library_file_name(n).is_ok() && is_library(dir, n))
        .take(MAX_LISTED)
        .collect();
    names.sort();
    names
}

/// A library read from the folder, and how long ago its file was saved.
pub(super) struct Loaded {
    pub(super) imported: Imported,
    pub(super) age_seconds: Option<u64>,
}

pub(super) fn load(cmd: &str, dir: &Path, name: &str) -> Result<Loaded> {
    let file = mfg::library_file_name(name).map_err(|e| bad(cmd, e))?;
    let path = dir.join(file);
    let bytes = crate::slicer_icon::read_capped(&path, library::MAX_FILE_BYTES as u64)
        .ok_or_else(|| bad(cmd, format!("can't read the tool library {name:?} in {dir:?} (missing, unreadable or too large)")))?;
    let imported = library::read(&bytes).map_err(|e| bad(cmd, e.to_string()))?;
    let age_seconds = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
        .map(|d| d.as_secs());
    Ok(Loaded { imported, age_seconds })
}

fn library_cmd(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.tools.library";
    let r: ToolLibraryParams = crate::schema::read(CMD, p)?;
    let dir = folder_path(CMD, &r.folder)?;
    let libraries = list(&dir);
    let library = match &r.name {
        None => Value::Null,
        Some(name) => {
            let l = load(CMD, &dir, name)?;
            let tools = tools_json(&l.imported);
            let problems: Vec<Value> = l
                .imported
                .problems
                .iter()
                .map(|p| json!({"error": p.severity == library::Severity::Error, "tool": p.tool.as_ref().map(|t| t.to_string()), "field": p.field, "message": p.message}))
                .collect();
            let left_out = left_out_lines(&l.imported);
            json!({"name": name, "source": l.imported.library.source, "tools": tools, "problems": problems, "left_out": left_out, "newer": l.imported.newer.is_some(), "age_seconds": l.age_seconds})
        }
    };
    Ok(json!({"libraries": libraries, "library": library}))
}

fn check_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.tools.check";
    let r: ToolsCheckParams = crate::schema::read(CMD, p)?;
    let m = &s.doc.manufacture;
    let machine = m.machines.iter().find(|x| x.id == r.machine).ok_or_else(|| bad(CMD, format!("no machine {:?} in the program", r.machine)))?;
    let name = machine.tool_library.clone().ok_or_else(|| bad(CMD, format!("machine {:?} names no tool library", machine.id)))?;
    let dir = folder_path(CMD, &r.folder)?;
    let l = load(CMD, &dir, &name)?;
    let lib = &l.imported.library;
    let fields = |f: &[lookup::Field]| f.iter().map(|x| x.name()).collect::<Vec<_>>();
    let tools: Vec<Value> = m
        .tools
        .iter()
        .map(|t| {
            let base = json!({"tool": t.id, "number": t.number});
            let more = match lookup::check_tool(lib, t) {
                ToolCheck::Same => json!({"status": "same", "fields": []}),
                ToolCheck::Missing => json!({"status": "missing", "fields": []}),
                ToolCheck::Ambiguous { candidates } => {
                    json!({"status": "ambiguous", "fields": [], "candidates": candidates.iter().map(|c| c.description.clone()).collect::<Vec<_>>()})
                }
                ToolCheck::Differs { fields: f, .. } => json!({"status": "differs", "fields": fields(&f)}),
                ToolCheck::Renumbered { library_number, fields: f, .. } => {
                    json!({"status": "renumbered", "fields": fields(&f), "library_number": library_number})
                }
            };
            let mut v = base;
            if let (Some(a), Some(b)) = (v.as_object_mut(), more.as_object()) {
                a.extend(b.clone());
            }
            v
        })
        .collect();
    let mut clashes: Vec<u32> = Vec::new();
    for t in &lib.tools {
        if !clashes.contains(&t.number) && lib.tools.iter().filter(|x| x.number == t.number).count() > 1 {
            clashes.push(t.number);
        }
    }
    clashes.sort_unstable();
    let left_out: Vec<String> = l.imported.left_out().map(|p| p.to_string()).collect();
    Ok(json!({"library": name, "age_seconds": l.age_seconds, "tools": tools, "clashes": clashes, "left_out": left_out}))
}

#[cfg(test)]
#[path = "manufacture_tools_tests.rs"]
mod tests;
