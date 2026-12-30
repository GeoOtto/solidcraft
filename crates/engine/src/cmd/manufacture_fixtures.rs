//! Fixture library commands (`cam.fixtures.*`) and a setup's placed workholding
//! (`cam.setup.placement`). A fixture library is a folder: `library.json` and the model files its
//! fixtures name (`solidcraft-cam-fixture`). These commands read and write that folder, never the
//! design; a setup's workholding is set with `cam.setup.create` / `cam.setup.update`, which keep a
//! copy of each fixture's definition (its model by path and hash, no geometry).
//!
//! Called from a script or the MCP server they open nothing; the Manufacture workspace opens its
//! Fixtures window from `cam.fixtures.library` itself.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use solidcraft_cam_fixture::{self as fixture, LIBRARY_FILE};
use solidcraft_doc::manufacture::model::{FixtureConfig, FixtureDef, FixtureLibrary, FixtureUse, Setup, SetupFinding, Stock};

use super::CommandSpec;
use crate::params::bad;
use crate::schema::manufacture_fixtures::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

/// The largest fixture model file hashed, in bytes.
pub const MAX_MODEL_BYTES: u64 = 1 << 30;

const LIBRARY: TypedContract<FixtureLibraryParams> = TypedContract::new();
const ADD: TypedContract<FixtureAddParams> = TypedContract::new();
const CONFIG_SAVE: TypedContract<FixtureConfigSaveParams> = TypedContract::new();
const PLACEMENT: TypedContract<SetupPlacementParams> = TypedContract::new();
const MODEL_BODIES: TypedContract<FixtureModelBodiesParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.fixtures.library", "Fixtures", crate::checked!("cam.fixtures.library", library))
        .icon("cam_fixture")
        .contract(&LIBRARY)
        .output(output_schema_for::<FixtureLibraryListing>)
        .noundo()
        .read_only()
        .doc_only()
        .params("folder: the fixture library folder → name, fixtures: [CAM-model fixture], problems: [{index, id?, message}], newer, default_fixture, hashes: [each entry's hash, the `was` of cam.fixtures.save/remove]"),
    CommandSpec::new("cam.fixtures.check", "Check Fixture Library", crate::checked!("cam.fixtures.check", check_library))
        .icon("cam_fixture")
        .contract(&LIBRARY)
        .output(output_schema_for::<FixtureLibraryCheck>)
        .noundo()
        .read_only()
        .doc_only()
        .params("folder: the fixture library folder → fixtures: [{id, name, gaps: [plain lines]}] (only fixtures lacking something), complete: how many lack nothing, problems: [entries the build can't read]. Lists each fixture missing its ProShop link, zero points, jaw versions or model file"),
    CommandSpec::new("cam.fixtures.add", "Add Fixture", crate::checked!("cam.fixtures.add", add))
        .icon("import")
        .contract(&ADD)
        .output(output_schema_for::<FixtureAdded>)
        .noundo()
        .doc_only()
        .params("folder: the fixture library folder; fixture: CAM-model fixture (its model file must be in the folder; its sha256 is worked out); make_default? → fixture: id, replaced, sha256"),
    CommandSpec::new("cam.fixtures.config.save", "Save Fixture Setup", crate::checked!("cam.fixtures.config.save", config_save))
        .icon("save")
        .contract(&CONFIG_SAVE)
        .output(output_schema_for::<FixtureConfigSaved>)
        .noundo()
        .doc_only()
        .params("folder; fixture: id; config: CAM-model fixture configuration with a name → fixture, config, replaced"),
    CommandSpec::new("cam.setup.placement", "Workholding Placement", crate::checked!("cam.setup.placement", placement))
        .icon("cam_fixture")
        .contract(&PLACEMENT)
        .output(output_schema_for::<SetupPlacement>)
        .noundo()
        .read_only()
        .doc_only()
        .params("setup: id; folder?: the fixture library folder (to check each model file); stock_box?: [[min], [max]] for a body stock; check_models? (read the models, check the part against the jaws) → fixtures, bodies, parallels, findings, unchecked"),
    CommandSpec::new("cam.fixtures.model_bodies", "Fixture Model Bodies", crate::checked!("cam.fixtures.model_bodies", model_bodies))
        .icon("cam_fixture")
        .contract(&MODEL_BODIES)
        .output(output_schema_for::<FixtureModelBodies>)
        .noundo()
        .read_only()
        .doc_only()
        .params("folder; path: the model file inside the folder (STEP) → bodies: [name], sha256"),
];

