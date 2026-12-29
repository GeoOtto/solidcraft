//! Saving a design opened from ProShop (George, 2026-12-22: "i want files to automatically save
//! into the correct folder when opened from proshop. so i dont have to try and navigate to the
//! nested cloud folder"). ProShop's Open in SolidCraft passes the part's `G-Code` folder as the
//! job's sheet folder; the part's designs go in `CAM_Data` beside it (proshop-project issue #8).

use std::path::{Path, PathBuf};

use serde_json::json;
use solidcraft_engine::Session;

use crate::SolveApp;

/// The part's `CAM_Data` folder and the design's name there, when the design was opened for a
/// ProShop job whose part folder is there.
fn job_folder(session: &Session) -> Option<(PathBuf, String)> {
    if cfg!(target_arch = "wasm32") {
        return None;
    }
    let (folder, name) = session.cam_job.design_save()?;
    let folder = PathBuf::from(folder);
    folder.parent().is_some_and(Path::is_dir).then_some((folder, name))
}

/// Save for a design with no file yet: opened from ProShop, it is written straight into the part's
/// `CAM_Data` folder as `<part>_Rev_<rev>.sc` (`<part>.sc` when the job has no revision), with no
/// dialog, and the status line says where. False, with nothing done, when it wasn't opened from
/// ProShop or a design of that name is already there (never written over: Save As then asks,
/// opening in that folder).
pub(crate) fn save_into_part_folder(app: &mut SolveApp) -> bool {
    let Some((folder, name)) = job_folder(&app.session) else { return false };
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

/// Whether saving `session` would write over the design of another revision of its job's part:
/// opened for a job at `C`, `<part>_Rev_B.sc` stays as it is. Save then asks; Save All leaves it out.
pub(crate) fn is_another_revs(session: &Session) -> bool {
    let stem = session.path.as_deref().and_then(|p| Path::new(p).file_stem());
    stem.is_some_and(|s| session.cam_job.is_another_rev(&s.to_string_lossy())) && job_folder(session).is_some()
}

/// The most second files looked for before the plain name is offered after all.
const MOST_SECONDS: usize = 99;

/// The name Save As offers: inside the part's `CAM_Data` folder (made when missing) when the design
/// was opened from ProShop, so the dialog opens there; else `name` as it is. A design with no file
/// yet, or whose file is the part's with no revision or another one, is offered the part with its
/// revision, `(2)` after it when that file is there already.
pub(crate) fn save_as_offer(app: &SolveApp, name: &str) -> String {
    let Some((folder, own)) = job_folder(&app.session).filter(|(folder, _)| folder.is_dir() || std::fs::create_dir_all(folder).is_ok()) else {
        return name.to_string();
    };
    let asked = Path::new(name);
    let (stem, ext) = (asked.file_stem().unwrap_or_default().to_string_lossy(), asked.extension().unwrap_or_default().to_string_lossy());
    let job = &app.session.cam_job;
    let stands_for_it = app.session.path.is_none() || (stem != own && (job.is_part_alone(&stem) || job.is_another_rev(&stem)));
    if !stands_for_it || ext.is_empty() {
        return folder.join(name).to_string_lossy().into_owned();
    }
    let named = |k: usize| folder.join(if k < 2 { format!("{own}.{ext}") } else { format!("{own} ({k}).{ext}") });
    let free = (1..=MOST_SECONDS).map(named).find(|p| matches!(p.try_exists(), Ok(false)));
    free.unwrap_or_else(|| named(1)).to_string_lossy().into_owned()
}

#[cfg(test)]
#[path = "job_save_tests.rs"]
mod tests;
