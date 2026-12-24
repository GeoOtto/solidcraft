//! `cam.fixtures.save_from_design`: a fixture the job made its own in the design (plan "Library
//! fixtures linked into Design", piece 4) saved back to the fixture library, as a new fixture or
//! as a new model of the one it came from: the living version George keeps beside ProShop.
//!
//! The use's own bodies are written to a new STEP file in the library folder's [`MODELS_FOLDER`]
//! (never over another file), named as the library reads them; the library entry keeps every seat,
//! jaw, station and datum of the fixture it came from, by body name. The library is written the
//! way the library editor writes it (re-read, only this entry changed, a dated backup kept), and
//! one record is left for the ProShop side (`solidcraft_cam_fixture::saved`); a record that can't
//! be written is a note, never a failed save. The design and the setup are left as they are.
//! A replace keeps the old model file: jobs that name it by its hash still find it
//! (`library_model_file`).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use solidcraft_cam_fixture::{self as fixture, saved};
use solidcraft_doc::manufacture::model::{FixtureDef, ModelRef};

use super::CommandSpec;
use super::manufacture_fixture_edit::{change_library, entry_hash, same_as_listed, utc_stamp};
use super::manufacture_fixture_solids::{MAX_MODEL_TEXT, sha256_hex};
use super::manufacture_fixtures::{library_path, read_library};
use crate::params::bad;
use crate::schema::manufacture_fixtures::{FixtureSaveFromDesignParams, FixtureSavedFromDesign, SaveAs};
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

/// The folder, inside the library folder, a saved model is written to.
pub const MODELS_FOLDER: &str = "models";

const SAVE: TypedContract<FixtureSaveFromDesignParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(
    "cam.fixtures.save_from_design",
    "Save Fixture to Library",
    crate::checked!("cam.fixtures.save_from_design", save_from_design),
)
.icon("save")
.contract(&SAVE)
.output(output_schema_for::<FixtureSavedFromDesign>)
.noundo()
.doc_only()
.params(
    "setup: id; use: the fixture's use id; as: new|replace; id?: the new fixture's id (as new); name?; was?: the entry's hash as \
     listed (as replace); proshop?: its ProShop record page; folder? (default: the session's) → fixture, replaced, model, sha256, \
     entry, proshop, notes. Saves the job's own copy of a fixture (its link broken in the design) to the fixture library",
)];

/// `secs` since 1970 as ISO 8601 UTC (`2026-12-21T14:05:09Z`).
fn iso_utc(secs: u64) -> String {
    let s = utc_stamp(secs);
    let (day, time) = s.split_once(' ').unwrap_or((&s, "000000"));
    let t = |r: std::ops::Range<usize>| time.get(r).unwrap_or("00");
    format!("{day}T{}:{}:{}Z", t(0..2), t(2..4), t(4..6))
}

/// The own bodies of `component` in its own coordinates, by the names the library reads them by.
fn own_bodies(s: &Session, component: u64) -> std::result::Result<Vec<(String, solidcraft_kernel::Body)>, String> {
    let state = s.model.state();
    let owners = s.doc.model_body_components(&state);
    let mut out = Vec::new();
    for (b, owner) in state.bodies.iter().zip(owners) {
        if owner != component {
            continue;
        }
        let body = match s.doc.model_body_offset(b) {
            Some(offset) => solidcraft_kernel::transform_matrix(&b.body, *offset).map_err(|e| format!("body {:?} can't be written: {e}", b.name))?,
            None => b.body.clone(),
        };
        out.push((b.definition_name().to_string(), body));
    }
    Ok(out)
}

/// Every body the fixture names is exactly one of `bodies`: the library finds its jaws by name.
fn check_names(def: &FixtureDef, bodies: &[(String, solidcraft_kernel::Body)]) -> std::result::Result<(), String> {
    let jaw_bodies = def.jaw_sets.iter().filter(|j| j.model.is_none()).flat_map(|j| j.fixed_bodies.iter().chain(&j.moving_bodies));
    for name in def.parts.iter().flat_map(|p| &p.bodies).chain(jaw_bodies) {
        match bodies.iter().filter(|(n, _)| n == name).count() {
            1 => {}
            0 => {
                return Err(format!(
                    "the fixture's body {name:?} is no longer in the design: give that body its name back, so the library knows which part it is"
                ));
            }
            n => return Err(format!("{n} bodies of the fixture are named {name:?}: give each its own name, so the library knows which is which")),
        }
    }
    Ok(())
}

/// The exact box of each body, by name.
fn named_boxes<'a>(bodies: impl Iterator<Item = (&'a str, &'a solidcraft_kernel::Body)>) -> Vec<(String, Option<([f64; 3], [f64; 3])>)> {
    bodies
        .map(|(name, body)| {
            let b = body.exact_bounds().ok().map(|b| ([b.min.x, b.min.y, b.min.z], [b.max.x, b.max.y, b.max.z]));
            (name.to_string(), b)
        })
        .collect()
}

/// How far two boxes may differ and still be the same body's.
const SAME_BOX: f64 = 1e-6;

