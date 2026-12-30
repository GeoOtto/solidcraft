//! The shop-job commands of the Manufacture workspace, the SolidCraft side of the ProShop commands
//! the shop has in Fusion (plan: `cam-plan/Plan - ProShop commands in SolidCraft (2026-12-07).md`):
//!
//! - `cam.job.work_order` answers the Work Order link the job was opened with (`--job-link`), else
//!   the page of the shop's system that looks up the design's part folder and goes on to its Active
//!   Work Order (`solidcraft_cam_sheet::place`). The app opens it in the browser on a press.
//! - `cam.job.find_part` finds a part's folder in the jobs folder by its number, and in it the
//!   newest design, the models and the `G-Code` folder. It only lists folders and compares names
//!   (`solidcraft_cam_sheet::open`); the typed number is never joined into a path.
//! - `cam.setups.name.preview` and `cam.setups.name` name the setups from the job's ops
//!   (`<part>_OP<op>`), or from each setup's own op number when the job sent none, the part read
//!   from the design's folder or file: the preview is shown for OK, and the rename takes only what it showed.
//! - `cam.setups.from_job.preview` and `cam.setups.from_job` make the setups the job's ops still
//!   need, by the same names: shown first, then made in one step, each from what the one before
//!   it leaves.
//!
//! The job itself is `Session::cam_job` (`cam.job`, `cam.job.set`); none of this is saved in the
//! design.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use serde_json::Value;
use solidcraft_cam_sheet::filing::is_fixture_program;
use solidcraft_cam_sheet::open::{self as job_open, FolderMatch, PartFolder, PlannedHold, SetupNow};
use solidcraft_cam_sheet::place;
use solidcraft_doc::manufacture::{self as mfg, Manufacture};

use super::CommandSpec;
use crate::params::bad;
use crate::schema::manufacture_job::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const WORK_ORDER: TypedContract<WorkOrderParams> = TypedContract::new();
const FIND_PART: TypedContract<FindPartParams> = TypedContract::new();
const NAMES_PREVIEW: TypedContract<SetupNamesPreviewParams> = TypedContract::new();
const NAMES: TypedContract<SetupNamesParams> = TypedContract::new();
const FROM_JOB_PREVIEW: TypedContract<JobSetupsPreviewParams> = TypedContract::new();
const FROM_JOB: TypedContract<JobSetupsParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.job.work_order", "Open Work Order", crate::checked!("cam.job.work_order", work_order))
        .icon("open")
        .contract(&WORK_ORDER)
        .output(output_schema_for::<WorkOrderLink>)
        .enabled(work_order_possible)
        .noundo()
        .read_only()
        .doc_only()
        .params("site?: the shop system's https address; customers_folder? → url: the Work Order page the job was opened with (--job-link), else the site's page that looks up the design's part folder and goes to its Active Work Order; host"),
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
        .params("customers_folder? → renames [{setup, from, to: <part>_OP<op>, op}]; left_alone [{name, why}] (from the job's ops, else each setup's own op number; nothing changes)"),
    CommandSpec::new("cam.setups.name", "Name Setups", crate::checked!("cam.setups.name", names_apply))
        .icon("rename")
        .contract(&NAMES)
        .output(output_schema_for::<SetupNamesResult>)
        .enabled(names_possible)
        .params("renames: [{setup, to, op}] as cam.setups.name.preview gave them; customers_folder?: as the preview had it (refused if the setups or the job changed since) → renames; left_alone"),
    CommandSpec::new("cam.setups.from_job.preview", "Show Setups to Make", crate::checked!("cam.setups.from_job.preview", from_job_preview))
        .icon("list")
        .contract(&FROM_JOB_PREVIEW)
        .output(output_schema_for::<JobSetupsPreview>)
        .enabled(from_job_possible)
        .noundo()
        .read_only()
        .doc_only()
        .params("machine_resources?: {machine id: [work cells]} → rows [{number, op, description, resource, name, machine, same_machines, hold: lettered|before|unnamed, hold_setup, after}] (the job's ops with no setup; nothing changes); setups: ids of the part's setups there now (fixture setups left out)"),
    CommandSpec::new("cam.setups.from_job", "Make Setups from ProShop", crate::checked!("cam.setups.from_job", from_job))
        .icon("cam_setup")
        .contract(&FROM_JOB)
        .output(output_schema_for::<JobSetupsMade>)
        .enabled(from_job_possible)
        .params("setups: [{op, name, machine?}] as cam.setups.from_job.preview gave them (refused if the setups or the job changed since); first?, next?: cam.setup.create parameters for the design's first setup and for the later ones, which start from the setup before → setups: ids"),
];

/// The most folders a jobs-folder listing reads (customers and parts together): a share holding
/// more is listed only this far, and the answer says so.
pub const MAX_LISTED: usize = 50_000;

/// The most models listed for one part.
pub const MAX_MODELS: usize = 20;

/// The part folder's design folder and program folder, matched ignoring case.
const CAM_DATA: &str = "CAM_Data";
const G_CODE: &str = "G-Code";

