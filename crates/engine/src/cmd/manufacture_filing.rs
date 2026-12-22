//! Writing posted programs into a part's `OP<n>` folder by the shop's replace-and-archive rule
//! (`solidcraft_cam_sheet::filing`, the rule ProShop's own G-code filer uses): a program already
//! there under the same name and different is moved to the part's `Archive G-code` folder, never
//! written over. Names no longer carry the Work Order, so the next job of a part meets the last
//! one's program.

use std::path::{Path, PathBuf};

use chrono::{Datelike, Timelike};
use solidcraft_cam_sheet::filing::{FileStep, Stamp, filing_plan};

use crate::Result;

/// The names in `folder`; none when it isn't there yet.
fn listing(folder: &Path) -> Result<Vec<String>> {
    match std::fs::read_dir(folder) {
        Ok(entries) => entries
            .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect::<std::io::Result<_>>()
            .map_err(|e| super::manufacture_output::io_error(folder, e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(super::manufacture_output::io_error(folder, e)),
    }
}

/// The time on this computer's clock, which a replaced file's archive name carries.
fn now() -> Stamp {
    let t = chrono::Local::now();
    Stamp { year: u32::try_from(t.year()).unwrap_or(0), month: t.month(), day: t.day(), hour: t.hour(), minute: t.minute() }
}

/// Files `programs` (name and text) in `op_folder`, the `OP<op>` folder of the job's sheet folder,
/// both of which are there. Returns a line for each program moved to the archive. A failure leaves
/// the program that was there in its place.
pub(super) fn file_programs(op: u32, op_folder: &Path, programs: &[(String, &str)]) -> Result<Vec<String>> {
    let sheet_folder = op_folder.parent().unwrap_or(op_folder);
    let gcode = listing(sheet_folder)?;
    let op_listing = listing(op_folder)?;
    let archive = solidcraft_cam_sheet::filing::find_archive_folder(&gcode).map_or_else(|| Ok(Vec::new()), |a| listing(&sheet_folder.join(a)))?;
    let names: Vec<String> = programs.iter().map(|(n, _)| n.clone()).collect();
    let plan = filing_plan(&op.to_string(), &names, &op_listing, &gcode, &archive, now());
    let archive_folder = sheet_folder.join(&plan.archive_folder);
    let mut notes = plan.warnings;
    for step in plan.steps {
        let (FileStep::New { file } | FileStep::Replace { file, .. }) = &step;
        let Some((_, text)) = programs.iter().find(|(n, _)| n.eq_ignore_ascii_case(file)) else { continue };
        let path = op_folder.join(file);
        match &step {
            FileStep::New { .. } => super::manufacture_output::write_file(&path, text.as_bytes())?,
            // The same program again changes nothing.
            FileStep::Replace { .. } if std::fs::read(&path).is_ok_and(|old| old == text.as_bytes()) => {}
            FileStep::Replace { staged, archived, .. } => {
                let to = archive_folder.join(archived);
                replace(&path, &op_folder.join(staged), &to, text)?;
                notes.push(format!("the {file} that was there is now {}", to.display()));
            }
        }
    }
    Ok(notes)
}

/// The new text beside the old file first, then the old one to the archive, then the new one in its
/// place. When a move fails the old file is put back, so the folder always holds a program.
fn replace(path: &Path, staged: &PathBuf, archived: &PathBuf, text: &str) -> Result<()> {
    let failed = |at: &Path, e: std::io::Error| super::manufacture_output::io_error(at, e);
    super::manufacture_output::write_file(staged, text.as_bytes())?;
    let moved = archived.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::rename(path, archived));
    if let Err(e) = moved {
        let _ = std::fs::remove_file(staged);
        return Err(failed(archived, e));
    }
    std::fs::rename(staged, path).map_err(|e| {
        if std::fs::rename(archived, path).is_ok() {
            let _ = std::fs::remove_file(staged);
        }
        failed(path, e)
    })
}

#[cfg(test)]
#[path = "manufacture_filing_tests.rs"]
mod tests;
