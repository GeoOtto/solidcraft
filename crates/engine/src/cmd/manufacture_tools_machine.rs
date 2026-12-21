//! A machine's loaded tools, kept true as jobs run back to back (George, 2026-12-21; plan
//! `cam-plan/Plan - Machine tool lists that stay true (2026-12-21).md`, Verify Vera's conditions
//! on #587).
//!
//! A setup's machine names its tool library in the shared folder (`Machine::tool_library`), one
//! tool per pocket. `cam.tools.machine_loadout` reads it and marks each job tool against it: the
//! same tool, an edited one, a tool loaded into an empty pocket, or a swap. `cam.tools.machine_seen`
//! keeps what the job saw (`Manufacture::machine_lists`). `cam.tools.make_machine_current`, which
//! Post calls when its box is ticked, writes the posted tools into the machine's library through
//! the one library write path (re-read, dated backup, atomic write), and stamps it with the job.
//!
//! What is never written: a tool loaded by hand, a pocket of 0 or one two job tools share, a
//! pocket holding two tools in the library, and any pocket whose tool changed since the job saw
//! it (another job's Post, another PC's edit). Each is left out and named, and nothing here ever
//! holds the post. Called from a script or the MCP server they open nothing.

use std::collections::HashMap;

use serde_json::{Value, json};
use solidcraft_doc::manufacture::model::{LoadoutStamp, MachineListSeen, PocketSeen, Tool, ToolLibrary, ToolSource};

use super::CommandSpec;
use super::manufacture::manufacture;
use super::manufacture_tools::{folder_path, load};
use super::manufacture_tools_link::{Sides, rewrite_library, snapshot, with_settings};
use crate::params::bad;
use crate::schema::manufacture_tools::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const LOADOUT: TypedContract<MachineLoadoutParams> = TypedContract::new();
const SEEN: TypedContract<MachineLoadoutParams> = TypedContract::new();
const CURRENT: TypedContract<MakeMachineCurrentParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.tools.machine_loadout", "Machine's Loaded Tools", crate::checked!("cam.tools.machine_loadout", loadout_cmd))
        .icon("list")
        .contract(&LOADOUT)
        .output(output_schema_for::<MachineLoadout>)
        .noundo()
        .read_only()
        .doc_only()
        .params("folder; setup: a setup whose machine has a tool library → library, machine, set_by?, tools (the machine's, by pocket), marks: [{tool, number, mark, replaces?, fields, changes, why?}] (changes: each edited setting in shop words, lengths in inches), seen"),
    CommandSpec::new("cam.tools.machine_seen", "Remember Machine's Loaded Tools", crate::checked!("cam.tools.machine_seen", seen_cmd))
        .contract(&SEEN)
        .output(output_schema_for::<MachineSeen>)
        .noundo()
        .params("folder; setup → library, pockets, changed. Keeps what the job saw in the machine's library, so a later write never overwrites a pocket changed since. Not an undo step, and a design with no other change stays saved"),
    CommandSpec::new("cam.tools.make_machine_current", "Make Job Tools Machine's Current List", crate::checked!("cam.tools.make_machine_current", current_cmd))
        .contract(&CURRENT)
        .output(output_schema_for::<MachineMadeCurrent>)
        .params("folder; setup; tools: the posted program's tool ids; job: the job's name → library, written: [line], left_out: [{tool, number, why}], backup?. Writes the shared library file"),
];

/// How a job tool stands against the machine's library.
#[derive(Clone, Debug, PartialEq)]
enum Mark {
    /// The machine has this tool in this pocket with the same settings.
    Same,
    /// The machine has this tool in this pocket; the job changed these settings.
    Edited(Vec<String>),
    /// The pocket is empty on the machine.
    Load,
    /// The machine has another tool in this pocket.
    Swap(Box<Tool>),
    /// Never written, and why.
    LeftOut(String),
}

impl Mark {
    fn word(&self) -> &'static str {
        match self {
            Mark::Same => "same",
            Mark::Edited(_) => "edited",
            Mark::Load => "load",
            Mark::Swap(_) => "swap",
            Mark::LeftOut(_) => "left_out",
        }
    }
}