const NOT_LINKED: &str = "Save the design in its part's folder, or open the part from ProShop, so its Work Order can be found.";
const NO_SITE: &str = "Set ProShop's address in Preferences > Manufacture: it starts with https:// and has nothing after the name.";
const NO_PART: &str = "Save the design first, so its part is known, or open it from ProShop.";

/// Whether the job came with its link, or the design lies somewhere that can name its part: which
/// folder is the customers' is only known on the press.
fn work_order_possible(s: &Session) -> std::result::Result<(), String> {
    if s.cam_job.link.is_some() || s.cam_job.sheet_folder.is_some() || s.path.is_some() { Ok(()) } else { Err(NOT_LINKED.to_string()) }
}

/// The customers folder a caller gave, or the shop's usual one.
fn customers(given: &str) -> &str {
    if given.trim().is_empty() { super::print_find::CUSTOMERS_FOLDER } else { given }
}

fn work_order(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.job.work_order";
    let r: WorkOrderParams = crate::schema::read(CMD, p)?;
    let url = match &s.cam_job.link {
        Some(link) => link.clone(),
        None => {
            let found = place::job_place(&s.cam_job, s.path.as_deref(), customers(&r.customers_folder)).ok_or_else(|| bad(CMD, NOT_LINKED))?;
            place::work_order_page(&r.site, &found).ok_or_else(|| bad(CMD, NO_SITE))?
        }
    };
    let host = solidcraft_cam_sheet::job::host_of(&url).unwrap_or_default().to_string();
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

/// The `G-Code` folder of `part` (its folder) when it has one.
pub(super) fn programs_in(part: &Path) -> Option<String> {
    let programs = part.join(G_CODE);
    programs.is_dir().then(|| programs.to_string_lossy().into_owned())
}

/// The `G-Code` folder of the part whose `CAM_Data` folder `design` lies in.
fn programs_beside(design: &str) -> Option<String> {
    let folder = Path::new(design).parent()?;
    folder.file_name().filter(|n| n.to_string_lossy().eq_ignore_ascii_case(CAM_DATA))?;
    programs_in(folder.parent()?)
}

impl Session {
    /// A design opened by itself from a part's `CAM_Data` folder posts to that part's `G-Code`
    /// folder, as one opened for its job does; saved on into another part's from `was`, to that
    /// part's. A job that was given, or a folder that was, stays.
    pub(crate) fn follow_part_folder(&mut self, was: Option<&str>) {
        let given = solidcraft_cam_sheet::JobContext { sheet_folder: None, ..self.cam_job.clone() };
        if given.is_empty() && self.cam_job.sheet_folder == was.and_then(programs_beside) {
            self.cam_job.sheet_folder = self.path.as_deref().and_then(programs_beside);
        }
    }
}

/// The setups the Work Order's ops are held against. An op programmed for two machines is one op
/// there: the version that stands first.
fn setups_now(m: &Manufacture) -> Vec<SetupNow> {
    let firsts = m.setups.iter().enumerate().filter(|(i, _)| mfg::model::copies::stands_first(&m.setups, *i));
    firsts.map(|(_, x)| x).map(|x| SetupNow { id: x.id.clone(), name: x.name.clone(), op_number: x.op_number }).collect()
}

/// The names as things are now; the part of a design opened by hand is read from where it lies.
fn proposal(s: &Session, customers_folder: &str) -> SetupNamesResult {
    let mut job = std::borrow::Cow::Borrowed(&s.cam_job);
    if job.part_number.is_none() {
        job.to_mut().part_number = place::part_name(&s.cam_job, s.path.as_deref(), customers(customers_folder));
    }
    let names = job_open::propose_setup_names(&job, &setups_now(&s.doc.manufacture));
    SetupNamesResult {
        renames: names.renames.into_iter().map(|r| SetupRename { setup: r.setup_id, from: r.from, to: r.to, op: r.op }).collect(),
        left_alone: names.left_alone.into_iter().map(|(name, why)| SetupLeftAlone { name, why }).collect(),
    }
}

fn names_possible(s: &Session) -> std::result::Result<(), String> {
    if s.cam_job.part_number.is_none() && s.cam_job.sheet_folder.is_none() && s.path.is_none() {
        return Err(NO_PART.to_string());
    }
    if s.doc.manufacture.setups.is_empty() {
        return Err("Add a setup first.".to_string());
    }
    Ok(())
}

fn names_preview(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setups.name.preview";
    let r: SetupNamesPreviewParams = crate::schema::read(CMD, p)?;
    names_possible(s).map_err(|e| bad(CMD, e))?;
    serde_json::to_value(proposal(s, &r.customers_folder)).map_err(|e| bad(CMD, e.to_string()))
}

fn names_apply(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setups.name";
    let r: SetupNamesParams = crate::schema::read(CMD, p)?;
    names_possible(s).map_err(|e| bad(CMD, e))?;
    if r.renames.is_empty() {
        return Err(bad(CMD, "nothing to rename: give the renames cam.setups.name.preview showed"));
    }
    let now = proposal(s, &r.customers_folder);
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
        m.rename_setup(&given.setup, &given.to);
        if let Some(setup) = m.setup_mut(&given.setup) {
            setup.op_number = Some(given.op);
        }
    }
    let done: Vec<SetupRename> = now.renames.into_iter().filter(|x| r.renames.iter().any(|g| g.setup == x.setup)).collect();
    serde_json::to_value(SetupNamesResult { renames: done, left_alone: now.left_alone }).map_err(|e| bad(CMD, e.to_string()))
}

