//! The machine library's commands: the shop's machine list in a folder every PC reads
//! (`machines.json`), a machine added, changed or taken off it, and its post marked proved. They
//! read and write that folder only; a design keeps the copy of the machine it was given until
//! `cam.machine.update` brings the list's in.
//!
//! Saving is the fixture library's ([`save_over`]): the file is read again, only this machine is
//! changed in it, and it is refused when that machine changed since the person opened it (its
//! hash, `was`). The old file is kept as `machines.json.bak` and in the backups folder.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use solidcraft_cam_library::machines::{self as library, Change, Entry, Listed, Machines, Model, Problem, Proved};
use solidcraft_doc::manufacture::model::Machine;

use super::CommandSpec;
use super::manufacture_fixture_edit::{DISK, Shared, Wrote, save_over, utc_stamp};
use super::manufacture_fixture_solids::sha256_hex;
use super::manufacture_machines::{machine_shown_name, shop_machines};
use crate::params::bad;
use crate::schema::manufacture_machine_library::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

/// How many times a save is redone when another PC saved the list between its read and its write.
const SAVE_TRIES: usize = 3;
/// The largest STEP model of a machine that is read to tell whether it changed.
const MAX_MODEL_BYTES: u64 = 1 << 30;
/// What `was` says for a built-in machine nobody has changed.
const AS_IT_COMES: &str = "built-in";

const LIST: TypedContract<MachineLibraryParams> = TypedContract::new();
const SAVE: TypedContract<MachineSaveParams> = TypedContract::new();
const REMOVE: TypedContract<MachineRemoveParams> = TypedContract::new();
const RESTORE: TypedContract<MachineRestoreParams> = TypedContract::new();
const PROVE: TypedContract<MachineProveParams> = TypedContract::new();
const UPDATE: TypedContract<MachineUpdateParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.machines.library", "Machine Library", crate::checked!("cam.machines.library", list))
        .icon("list")
        .contract(&LIST)
        .output(output_schema_for::<MachineLibrary>)
        .noundo()
        .read_only()
        .doc_only()
        .params("folder → machines: [{machine: as saved, name, based_on, added, changed, axes, hash, post_proved, proved?}], removed: [{id, name}], problems, newer"),
    CommandSpec::new("cam.machines.save", "Save Machine", crate::checked!("cam.machines.save", save))
        .icon("save")
        .contract(&SAVE)
        .output(output_schema_for::<MachineSaved>)
        .noundo()
        .doc_only()
        .params("folder; machine: {id? (none for a new one), based_on: a built-in machine's id, name, post?, travel?: [x, y, z] mm, max_spindle_rpm?, max_feed?, rapid_feed? (mm/min), table?: {size, below_spindle}, tool_setter?, tool_library?, proshop_resources?, model?: {path}}; was?: its hash as listed (omit for a new machine) → machine, replaced, hash"),
    CommandSpec::new("cam.machines.remove", "Remove Machine", crate::checked!("cam.machines.remove", remove))
        .icon("delete")
        .contract(&REMOVE)
        .output(output_schema_for::<MachineRemoved>)
        .noundo()
        .doc_only()
        .params("folder; id; was?: its hash as listed → removed, entry (what cam.machines.restore puts back; null for a built-in one nobody changed)"),
    CommandSpec::new("cam.machines.restore", "Put Machine Back", crate::checked!("cam.machines.restore", restore))
        .icon("undo")
        .contract(&RESTORE)
        .output(output_schema_for::<MachineRestored>)
        .noundo()
        .doc_only()
        .params("folder; id; entry?: from cam.machines.remove → restored"),
    CommandSpec::new("cam.machines.prove", "Post Proved on Machine", crate::checked!("cam.machines.prove", prove))
        .icon("cam_post")
        .contract(&PROVE)
        .output(output_schema_for::<MachineProved>)
        .noundo()
        .doc_only()
        .params("folder; id; proved: true once its first program ran right; by?: who says so; was?: its hash as listed → machine, proved"),
    CommandSpec::new("cam.machine.update", "Update Machine", crate::checked!("cam.machine.update", update))
        .icon("reload")
        .contract(&UPDATE)
        .output(output_schema_for::<MachineUpdated>)
        .params("machine: the id of a machine of the program → machine, updated (false: it was the list's already)"),
];

