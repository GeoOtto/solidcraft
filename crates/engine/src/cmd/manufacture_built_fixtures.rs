//! Fixtures built from fixtures, in the shop's library folder: list them, save one from what
//! stands in a setup, and give one's pieces back for a setup's workholding (George, 2026-12-22:
//! "so fixtures can be made with other fixtures"). The recipe itself is
//! [`solidcraft_cam_fixture::built`]; these commands read and write its files, one per built
//! fixture (`built/<id>.json`), and never change the design.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use solidcraft_cam_fixture::built::{self, BuiltFixture};
use solidcraft_cam_fixture::{answers, number, saved};
use solidcraft_doc::manufacture::model::Stock;

use super::CommandSpec;
use super::manufacture_fixture_edit::{BACKUPS_FOLDER, DISK, Disk, remove_stale_temps, temp_beside, utc_stamp};
use super::manufacture_fixture_solids::sha256_hex;
use super::manufacture_fixtures::{library_path, read_library};
use crate::params::bad;
use crate::schema::manufacture_fixtures::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

/// The most files read from the folder: more than any shop's, so a wrong folder ends.
const MAX_FILES: usize = 2000;

/// Whether the ProShop side reads records of built fixtures yet (GeoOtto/proshop-project#45).
/// Until it does none is written, and the form does not offer it.
pub const PROSHOP_READS_BUILT: bool = false;

const LIST: TypedContract<FixtureLibraryParams> = TypedContract::new();
const SAVE: TypedContract<BuiltFixtureSaveParams> = TypedContract::new();
const EXPAND: TypedContract<BuiltFixtureExpandParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.fixtures.built", "Saved Fixtures", crate::checked!("cam.fixtures.built", list))
        .icon("library")
        .contract(&LIST)
        .output(output_schema_for::<BuiltFixtureList>)
        .noundo()
        .read_only()
        .doc_only()
        .params("folder → fixtures: the ones built from other fixtures, hashes, problems"),
    CommandSpec::new("cam.fixtures.built.save", "Save As One Fixture", crate::checked!("cam.fixtures.built.save", save))
        .icon("save")
        .contract(&SAVE)
        .output(output_schema_for::<BuiltFixtureSaved>)
        .noundo()
        .doc_only()
        .params("folder; setup: its id, or cam.setup.create/update parameters; uses: ids; name; id? + was? to replace one; proshop?; number?: {ask: new} | {ask: existing, fixture_number} → id, fixture, sha256, replaced, asked"),
    CommandSpec::new("cam.fixtures.built.numbers", "ProShop Numbers Of Saved Fixtures", crate::checked!("cam.fixtures.built.numbers", numbers))
        .icon("library")
        .contract(&LIST)
        .output(output_schema_for::<BuiltFixtureNumbers>)
        .noundo()
        .doc_only()
        .params("folder → fixtures: [{id, name, number?, proshop?, waits, problem?}] that have a number or asked for one (an answered one is kept in its file), problems"),
    CommandSpec::new("cam.fixtures.built.expand", "Pieces Of A Saved Fixture", crate::checked!("cam.fixtures.built.expand", expand))
        .icon("library")
        .contract(&EXPAND)
        .output(output_schema_for::<BuiltFixturePieces>)
        .noundo()
        .read_only()
        .doc_only()
        .params("folder; id; group: its name in the setup → uses, notes"),
];

/// A file that could not be read, and why.
struct Problem {
    file: String,
    message: String,
}

/// The built fixtures of a library folder, by name, each with its file's hash.
#[derive(Default)]
struct Shelf {
    fixtures: Vec<BuiltFixture>,
    hashes: Vec<String>,
    problems: Vec<Problem>,
}

fn file_of(folder: &str, id: &str) -> PathBuf {
    Path::new(folder).join(built::FOLDER).join(format!("{id}.json"))
}

/// The file's bytes; `None` when there is none.
fn bytes_of(cmd: &str, file: &Path) -> Result<Option<Vec<u8>>> {
    if !file.exists() {
        return Ok(None);
    }
    crate::slicer_icon::read_capped(file, built::MAX_FILE_BYTES as u64).map(Some).ok_or_else(|| bad(cmd, format!("can't read {file:?}")))
}

