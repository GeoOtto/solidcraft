//! A job's tools linked to the library tools they were taken from (George, 2026-12-09): a change
//! of speeds, feeds, stick-out or any other setting on either side is shown per tool
//! (`cam.tools.drift`), and nothing flows by itself. Per tool the user takes the master's changes
//! into the job (`cam.tools.take_master`) or sends the job's changes to the master
//! (`cam.tools.send_master`).
//!
//! Each side's changes are found against the master as it was when the tool was taken or last
//! matched (`ToolSource::synced`), so taking or sending moves only the settings that side
//! changed. A setting changed on both sides is never sent: the library file is shared by every
//! PC, and sending would overwrite someone's change unseen. The library file is re-read just
//! before it is written, a copy of it is kept in its folder's `backups` folder, and only the one
//! tool is replaced, so other tools changed meanwhile are kept.
//!
//! A library can also be another job's file (George: each job file is a library of its own). Its
//! tools are read without opening it (`solidcraft_io::read_design_tools`), and its link keeps the
//! path relative to this job's folder where it can. A job file's tools are taken or copied, never
//! written from here.
//!
//! Called from a script or the MCP server they open nothing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use solidcraft_cam_library as library;
use solidcraft_doc::manufacture as mfg;
use solidcraft_doc::manufacture::model::{Tool, ToolLibrary, ToolSource};

use super::CommandSpec;
use super::design_link::{resolve, same_file, stored};
use super::manufacture::{manufacture, replace_tool};
use super::manufacture_tools::{folder_path, is_other_file, load};
use crate::params::bad;
use crate::schema::manufacture_tools::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

/// Tries at writing a library that another PC keeps changing under us.
const WRITE_TRIES: usize = 3;

const DRIFT: TypedContract<ToolsDriftParams> = TypedContract::new();
const TAKE: TypedContract<ToolMasterParams> = TypedContract::new();
const SEND: TypedContract<ToolMasterParams> = TypedContract::new();
const COPY: TypedContract<ToolLibraryCopyParams> = TypedContract::new();
const DESIGN: TypedContract<ToolDesignLibraryParams> = TypedContract::new();
const NEW: TypedContract<ToolLibraryNewParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.tools.drift", "Compare Tools With Their Libraries", crate::checked!("cam.tools.drift", drift_cmd))
        .icon("list")
        .contract(&DRIFT)
        .output(output_schema_for::<ToolsDriftListing>)
        .noundo()
        .read_only()
        .doc_only()
        .params("folder: the shared tool library folder → tools: [{tool, number, library, master, status, job, master_changed, conflict, reason?}]"),
    CommandSpec::new("cam.tools.take_master", "Take Master Tool Changes", crate::checked!("cam.tools.take_master", take_cmd))
        .icon("import")
        .contract(&TAKE)
        .output(output_schema_for::<ToolMasterTaken>)
        .params("folder; tool: a linked job tool's id → tool, fields (taken from the master), kept (job changes kept)"),
    CommandSpec::new("cam.tools.send_master", "Send Tool Changes To Master", crate::checked!("cam.tools.send_master", send_cmd))
        .icon("export")
        .contract(&SEND)
        .output(output_schema_for::<ToolMasterSent>)
        .params("folder; tool: a linked job tool's id (refused when a setting changed on both sides) → tool, library, fields, backup. Writes the shared library file"),
    CommandSpec::new("cam.tools.design_library", "Job File Tool Library", crate::checked!("cam.tools.design_library", design_cmd))
        .icon("list")
        .contract(&DESIGN)
        .output(output_schema_for::<ToolDesignLibrary>)
        .noundo()
        .read_only()
        .doc_only()
        .params("path: a saved job file → library (as a link keeps it: relative to the open job where it can be), name, tools, left_out. Reads only its tools"),
    CommandSpec::new("cam.tools.library_copy", "Copy Tools Between Libraries", crate::checked!("cam.tools.library_copy", copy_cmd))
        .icon("copy")
        .contract(&COPY)
        .output(output_schema_for::<ToolLibraryCopied>)
        .params("folder; from?: a library (left out: the job's tools, then linked to the copies); to: a library; tools: [id]; remove?: move instead of copy → tools (ids written), to, from, moved, backups. Writes the shared library files"),
    CommandSpec::new("cam.tools.library_new", "New Tool Library", crate::checked!("cam.tools.library_new", new_cmd))
        .icon("plus")
        .contract(&NEW)
        .output(output_schema_for::<ToolLibraryMade>)
        .noundo()
        .doc_only()
        .params("folder; name: what the new library is called → library. Writes an empty library file into the shared folder; refused when it has one of that name"),
];