/// The shop's list as read from its folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShopList {
    pub machines: Vec<Listed>,
    /// The built-in machines taken off it: id and name.
    pub removed: Vec<(String, String)>,
    pub problems: Vec<Problem>,
    pub newer: bool,
}

impl ShopList {
    fn of(file: &Machines) -> ShopList {
        let built_in = shop_machines();
        let (machines, problems) = library::list(file, &built_in);
        let removed = built_in
            .iter()
            .filter(|m| file.removed.contains(&m.id))
            .map(|m| (m.id.clone(), machine_shown_name(&m.id, &m.name).to_string()))
            .collect();
        ShopList { machines, removed, problems, newer: file.newer }
    }

    /// The list as the file's bytes give it: a copy of the file kept on this PC, for one.
    ///
    /// # Errors
    /// Bytes that are no machine list, in words.
    pub fn from_bytes(bytes: &[u8]) -> std::result::Result<ShopList, String> {
        library::read(bytes).map(|file| ShopList::of(&file))
    }

    /// The list of a folder with no file in it: the built-in machines.
    #[must_use]
    pub fn built_in() -> ShopList {
        ShopList::of(&Machines::default())
    }
}

/// The list's file in `folder`, `None` when there is none yet. Reads the drive: never on the
/// window's thread for a folder on another PC.
///
/// # Errors
/// A folder or file that can't be read, in words.
pub fn file_in(folder: &str) -> std::result::Result<Option<Vec<u8>>, String> {
    let path = path_in(folder)?;
    // Only a drive that says there is no file has none: one that doesn't answer says nothing.
    match std::fs::metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("can't read {path:?}: {e}")),
        Ok(_) => {}
    }
    crate::slicer_icon::read_capped(&path, library::MAX_FILE_BYTES as u64).map(Some).ok_or_else(|| format!("can't read {path:?}"))
}

fn path_in(folder: &str) -> std::result::Result<PathBuf, String> {
    let dir = Path::new(folder);
    if folder.trim().is_empty() || !dir.is_dir() {
        return Err(format!("{folder:?} is not a folder"));
    }
    Ok(dir.join(library::FILE))
}

/// The machines a setup of this session can be given: the shop's list when it has been read, else
/// the built-in ones.
pub fn machines_of(s: &Session) -> Vec<Machine> {
    match &s.cam_machines {
        Some(list) => list.machines.iter().map(|l| l.machine.clone()).collect(),
        None => shop_machines(),
    }
}

/// Whether nobody has said that `m`'s post writes programs that run right on it: a machine someone
/// added, or a built-in one given another post. The built-in ones run the shop's programs.
#[must_use]
pub fn post_unproved(m: &Machine, proved: Option<&Proved>) -> bool {
    let as_built = shop_machines().iter().any(|b| b.id == m.id && b.post == m.post);
    !as_built && proved.is_none_or(|p| p.against != basis_of(m))
}

/// What a tick says the post was proved with.
fn basis_of(m: &Machine) -> String {
    sha256_hex(library::post_basis(m, solidcraft_cam_post::revision(&m.post)).as_bytes())
}

/// The line at Post for machine `m`, while its post isn't proved on it.
pub(super) fn unproved_line(s: &Session, m: &Machine) -> Option<String> {
    let entry = s.cam_machines.as_ref().and_then(|l| l.machines.iter().find(|l| l.machine.id == m.id)).and_then(|l| l.entry.as_ref());
    post_unproved(m, entry.and_then(|e| e.proved.as_ref()))
        .then(|| format!("The post hasn't been proved on {}: run its first program in single block", machine_shown_name(&m.id, &m.name)))
}