/// The bodies `def` names whose shape differs from the same-named body of the library's model
/// `old` (by exact box); `None` when the library's model can't be read to compare.
fn reshaped(folder: &Path, old: &ModelRef, def: &FixtureDef, bodies: &[(String, solidcraft_kernel::Body)]) -> Option<Vec<String>> {
    let file = super::manufacture_fixture_design::library_model_file(folder, old)?;
    let bytes = crate::slicer_icon::read_capped(&file, MAX_MODEL_TEXT)?;
    let imported = super::manufacture_fixture_solids::import_model(&file, &sha256_hex(&bytes), &bytes).ok()?;
    let was = named_boxes(imported.bodies.iter().map(|b| (b.name.as_str(), &b.body)));
    let now = named_boxes(bodies.iter().map(|(n, b)| (n.as_str(), b)));
    let jaw_bodies = def.jaw_sets.iter().filter(|j| j.model.is_none()).flat_map(|j| j.fixed_bodies.iter().chain(&j.moving_bodies));
    let mut out = Vec::new();
    for name in def.parts.iter().flat_map(|p| &p.bodies).chain(jaw_bodies) {
        let find = |list: &[(String, Option<([f64; 3], [f64; 3])>)]| list.iter().find(|(n, _)| n == name).and_then(|(_, b)| *b);
        let same = match (find(&was), find(&now)) {
            (Some(a), Some(b)) => (0..3).all(|k| (a.0[k] - b.0[k]).abs() <= SAME_BOX && (a.1[k] - b.1[k]).abs() <= SAME_BOX),
            _ => false,
        };
        if !same && !out.contains(name) {
            out.push(name.clone());
        }
    }
    Some(out)
}

/// A file name part made of `id`: letters, digits, `-` and `_` kept, anything else `_`.
fn file_safe(id: &str) -> String {
    id.chars().take(80).map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

/// Writes `text` as a new file `models/<id> <stamp>.step` (then ` 2`, ` 3` ...) in `folder`,
/// never over another file. Gives its path as the library names it.
fn write_model(folder: &Path, id: &str, stamp: &str, text: &[u8]) -> std::result::Result<String, String> {
    use std::io::Write as _;
    let dir = folder.join(MODELS_FOLDER);
    std::fs::create_dir_all(&dir).map_err(|e| format!("the folder {} could not be made: {e}", dir.display()))?;
    let base = format!("{} {}", file_safe(id), stamp.replace(' ', "-"));
    for n in 1..=saved::MAX_SAME_NAME {
        let name = if n == 1 { format!("{base}.step") } else { format!("{base} {n}.step") };
        let path: PathBuf = dir.join(&name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(text).and_then(|()| f.sync_all()) {
                    drop(f);
                    let _ = std::fs::remove_file(&path);
                    return Err(format!("{} could not be written: {e}", path.display()));
                }
                return Ok(format!("{MODELS_FOLDER}/{name}"));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("{} could not be written: {e}", path.display())),
        }
    }
    Err(format!("{} models named {base} are already there", saved::MAX_SAME_NAME))
}