/// How a job tool stands against its master, read now.
#[derive(Debug, PartialEq)]
struct Sides {
    /// Settings changed in the job only.
    job: Vec<String>,
    /// Settings changed in the master only.
    master: Vec<String>,
    /// Settings changed on both sides to different values.
    conflict: Vec<String>,
}

impl Sides {
    fn of(t: &Tool, master: &Tool) -> Sides {
        let apart = t.settings_differing(master);
        let d = t.drift(Some(master));
        let conflict: Vec<String> = d.both().into_iter().filter(|f| apart.contains(f)).collect();
        let only = |side: &[String]| side.iter().filter(|f| apart.contains(f) && !conflict.contains(f)).cloned().collect::<Vec<_>>();
        Sides { job: only(&d.job), master: only(&d.master), conflict }
    }

    fn status(&self) -> &'static str {
        match (self.job.is_empty(), self.master.is_empty(), self.conflict.is_empty()) {
            (_, _, false) => "conflict",
            (true, true, true) => "same",
            (false, true, true) => "job_changed",
            (true, false, true) => "master_changed",
            (false, false, true) => "both_changed",
        }
    }
}

/// `base` with the named settings copied from `from`; its id, T number, offsets and link stay.
fn with_settings(cmd: &str, base: &Tool, from: &Tool, fields: &[String]) -> Result<Tool> {
    let mut to = serde_json::to_value(base).map_err(|e| bad(cmd, e.to_string()))?;
    let from = serde_json::to_value(from).map_err(|e| bad(cmd, e.to_string()))?;
    if let (Some(to), Some(from)) = (to.as_object_mut(), from.as_object()) {
        for f in fields {
            match from.get(f) {
                Some(v) => {
                    to.insert(f.clone(), v.clone());
                }
                None => {
                    to.remove(f);
                }
            }
        }
    }
    let t: Tool = serde_json::from_value(to).map_err(|e| bad(cmd, e.to_string()))?;
    mfg::check_tool(&t).map_err(|e| bad(cmd, e))?;
    Ok(t)
}

/// `master` as a link's snapshot: never linked itself.
fn snapshot(master: &Tool) -> Box<Tool> {
    let mut m = master.clone();
    m.source = None;
    Box::new(m)
}

/// The one tool with `id` in a library's tools; more than one is refused by name.
fn find<'a>(cmd: &str, tools: &'a [Tool], id: &str, library: &str) -> Result<Option<&'a Tool>> {
    let mut found = tools.iter().filter(|t| t.id == id);
    let first = found.next();
    if found.next().is_some() {
        return Err(bad(cmd, format!("the tool library {library:?} holds tool id {id:?} more than once")));
    }
    Ok(first)
}

/// Why a linked tool's library can't be read from the folder, or `None` when it can be tried.
fn unread_reason(dir: &Path, library: &str) -> Option<String> {
    match mfg::library_file_name(library) {
        Err(_) => Some(format!("{library:?} is not a library in the shared folder")),
        Ok(file) if !dir.join(&file).is_file() => Some(format!("the shared folder has no library {library:?}")),
        Ok(_) => None,
    }
}

/// Whether a link's library is a design file (another job used as a library) rather than a
/// library in the shared folder.
fn is_design(library: &str) -> bool {
    solidcraft_io::is_design_container_path(Path::new(library))
}

/// The tools of the job file at `library` (relative to the open design's folder, or absolute),
/// each checked; how many were left out because they fail the tool checks.
fn design_tools(design: Option<&str>, library: &str) -> std::result::Result<(Vec<Tool>, usize), String> {
    let path = resolve(design, library);
    let shown = path.to_string_lossy().to_string();
    if design.is_some_and(|d| same_file(Path::new(d), &path)) {
        return Err("this is the open job: its tools are the job's own".into());
    }
    solidcraft_io::vfs::check(&shown).map_err(|e| e.to_string())?;
    let values = solidcraft_io::read_design_tools(&shown).map_err(|e| format!("can't read the job file {library:?}: {e}"))?;
    let mut tools = Vec::new();
    let mut left_out = 0;
    for v in values.into_iter().take(mfg::MAX_TOOLS) {
        match serde_json::from_value::<Tool>(v) {
            Ok(mut t) if mfg::check_tool(&t).is_ok() => {
                // A job file's own links are its business; its tools are masters here.
                t.source = None;
                tools.push(t);
            }
            _ => left_out += 1,
        }
    }
    Ok((tools, left_out))
}