/// The machine of `setup` and its library's name.
fn machine_library(cmd: &str, s: &Session, setup: &str) -> Result<(String, String)> {
    let m = &s.doc.manufacture;
    let st = m.setup(setup).ok_or_else(|| bad(cmd, format!("no setup {setup:?}")))?;
    let id = st.machine.as_deref().ok_or_else(|| bad(cmd, format!("setup {:?} has no machine", st.name)))?;
    let machine = m.machines.iter().find(|x| x.id == id).ok_or_else(|| bad(cmd, format!("no machine {id:?} in the program")))?;
    let library = machine.tool_library.clone().ok_or_else(|| bad(cmd, format!("the {} has no tool library", machine.name)))?;
    Ok((machine.name.clone(), library))
}

/// The pockets of a library: T number to the tools in it (more than one is a clash).
fn by_pocket(tools: &[Tool]) -> HashMap<u32, Vec<&Tool>> {
    let mut out: HashMap<u32, Vec<&Tool>> = HashMap::new();
    for t in tools {
        out.entry(t.number).or_default().push(t);
    }
    out
}

/// What the job saw in `library`'s pockets, if it has looked.
fn seen_of<'a>(s: &'a Session, library: &str) -> Option<&'a MachineListSeen> {
    s.doc.manufacture.machine_lists.iter().find(|m| m.library == library)
}

/// The library as the job would remember it: each loaded pocket's tool id.
fn seen_now(library: &str, tools: &[Tool]) -> MachineListSeen {
    let mut pockets: Vec<PocketSeen> = Vec::new();
    for (number, at) in by_pocket(tools) {
        if let [one] = at.as_slice() {
            pockets.push(PocketSeen { number, tool: one.id.clone() });
        }
    }
    pockets.sort_by_key(|p| p.number);
    pockets.truncate(solidcraft_doc::manufacture::model::MAX_POCKETS_SEEN);
    MachineListSeen { library: library.to_string(), at: utc_now(), pockets }
}

/// How job tool `t` stands against the machine's `library` tools. `shared` is true when another
/// job tool has the same T number.
fn mark(t: &Tool, library: &str, tools: &[Tool], shared: bool) -> Mark {
    if t.manual_tool_change {
        return Mark::LeftOut("loaded by hand, so it is not in a pocket".into());
    }
    if t.number == 0 {
        return Mark::LeftOut("it has no pocket number".into());
    }
    if shared {
        return Mark::LeftOut(format!("T{} is given to two tools in this job", t.number));
    }
    let at: Vec<&Tool> = tools.iter().filter(|x| x.number == t.number).collect();
    if at.len() > 1 {
        return Mark::LeftOut(format!("the machine's list has {} tools in T{}", at.len(), t.number));
    }
    // The machine's copy of this tool: the one it was taken from (the machine's own, or the master
    // library's id the machine's copy was made with), else one with its id.
    let mine = t.source.as_ref().map_or(t.id.as_str(), |src| src.tool.as_str());
    if let Some(elsewhere) = tools.iter().find(|x| x.id == mine && x.number != t.number) {
        return Mark::LeftOut(format!("the machine has this tool in T{}", elsewhere.number));
    }
    match at.first() {
        None => Mark::Load,
        Some(there) if there.id == mine => {
            match t.source.as_ref() {
                Some(src) if src.library == library => {
                    let fields = Sides::of(t, there).job;
                    if fields.is_empty() { Mark::Same } else { Mark::Edited(fields) }
                }
                // Linked to its master library (George 2026-12-08): the master's snapshot is the
                // base, so the job's own changes are told from the machine's. A setting both
                // changed is never written.
                Some(_) => {
                    let sides = Sides::of(t, there);
                    if !sides.conflict.is_empty() {
                        Mark::LeftOut(format!("T{} was changed on the machine's list and in this job: take the machine's first", t.number))
                    } else if sides.job.is_empty() {
                        Mark::Same
                    } else {
                        Mark::Edited(sides.job)
                    }
                }
                // Not linked: nothing tells this job's changes from another job's, so it is never
                // written blind (Verify Vera on #592).
                None if t.settings_differing(there).is_empty() => Mark::Same,
                None => Mark::LeftOut(format!("T{} is not linked to the machine's list: take the machine's or link it", t.number)),
            }
        }
        Some(there) => Mark::Swap(Box::new((*there).clone())),
    }
}