fn shelf(cmd: &str, folder: &str) -> Result<Shelf> {
    library_path(cmd, folder)?;
    let dir = Path::new(folder).join(built::FOLDER);
    let mut out = Shelf::default();
    if !dir.is_dir() {
        return Ok(out);
    }
    let entries = std::fs::read_dir(&dir).map_err(|e| bad(cmd, format!("can't read {dir:?}: {e}")))?;
    let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    files.sort();
    if files.len() > MAX_FILES {
        return Err(bad(cmd, format!("{dir:?} holds more than {MAX_FILES} files")));
    }
    let mut found = Vec::new();
    for file in files {
        let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let read = crate::slicer_icon::read_capped(&file, built::MAX_FILE_BYTES as u64)
            .ok_or_else(|| "it can't be read, or is too large".to_string())
            .and_then(|bytes| built::read(&bytes).map(|b| (b, sha256_hex(&bytes))));
        match read {
            Ok((b, _)) if b.id != stem => out.problems.push(Problem { file: stem, message: format!("it holds `{}`, not what its name says", b.id) }),
            Ok(both) => found.push(both),
            Err(message) => out.problems.push(Problem { file: stem, message }),
        }
    }
    found.sort_by_cached_key(|(b, _)| (b.name.to_lowercase(), b.id.clone()));
    (out.fixtures, out.hashes) = found.into_iter().unzip();
    Ok(out)
}

fn list(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.built";
    let r: FixtureLibraryParams = crate::schema::read(CMD, p)?;
    let shelf = shelf(CMD, &r.folder)?;
    let problems: Vec<Value> = shelf.problems.iter().map(|p| json!({"file": p.file, "message": p.message})).collect();
    Ok(json!({"fixtures": shelf.fixtures, "hashes": shelf.hashes, "problems": problems}))
}

fn save(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.built.save";
    let r: BuiltFixtureSaveParams = crate::schema::read(CMD, p)?;
    save_built(s, r, PROSHOP_READS_BUILT)
}

/// The time now as the records write it.
fn time_now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let stamp = utc_stamp(secs);
    let (day, time) = stamp.split_once(' ').unwrap_or((&stamp, "000000"));
    let part = |k: usize| time.get(k..k + 2).unwrap_or("00");
    format!("{day}T{}:{}:{}Z", part(0), part(2), part(4))
}

