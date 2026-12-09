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
//! Masters in a design file (a job used as a library) are not read here yet; they show `unread`.
//!
//! Called from a script or the MCP server they open nothing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use solidcraft_cam_library as library;
use solidcraft_doc::manufacture::model::Tool;
use solidcraft_doc::manufacture as mfg;

use super::CommandSpec;
use super::manufacture::manufacture;
use super::manufacture_tools::{folder_path, load};
use crate::params::bad;
use crate::schema::manufacture_tools::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

/// Tries at writing a library that another PC keeps changing under us.
const WRITE_TRIES: usize = 3;

const DRIFT: TypedContract<ToolsDriftParams> = TypedContract::new();
const TAKE: TypedContract<ToolMasterParams> = TypedContract::new();
const SEND: TypedContract<ToolMasterParams> = TypedContract::new();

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
        .contract(&TAKE)
        .output(output_schema_for::<ToolMasterTaken>)
        .params("folder; tool: a linked job tool's id → tool, fields (taken from the master), kept (job changes kept)"),
    CommandSpec::new("cam.tools.send_master", "Send Tool Changes To Master", crate::checked!("cam.tools.send_master", send_cmd))
        .contract(&SEND)
        .output(output_schema_for::<ToolMasterSent>)
        .params("folder; tool: a linked job tool's id (refused when a setting changed on both sides) → tool, library, fields, backup. Writes the shared library file"),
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
        Err(_) => Some(format!("{library:?} is not a library in the shared folder (a design file used as a library is not read here yet)")),
        Ok(file) if !dir.join(&file).is_file() => Some(format!("the shared folder has no library {library:?}")),
        Ok(_) => None,
    }
}

fn drift_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.tools.drift";
    let r: ToolsDriftParams = crate::schema::read(CMD, p)?;
    let dir = folder_path(CMD, &r.folder)?;
    let mut read: BTreeMap<String, std::result::Result<Vec<Tool>, String>> = BTreeMap::new();
    let mut out = Vec::new();
    for t in &s.doc.manufacture.tools {
        let Some(src) = &t.source else { continue };
        let tools = read.entry(src.library.clone()).or_insert_with(|| match unread_reason(&dir, &src.library) {
            Some(why) => Err(why),
            None => load(CMD, &dir, &src.library).map(|l| l.imported.library.tools).map_err(|e| e.to_string()),
        });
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
    let m = manufacture(s);
    if let Some(slot) = m.tools.iter_mut().find(|x| x.id == t.id) {
        *slot = t;
    }
}

fn take_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.tools.take_master";
    let r: ToolMasterParams = crate::schema::read(CMD, p)?;
    let dir = folder_path(CMD, &r.folder)?;
    let t = linked(CMD, s, &r.tool)?;
    let Some(src) = t.source.clone() else { return Err(bad(CMD, format!("tool {:?} is not linked to a library tool", r.tool))) };
    if let Some(why) = unread_reason(&dir, &src.library) {
        return Err(bad(CMD, why));
    }
    let l = load(CMD, &dir, &src.library)?;
    let master = find(CMD, &l.imported.library.tools, &src.tool, &src.library)?
        .ok_or_else(|| bad(CMD, format!("the library {:?} no longer has the tool {:?}", src.library, src.tool)))?;
    let sides = Sides::of(&t, master);
    let fields: Vec<String> = sides.master.iter().chain(&sides.conflict).cloned().collect();
    let mut taken = with_settings(CMD, &t, master, &fields)?;
    if let Some(link) = &mut taken.source {
        link.synced = snapshot(master);
    }
    replace_job_tool(s, taken);
    Ok(json!({"tool": t.id, "fields": fields, "kept": sides.job}))
}

/// Seconds since 1970, for a backup's name.
fn stamp() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn read_bytes(cmd: &str, path: &Path, library: &str) -> Result<Vec<u8>> {
    crate::slicer_icon::read_capped(path, library::MAX_FILE_BYTES as u64)
        .ok_or_else(|| bad(cmd, format!("can't read the tool library {library:?} (missing, unreadable or too large)")))
}

fn send_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.tools.send_master";
    let r: ToolMasterParams = crate::schema::read(CMD, p)?;
    let dir = folder_path(CMD, &r.folder)?;
    let t = linked(CMD, s, &r.tool)?;
    let Some(src) = t.source.clone() else { return Err(bad(CMD, format!("tool {:?} is not linked to a library tool", r.tool))) };
    if let Some(why) = unread_reason(&dir, &src.library) {
        return Err(bad(CMD, why));
    }
    let file = mfg::library_file_name(&src.library).map_err(|e| bad(CMD, e))?;
    let path = dir.join(file);
    let shown = path.to_string_lossy().to_string();
    solidcraft_io::vfs::check(&shown).map_err(|e| bad(CMD, e.to_string()))?;
    for _ in 0..WRITE_TRIES {
        let before = read_bytes(CMD, &path, &src.library)?;
        let imported = library::read(&before).map_err(|e| bad(CMD, e.to_string()))?;
        if imported.newer.is_some() {
            return Err(bad(CMD, format!("the library {:?} was saved by a newer version; it is not written from here", src.library)));
        }
        if let Some(p) = imported.left_out().next() {
            return Err(bad(CMD, format!("the library {:?} has a tool this version can't read ({p}); writing it would lose that tool", src.library)));
        }
        let mut lib = imported.library;
        let master = find(CMD, &lib.tools, &src.tool, &src.library)?
            .ok_or_else(|| bad(CMD, format!("the library {:?} no longer has the tool {:?}", src.library, src.tool)))?
            .clone();
        let sides = Sides::of(&t, &master);
        if !sides.conflict.is_empty() {
            return Err(bad(
                CMD,
                format!("{} changed both here and in the library {:?}: take the master's first, then change the job again", sides.conflict.join(", "), src.library),
            ));
        }
        if sides.job.is_empty() {
            return Err(bad(CMD, format!("tool {:?} has no changes to send", t.id)));
        }
        let sent = with_settings(CMD, &master, &t, &sides.job)?;
        if let Some(slot) = lib.tools.iter_mut().find(|x| x.id == sent.id) {
            *slot = sent.clone();
        }
        let text = library::write(&lib).map_err(|e| bad(CMD, e.to_string()))?;
        // Another PC may have saved the library since it was read: read it again and start over.
        if read_bytes(CMD, &path, &src.library)? != before {
            continue;
        }
        let backup = backup_path(&dir, &src.library);
        let backup_shown = backup.to_string_lossy().to_string();
        solidcraft_io::vfs::check_new(&backup_shown).map_err(|e| bad(CMD, e.to_string()))?;
        if let Some(parent) = backup.parent() {
            std::fs::create_dir_all(parent).map_err(|e| bad(CMD, format!("can't make the backups folder: {e}")))?;
        }
        solidcraft_io::safe_write::create_atomic(&backup, &before).map_err(|e| bad(CMD, format!("can't keep a backup of the library: {e}")))?;
        solidcraft_io::safe_write::write_atomic(&path, text.as_bytes(), false).map_err(|e| bad(CMD, format!("can't write the library {:?}: {e}", src.library)))?;
        let mut linked = t.clone();
        if let Some(link) = &mut linked.source {
            link.synced = snapshot(&sent);
        }
        replace_job_tool(s, linked);
        return Ok(json!({"tool": t.id, "library": src.library, "fields": sides.job, "backup": backup_shown}));
    }
    Err(bad(CMD, format!("the library {:?} kept changing while it was being written; try again", src.library)))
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