/// The T numbers two or more of `tools` share.
fn shared_numbers<'a>(tools: impl Iterator<Item = &'a Tool>) -> Vec<u32> {
    let mut count: HashMap<u32, usize> = HashMap::new();
    for t in tools {
        *count.entry(t.number).or_default() += 1;
    }
    count.into_iter().filter(|(_, n)| *n > 1).map(|(k, _)| k).collect()
}

fn loadout_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.tools.machine_loadout";
    let r: MachineLoadoutParams = crate::schema::read(CMD, p)?;
    let (machine, library) = machine_library(CMD, s, &r.setup)?;
    let dir = folder_path(CMD, &r.folder)?;
    let lib = load(CMD, &dir, &library)?.imported.library;
    let shared = shared_numbers(s.doc.manufacture.tools.iter());
    let marks: Vec<Value> = s
        .doc
        .manufacture
        .tools
        .iter()
        .map(|t| {
            let m = mark(t, &library, &lib.tools, shared.contains(&t.number));
            let mut v = json!({"tool": t.id, "number": t.number, "mark": m.word(), "fields": [], "changes": []});
            match &m {
                Mark::Edited(f) => {
                    v["fields"] = json!(f);
                    if let Some(there) = lib.tools.iter().find(|x| x.number == t.number) {
                        v["changes"] = json!(f.iter().map(|f| setting_change(f, there, t)).collect::<Vec<_>>());
                    }
                }
                Mark::Swap(old) => v["replaces"] = json!(old.id),
                Mark::LeftOut(why) => v["why"] = json!(why),
                Mark::Same | Mark::Load => {}
            }
            v
        })
        .collect();
    let tools: Vec<Value> = lib.tools.iter().map(|t| serde_json::to_value(t).unwrap_or(Value::Null)).collect();
    Ok(json!({"library": library, "machine": machine, "set_by": lib.set_by, "tools": tools, "marks": marks,
        "seen": seen_of(s, &library).is_some()}))
}

/// Keeps `seen` as the job's record of its library, replacing an older one. Returns whether the
/// record changed.
fn remember(s: &mut Session, seen: MachineListSeen) -> bool {
    let lists = &s.doc.manufacture.machine_lists;
    if lists.iter().any(|m| m.library == seen.library && m.pockets == seen.pockets) {
        return false;
    }
    let m = manufacture(s);
    m.machine_lists.retain(|x| x.library != seen.library);
    m.machine_lists.push(seen);
    if m.machine_lists.len() > solidcraft_doc::manufacture::model::MAX_MACHINE_LISTS {
        m.machine_lists.remove(0);
    }
    true
}

fn seen_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.tools.machine_seen";
    let r: MachineLoadoutParams = crate::schema::read(CMD, p)?;
    let (_, library) = machine_library(CMD, s, &r.setup)?;
    let dir = folder_path(CMD, &r.folder)?;
    let lib = load(CMD, &dir, &library)?.imported.library;
    let seen = seen_now(&library, &lib.tools);
    let pockets = seen.pockets.len();
    // Remembering what was seen is not an edit: a design with nothing else unsaved stays saved.
    let clean = !s.document_differs();
    let changed = remember(s, seen);
    if changed && clean {
        s.saved = s.doc.clone();
    }
    Ok(json!({"library": library, "pockets": pockets, "changed": changed}))
}

/// One left-out tool.
fn left(t: &Tool, why: impl Into<String>) -> Value {
    json!({"tool": t.id, "number": t.number, "why": why.into()})
}