/// The tools of a link's library: a shared one in `dir`, or a job file.
fn master_tools(cmd: &str, design: Option<&str>, dir: Option<&Path>, library: &str) -> std::result::Result<Vec<Tool>, String> {
    if is_design(library) {
        return design_tools(design, library).map(|(t, _)| t);
    }
    let dir = dir.ok_or_else(|| "no shared tool library folder is set".to_string())?;
    if let Some(why) = unread_reason(dir, library) {
        return Err(why);
    }
    load(cmd, dir, library).map(|l| l.imported.library.tools).map_err(|e| e.to_string())
}

/// The shared folder, when one is given and is a folder.
fn folder_opt(cmd: &str, folder: &str) -> Result<Option<PathBuf>> {
    if folder.trim().is_empty() { Ok(None) } else { folder_path(cmd, folder).map(Some) }
}

fn drift_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.tools.drift";
    let r: ToolsDriftParams = crate::schema::read(CMD, p)?;
    let dir = folder_opt(CMD, &r.folder)?;
    let design = s.path.clone();
    let mut read: BTreeMap<String, std::result::Result<Vec<Tool>, String>> = BTreeMap::new();
    let mut out = Vec::new();
    for t in &s.doc.manufacture.tools {
        let Some(src) = &t.source else { continue };
        let tools = read.entry(src.library.clone()).or_insert_with(|| master_tools(CMD, design.as_deref(), dir.as_deref(), &src.library));
        let mut entry = json!({"tool": t.id, "number": t.number, "library": src.library, "master": src.tool,
            "job": [], "master_changed": [], "conflict": []});
        let more = match tools {
            Err(why) => json!({"status": "unread", "reason": why}),
            Ok(tools) => match find(CMD, tools, &src.tool, &src.library) {
                Err(e) => json!({"status": "unread", "reason": e.to_string()}),
                Ok(None) => json!({"status": "master_gone", "job": t.settings_differing(&src.synced)}),
                Ok(Some(m)) => {
                    let sides = Sides::of(t, m);
                    json!({"status": sides.status(), "job": sides.job, "master_changed": sides.master, "conflict": sides.conflict})
                }
            },
        };
        if let (Some(a), Some(b)) = (entry.as_object_mut(), more.as_object()) {
            a.extend(b.clone());
        }
        out.push(entry);
    }
    Ok(json!({ "tools": out }))
}

/// The linked job tool `id` and its link, or a refusal naming why it can't be compared.
fn linked(cmd: &str, s: &Session, id: &str) -> Result<Tool> {
    let t = s.doc.manufacture.tools.iter().find(|t| t.id == id).ok_or_else(|| bad(cmd, format!("no tool {id:?} in the program")))?;
    if t.source.is_none() {
        return Err(bad(cmd, format!("tool {id:?} is not linked to a library tool")));
    }
    Ok(t.clone())
}

fn replace_job_tool(s: &mut Session, t: Tool) {
    // Every caller read the tool from the job, so it is there.
    let _ = replace_tool(manufacture(s), t);
}

fn take_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.tools.take_master";
    let r: ToolMasterParams = crate::schema::read(CMD, p)?;
    let dir = folder_opt(CMD, &r.folder)?;
    let t = linked(CMD, s, &r.tool)?;
    let Some(src) = t.source.clone() else { return Err(bad(CMD, format!("tool {:?} is not linked to a library tool", r.tool))) };
    let tools = master_tools(CMD, s.path.as_deref(), dir.as_deref(), &src.library).map_err(|e| bad(CMD, e))?;
    let master = find(CMD, &tools, &src.tool, &src.library)?
        .ok_or_else(|| bad(CMD, format!("the library {:?} no longer has the tool {:?}", src.library, src.tool)))?;
    let sides = Sides::of(&t, master);
    let fields: Vec<String> = sides.master.iter().chain(&sides.conflict).cloned().collect();
    let mut taken = with_settings(CMD, &t, master, &fields)?;
    if let Some(link) = &mut taken.source {
        link.synced = snapshot(master);
    }
    replace_job_tool(s, taken);
    Ok(json!({"tool": t.id, "fields": fields, "replaced": sides.conflict, "kept": sides.job}))
}