/// `reads`: whether ProShop can be asked for a built fixture's number.
fn save_built(s: &Session, r: BuiltFixtureSaveParams, reads: bool) -> Result<Value> {
    const CMD: &str = "cam.fixtures.built.save";
    let wanted = r.number.map(|n| match n {
        BuiltFixtureNumber::New => number::Wanted::New,
        BuiltFixtureNumber::Existing { fixture_number } => number::Wanted::Existing(fixture_number),
    });
    if wanted.is_some() && !reads {
        return Err(bad(CMD, "`number`: ProShop can't be asked for a built fixture's number yet"));
    }
    if matches!(&wanted, Some(number::Wanted::Existing(n)) if n.trim().is_empty()) {
        return Err(bad(CMD, "`number`: type the fixture number ProShop has"));
    }
    let setup = match r.setup.as_str() {
        Some(id) => {
            let found = s.doc.manufacture.setups.iter().find(|x| x.id == id);
            let found = found.ok_or_else(|| bad(CMD, format!("no setup {id:?}")))?;
            super::manufacture_stock_joint::follow(s, found).into_owned()
        }
        None => super::manufacture::setup_preview(s, &r.setup)?,
    };
    let stock_box = match &setup.stock {
        Stock::Body { .. } | Stock::FromSetup { .. } => super::manufacture::held_box(CMD, s, &setup).ok(),
        _ => None,
    };
    let placement = solidcraft_cam_fixture::place(&setup.workholding, &setup.stock, stock_box).map_err(|e| bad(CMD, e.to_string()))?;
    let library = read_library(CMD, &r.folder, true)?.imported.library;
    let mut shelf = shelf(CMD, &r.folder)?;
    let id = r.id.unwrap_or_else(|| built::plain_id(&r.name));
    let uses: Vec<&str> = r.uses.iter().map(String::as_str).collect();
    let mut made = built::from_uses((&id, r.name.trim(), r.proshop.as_deref()), &uses, &setup.workholding, &placement, &shelf.fixtures, &library)
        .map_err(|e| bad(CMD, e))?;

    let file = file_of(&r.folder, &id);
    let before = bytes_of(CMD, &file)?;
    match (&before, &r.was) {
        (None, None) => {}
        (Some(_), None) => {
            return Err(bad(CMD, format!("the library already has a built fixture {id:?}: replace it, or give this one another name")));
        }
        (None, Some(_)) => return Err(bad(CMD, format!("built fixture {id:?} was removed by someone else meanwhile"))),
        (Some(now), Some(was)) if &sha256_hex(now) == was => {}
        (Some(_), Some(_)) => return Err(bad(CMD, format!("built fixture {id:?} was changed by someone else meanwhile"))),
    }
    // Refused here rather than found out on the next pick: one inside itself, or a piece that is
    // no library fixture.
    let now = time_now();
    number::carry(&mut made, shelf.fixtures.iter().find(|b| b.id == id), wanted.as_ref(), &now).map_err(|e| bad(CMD, e))?;
    shelf.fixtures.retain(|b| b.id != id);
    shelf.fixtures.push(made.clone());
    let back = built::expand(&id, &shelf.fixtures, &library, "check").map_err(|e| bad(CMD, e))?;
    if !back.notes.is_empty() {
        return Err(bad(CMD, format!("it can't be saved whole: {}", back.notes.join("; ").replace("`check/", "`"))));
    }
    let text = built::write(&made).map_err(|e| bad(CMD, e))?;
    write_file(CMD, &file, before.as_deref(), &text, &DISK)?;
    let sha256 = sha256_hex(text.as_bytes());
    let replaced = before.is_some();
    let record = number::record(&made, &shelf.fixtures, &library, sha256.clone(), replaced, &now).filter(|_| reads);
    let asked = record.map(|r2| saved::write(Path::new(&r.folder), &r2));
    let mut out = json!({"id": id, "fixture": made, "sha256": sha256, "replaced": replaced, "asked": matches!(asked, Some(Ok(_)))});
    if let Some(Err(why)) = asked {
        out["ask_problem"] = json!(why);
    }
    Ok(out)
}

/// Reads ProShop's answers, and keeps each number and link in its fixture's file.
fn numbers(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.built.numbers";
    let r: FixtureLibraryParams = crate::schema::read(CMD, p)?;
    numbers_in(&r.folder)
}

/// [`numbers`] for the library `folder`: files only, so a window can run it beside its thread.
///
/// # Errors
/// The folder can't be read.
pub fn numbers_in(folder: &str) -> Result<Value> {
    const CMD: &str = "cam.fixtures.built.numbers";
    let shelf = shelf(CMD, folder)?;
    let asking: Vec<BuiltFixture> = shelf.fixtures.into_iter().filter(|b| b.asked.is_some() || b.number.is_some()).collect();
    // Thousands of small files at worst: only read while one waits.
    let waits = asking.iter().any(|b| b.asked.is_some());
    let (answers, mut problems) = if waits { answers::read(Path::new(folder)) } else { Default::default() };
    let mut fixtures = Vec::new();
    for b in asking {
        let found = number::answer(&b, &answers);
        let mut kept = b.clone();
        if found.is_some_and(|a| number::take(&mut kept, a))
            && let Err(why) = keep_number(CMD, folder, &b, &kept)
        {
            problems.push(format!("{}: {why}", kept.name));
        }
        let mut line = json!({"id": kept.id, "name": kept.name, "waits": kept.asked.is_some()});
        for (key, value) in [("number", &kept.number), ("proshop", &kept.proshop), ("problem", &found.and_then(|a| a.problem.clone()))] {
            if let Some(v) = value {
                line[key] = json!(v);
            }
        }
        fixtures.push(line);
    }
    Ok(json!({"fixtures": fixtures, "problems": problems}))
}