/// What the job writes for `t` into `tools`, re-marked against the library as read now and
/// checked against what the job saw. Returns the line for the stamp, or why it is left out.
fn write_one(
    t: &Tool,
    library: &str,
    tools: &mut Vec<Tool>,
    seen: Option<&MachineListSeen>,
    shared: bool,
) -> std::result::Result<Option<String>, String> {
    let m = mark(t, library, tools, shared);
    if let Mark::LeftOut(why) = m {
        return Err(why);
    }
    if m == Mark::Same {
        return Ok(None);
    }
    let Some(seen) = seen else {
        return Err("this job hasn't read the machine's list yet: open its Tools list first".into());
    };
    let was = seen.pockets.iter().find(|p| p.number == t.number).map(|p| p.tool.as_str());
    let now = tools.iter().find(|x| x.number == t.number).map(|x| x.id.as_str());
    if was != now {
        return Err(format!("T{} changed on the machine's list since this job read it", t.number));
    }
    let name = shown_name(t);
    match m {
        Mark::Edited(fields) => {
            let Some(there) = tools.iter().position(|x| x.number == t.number) else { return Err("the pocket is gone".into()) };
            let master = tools[there].clone();
            if t.source.as_ref().is_some_and(|src| src.library == library) {
                let sides = Sides::of(t, &master);
                if !sides.master.is_empty() || !sides.conflict.is_empty() {
                    return Err(format!("T{} was changed on the machine's list since this job took it: take the machine's first", t.number));
                }
            }
            let new = with_settings("cam.tools.make_machine_current", &master, t, &fields).map_err(|e| e.to_string())?;
            let line = format!("T{}: {}", t.number, fields.iter().map(|f| setting_change(f, &master, &new)).collect::<Vec<_>>().join("; "));
            tools[there] = new;
            Ok(Some(line))
        }
        Mark::Load => {
            tools.push(machine_copy(t));
            Ok(Some(format!("T{}: loaded {name}", t.number)))
        }
        Mark::Swap(old) => {
            tools.retain(|x| x.number != t.number);
            tools.push(machine_copy(t));
            Ok(Some(format!("T{}: {} swapped for {name}", t.number, shown_name(&old))))
        }
        Mark::Same | Mark::LeftOut(_) => Ok(None),
    }
}

/// A job tool as the machine's library keeps it: never linked, with the id it was taken from.
fn machine_copy(t: &Tool) -> Tool {
    let mut c = t.clone();
    if let Some(src) = c.source.take() {
        c.id = src.tool;
    }
    c
}

fn shown_name(t: &Tool) -> String {
    if t.description.trim().is_empty() { format!("tool {}", t.id) } else { t.description.trim().to_string() }
}

const MM_PER_INCH: f64 = 25.4;

/// One edited setting in shop words, lengths in inches: "stick-out 1.2500 -> 1.3750 in".
fn setting_change(field: &str, old: &Tool, new: &Tool) -> String {
    let (a, b) = (serde_json::to_value(old).unwrap_or(Value::Null), serde_json::to_value(new).unwrap_or(Value::Null));
    let (a, b) = (&a[field], &b[field]);
    let words = match field {
        "body_length" => "stick-out",
        "flute_length" => "flute length",
        "shoulder_length" => "shoulder length",
        "overall_length" => "overall length",
        "shaft_diameter" => "shank diameter",
        "neck_diameter" => "neck diameter",
        "corner_radius" => "corner radius",
        "tip_diameter" => "tip diameter",
        "thread_pitch" => "pitch",
        "presets" => return "speeds and feeds".into(),
        "holder" => return "holder".into(),
        "shaft" => return "body above the neck".into(),
        other => return format!("{} {} -> {}", other.replace('_', " "), plain(a), plain(b)),
    };
    let inch = |v: &Value| v.as_f64().map_or_else(|| plain(v), |x| format!("{:.4}", x / MM_PER_INCH));
    format!("{words} {} -> {} in", inch(a), inch(b))
}