/// Seconds since 1970, for a backup's name.
fn stamp() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn read_bytes(cmd: &str, path: &Path, library: &str) -> Result<Vec<u8>> {
    crate::slicer_icon::read_capped(path, library::MAX_FILE_BYTES as u64)
        .ok_or_else(|| bad(cmd, format!("can't read the tool library {library:?} (missing, unreadable or too large)")))
}

/// Re-read the shared library `name`, let `change` edit its tools, keep a copy of the file as it
/// was in the folder's `backups` folder, and write it atomically; start over when another PC
/// saved it meanwhile. A library this version can't fully read is never written (it would lose
/// what it can't read). Returns `change`'s answer and the backup's path.
fn rewrite<R>(cmd: &str, dir: &Path, name: &str, mut change: impl FnMut(&mut Vec<Tool>) -> Result<R>) -> Result<(R, String)> {
    if let Some(why) = unread_reason(dir, name) {
        return Err(bad(cmd, why));
    }
    let file = mfg::library_file_name(name).map_err(|e| bad(cmd, e))?;
    let path = dir.join(file);
    solidcraft_io::vfs::check(&path.to_string_lossy()).map_err(|e| bad(cmd, e.to_string()))?;
    for _ in 0..WRITE_TRIES {
        let before = read_bytes(cmd, &path, name)?;
        let imported = library::read(&before).map_err(|e| bad(cmd, e.to_string()))?;
        if imported.newer.is_some() {
            return Err(bad(cmd, format!("the library {name:?} was saved by a newer version; it is not written from here")));
        }
        if let Some(p) = imported.left_out().next() {
            return Err(bad(cmd, format!("the library {name:?} has a tool this version can't read ({p}); writing it would lose that tool")));
        }
        let mut lib = imported.library;
        let answer = change(&mut lib.tools)?;
        if lib.tools.len() > mfg::MAX_TOOLS {
            return Err(bad(cmd, format!("the library {name:?} would hold too many tools")));
        }
        let text = library::write(&lib).map_err(|e| bad(cmd, e.to_string()))?;
        // Another PC may have saved the library since it was read: read it again and start over.
        if read_bytes(cmd, &path, name)? != before {
            continue;
        }
        let backup = backup_path(dir, name);
        let shown = backup.to_string_lossy().to_string();
        solidcraft_io::vfs::check_new(&shown).map_err(|e| bad(cmd, e.to_string()))?;
        if let Some(parent) = backup.parent() {
            std::fs::create_dir_all(parent).map_err(|e| bad(cmd, format!("can't make the backups folder: {e}")))?;
        }
        solidcraft_io::safe_write::create_atomic(&backup, &before).map_err(|e| bad(cmd, format!("can't keep a backup of the library: {e}")))?;
        solidcraft_io::safe_write::write_atomic(&path, text.as_bytes(), false)
            .map_err(|e| bad(cmd, format!("can't write the library {name:?}: {e}")))?;
        return Ok((answer, shown));
    }
    Err(bad(cmd, format!("the library {name:?} kept changing while it was being written; try again")))
}

