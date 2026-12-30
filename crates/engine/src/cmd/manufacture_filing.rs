//! Writing posted programs into a part's `OP<n>` folder by the shop's replace-and-archive rule
//! (`solidcraft_cam_sheet::filing`, the rule ProShop's own G-code filer uses): a program already
//! there under the same name and different is moved to the part's `Archive G-code` folder, never
//! written over. Names no longer carry the Work Order, so the next job of a part meets the last
//! one's program.

use std::path::Path;

use chrono::{Datelike, Timelike};
use solidcraft_cam_sheet::SHEET_FILE_SUFFIX;
use solidcraft_cam_sheet::filing::{ARCHIVE_FOLDER, FileStep, Stamp, archive_name, filing_plan, find_archive_folder};
use solidcraft_cam_sheet::naming::SHEET_SUBFOLDER;

use crate::Result;

/// The names in `folder`; none when it isn't there yet.
pub(super) fn listing(folder: &Path) -> Result<Vec<String>> {
    match std::fs::read_dir(folder) {
        Ok(entries) => entries
            .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect::<std::io::Result<_>>()
            .map_err(|e| super::manufacture_output::io_error(folder, e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(super::manufacture_output::io_error(folder, e)),
    }
}

/// The folder that holds the archive for programs in `folder`: the part's, which the `OP<n>`
/// folders are in, and for any other folder that one itself.
fn archive_beside(folder: &Path) -> &Path {
    let name = folder.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let of_an_op = name.strip_prefix("op").is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()))
        || name.eq_ignore_ascii_case(super::manufacture_output::NO_OP_FOLDER);
    folder.parent().filter(|_| of_an_op).unwrap_or(folder)
}

/// The time on this computer's clock, which a replaced file's archive name carries.
fn now() -> Stamp {
    let t = chrono::Local::now();
    Stamp { year: u32::try_from(t.year()).unwrap_or(0), month: t.month(), day: t.day(), hour: t.hour(), minute: t.minute() }
}

/// Files `programs` (name and text) in `op_folder`, the `OP<op>` folder of the job's sheet folder
/// (an archived name says OP0 for a setup with no op number), both of which are there. Returns a line for each program moved to the archive. A failure leaves
/// the program that was there in its place.
pub(super) fn file_programs(op: Option<u32>, op_folder: &Path, programs: &[(String, &str)]) -> Result<Vec<String>> {
    let op = op.unwrap_or(0).to_string();
    let sheet_folder = archive_beside(op_folder);
    let gcode = listing(sheet_folder)?;
    let op_listing = listing(op_folder)?;
    let archive = solidcraft_cam_sheet::filing::find_archive_folder(&gcode).map_or_else(|| Ok(Vec::new()), |a| listing(&sheet_folder.join(a)))?;
    let when = now();
    let names: Vec<String> = programs.iter().map(|(n, _)| n.clone()).collect();
    let plan = filing_plan(&op, &names, &op_listing, &gcode, &archive, when);
    let archive_folder = sheet_folder.join(&plan.archive_folder);
    let mut notes = plan.warnings;
    for step in plan.steps {
        let (FileStep::New { file } | FileStep::Replace { file, .. }) = &step;
        let Some((_, text)) = programs.iter().find(|(n, _)| n.eq_ignore_ascii_case(file)) else { continue };
        let text = super::manufacture_output::program_file(text);
        let path = op_folder.join(file);
        match &step {
            FileStep::New { .. } => super::manufacture_output::write_file(&path, text.as_bytes())?,
            // The same program again changes nothing.
            FileStep::Replace { .. } if std::fs::read(&path).is_ok_and(|old| old == text.as_bytes()) => {}
            FileStep::Replace { staged, .. } => {
                // Named from the archive as it is now: another PC may have archived this same
                // program since the plan was made, and a rename would write over it.
                let to = archive_folder.join(archive_name(&op, file, when, &listing(&archive_folder)?));
                replace(&path, &op_folder.join(staged), &to, &text)?;
                notes.push(format!("the {file} that was there is now {}", to.display()));
                notes.extend(archive_sheet(op_folder, file, &to));
            }
        }
    }
    Ok(notes)
}

/// The names in the archive beside `op_folder`; none when there is no archive yet.
pub(super) fn archived_names(op_folder: &Path) -> Result<Vec<String>> {
    let sheet_folder = archive_beside(op_folder);
    find_archive_folder(&listing(sheet_folder)?).map_or_else(|| Ok(Vec::new()), |a| listing(&sheet_folder.join(a)))
}

