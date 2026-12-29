//! The work materials a setup can pick (`cam.materials`): the shop's own from the materials file
//! beside the tool libraries (`materials.json`, `cam-library`'s format), then the common ones that
//! file doesn't name, which need no file. Read-only; the file is hostile input, so a damaged
//! material is left out and named and the rest are listed.

use std::path::Path;

use serde_json::{Value, json};
use solidcraft_cam_library::{common, materials};

use super::CommandSpec;
use crate::params::bad;
use crate::schema::manufacture_materials::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

/// The materials file's name in its folder.
pub const MATERIALS_FILE: &str = "materials.json";

const LIST: TypedContract<CamMaterialsParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new("cam.materials", "Work Materials", crate::checked!("cam.materials", list))
    .icon("list")
    .contract(&LIST)
    .output(output_schema_for::<CamMaterials>)
    .noundo()
    .read_only()
    .doc_only()
    .params("folder?: the folder that may hold materials.json → found (that file), materials: [{id, name, group?, aliases}] (the file's by name, then the common ones it doesn't name), problems: [text]")];

fn list(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.materials";
    let r: CamMaterialsParams = crate::schema::read(CMD, p)?;
    let as_row = |m: &materials::Material| json!({ "id": m.id, "name": m.name, "group": m.group, "aliases": m.aliases });
    let built_in = || Value::from(common::common().materials.iter().map(as_row).collect::<Vec<_>>());
    if r.folder.trim().is_empty() {
        return Ok(json!({ "found": false, "materials": built_in(), "problems": [] }));
    }
    let dir = Path::new(&r.folder);
    if !dir.is_dir() {
        return Err(bad(CMD, format!("{:?} is not a folder", r.folder)));
    }
    let path = dir.join(MATERIALS_FILE);
    if !path.exists() {
        return Ok(json!({ "found": false, "materials": built_in(), "problems": [] }));
    }
    let bytes = crate::slicer_icon::read_capped(&path, materials::MAX_FILE_BYTES as u64)
        .ok_or_else(|| bad(CMD, format!("can't read {path:?} (unreadable or over {} MB)", materials::MAX_FILE_BYTES >> 20)))?;
    let read = materials::read(&bytes).map_err(|e| bad(CMD, format!("{MATERIALS_FILE}: {e}")))?;
    let mut list: Vec<&materials::Material> = read.materials.materials.iter().collect();
    list.sort_by_cached_key(|m| (materials::normalise(&m.name), m.id.clone()));
    let materials: Vec<Value> = list.into_iter().chain(common::beside(&read.materials)).map(as_row).collect();
    let problems: Vec<String> = read.problems.iter().map(ToString::to_string).collect();
    Ok(json!({ "found": true, "materials": materials, "problems": problems }))
}

#[cfg(test)]
#[path = "manufacture_materials_tests.rs"]
mod tests;