fn send_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.tools.send_master";
    let r: ToolMasterParams = crate::schema::read(CMD, p)?;
    let dir = folder_path(CMD, &r.folder)?;
    let t = linked(CMD, s, &r.tool)?;
    let Some(src) = t.source.clone() else { return Err(bad(CMD, format!("tool {:?} is not linked to a library tool", r.tool))) };
    if is_design(&src.library) {
        return Err(bad(CMD, format!("{:?} is a job file: open it to change its tools", src.library)));
    }
    let ((fields, synced), backup) = rewrite(CMD, &dir, &src.library, |tools| {
        let master = find(CMD, tools, &src.tool, &src.library)?
            .ok_or_else(|| bad(CMD, format!("the library {:?} no longer has the tool {:?}", src.library, src.tool)))?
            .clone();
        let sides = Sides::of(&t, &master);
        if !sides.conflict.is_empty() {
            return Err(bad(
                CMD,
                format!(
                    "{} changed both here and in the library {:?}: take the master's first, then change the job again",
                    sides.conflict.join(", "),
                    src.library
                ),
            ));
        }
        if sides.job.is_empty() {
            return Err(bad(CMD, format!("tool {:?} has no changes to send", t.id)));
        }
        let sent = with_settings(CMD, &master, &t, &sides.job)?;
        // The link now agrees with the master on what was sent; a change made only in the
        // master stays a master change.
        let synced = with_settings(CMD, &src.synced, &sent, &sides.job)?;
        if let Some(slot) = tools.iter_mut().find(|x| x.id == sent.id) {
            *slot = sent;
        }
        Ok((sides.job, synced))
    })?;
    let mut linked = t.clone();
    if let Some(link) = &mut linked.source {
        link.synced = snapshot(&synced);
    }
    replace_job_tool(s, linked);
    Ok(json!({"tool": t.id, "library": src.library, "fields": fields, "backup": backup}))
}

fn design_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.tools.design_library";
    let r: ToolDesignLibraryParams = crate::schema::read(CMD, p)?;
    if !is_design(&r.path) {
        return Err(bad(CMD, format!("{:?} is not a job file", r.path)));
    }
    let design = s.path.clone();
    let path = resolve(design.as_deref(), &r.path);
    let library = stored(design.as_deref(), &path);
    if library.chars().count() > mfg::MAX_TOOL_LIBRARY_LINK_CHARS {
        return Err(bad(CMD, "the job file's path is too long to link to"));
    }
    let (tools, left_out) = design_tools(design.as_deref(), &library).map_err(|e| bad(CMD, e))?;
    let name = path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| library.clone());
    let tools: Vec<Value> = tools.iter().map(|t| serde_json::to_value(t).unwrap_or(Value::Null)).collect();
    Ok(json!({"library": library, "name": name, "tools": tools, "left_out": left_out}))
}

/// An id no tool in `taken` has: `id`, else `id-copy`, `id-copy-2`, ...
fn free_id(id: &str, taken: &[&str]) -> String {
    if !taken.contains(&id) {
        return id.to_string();
    }
    let base = format!("{id}-copy");
    let mut n = 1u32;
    loop {
        let c = if n == 1 { base.clone() } else { format!("{base}-{n}") };
        if !taken.contains(&c.as_str()) || n >= 100_000 {
            return c;
        }
        n += 1;
    }
}