pub(super) fn library_path(cmd: &str, folder: &str) -> Result<PathBuf> {
    let dir = Path::new(folder);
    if folder.trim().is_empty() || !dir.is_dir() {
        return Err(bad(cmd, format!("{folder:?} is not a folder")));
    }
    Ok(dir.join(LIBRARY_FILE))
}

/// A library as read, with the file's bytes (`None` when there was no file yet), so a save can
/// tell whether someone else saved it meanwhile.
pub(super) struct Read {
    pub(super) imported: fixture::Imported,
    pub(super) bytes: Option<Vec<u8>>,
}

/// `library` as it is saved over the file it was read from, whose fields this build has no place
/// for (a fixture's notes) stay in it.
pub(super) fn library_text(library: &FixtureLibrary, was: Option<&[u8]>) -> std::result::Result<String, fixture::LibraryError> {
    match was {
        Some(was) => fixture::kept::write_keeping(library, was),
        None => fixture::write(library),
    }
}

/// The file's bytes as they are now; `None` when there is no file.
pub(super) fn library_bytes(cmd: &str, path: &Path) -> Result<Option<Vec<u8>>> {
    if !path.exists() {
        return Ok(None);
    }
    crate::slicer_icon::read_capped(path, fixture::MAX_FILE_BYTES as u64)
        .map(Some)
        .ok_or_else(|| bad(cmd, format!("can't read {path:?} (unreadable or over {} MB)", fixture::MAX_FILE_BYTES >> 20)))
}

/// The library in `folder`; an empty one when the folder has no library file yet.
pub(super) fn read_library(cmd: &str, folder: &str, must_exist: bool) -> Result<Read> {
    let path = library_path(cmd, folder)?;
    let Some(bytes) = library_bytes(cmd, &path)? else {
        if must_exist {
            return Err(bad(cmd, format!("no {LIBRARY_FILE} in {folder:?}")));
        }
        return Ok(Read { imported: fixture::Imported { library: FixtureLibrary::default(), problems: Vec::new(), newer: None }, bytes: None });
    };
    let imported = fixture::read(&bytes).map_err(|e| bad(cmd, e.to_string()))?;
    Ok(Read { imported, bytes: Some(bytes) })
}

/// Write the library, refusing when the file holds fixtures this build left out (they would be
/// lost), was written by a newer SolidCraft, or changed since it was read (another PC saved the
/// shared folder meanwhile: read it again and redo the change).
fn write_library(cmd: &str, folder: &str, read: &Read, library: &FixtureLibrary) -> Result<()> {
    if !read.imported.problems.is_empty() {
        return Err(bad(
            cmd,
            format!(
                "{LIBRARY_FILE} has {} fixtures this build can't read; fix them before saving, or they would be lost",
                read.imported.problems.len()
            ),
        ));
    }
    if read.imported.newer.is_some() {
        return Err(bad(cmd, format!("{LIBRARY_FILE} was saved by a newer SolidCraft; saving here would drop what it added")));
    }
    let text = library_text(library, read.bytes.as_deref()).map_err(|e| bad(cmd, e.to_string()))?;
    let path = library_path(cmd, folder)?;
    let tmp = path.with_extension("json.saving");
    let written = std::fs::File::create(&tmp).and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(bad(cmd, format!("can't save {path:?}: {e}")));
    }
    // Checked as late as can be, just before the rename: a save from another PC in between is
    // not overwritten.
    match library_bytes(cmd, &path) {
        Ok(now) if now == read.bytes => {}
        Ok(_) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(bad(cmd, format!("{LIBRARY_FILE} was changed by someone else while this was saved; nothing was written, try again")));
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    }
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(bad(cmd, format!("can't save {path:?}: {e}")));
    }
    Ok(())
}

