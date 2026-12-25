//! The shop-job commands of the Manufacture workspace, the SolidCraft side of the ProShop commands
//! the shop has in Fusion (plan: `cam-plan/Plan - ProShop commands in SolidCraft (2026-12-07).md`):
//!
//! - `cam.job.work_order` answers the Work Order link the job was opened with (`--job-link`). The
//!   app opens it in the browser on a press; SolidCraft never builds a shop address.
//! - `cam.job.find_part` finds a part's folder in the jobs folder by its number, and in it the
//!   newest design, the models and the `G-Code` folder. It only lists folders and compares names
//!   (`solidcraft_cam_sheet::open`); the typed number is never joined into a path.
//! - `cam.setups.name.preview` and `cam.setups.name` name the setups from the job's ops
//!   (`<part>_OP<op>-1A`): the preview is shown for OK, and the rename takes only what it showed.
//!
//! The job itself is `Session::cam_job` (`cam.job`, `cam.job.set`); none of this is saved in the
//! design.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use serde_json::Value;
use solidcraft_cam_sheet::open::{self as job_open, FolderMatch, PartFolder, SetupNow};
use solidcraft_doc::manufacture::{self as mfg, Manufacture};

use super::CommandSpec;
use crate::params::bad;
use crate::schema::manufacture_job::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const WORK_ORDER: TypedContract<NoParams> = TypedContract::new();
const FIND_PART: TypedContract<FindPartParams> = TypedContract::new();
const NAMES_PREVIEW: TypedContract<NoParams> = TypedContract::new();
const NAMES: TypedContract<SetupNamesParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.job.work_order", "Open Work Order", crate::checked!("cam.job.work_order", work_order))
        .icon("open")
        .contract(&WORK_ORDER)
        .output(output_schema_for::<WorkOrderLink>)
        .enabled(job_linked)
        .noundo()
        .read_only()
        .doc_only()
        .params("→ url: the Work Order page the job was opened with (--job-link); host"),
    CommandSpec::new("cam.job.find_part", "Open Job", crate::checked!("cam.job.find_part", find_part))
        .icon("open")
        .contract(&FIND_PART)
        .output(output_schema_for::<FindPartResult>)
        .noundo()
        .read_only()
        .doc_only()
        .params("part: part number; jobs_folder: folder of customer folders of part folders; customer?: pick one of several → found: one|several|none; folders [{customer, folder, path}]; design?: newest .sc in CAM_Data {file, path, modified}; models [STEP, newest first]; sheet_folder?: its G-Code folder; warnings"),
    CommandSpec::new("cam.setups.name.preview", "Name Setups", crate::checked!("cam.setups.name.preview", names_preview))
        .icon("rename")
        .contract(&NAMES_PREVIEW)
        .output(output_schema_for::<SetupNamesResult>)
        .enabled(names_possible)
        .noundo()
        .read_only()
        .doc_only()
        .params("→ renames [{setup, from, to: <part>_OP<op>-1A, op}]; left_alone [{name, why}] (from the job's ops; nothing changes)"),
    CommandSpec::new("cam.setups.name", "Name Setups", crate::checked!("cam.setups.name", names_apply))
        .icon("rename")
        .contract(&NAMES)
        .output(output_schema_for::<SetupNamesResult>)
        .enabled(names_possible)
        .params("renames: [{setup, to, op}] as cam.setups.name.preview gave them (refused if the setups or the job changed since) → renames; left_alone"),
];

/// The most folders a jobs-folder listing reads (customers and parts together): a share holding
/// more is listed only this far, and the answer says so.
pub const MAX_LISTED: usize = 50_000;

/// The most models listed for one part.
pub const MAX_MODELS: usize = 20;

/// The part folder's design folder and program folder, matched ignoring case.
const CAM_DATA: &str = "CAM_Data";
const G_CODE: &str = "G-Code";

const NOT_LINKED: &str = "Open this part from ProShop's Open in SolidCraft to link its Work Order.";

fn job_linked(s: &Session) -> std::result::Result<(), String> {
    if s.cam_job.link.is_some() { Ok(()) } else { Err(NOT_LINKED.to_string()) }
}