fn save_from_design(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.save_from_design";
    let r: FixtureSaveFromDesignParams = crate::schema::read(CMD, p)?;
    let folder = r.folder.clone().or_else(|| s.cam_fixture_folder.clone()).filter(|f| !f.trim().is_empty());
    let Some(folder) = folder else { return Err(bad(CMD, "no fixture library folder is set")) };
    library_path(CMD, &folder)?;
    let setup = s.doc.manufacture.setup(&r.setup).ok_or_else(|| bad(CMD, format!("no setup {:?}", r.setup)))?;
    let u = setup.workholding.iter().find(|u| u.use_id() == r.use_id).ok_or_else(|| bad(CMD, format!("the setup has no fixture {:?}", r.use_id)))?;
    let from = u.def.clone();
    let link = setup
        .fixture_links
        .iter()
        .find(|l| l.use_id == r.use_id && l.jaw_set.is_none() && l.component != 0)
        .ok_or_else(|| bad(CMD, format!("{} is not shown in the design; show it there and make it the job's own copy first", r.use_id)))?;
    let component = link.component;
    if s.doc.links.contains_key(&component) {
        return Err(bad(
            CMD,
            format!("{} is still the library's model in the design: make it the job's own copy, change it, then save it", r.use_id),
        ));
    }
    let bodies = own_bodies(s, component).map_err(|e| bad(CMD, e))?;
    if bodies.is_empty() {
        return Err(bad(CMD, format!("{} has no bodies in the design to save", r.use_id)));
    }

    // The entry: the fixture it came from, with its new id and name when saved as a new one.
    let mut def = from.clone();
    let replace = matches!(r.save_as, SaveAs::Replace);
    if replace {
        if r.id.as_deref().is_some_and(|id| id != from.id) {
            return Err(bad(CMD, "`id` is for a new fixture; a replaced one keeps its id"));
        }
    } else {
        def.id = r.id.clone().filter(|i| !i.trim().is_empty()).ok_or_else(|| bad(CMD, "a new fixture needs its `id`"))?;
        if def.id == from.id {
            return Err(bad(CMD, format!("the library already has {:?}: save this one under another id, or replace that one", def.id)));
        }
    }
    if let Some(name) = r.name.clone().filter(|n| !n.trim().is_empty()) {
        def.name = name;
    }
    check_names(&def, &bodies).map_err(|e| bad(CMD, e))?;

    // What the library holds now, for the ProShop link and the checks before anything is written.
    let read = read_library(CMD, &folder, false)?;
    let listed = |id: &str| read.imported.library.fixtures.iter().find(|f| f.id == id).cloned();
    let (now, came_from) = (listed(&def.id), listed(&from.id));
    let was = if replace { r.was.as_deref() } else { None };
    if replace && now.is_none() {
        return Err(bad(CMD, format!("the library has no fixture {:?} to replace; save it as a new one", def.id)));
    }
    if replace && was.is_none() {
        return Err(bad(CMD, format!("list the library again and replace {:?} from there (`was` is its entry as listed)", def.id)));
    }
    same_as_listed(&def.id, now.as_ref(), was).map_err(|e| bad(CMD, e))?;
    let link =
        saved::proshop_for_save(r.proshop.as_deref(), if replace { now.as_ref() } else { None }, came_from.as_ref()).map_err(|e| bad(CMD, e))?;
    def.proshop.clone_from(&link.link);
    let mut notes = link.notes;
    if def.proshop.is_none() {
        notes.push("no ProShop record is linked to this fixture".into());
    }
    // The seat, jaws and datums are numbers kept from the fixture it came from: a body reshaped in
    // the design may no longer match them (Verify Vera, #632). Said, never refused.
    match reshaped(Path::new(&folder), &from.model, &def, &bodies) {
        Some(changed) if changed.is_empty() => {}
        Some(changed) => notes.push(format!(
            "{} changed shape: the seat and jaw settings were kept from {}; check them in the fixture editor",
            changed.join(", "),
            from.name
        )),
        None => notes.push(format!(
            "the seat and jaw settings were kept from {}; its model could not be read to compare, so check them in the fixture editor",
            from.name
        )),
    }

    // The model, then the entry naming it.
    let list: Vec<solidcraft_kernel::ExportBody> =
        bodies.iter().map(|(name, body)| solidcraft_kernel::ExportBody { name: name.clone(), body, color: body.color() }).collect();
    let header = solidcraft_kernel::StepHeader { organization: "Millmold".into(), ..Default::default() };
    let text =
        solidcraft_kernel::step_export_bodies(&list, &header).map_err(|e| bad(CMD, format!("the fixture's model could not be written: {e}")))?;
    if text.len() as u64 > MAX_MODEL_TEXT {
        return Err(bad(CMD, format!("the fixture's model is over {} MB", MAX_MODEL_TEXT >> 20)));
    }
    let sha = sha256_hex(text.as_bytes());
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let path = write_model(Path::new(&folder), &def.id, &utc_stamp(secs), text.as_bytes()).map_err(|e| bad(CMD, e))?;
    def.model = ModelRef { path: path.clone(), sha256: sha.clone() };
    if let Err(e) = fixture::check_fixture(&def) {
        let _ = std::fs::remove_file(Path::new(&folder).join(&path));
        return Err(bad(CMD, format!("the fixture can't be saved: {e}")));
    }
    let wrote = change_library(CMD, &folder, |library| {
        let at = library.fixtures.iter().position(|f| f.id == def.id);
        same_as_listed(&def.id, at.and_then(|i| library.fixtures.get(i)), was)?;
        let full = library.fixtures.len() >= fixture::MAX_FIXTURES;
        match at.and_then(|i| library.fixtures.get_mut(i)) {
            Some(old) => *old = def.clone(),
            None if replace => return Err(format!("fixture {:?} was removed from the library by someone else meanwhile", def.id)),
            None if full => return Err("the library is full".into()),
            None => library.fixtures.push(def.clone()),
        }
        Ok(())
    });
    if let Err(e) = wrote {
        // Nothing names the model written: it goes again.
        let _ = std::fs::remove_file(Path::new(&folder).join(&path));
        return Err(e);
    }
    super::manufacture_fixture_design::forget_library_finds(Path::new(&folder));

    // The record for the ProShop side; one that can't be written is only a note.
    let record = saved::FixtureSaved::new(&def, def.proshop.clone(), path.clone(), sha.clone(), replace, iso_utc(secs));
    if let Err(e) = saved::write(Path::new(&folder), &record) {
        notes.push(format!("the note for ProShop could not be left in {}: {e}", saved::PENDING_FOLDER));
    }
    Ok(json!({
        "fixture": def.id,
        "replaced": replace,
        "model": path,
        "sha256": sha,
        "entry": entry_hash(&def),
        "proshop": def.proshop,
        "notes": notes,
    }))
}

#[cfg(test)]
#[path = "manufacture_fixture_save_tests.rs"]
mod tests;