/// The SHA-256 of a fixture's model file, read in pieces, or why it can't be read.
fn model_hash(folder: &Path, model_path: &str) -> std::result::Result<String, String> {
    use std::io::Read as _;
    if !fixture::model_path_is_valid(model_path) {
        return Err("the model's path must be relative to the library folder".into());
    }
    let path = folder.join(model_path);
    let cant = |e: &dyn std::fmt::Display| format!("can't read {path:?}: {e}");
    let mut file = std::fs::File::open(&path).map_err(|e| cant(&e))?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut total: u64 = 0;
    loop {
        let n = file.read(&mut buf).map_err(|e| cant(&e))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_MODEL_BYTES {
            return Err(format!("{path:?} is over 1 GB"));
        }
        hash.update(buf.get(..n).unwrap_or_default());
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn library(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.library";
    let r: FixtureLibraryParams = crate::schema::read(CMD, p)?;
    let read = read_library(CMD, &r.folder, false)?;
    let fixtures = read.imported.library.fixtures.iter().map(|f| serde_json::to_value(f).unwrap_or(Value::Null)).collect::<Vec<_>>();
    let problems = read.imported.problems.iter().map(|p| json!({"index": p.index, "id": p.id, "message": p.message})).collect::<Vec<_>>();
    let hashes = read.imported.library.fixtures.iter().map(super::manufacture_fixture_edit::entry_hash).collect::<Vec<_>>();
    let back = read.imported.library.fixtures.iter().map(fixture::edit::fixed_jaw_at_back).collect::<Vec<_>>();
    let default = read.imported.library.default_fixture.as_ref().filter(|d| read.imported.library.fixtures.iter().any(|f| &f.id == *d));
    Ok(
        json!({"name": read.imported.library.name, "fixtures": fixtures, "problems": problems, "newer": read.imported.newer.is_some(), "default_fixture": default, "hashes": hashes, "fixed_jaw_back": back}),
    )
}

/// `cam.fixtures.check`: each library fixture that still lacks something the shop needs
/// (`solidcraft_cam_fixture::edit::library_gaps`, and its model file in the folder), so the
/// library can be finished fixture by fixture. Reads only.
fn check_library(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.check";
    let r: FixtureLibraryParams = crate::schema::read(CMD, p)?;
    let read = read_library(CMD, &r.folder, true)?;
    let mut fixtures = Vec::new();
    let mut complete = 0usize;
    for def in &read.imported.library.fixtures {
        let mut gaps = fixture::edit::library_gaps(def);
        if !(fixture::model_path_is_valid(&def.model.path) && Path::new(&r.folder).join(&def.model.path).is_file()) {
            gaps.push(format!("its model file {:?} is not in the library folder", def.model.path));
        }
        if gaps.is_empty() {
            complete += 1;
        } else {
            fixtures.push(json!({"id": def.id, "name": def.name, "gaps": gaps}));
        }
    }
    let problems = read.imported.problems.iter().map(|p| json!({"index": p.index, "id": p.id, "message": p.message})).collect::<Vec<_>>();
    Ok(json!({"fixtures": fixtures, "complete": complete, "problems": problems}))
}

fn add(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.add";
    let r: FixtureAddParams = crate::schema::read(CMD, p)?;
    let mut def: FixtureDef = serde_json::from_value(r.fixture).map_err(|e| bad(CMD, format!("`fixture`: {e}")))?;
    let read = read_library(CMD, &r.folder, false)?;
    def.model.sha256 = model_hash(Path::new(&r.folder), &def.model.path).map_err(|e| bad(CMD, format!("`fixture.model`: {e}")))?;
    fixture::check_fixture(&def).map_err(|e| bad(CMD, format!("`fixture`: {e}")))?;
    let mut library = read.imported.library.clone();
    let replaced = match library.fixtures.iter_mut().find(|f| f.id == def.id) {
        Some(old) => {
            *old = def.clone();
            true
        }
        None => {
            if library.fixtures.len() >= fixture::MAX_FIXTURES {
                return Err(bad(CMD, "the library is full"));
            }
            library.fixtures.push(def.clone());
            false
        }
    };
    if r.make_default {
        library.default_fixture = Some(def.id.clone());
    }
    write_library(CMD, &r.folder, &read, &library)?;
    Ok(json!({"fixture": def.id, "replaced": replaced, "sha256": def.model.sha256}))
}

fn config_save(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.config.save";
    let r: FixtureConfigSaveParams = crate::schema::read(CMD, p)?;
    let config: FixtureConfig = serde_json::from_value(r.config).map_err(|e| bad(CMD, format!("`config`: {e}")))?;
    let read = read_library(CMD, &r.folder, true)?;
    let mut library = read.imported.library.clone();
    let def =
        library.fixtures.iter_mut().find(|f| f.id == r.fixture).ok_or_else(|| bad(CMD, format!("no fixture {:?} in the library", r.fixture)))?;
    let replaced = match def.configs.iter_mut().find(|c| c.name == config.name) {
        Some(old) => {
            *old = config.clone();
            true
        }
        None => {
            def.configs.push(config.clone());
            false
        }
    };
    fixture::check_fixture(def).map_err(|e| bad(CMD, format!("`config`: {e}")))?;
    write_library(CMD, &r.folder, &read, &library)?;
    Ok(json!({"fixture": r.fixture, "config": config.name, "replaced": replaced}))
}

/// `setup` with each fixture the library has other numbers for now said in its findings: a vise
/// corrected there goes on standing in the setup as it was copied (Verify Vera, 2026-12-24). A
/// library that can't be read, and a fixture it no longer has, say nothing here.
pub(super) fn with_library_changes(s: &Session, mut setup: Setup) -> Setup {
    // As the setup keeps them, not as a piece changed in the design reads.
    let Some(own) = s.doc.manufacture.setup(&setup.id).filter(|x| !x.workholding.is_empty()) else { return setup };
    let Some(folder) = &s.cam_fixture_folder else { return setup };
    let Ok(read) = read_library("cam.setup.placement", folder, true) else { return setup };
    // A plate that is only in the design is none of the library's, whatever that calls its own.
    // One whose bodies a person changed here is its own shape: only other numbers are news to it.
    let own_shape = |u: &FixtureUse, now: &FixtureDef| {
        setup.workholding.iter().any(|x| x.use_id() == u.use_id() && super::manufacture_fixture_solids::own_bodies(x))
            && super::manufacture_fixture_solids::same_but_bodies(now, &u.def)
    };
    let differs = |u: &&FixtureUse| {
        !super::manufacture_new_plate::only_in_design(&u.def)
            && read.imported.library.fixtures.iter().any(|now| now.id == u.def.id && numbers(now) != numbers(&u.def) && !own_shape(u, now))
    };
    let found: Vec<_> = own.workholding.iter().filter(differs).map(|u| SetupFinding::LibraryDiffers { fixture: u.use_id().to_string() }).collect();
    setup.findings.extend(found);
    setup
}

/// What of a fixture says where it stands and what it is made of, without what it is called.
fn numbers(def: &FixtureDef) -> FixtureDef {
    FixtureDef { name: String::new(), source: String::new(), nickname: None, proshop: None, configs: Vec::new(), ..def.clone() }
}

fn frame_json(f: &solidcraft_doc::manufacture::model::Frame) -> Value {
    json!({"origin": f.origin, "x_axis": f.x_axis, "z_axis": f.z_axis})
}

fn placement(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setup.placement";
    let r: SetupPlacementParams = crate::schema::read(CMD, p)?;
    let setup = s.doc.manufacture.setup(&r.setup).ok_or_else(|| bad(CMD, format!("no setup {:?}", r.setup)))?;
    let setup = &*super::manufacture_stock_joint::follow(s, setup);
    let stock_box = match (&setup.stock, r.stock_box) {
        (Stock::Body { .. } | Stock::FromSetup { .. }, Some([min, max])) => Some((min, max)),
        (_, Some(_)) => return Err(bad(CMD, "`stock_box` is only for a body stock or an earlier setup's result")),
        (_, None) => None,
    };
    let placed = fixture::place_setup(setup, stock_box).map_err(|e| bad(CMD, e.to_string()))?;
    let mut findings = placed.findings.clone();
    let of_pieces = |f: &&SetupFinding| super::manufacture_fixture_piece::is_of_a_change(f);
    findings.extend(setup.findings.iter().filter(of_pieces).cloned());
    if let Some(folder) = &r.folder {
        let dir = Path::new(folder);
        if !dir.is_dir() {
            return Err(bad(CMD, format!("{folder:?} is not a folder")));
        }
        for u in &setup.workholding {
            // The fixture's model, and a fitted jaw set's own file.
            let fitted = placed.fixtures.iter().find(|f| f.id == u.use_id()).and_then(|f| f.jaw_set.as_ref());
            let own = fitted.and_then(|n| u.def.jaw_sets.iter().find(|j| &j.name == n));
            let own = own.map_or([None, None], |j| [j.drawn_in(false).0, j.drawn_in(true).0.filter(|_| j.pair.is_some())]).into_iter().flatten();
            let files = std::iter::once(&u.def.model).chain(own).filter(|m| super::manufacture_new_plate::is_a_file(m));
            for m in files {
                match model_hash(dir, &m.path) {
                    Err(_)
                        if super::manufacture_fixture_files::is_gone(dir, &m.path)
                            && super::manufacture_fixture_from_file::held_text(&m.sha256).is_some() =>
                    {
                        findings.push(SetupFinding::ModelFromDesign { fixture: u.use_id().to_string(), path: m.path.clone() });
                    }
                    Err(_) => findings.push(SetupFinding::ModelMissing { fixture: u.use_id().to_string(), path: m.path.clone() }),
                    Ok(h) if h != m.sha256 => findings.push(SetupFinding::ModelChanged { fixture: u.use_id().to_string(), path: m.path.clone() }),
                    Ok(_) => {}
                }
            }
        }
    }
    let fixtures =
        placed.fixtures.iter().map(|f| json!({"id": f.id, "frame": frame_json(&f.frame), "opening": f.opening, "grip": f.grip, "jaw_set": f.jaw_set})).collect::<Vec<_>>();
    let bodies = placed
        .bodies
        .iter()
        .map(|b| match &b.model {
            None => json!({"fixture": b.fixture, "body": b.body, "frame": frame_json(&b.frame)}),
            Some(m) => json!({"fixture": b.fixture, "body": b.body, "frame": frame_json(&b.frame), "model": m.path}),
        })
        .collect::<Vec<_>>();
    let mut unchecked = Vec::new();
    if r.check_models {
        let Some(folder) = &r.folder else { return Err(bad(CMD, "`check_models` needs `folder`")) };
        let mut solids =
            super::manufacture_fixture_solids::fixture_solids(setup, Some(Path::new(folder)), stock_box, &|| false).map_err(|e| bad(CMD, e))?;
        // The file findings were added above; add only what reading the models found besides.
        let st = s.world_state()?;
        let parts = super::manufacture_soft_jaws::part_bodies(setup, &st);
        let held = super::manufacture_soft_jaws::held(setup, &st);
        let cut = super::manufacture_soft_jaws::cut_to_part(&mut solids, setup, &held, &|| false);
        findings.extend(super::manufacture_soft_jaws::overlaps(&solids, setup, &held, &cut.done).map_err(|e| bad(CMD, e))?);
        findings.extend(cut.findings);
        unchecked = solids.unchecked.iter().map(|u| json!({"fixture": u.fixture, "reason": u.reason})).collect();
        findings.extend(super::manufacture_fixture_solids::part_in_workholding(setup, &parts, stock_box, &|| false).map_err(|e| bad(CMD, e))?);
    }
    let parallels = placed.parallels.iter().map(|b| json!({"fixture": b.fixture, "min": b.min, "max": b.max})).collect::<Vec<_>>();
    let findings = findings.iter().map(|f| serde_json::to_value(f).unwrap_or(Value::Null)).collect::<Vec<_>>();
    let runs = placed.runs.iter().map(|r| json!({"fixture": r.fixture, "motion": frame_json(&r.motion)})).collect::<Vec<_>>();
    Ok(json!({"fixtures": fixtures, "bodies": bodies, "parallels": parallels, "findings": findings, "unchecked": unchecked, "runs": runs}))
}

fn model_bodies(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.model_bodies";
    let r: FixtureModelBodiesParams = crate::schema::read(CMD, p)?;
    library_path(CMD, &r.folder)?;
    if !fixture::model_path_is_valid(&r.path) {
        return Err(bad(CMD, "`path` must be relative to the library folder"));
    }
    let lower = r.path.to_ascii_lowercase();
    if !(lower.ends_with(".step") || lower.ends_with(".stp")) {
        return Err(bad(CMD, "only STEP fixture models are read so far"));
    }
    let file = Path::new(&r.folder).join(&r.path);
    let bytes = crate::slicer_icon::read_capped(&file, super::manufacture_fixture_solids::MAX_MODEL_TEXT)
        .ok_or_else(|| bad(CMD, format!("can't read {file:?} (missing, unreadable or too large)")))?;
    let imported =
        solidcraft_kernel::step_import_shared(&String::from_utf8_lossy(&bytes)).map_err(|e| bad(CMD, format!("{file:?} does not read: {e}")))?;
    let names = imported.bodies.iter().map(|b| b.name.clone()).collect::<Vec<_>>();
    Ok(json!({"bodies": names, "sha256": super::manufacture_fixture_solids::sha256_hex(&bytes)}))
}

#[cfg(test)]
#[path = "manufacture_fixtures_tests.rs"]
mod tests;