/// Puts the number and link of `kept` in its file, unless what it asks changed since it was read
/// as `was`.
fn keep_number(cmd: &str, folder: &str, was: &BuiltFixture, kept: &BuiltFixture) -> Result<()> {
    let file = file_of(folder, &kept.id);
    let Some(before) = bytes_of(cmd, &file)? else { return Ok(()) };
    let mut now = built::read(&before).map_err(|e| bad(cmd, e))?;
    if now.asked != was.asked || now.proshop != was.proshop {
        return Ok(());
    }
    (now.number, now.proshop, now.asked) = (kept.number.clone(), kept.proshop.clone(), None);
    let text = built::write(&now).map_err(|e| bad(cmd, e))?;
    write_file(cmd, &file, Some(&before), &text, &DISK)
}

/// Writes one built fixture's file: to a temp file of its own, a last look that the file is still
/// `before`, the old one kept in the library's backups under the time, then the temp moved over
/// it. Where the move is refused (some WebDAV mounts), the text is written in place and read back.
fn write_file(cmd: &str, file: &Path, before: Option<&[u8]>, text: &str, disk: &Disk<'_>) -> Result<()> {
    use std::io::Write as _;
    let Some(dir) = file.parent() else { return Err(bad(cmd, "no folder to save in")) };
    std::fs::create_dir_all(dir).map_err(|e| bad(cmd, format!("can't make {dir:?}: {e}")))?;
    remove_stale_temps(file, "saving");
    let tmp = temp_beside(file, "saving");
    let gone = |e: String| {
        let _ = std::fs::remove_file(&tmp);
        bad(cmd, e)
    };
    std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()))
        .map_err(|e| gone(format!("can't save {file:?}: {e}")))?;
    let now = match bytes_of(cmd, file) {
        Ok(now) => now,
        Err(e) => return Err(gone(e.to_string())),
    };
    if now.as_deref() != before {
        return Err(gone(format!("{file:?} was saved by someone else just now: try again")));
    }
    if let (Some(old), Some(library)) = (before, dir.parent()) {
        let backups = library.join(BACKUPS_FOLDER);
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let kept = backups.join(format!("built {stem} {}.json", utc_stamp(secs)));
        std::fs::create_dir_all(&backups)
            .and_then(|()| std::fs::write(&kept, old))
            .map_err(|e| gone(format!("can't keep the old one as {kept:?}: {e}")))?;
    }
    if (disk.rename)(&tmp, file).is_ok() {
        return Ok(());
    }
    let _ = std::fs::remove_file(&tmp);
    (disk.write)(file, text.as_bytes()).map_err(|e| bad(cmd, format!("can't save {file:?}: {e}")))?;
    match bytes_of(cmd, file)? {
        Some(now) if now == text.as_bytes() => Ok(()),
        _ => Err(bad(cmd, format!("{file:?} did not read back as saved"))),
    }
}

/// The pieces of built fixture `id` of the library `folder`, as [`built::expand`] gives them:
/// files only, so a picture of it can be drawn beside the window's thread.
pub(super) fn pieces(folder: &str, id: &str) -> Result<Vec<solidcraft_doc::manufacture::model::FixtureUse>> {
    const CMD: &str = "cam.fixtures.built.expand";
    let library = read_library(CMD, folder, true)?.imported.library;
    Ok(built::expand(id, &shelf(CMD, folder)?.fixtures, &library, "picture").map_err(|e| bad(CMD, e))?.uses)
}

fn expand(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.built.expand";
    let r: BuiltFixtureExpandParams = crate::schema::read(CMD, p)?;
    if !built::id_is_valid(&r.group) {
        return Err(bad(CMD, "`group` must be lower-case letters, digits and dashes, 64 at most"));
    }
    let library = read_library(CMD, &r.folder, true)?.imported.library;
    let found = built::expand(&r.id, &shelf(CMD, &r.folder)?.fixtures, &library, &r.group).map_err(|e| bad(CMD, e))?;
    let mut notes = found.notes;
    for u in found.uses.iter().filter(|u| u.config.cut.is_some()) {
        notes.push(format!("{}: its soft jaws are cut to this job's part", u.def.name));
    }
    Ok(json!({"uses": found.uses, "notes": notes}))
}

#[cfg(test)]
#[path = "manufacture_built_fixtures_tests.rs"]
mod tests;