fn plain(v: &Value) -> String {
    match v {
        Value::Null => "none".into(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn current_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.tools.make_machine_current";
    let r: MakeMachineCurrentParams = crate::schema::read(CMD, p)?;
    let (_, library) = machine_library(CMD, s, &r.setup)?;
    let dir = folder_path(CMD, &r.folder)?;
    let job = r.job.trim().chars().take(200).collect::<String>();
    let posted: Vec<Tool> = r.tools.iter().filter_map(|id| s.doc.manufacture.tool(id).cloned()).collect();
    let mut left_out: Vec<Value> = r
        .tools
        .iter()
        .filter(|id| s.doc.manufacture.tool(id).is_none())
        .map(|id| json!({"tool": id, "number": 0, "why": "not in the job"}))
        .collect();
    let shared = shared_numbers(posted.iter());
    let seen = seen_of(s, &library).cloned();
    // A dry run on the list as it is now: with nothing to write, the file is left alone.
    let mut trial = load(CMD, &dir, &library)?.imported.library.tools;
    let mut lines = 0;
    for t in &posted {
        match write_one(t, &library, &mut trial, seen.as_ref(), shared.contains(&t.number)) {
            Ok(Some(_)) => lines += 1,
            Ok(None) => {}
            Err(why) => left_out.push(left(t, why)),
        }
    }
    if lines == 0 {
        return Ok(json!({"library": library, "written": [], "left_out": left_out, "backup": null}));
    }
    left_out.retain(|v| v["number"] == json!(0));
    let mut written: Vec<String> = Vec::new();
    let mut wrote: Vec<(String, u32)> = Vec::new();
    let mut after: Vec<Tool> = Vec::new();
    let (out, backup) = rewrite_library(CMD, &dir, &library, |lib: &mut ToolLibrary| {
        written.clear();
        wrote.clear();
        let mut out = Vec::new();
        for t in &posted {
            match write_one(t, &library, &mut lib.tools, seen.as_ref(), shared.contains(&t.number)) {
                Ok(Some(line)) => {
                    written.push(line);
                    wrote.push((t.id.clone(), t.number));
                }
                Ok(None) => {}
                Err(why) => out.push(left(t, why)),
            }
        }
        if written.is_empty() {
            return Err(bad(CMD, "the machine's list changed while it was being written: nothing of this job's is left to write"));
        }
        lib.tools.sort_by_key(|t| t.number);
        lib.set_by = Some(LoadoutStamp { job: job.clone(), at: utc_now(), changes: written.clone() });
        after = lib.tools.clone();
        Ok(out)
    })?;
    left_out.extend(out);
    // The job's record moves only for the pockets it wrote: one left out because another job
    // changed it keeps what this job saw, so the next Post still leaves it out (Verify Vera on
    // #592). Only `cam.tools.machine_seen` takes the whole list.
    let mut record = seen.clone().unwrap_or_else(|| MachineListSeen { library: library.clone(), at: utc_now(), pockets: Vec::new() });
    for (_, number) in &wrote {
        record.pockets.retain(|p| p.number != *number);
        if let Some(now) = after.iter().find(|x| x.number == *number) {
            record.pockets.push(PocketSeen { number: *number, tool: now.id.clone() });
        }
    }
    record.pockets.sort_by_key(|p| p.number);
    record.pockets.truncate(solidcraft_doc::manufacture::model::MAX_POCKETS_SEEN);
    record.at = utc_now();
    remember(s, record);
    let m = manufacture(s);
    // Each tool written is linked to the machine's copy, so a later edit on either side is told
    // apart; one linked to its master library keeps that link (it is matched to the machine's copy
    // by the master's id). The job's other machine-linked tools agree with the machine's copies.
    for (id, number) in &wrote {
        let keeps_master = |t: &&mut Tool| t.source.as_ref().is_some_and(|src| src.library != library);
        if let (Some(t), Some(master)) =
            (m.tools.iter_mut().find(|t| t.id == *id).filter(|t| !keeps_master(t)), after.iter().find(|x| x.number == *number))
        {
            t.source = Some(ToolSource { library: library.clone(), tool: master.id.clone(), synced: snapshot(master) });
        }
    }
    for t in m.tools.iter_mut() {
        if let Some(src) = t.source.as_mut().filter(|src| src.library == library)
            && let Some(master) = after.iter().find(|x| x.id == src.tool)
        {
            src.synced = snapshot(master);
        }
    }
    Ok(json!({"library": library, "written": written, "left_out": left_out, "backup": backup}))
}

/// Now as RFC 3339 UTC, to the second.
fn utc_now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    utc_text(secs)
}

fn utc_text(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil date from days since 1970-01-01 (proleptic Gregorian).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
#[path = "manufacture_tools_machine_tests.rs"]
mod tests;