/// Whether the shop's list has machine `m` of a program otherwise than the program's own copy, in
/// what a person types there. A machine nobody changed in the list is never newer: a program made
/// before keeps what it was made with.
#[must_use]
pub fn newer_in_list(list: &ShopList, m: &Machine) -> bool {
    let Some(l) = list.machines.iter().find(|l| l.machine.id == m.id && l.entry.is_some()) else { return false };
    let typed = |m: &Machine| Entry { name: machine_shown_name(&m.id, &m.name).to_string(), ..library::entry_of(m, "") };
    typed(&l.machine) != typed(m)
}

fn hash(entry: Option<&Entry>) -> String {
    entry.map_or_else(|| AS_IT_COMES.to_string(), |e| sha256_hex(&serde_json::to_vec(e).unwrap_or_default()))
}

/// `was`, the hash the person opened machine `id` with, against the file as it is now.
fn same_as_listed(file: &Machines, id: &str, was: Option<&str>) -> std::result::Result<(), String> {
    let built_in = shop_machines().iter().any(|m| m.id == id);
    let entry = file.entries.iter().find(|e| e.id == id);
    let there = entry.is_some() || (built_in && !file.removed.iter().any(|r| r == id));
    match was {
        None if there => Err("the list already has that machine; edit that one".into()),
        None => Ok(()),
        Some(_) if !there => Err("that machine was taken off the list on another PC".into()),
        Some(was) if was == hash(entry) => Ok(()),
        Some(_) => Err("that machine was changed on another PC meanwhile; open it again to see the change".into()),
    }
}

/// Change the list in `folder`: `change` sees the file as it is now and says what to write, again
/// when another PC saved in between. The session's list is the new one afterwards.
fn change_list<T>(
    cmd: &str,
    s: &mut Session,
    folder: &str,
    mut change: impl FnMut(&Machines, Option<&[u8]>) -> std::result::Result<(String, T), String>,
) -> Result<T> {
    let path = path_in(folder).map_err(|e| bad(cmd, e))?;
    let backup = path.with_file_name(format!("{}.bak", library::FILE));
    let read = || file_in(folder).map_err(|e| bad(cmd, e));
    let shared = Shared { path: &path, backup: &backup, dated: "machines", read: &read };
    for _ in 0..SAVE_TRIES {
        let before = read()?;
        let file = match &before {
            Some(bytes) => library::read(bytes).map_err(|e| bad(cmd, e))?,
            None => Machines::default(),
        };
        let (text, out) = change(&file, before.as_deref()).map_err(|e| bad(cmd, e))?;
        if save_over(cmd, &shared, &before, &text, &DISK)? == Wrote::Done {
            s.cam_machines = Some(Arc::new(ShopList::from_bytes(text.as_bytes()).map_err(|e| bad(cmd, e))?));
            return Ok(out);
        }
    }
    Err(bad(cmd, "the machine list kept changing while this was saved (another PC is saving it); nothing was written, try again"))
}

fn list(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.machines.library";
    let r: MachineLibraryParams = crate::schema::read(CMD, p)?;
    let found = match file_in(&r.folder).map_err(|e| bad(CMD, e))? {
        Some(bytes) => ShopList::from_bytes(&bytes).map_err(|e| bad(CMD, e))?,
        None => ShopList::built_in(),
    };
    let machines: Vec<Value> = found.machines.iter().map(listed).collect();
    let removed: Vec<Value> = found.removed.iter().map(|(id, name)| json!({"id": id, "name": name})).collect();
    let problems: Vec<Value> = found.problems.iter().map(|p| json!({"id": p.id, "why": p.why})).collect();
    let newer = found.newer;
    s.cam_machines = Some(Arc::new(found));
    Ok(json!({"machines": machines, "removed": removed, "problems": problems, "newer": newer}))
}