fn copy_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.tools.library_copy";
    let r: ToolLibraryCopyParams = crate::schema::read(CMD, p)?;
    let dir = folder_path(CMD, &r.folder)?;
    if r.tools.is_empty() || r.tools.len() > mfg::MAX_TOOLS {
        return Err(bad(CMD, "`tools` must name 1 or more tools"));
    }
    if r.from.as_deref() == Some(r.to.as_str()) {
        return Err(bad(CMD, "`from` and `to` are the same library"));
    }
    // The tools as they are now, from the library or the job.
    let picked: Vec<Tool> = match &r.from {
        Some(from) => {
            if r.remove && is_design(from) {
                return Err(bad(CMD, format!("{from:?} is a job file: its tools are copied, never moved out of it")));
            }
            let tools = master_tools(CMD, s.path.as_deref(), Some(&dir), from).map_err(|e| bad(CMD, e))?;
            r.tools
                .iter()
                .map(|id| find(CMD, &tools, id, from)?.cloned().ok_or_else(|| bad(CMD, format!("the library {from:?} has no tool {id:?}"))))
                .collect::<Result<_>>()?
        }
        None => {
            if r.remove {
                return Err(bad(CMD, "a job's tools are copied into a library, never moved out of the job"));
            }
            r.tools
                .iter()
                .map(|id| {
                    s.doc.manufacture.tools.iter().find(|t| t.id == *id).cloned().ok_or_else(|| bad(CMD, format!("no tool {id:?} in the program")))
                })
                .collect::<Result<_>>()?
        }
    };
    // A move keeps each tool's id, so jobs linked to it follow it; a copy is a new library tool.
    let (written, to_backup) = rewrite(CMD, &dir, &r.to, |tools| {
        let mut ids: Vec<String> = Vec::new();
        for t in &picked {
            let mut t = t.clone();
            t.source = None;
            let taken: Vec<&str> = tools.iter().map(|x| x.id.as_str()).collect();
            if r.remove {
                if taken.contains(&t.id.as_str()) {
                    return Err(bad(CMD, format!("the library {:?} already has a tool {:?}", r.to, t.id)));
                }
            } else {
                t.id = free_id(&t.id, &taken);
            }
            ids.push(t.id.clone());
            tools.push(t);
        }
        Ok(ids)
    })?;
    let mut backups = vec![to_backup];
    if r.remove
        && let Some(from) = &r.from
    {
        let moved = r.tools.clone();
        match rewrite(CMD, &dir, from, |tools| {
            tools.retain(|t| !moved.contains(&t.id));
            Ok(())
        }) {
            Ok(((), b)) => backups.push(b),
            Err(e) => return Err(bad(CMD, format!("the tools were copied into {:?} but are still in {from:?}: {e}", r.to))),
        }
    }
    // This job's tools linked to a moved tool follow it to its new library.
    if r.remove
        && let Some(from) = &r.from
    {
        let follow: Vec<Tool> = s
            .doc
            .manufacture
            .tools
            .iter()
            .filter(|t| t.source.as_ref().is_some_and(|l| l.library == *from && r.tools.contains(&l.tool)))
            .cloned()
            .map(|mut t| {
                if let Some(l) = &mut t.source {
                    l.library = r.to.clone();
                }
                t
            })
            .collect();
        for t in follow {
            replace_job_tool(s, t);
        }
    }
    // A job tool copied into a library is linked to the copy, so later changes show.
    if r.from.is_none() {
        let mut relinked = Vec::new();
        for (t, id) in picked.iter().zip(&written) {
            let mut master = t.clone();
            master.source = None;
            master.id = id.clone();
            let mut j = t.clone();
            j.source = Some(ToolSource { library: r.to.clone(), tool: id.clone(), synced: snapshot(&master) });
            relinked.push(j);
        }
        for j in relinked {
            replace_job_tool(s, j);
        }
    }
    Ok(json!({"tools": written, "to": r.to, "from": r.from, "moved": r.remove, "backups": backups}))
}

/// `cam.tools.library_new`: an empty tool library in the folder.
fn new_cmd(_: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.tools.library_new";
    let r: ToolLibraryNewParams = crate::schema::read(CMD, p)?;
    let dir = folder_path(CMD, &r.folder)?;
    let name = r.name.trim();
    let file = mfg::library_file_name(name).map_err(|_| bad(CMD, "that name can't be a file's: use letters, numbers, spaces and dashes"))?;
    if is_other_file(name) || is_design(name) {
        return Err(bad(CMD, format!("the folder keeps something else as {name:?}; pick another name")));
    }
    // Two names that differ in capitals alone are one file on the shop's drive.
    let there = std::fs::read_dir(&dir).map_err(|e| bad(CMD, format!("can't read the tool library folder: {e}")))?;
    if there.flatten().any(|f| f.file_name().to_string_lossy().eq_ignore_ascii_case(&file)) {
        return Err(bad(CMD, format!("there is a tool library called {name} already")));
    }
    let empty = library::write(&ToolLibrary { name: name.to_string(), source: None, tools: Vec::new() }).map_err(|e| bad(CMD, e.to_string()))?;
    let path = dir.join(file);
    solidcraft_io::vfs::check_new(&path.to_string_lossy()).map_err(|e| bad(CMD, e.to_string()))?;
    solidcraft_io::safe_write::create_atomic(&path, empty.as_bytes()).map_err(|e| bad(CMD, format!("can't write the library {name:?}: {e}")))?;
    Ok(json!({ "library": name }))
}

/// Where the library's copy is kept before a write: `backups/<name> <seconds>.json` in its folder.
fn backup_path(dir: &Path, library: &str) -> PathBuf {
    let base = dir.join("backups");
    let mut n = 0u32;
    loop {
        let name = if n == 0 { format!("{library} {}.json", stamp()) } else { format!("{library} {} {n}.json", stamp()) };
        let p = base.join(name);
        if !p.exists() || n >= 1000 {
            return p;
        }
        n += 1;
    }
}

#[cfg(test)]
#[path = "manufacture_tools_link_tests.rs"]
mod tests;
