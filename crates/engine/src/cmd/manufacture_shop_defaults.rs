//! The shop's starting values for new operations (`cam.shop_defaults`, `cam.shop_defaults.save`):
//! `shop-defaults.json` in the tool library folder (`cam-library`'s format), so every programming
//! PC starts new operations the same way. Only the operation forms read it, to seed a new
//! operation with concrete numbers they then pass to `cam.operation.create`; no command that
//! makes, checks or posts a toolpath reads it (plan "Lean forms and shop defaults", Vera's rules).

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use solidcraft_cam_library::shop_defaults::{self, FILE, MAX_FILE_BYTES, ShopDefaults};

use super::CommandSpec;
use crate::params::bad;
use crate::schema::manufacture_shop_defaults::{self as schema, ShopDefaultsParams, ShopDefaultsSaveParams, ShopDefaultsSaved};
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const READ: TypedContract<ShopDefaultsParams> = TypedContract::new();
const SAVE: TypedContract<ShopDefaultsSaveParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.shop_defaults", "Shop Defaults", crate::checked!("cam.shop_defaults", read))
        .icon("list")
        .contract(&READ)
        .output(output_schema_for::<schema::ShopDefaults>)
        .noundo()
        .read_only()
        .doc_only()
        .params("folder: the tool library folder → found, defaults: {clearance_above, retract_above, ... (mm, deg, mm/min, s)}, bad: [{field, why}], newer, sha256"),
    CommandSpec::new("cam.shop_defaults.save", "Save Shop Defaults", crate::checked!("cam.shop_defaults.save", save))
        .icon("save")
        .contract(&SAVE)
        .output(output_schema_for::<ShopDefaultsSaved>)
        .noundo()
        .doc_only()
        .params("folder; defaults: every value; base: the sha256 cam.shop_defaults gave (null: no file) → sha256"),
];

fn file_path(cmd: &str, folder: &str) -> Result<PathBuf> {
    let dir = Path::new(folder);
    if folder.trim().is_empty() || !dir.is_dir() {
        return Err(bad(cmd, format!("{folder:?} is not a folder")));
    }
    Ok(dir.join(FILE))
}

/// The file's bytes now; `None` when there is no file.
fn bytes_now(cmd: &str, path: &Path) -> Result<Option<Vec<u8>>> {
    if !path.exists() {
        return Ok(None);
    }
    crate::slicer_icon::read_capped(path, MAX_FILE_BYTES as u64)
        .map(Some)
        .ok_or_else(|| bad(cmd, format!("can't read {path:?} (unreadable or over {} KB)", MAX_FILE_BYTES >> 10)))
}

fn sha(bytes: &[u8]) -> String {
    super::manufacture_fixture_solids::sha256_hex(bytes)
}

fn read(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.shop_defaults";
    let r: ShopDefaultsParams = crate::schema::read(CMD, p)?;
    let path = file_path(CMD, &r.folder)?;
    let Some(bytes) = bytes_now(CMD, &path)? else {
        let d = serde_json::to_value(ShopDefaults::default()).map_err(|e| bad(CMD, e.to_string()))?;
        return Ok(json!({"found": false, "defaults": d, "bad": [], "newer": false, "sha256": null}));
    };
    let read = match shop_defaults::read(&bytes) {
        Ok(read) => read,
        // A broken file (not JSON, not this format) reads as the built-ins, said, with its hash:
        // saving then writes a good file over it (Verify Vera, on #416). A newer build's file
        // reads as `newer` above and is never written over.
        Err(why) => {
            let d = serde_json::to_value(ShopDefaults::default()).map_err(|e| bad(CMD, e.to_string()))?;
            return Ok(json!({"found": true, "defaults": d, "bad": [{"field": "file", "why": why}], "newer": false, "sha256": sha(&bytes)}));
        }
    };
    let d = serde_json::to_value(&read.defaults).map_err(|e| bad(CMD, e.to_string()))?;
    let bad_values: Vec<Value> = read.bad.iter().map(|b| json!({"field": b.field, "why": b.why})).collect();
    Ok(json!({"found": true, "defaults": d, "bad": bad_values, "newer": read.newer, "sha256": sha(&bytes)}))
}

/// Write the file, refusing a value outside its limits, a file a newer build wrote, and a file
/// that changed since it was read (another PC saved meanwhile: read it again and redo the change).
fn save(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.shop_defaults.save";
    let r: ShopDefaultsSaveParams = crate::schema::read(CMD, p)?;
    let d: ShopDefaults = serde_json::from_value(r.defaults).map_err(|e| bad(CMD, format!("defaults: {e}")))?;
    shop_defaults::write(&d).map_err(|e| bad(CMD, e))?;
    let path = file_path(CMD, &r.folder)?;
    let changed = |now: &Option<Vec<u8>>| now.as_deref().map(sha) != r.base;
    let now = bytes_now(CMD, &path)?;
    if changed(&now) {
        return Err(bad(CMD, format!("{FILE} was changed by someone else since it was read; nothing was written, read it again")));
    }
    if let Some(bytes) = &now
        && shop_defaults::read(bytes).is_ok_and(|r| r.newer)
    {
        return Err(bad(CMD, format!("{FILE} was saved by a newer SolidCraft; saving here would drop what it added")));
    }
    // Values a later build added to the same format are kept, never dropped for the whole shop.
    let text = shop_defaults::write_keeping(&d, now.as_deref()).map_err(|e| bad(CMD, e))?;
    let tmp = path.with_extension("json.saving");
    let written = std::fs::File::create(&tmp).and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(bad(CMD, format!("can't save {path:?}: {e}")));
    }
    // Checked again just before the rename: a save from another PC in between is never overwritten.
    match bytes_now(CMD, &path) {
        Ok(again) if !changed(&again) => {}
        Ok(_) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(bad(CMD, format!("{FILE} was changed by someone else while this was saved; nothing was written, try again")));
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    }
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(bad(CMD, format!("can't save {path:?}: {e}")));
    }
    Ok(json!({"sha256": sha(text.as_bytes())}))
}

#[cfg(test)]
#[path = "manufacture_shop_defaults_tests.rs"]
mod tests;