fn planned(s: &Session) -> Vec<job_open::PlannedSetup> {
    job_open::planned_setups(&s.cam_job, &setups_now(&s.doc.manufacture))
}

/// The ids of the setups that cut the part itself (`None`) or one separate piece of the job, in
/// the design's order. A setup that cuts soft jaws or another fixture leaves no stock for either.
fn piece_setups(s: &Session, piece: Option<&str>) -> Vec<String> {
    let cuts = |x: &SetupNow| !is_fixture_program(&x.name) && job_open::setup_piece(&s.cam_job, x).as_deref() == piece;
    setups_now(&s.doc.manufacture).into_iter().filter(cuts).map(|x| x.id).collect()
}

fn from_job_possible(s: &Session) -> std::result::Result<(), String> {
    if s.cam_job.part_number.is_none() {
        return Err("Open this part from ProShop to make its setups from the Work Order's ops.".to_string());
    }
    if planned(s).is_empty() {
        return Err("Every machining op the Work Order sent has its setup.".to_string());
    }
    Ok(())
}

fn from_job_preview(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setups.from_job.preview";
    let r: JobSetupsPreviewParams = crate::schema::read(CMD, p)?;
    from_job_possible(s).map_err(|e| bad(CMD, e))?;
    let rows = planned(s)
        .into_iter()
        .map(|row| {
            let found = row.resource.as_deref().map(|cell| super::manufacture_machines::for_resource(s, cell, &r.machine_resources));
            let (machine, same_machines) = match found.unwrap_or_default().as_slice() {
                [(id, _)] => (Some(id.clone()), Vec::new()),
                several => (None, several.iter().map(|(_, name)| name.clone()).collect()),
            };
            let (hold, hold_setup) = match row.hold {
                None => (None, None),
                Some(PlannedHold::Lettered) => (Some("lettered"), None),
                Some(PlannedHold::Before(setup)) => (Some("before"), Some(setup)),
                Some(PlannedHold::Unnamed(setup)) => (Some("unnamed"), Some(setup)),
            };
            JobSetupRow {
                before: piece_setups(s, row.piece.as_deref()).pop(),
                number: row.number,
                op: row.op,
                piece: row.piece,
                description: row.description,
                resource: row.resource,
                name: row.name,
                machine,
                same_machines,
                hold: hold.map(str::to_string),
                hold_setup,
            }
        })
        .collect();
    let setups = piece_setups(s, None);
    serde_json::to_value(JobSetupsPreview { rows, setups }).map_err(|e| bad(CMD, e.to_string()))
}

fn from_job(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setups.from_job";
    let r: JobSetupsParams = crate::schema::read(CMD, p)?;
    if r.setups.is_empty() {
        return Err(bad(CMD, "nothing to make: give the setups cam.setups.from_job.preview showed"));
    }
    let now = planned(s);
    let is = |row: &job_open::PlannedSetup, pick: &JobSetupPick| row.op == pick.op && row.hold.is_none() && row.name.as_ref() == Some(&pick.name);
    for (i, pick) in r.setups.iter().enumerate() {
        if !now.iter().any(|row| is(row, pick)) || r.setups.iter().take(i).any(|x| x.name == pick.name) {
            return Err(bad(CMD, "the setups or the job changed since the list was shown: look at it again"));
        }
    }
    let mut made = Vec::with_capacity(r.setups.len());
    // In the list's order, OP50.a after OP50.
    for row in &now {
        let Some(pick) = r.setups.iter().find(|pick| is(row, pick)) else { continue };
        let before = piece_setups(s, row.piece.as_deref()).pop();
        let start = match (&before, &row.piece) {
            (Some(_), _) => &r.next,
            (None, None) => &r.first,
            (None, Some(_)) => &r.piece_first,
        };
        let mut params = match start {
            None => serde_json::Map::new(),
            Some(Value::Object(m)) => m.clone(),
            Some(_) => return Err(bad(CMD, "`first`, `piece_first` and `next` are objects, as cam.setup.create takes them")),
        };
        params.insert("name".into(), pick.name.as_str().into());
        params.insert("op_number".into(), pick.op.into());
        params.insert("machine".into(), pick.machine.as_str().into());
        if let Some(before) = before {
            params.remove("stock_around");
            params.remove("stock_fixed");
            params.insert("stock".into(), serde_json::json!({ "kind": "from_setup", "setup": before }));
        }
        let answer = super::manufacture::setup_create(s, &Value::Object(params))?;
        made.extend(answer["setup"].as_str().map(str::to_string));
    }
    serde_json::to_value(JobSetupsMade { setups: made }).map_err(|e| bad(CMD, e.to_string()))
}

#[cfg(test)]
#[path = "manufacture_job_tests.rs"]
mod tests;