/// What a form shows of a machine of the list.
#[must_use]
pub fn shown(l: &Listed) -> Entry {
    let model = l.entry.as_ref().and_then(|e| e.model.clone());
    let proved = l.entry.as_ref().and_then(|e| e.proved.clone());
    let name = machine_shown_name(&l.machine.id, &l.machine.name).to_string();
    Entry { name, model, proved, ..library::entry_of(&l.machine, &l.based_on) }
}

/// The hash a form opened on `l` saves with.
#[must_use]
pub fn hash_of(l: &Listed) -> String {
    hash(l.entry.as_ref())
}

fn listed(l: &Listed) -> Value {
    let e = shown(l);
    let axes: String = l.machine.head_axes.iter().chain(&l.machine.table_axes).map(|a| a.address).collect();
    json!({
        "machine": e, "name": e.name, "based_on": l.based_on, "added": l.added(), "changed": l.entry.is_some(), "axes": axes,
        "hash": hash_of(l), "post_proved": !post_unproved(&l.machine, e.proved.as_ref()),
    })
}

fn save(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.machines.save";
    let r: MachineSaveParams = crate::schema::read(CMD, p)?;
    let mut typed: Entry = serde_json::from_value(r.machine).map_err(|e| bad(CMD, format!("`machine`: {e}")))?;
    typed.name = typed.name.trim().to_string();
    if let Some(m) = &mut typed.model {
        m.sha256 = model_hash(&r.folder, m).map_err(|e| bad(CMD, e))?;
    }
    let built_in = shop_machines();
    let in_program: Vec<String> = s.doc.manufacture.machines.iter().map(|m| m.id.clone()).collect();
    let (id, replaced, hash) = change_list(CMD, s, &r.folder, |file, was| {
        let mut e = typed.clone();
        if e.id.is_empty() {
            let own = file.entries.iter().map(|e| e.id.as_str()).chain(file.problems.iter().map(|p| p.id.as_str()));
            let taken: Vec<&str> = own.chain(built_in.iter().map(|m| m.id.as_str())).chain(in_program.iter().map(String::as_str)).collect();
            e.id = library::new_id(&e.name, &taken);
        } else {
            same_as_listed(file, &e.id, r.was.as_deref())?;
        }
        if file.problems.iter().any(|p| p.id == e.id) {
            return Err("that machine can't be read in the file, so it isn't saved over".into());
        }
        let named = |l: &Listed| l.machine.id != e.id && machine_shown_name(&l.machine.id, &l.machine.name).eq_ignore_ascii_case(&e.name);
        if library::list(file, &built_in).0.iter().any(named) {
            return Err(format!("the list already has a machine called {}", e.name));
        }
        // A post is proved with its own command, never by a form that was open meanwhile.
        e.proved = file.entries.iter().find(|o| o.id == e.id).and_then(|o| o.proved.clone());
        let e = library::lean(&e, &built_in);
        let machine = library::machine(&e, &built_in)?;
        solidcraft_doc::manufacture::check_machine(&machine).map_err(|e| e.to_string())?;
        let text = library::write(was, Change::Put(&e))?;
        Ok((text, (e.id.clone(), r.was.is_some(), hash(Some(&e)))))
    })?;
    Ok(json!({"machine": id, "replaced": replaced, "hash": hash}))
}

