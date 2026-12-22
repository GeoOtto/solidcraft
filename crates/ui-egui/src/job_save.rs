//! Saving a design opened from ProShop (George, 2026-12-22: "i want files to automatically save
//! into the correct folder when opened from proshop. so i dont have to try and navigate to the
//! nested cloud folder"). ProShop's Open in SolidCraft passes the part's `G-Code` folder as the
//! job's sheet folder; the part's designs go in `CAM_Data` beside it (proshop-project issue #8).

use std::path::{Path, PathBuf};

use serde_json::json;

use crate::SolveApp;

/// The part's `CAM_Data` folder and the design's name there, when the design was opened for a
/// ProShop job whose part folder is there.
fn job_folder(app: &SolveApp) -> Option<(PathBuf, String)> {
    if cfg!(target_arch = "wasm32") {
        return None;
    }
    let (folder, name) = app.session.cam_job.design_save()?;
    let folder = PathBuf::from(folder);
    folder.parent().is_some_and(Path::is_dir).then_some((folder, name))
}

/// Save for a design with no file yet: opened from ProShop, it is written straight into the part's
/// `CAM_Data` folder as `<part>.sc`, with no dialog, and the status line says where. False, with
/// nothing done, when it wasn't opened from ProShop or a design of that name is already there
/// (never written over: Save As then asks, opening in that folder).
pub(crate) fn save_into_part_folder(app: &mut SolveApp) -> bool {
    let Some((folder, name)) = job_folder(app) else { return false };
    let file = folder.join(format!("{name}.{}", solidcraft_engine::io::DESIGN_EXT));
    // Only when the drive clearly says no such file: an error reading K: is not "not there".
    if !matches!(file.try_exists(), Ok(false)) || std::fs::create_dir_all(&folder).is_err() {
        return false;
    }
    let mut params = crate::toolbar::provenance_params(app);
    params["path"] = json!(file.to_string_lossy());
    crate::save_job::start(app, "file.save_as", params);
    true
}

/// The name Save As offers: inside the part's `CAM_Data` folder (made when missing) when the design
/// was opened from ProShop, so the dialog opens there; else `name` as it is.
pub(crate) fn save_as_offer(app: &SolveApp, name: &str) -> String {
    match job_folder(app) {
        Some((folder, _)) if folder.is_dir() || std::fs::create_dir_all(&folder).is_ok() => folder.join(name).to_string_lossy().into_owned(),
        _ => name.to_string(),
    }
}

#[cfg(test)]
#[path = "job_save_tests.rs"]
mod tests;