/// Moves `files` of the `OP<op>` folder to the archive, each with its setup sheet: the tries of a
/// program now proven, the try before this one, the revision before. Run once the new program is
/// written; a file that can't be moved stays, and the line for it says so. Returns those lines.
pub(super) fn archive_programs(op: Option<u32>, op_folder: &Path, files: &[String]) -> Vec<String> {
    let op = op.unwrap_or(0).to_string();
    let sheet_folder = archive_beside(op_folder);
    let mut notes = Vec::new();
    for file in files {
        let moved = (|| {
            let archive = sheet_folder.join(find_archive_folder(&listing(sheet_folder)?).unwrap_or_else(|| ARCHIVE_FOLDER.into()));
            let failed = |e: std::io::Error| super::manufacture_output::io_error(&op_folder.join(file), e);
            std::fs::create_dir_all(&archive).map_err(failed)?;
            let to = archive.join(archive_name(&op, file, now(), &listing(&archive)?));
            std::fs::rename(op_folder.join(file), &to).map_err(failed)?;
            Ok::<_, crate::EngineError>(to)
        })();
        match moved {
            Ok(to) => {
                notes.push(format!("{file} is now in the archive"));
                notes.extend(archive_sheet(op_folder, file, &to));
            }
            Err(e) => notes.push(format!("{file} could not be moved to the archive, so it is still in the folder: {e}")),
        }
    }
    notes
}

/// Copies `file`, a program in a machine's folder that is about to be written over, into the archive
/// beside the part's `op_folder`. Returns where it is kept.
pub(super) fn copy_to_archive(op: Option<u32>, op_folder: &Path, file: &Path) -> Result<std::path::PathBuf> {
    let sheet_folder = archive_beside(op_folder);
    let archive = sheet_folder.join(find_archive_folder(&listing(sheet_folder)?).unwrap_or_else(|| ARCHIVE_FOLDER.into()));
    let failed = |e: std::io::Error| super::manufacture_output::io_error(&archive, e);
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    std::fs::create_dir_all(&archive).map_err(failed)?;
    let to = archive.join(archive_name(&op.unwrap_or(0).to_string(), &name, now(), &listing(&archive)?));
    let old = std::fs::read(file).map_err(|e| super::manufacture_output::io_error(file, e))?;
    super::manufacture_output::write_file(&to, &old)?;
    Ok(to)
}

/// The setup sheet of `program` and its pictures, moved into a folder of their own beside the
/// archived program `archived`, under their own names, which the sheet gives its pictures by.
/// Returns a line for each that could not be moved.
fn archive_sheet(op_folder: &Path, program: &str, archived: &Path) -> Vec<String> {
    let from = op_folder.join(SHEET_SUBFOLDER);
    let stem = Path::new(program).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    let (sheet, picture) = (format!("{stem}{SHEET_FILE_SUFFIX}"), format!("{stem} "));
    let is_its = |name: &String| {
        let name = name.to_lowercase();
        name == sheet || (name.starts_with(&picture) && name.ends_with(".png"))
    };
    let its: Vec<String> = match listing(&from) {
        Ok(names) => names.into_iter().filter(is_its).collect(),
        Err(e) => return vec![format!("the setup sheet of {program} could not be archived: {e}")],
    };
    if its.is_empty() {
        return Vec::new();
    }
    let mut to = archived.as_os_str().to_os_string();
    to.push(" setup sheet");
    let to = std::path::PathBuf::from(to);
    if let Err(e) = std::fs::create_dir_all(&to) {
        return vec![format!("the setup sheet of {program} could not be archived: {e}")];
    }
    its.iter()
        .filter_map(|name| std::fs::rename(from.join(name), to.join(name)).err().map(|e| format!("{name} could not be archived: {e}")))
        .collect()
}

/// The new text beside the old file first, then the old one to the archive, then the new one in its
/// place. When a move fails the old file is put back; should that fail too, the error says where
/// both files are.
fn replace(path: &Path, staged: &Path, archived: &Path, text: &str) -> Result<()> {
    let failed = |at: &Path, e: &dyn std::fmt::Display| super::manufacture_output::io_error(at, e);
    for (at, checked) in
        [(path, solidcraft_io::vfs::check_write(&path.to_string_lossy())), (archived, solidcraft_io::vfs::check_new(&archived.to_string_lossy()))]
    {
        checked.map_err(|e| failed(at, &e))?;
    }
    super::manufacture_output::write_file(staged, text.as_bytes())?;
    let moved = archived.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::rename(path, archived));
    if let Err(e) = moved {
        let _ = std::fs::remove_file(staged);
        return Err(failed(archived, &e));
    }
    std::fs::rename(staged, path).map_err(|e| {
        if std::fs::rename(archived, path).is_ok() {
            let _ = std::fs::remove_file(staged);
            return failed(path, &e);
        }
        failed(path, &format!("{e}. The program that was there is {}, and the new one is {}", archived.display(), staged.display()))
    })
}

#[cfg(test)]
#[path = "manufacture_filing_tests.rs"]
mod tests;