/// The hash of a machine's STEP file in the folder, read in pieces.
fn model_hash(folder: &str, model: &Model) -> std::result::Result<String, String> {
    if !library::model_path_is_valid(&model.path) {
        return Err("the STEP file must be in the machines folder".into());
    }
    let path = Path::new(folder).join(&model.path);
    use std::io::Read as _;
    let cant = |e: std::io::Error| format!("can't read {path:?}: {e}");
    let file = std::fs::File::open(&path).map_err(cant)?;
    if file.metadata().map_err(cant)?.len() > MAX_MODEL_BYTES {
        return Err(format!("{path:?} is over 1 GB"));
    }
    let mut file = file.take(MAX_MODEL_BYTES);
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf).map_err(cant)?;
        if n == 0 {
            break;
        }
        hash.update(buf.get(..n).unwrap_or_default());
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn remove(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.machines.remove";
    let r: MachineRemoveParams = crate::schema::read(CMD, p)?;
    let built_in = shop_machines().iter().any(|m| m.id == r.id);
    let entry = change_list(CMD, s, &r.folder, |file, was| {
        let entry = file.entries.iter().find(|e| e.id == r.id).cloned();
        let now = hash(entry.as_ref());
        same_as_listed(file, &r.id, Some(r.was.as_deref().unwrap_or(&now)))?;
        Ok((library::write(was, Change::Remove { id: &r.id, built_in })?, entry))
    })?;
    Ok(json!({"removed": r.id, "entry": entry}))
}

fn restore(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.machines.restore";
    let r: MachineRestoreParams = crate::schema::read(CMD, p)?;
    let entry: Option<Entry> = match r.entry {
        Some(e) if !e.is_null() => Some(serde_json::from_value(e).map_err(|e| bad(CMD, format!("`entry`: {e}")))?),
        _ => None,
    };
    let built_in = shop_machines();
    if entry.as_ref().map_or_else(|| !built_in.iter().any(|m| m.id == r.id), |e| e.id != r.id) {
        return Err(bad(CMD, "`entry` must be what cam.machines.remove gave for that machine"));
    }
    change_list(CMD, s, &r.folder, |file, was| {
        same_as_listed(file, &r.id, None)?;
        let change = entry.as_ref().map_or(Change::Restore(&r.id), Change::Put);
        if let Some(e) = &entry {
            library::machine(e, &built_in)?;
        }
        Ok((library::write(was, change)?, ()))
    })?;
    Ok(json!({"restored": r.id}))
}

fn prove(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.machines.prove";
    let r: MachineProveParams = crate::schema::read(CMD, p)?;
    let by = r.by.trim().to_string();
    if by.chars().count() > library::MAX_CHARS || by.chars().any(char::is_control) {
        return Err(bad(CMD, "`by` is a name"));
    }
    let built_in = shop_machines();
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let on: String = utc_stamp(secs).chars().take(10).collect();
    change_list(CMD, s, &r.folder, |file, was| {
        let entry = file.entries.iter().find(|e| e.id == r.id);
        let now = hash(entry);
        same_as_listed(file, &r.id, Some(r.was.as_deref().unwrap_or(&now)))?;
        let Some(mut e) = entry.cloned() else { return Err("a machine that comes with the app runs the shop's programs already".into()) };
        let machine = library::machine(&e, &built_in)?;
        e.proved = r.proved.then(|| Proved { by: by.clone(), on: on.clone(), against: basis_of(&machine) });
        Ok((library::write(was, Change::Put(&e))?, ()))
    })?;
    Ok(json!({"machine": r.id, "proved": r.proved}))
}

fn update(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.machine.update";
    let r: MachineUpdateParams = crate::schema::read(CMD, p)?;
    let Some(new) = machines_of(s).into_iter().find(|m| m.id == r.machine) else {
        return Err(bad(CMD, "`machine`: the shop's list has no such machine"));
    };
    let Some(at) = s.doc.manufacture.machines.iter().position(|m| m.id == r.machine) else {
        return Err(bad(CMD, "`machine`: the program has no such machine"));
    };
    let updated = s.doc.manufacture.machines.get(at) != Some(&new);
    if updated && let Some(m) = super::manufacture::manufacture(s).machines.get_mut(at) {
        *m = new;
    }
    Ok(json!({"machine": r.machine, "updated": updated}))
}

#[cfg(test)]
#[path = "manufacture_machine_library_tests.rs"]
mod tests;