fn work_order(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.job.work_order";
    crate::schema::read::<NoParams>(CMD, p)?;
    let url = s.cam_job.link.clone().ok_or_else(|| bad(CMD, NOT_LINKED))?;
    let host = s.cam_job.link_host().unwrap_or_default().to_string();
    serde_json::to_value(WorkOrderLink { url, host }).map_err(|e| bad(CMD, e.to_string()))
}

/// The entries of `dir` that are folders (names), or why it can't be read.
fn folders_in(dir: &Path) -> std::io::Result<Vec<String>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            out.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    Ok(out)
}

/// The files in `dir` whose ending is one of `exts` (lower case, without the dot), with their
/// last-changed time. A folder that can't be read has none.
fn files_in(dir: &Path, exts: &[&str]) -> Vec<FoundFile> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        if !exts.contains(&ext.as_str()) || !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let modified =
            entry.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        out.push(FoundFile { file: entry.file_name().to_string_lossy().into_owned(), path: path.to_string_lossy().into_owned(), modified });
    }
    out
}

/// The folder in `dir` named `name`, ignoring case, as it is spelled there.
fn child_named(dir: &Path, name: &str) -> Option<PathBuf> {
    folders_in(dir).ok()?.into_iter().find(|f| f.eq_ignore_ascii_case(name)).map(|f| dir.join(f))
}

/// Every part folder under the jobs folder (customer, part), at most [`MAX_LISTED`], and what
/// could not be listed.
fn part_folders(root: &Path, warnings: &mut Vec<String>) -> Vec<PartFolder> {
    let customers = match folders_in(root) {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    let mut unread = 0;
    let mut listed = customers.len();
    for customer in customers {
        if listed >= MAX_LISTED {
            warnings.push(format!("the jobs folder holds more than {MAX_LISTED} folders: only the first were looked at"));
            break;
        }
        match folders_in(&root.join(&customer)) {
            Ok(parts) => {
                listed += parts.len();
                out.extend(parts.into_iter().map(|folder| PartFolder { customer: customer.clone(), folder }));
            }
            Err(_) => unread += 1,
        }
    }
    if unread > 0 {
        warnings.push(format!("{unread} customer folders could not be read"));
    }
    out
}

fn found(root: &Path, p: &PartFolder) -> FoundFolder {
    FoundFolder {
        customer: p.customer.clone(),
        folder: p.folder.clone(),
        path: root.join(&p.customer).join(&p.folder).to_string_lossy().into_owned(),
    }
}

fn find_part(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.job.find_part";
    let r: FindPartParams = crate::schema::read(CMD, p)?;
    let root = PathBuf::from(r.jobs_folder.trim());
    if r.jobs_folder.trim().is_empty() || !root.is_absolute() {
        return Err(bad(CMD, "set the jobs folder first (the folder that holds a folder for each customer)"));
    }
    if folders_in(&root).is_err() {
        return Err(bad(CMD, format!("the jobs folder {} can't be read: check the drive is connected", root.display())));
    }
    let mut warnings = Vec::new();
    let mut listing = part_folders(&root, &mut warnings);
    if let Some(customer) = r.customer.as_deref().map(str::trim) {
        listing.retain(|f| f.customer.eq_ignore_ascii_case(customer));
        if listing.is_empty() {
            return Err(bad(CMD, format!("no customer folder {customer:?} in the jobs folder")));
        }
    }
    let matched = job_open::find_part_folder(&r.part, &listing).map_err(|e| bad(CMD, e))?;
    let mut out = FindPartResult { warnings, ..Default::default() };
    match matched {
        FolderMatch::None => out.found = "none".into(),
        FolderMatch::Several(folders) => {
            out.found = "several".into();
            out.folders = folders.iter().map(|f| found(&root, f)).collect();
        }
        FolderMatch::One(folder) => {
            out.found = "one".into();
            let part = found(&root, &folder);
            let dir = PathBuf::from(&part.path);
            let cam_data = child_named(&dir, CAM_DATA);
            if let Some(cam_data) = &cam_data {
                let designs = files_in(cam_data, &["sc"]);
                let listed: Vec<(String, u64)> = designs.iter().map(|f| (f.file.clone(), f.modified)).collect();
                if let Some((newest, _)) = job_open::newest_design(&listed) {
                    out.design = designs.iter().find(|f| &f.file == newest).cloned();
                }
            }
            let mut models = files_in(&dir, &["step", "stp"]);
            if let Some(cam_data) = &cam_data {
                models.extend(files_in(cam_data, &["step", "stp"]));
            }
            models.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.file.cmp(&b.file)));
            models.truncate(MAX_MODELS);
            out.models = models;
            out.sheet_folder = child_named(&dir, G_CODE).map(|g| g.to_string_lossy().into_owned());
            if out.sheet_folder.is_none() {
                out.warnings.push(format!("{} has no {G_CODE} folder: Post will ask where to save", part.folder));
            }
            out.folders = vec![part];
        }
    }
    serde_json::to_value(out).map_err(|e| bad(CMD, e.to_string()))
}

fn setups_now(m: &Manufacture) -> Vec<SetupNow> {
    m.setups.iter().map(|x| SetupNow { id: x.id.clone(), name: x.name.clone(), op_number: x.op_number }).collect()
}

fn proposal(s: &Session) -> SetupNamesResult {
    let names = job_open::propose_setup_names(&s.cam_job, &setups_now(&s.doc.manufacture));
    SetupNamesResult {
        renames: names.renames.into_iter().map(|r| SetupRename { setup: r.setup_id, from: r.from, to: r.to, op: r.op }).collect(),
        left_alone: names.left_alone.into_iter().map(|(name, why)| SetupLeftAlone { name, why }).collect(),
    }
}

fn names_possible(s: &Session) -> std::result::Result<(), String> {
    if s.cam_job.part_number.is_none() {
        return Err("Open this part from ProShop to name its setups from the Work Order's ops.".to_string());
    }
    let job = &s.cam_job;
    if job.machines.iter().all(|m| m.op.is_none()) && job.op_names.is_empty() && !job.ops.iter().any(|o| o.is_lettered_setup_op()) {
        return Err("The Work Order sent no ops to name the setups from.".to_string());
    }
    if s.doc.manufacture.setups.is_empty() {
        return Err("Add a setup first.".to_string());
    }
    Ok(())
}

fn names_preview(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setups.name.preview";
    crate::schema::read::<NoParams>(CMD, p)?;
    names_possible(s).map_err(|e| bad(CMD, e))?;
    serde_json::to_value(proposal(s)).map_err(|e| bad(CMD, e.to_string()))
}

fn names_apply(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setups.name";
    let r: SetupNamesParams = crate::schema::read(CMD, p)?;
    names_possible(s).map_err(|e| bad(CMD, e))?;
    if r.renames.is_empty() {
        return Err(bad(CMD, "nothing to rename: give the renames cam.setups.name.preview showed"));
    }
    let now = proposal(s);
    for given in &r.renames {
        if !now.renames.iter().any(|x| x.setup == given.setup && x.to == given.to && x.op == given.op) {
            return Err(bad(CMD, "the setups or the job changed since the names were shown: look at them again"));
        }
        if !mfg::name_is_valid(&given.to) {
            return Err(bad(CMD, format!("{:?} can't be a setup name", given.to)));
        }
    }
    let m = Arc::make_mut(&mut s.doc_mut().manufacture);
    for given in &r.renames {
        if let Some(setup) = m.setups.iter_mut().find(|x| x.id == given.setup) {
            setup.name = given.to.clone();
            setup.op_number = Some(given.op);
        }
    }
    let done: Vec<SetupRename> = now.renames.into_iter().filter(|x| r.renames.iter().any(|g| g.setup == x.setup)).collect();
    serde_json::to_value(SetupNamesResult { renames: done, left_alone: now.left_alone }).map_err(|e| bad(CMD, e.to_string()))
}

#[cfg(test)]
#[path = "manufacture_job_tests.rs"]
mod tests;
