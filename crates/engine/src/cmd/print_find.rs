//! `print.find`: the part's approved print, found where ProShop keeps it, so Read print needs
//! no browsing (George, 2026-12-21: "it should be reading it directly from proshop not need me to
//! navigate to it"). ProShop files a part's approved print on its file server as `<customers folder>\<customer>\<part>\Approved_Prints\<part>_Rev_<rev>.pdf`. The part
//! folder is found from the job the design was opened for (its sheet folder sits in the part
//! folder), from where the design is saved (the part folder or a folder in it, such as
//! `CAM_Data`), else by the part number under the customers folder the shop names in
//! Preferences. Of the prints there the one
//! for the job's revision is taken, else the newest revision, else the only PDF; when that does
//! not settle it the choices are listed for a person. Nothing is read, written or copied here.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::CommandSpec;
use crate::params::bad;
use crate::schema::print_features::{PrintFindParams, PrintFound};
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const CMD: &str = "print.find";
const CONTRACT: TypedContract<PrintFindParams> = TypedContract::new();
/// The folder in a part folder holding its approved prints.
const APPROVED: &str = "Approved_Prints";
/// Most customer folders looked through, most PDFs listed, and most folders up from the design.
const MAX_CUSTOMERS: usize = 5_000;
const MAX_PRINTS: usize = 200;
const MAX_UP: usize = 3;
/// Longest part number, revision or folder taken.
const MAX_TEXT: usize = 1024;
/// Where the shop keeps the customers' part folders, until Preferences names another (Preview only).
pub(crate) const CUSTOMERS_FOLDER: &str = r"K:\Current Projects";

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "Find Approved Print", crate::checked!("print.find", find))
    .icon("zoom")
    .noundo()
    .read_only()
    .contract(&CONTRACT)
    .output(output_schema_for::<PrintFound>)
    .params(
        "part? (default: the job's part number, else the part folder the design is saved in), revision? (default: the job's), \
         customers_folder? (the shop's, from Preferences; none: only the job's and the design's folders are looked in) → path? (the print to read), how? (revision|newest|only), part?, \
         revision?, folder? (its Approved_Prints folder), choices: [paths] (when a person must pick), why? (when none was found). \
         Finds the part's approved print where ProShop keeps it; reads and changes nothing.",
    )];

fn find(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintFindParams = crate::schema::read(CMD, p)?;
    let job = &s.cam_job;
    let input = FindInput {
        part: request.part.or_else(|| job.part_number.clone()),
        revision: request.revision.or_else(|| job.revision.clone()),
        customers_folder: request.customers_folder,
        sheet_folder: job.sheet_folder.clone(),
        design: s.path.clone(),
    };
    let found = find_print(&input).map_err(|e| bad(CMD, e))?;
    serde_json::to_value(found).map_err(|e| EngineError::Other(e.to_string()))
}

/// What `print.find` looks from, taken from the session so the looking can run on a worker
/// thread (a miss on a share lists every customer folder: George's window must keep drawing).
#[derive(Clone, Debug, Default)]
pub struct FindInput {
    pub part: Option<String>,
    pub revision: Option<String>,
    /// The folder holding the customers' part folders, from the shop's Preferences: none, no
    /// scan (the job's and the design's folders are still looked in).
    pub customers_folder: Option<String>,
    pub sheet_folder: Option<String>,
    /// The design's own file.
    pub design: Option<String>,
}

/// The input for [`find_print`] as the session holds it now (for the worker).
#[cfg(not(target_arch = "wasm32"))]
pub fn find_input(s: &Session, customers_folder: Option<String>) -> FindInput {
    let job = &s.cam_job;
    FindInput {
        part: job.part_number.clone(),
        revision: job.revision.clone(),
        customers_folder,
        sheet_folder: job.sheet_folder.clone(),
        design: s.path.clone(),
    }
}

/// A part number or revision names one folder or file: never a path (`..\x`, `C:`, `a/b`).
fn plain(field: &str, text: Option<String>) -> std::result::Result<Option<String>, String> {
    let Some(t) = clean(text.as_deref()) else { return Ok(None) };
    if t.contains(['/', '\\', ':']) || t.contains("..") {
        return Err(format!("the {field} \"{t}\" has a path in it (a slash, a colon or \"..\"): it must name one part"));
    }
    Ok(Some(t))
}

fn clean(t: Option<&str>) -> Option<String> {
    t.map(str::trim).filter(|t| !t.is_empty() && t.len() <= MAX_TEXT && !t.chars().any(char::is_control)).map(str::to_owned)
}

/// Finds the part's approved print where ProShop keeps it; reads and changes nothing.
pub fn find_print(input: &FindInput) -> std::result::Result<PrintFound, String> {
    let mut part = plain("part number", input.part.clone())?;
    let revision = plain("revision", input.revision.clone())?;
    let customers = clean(input.customers_folder.as_deref()).or_else(|| Some(CUSTOMERS_FOLDER.to_owned()));

    // Part folders: beside the job's sheet folder, then the design's folder and those above it.
    let mut starts: Vec<PathBuf> = Vec::new();
    if let Some(sheet) = clean(input.sheet_folder.as_deref()) {
        starts.push(PathBuf::from(sheet));
    }
    if let Some(design) = input.design.as_deref().and_then(|d| Path::new(d).parent()) {
        starts.push(design.to_path_buf());
    }
    let mut folders: Vec<PathBuf> = Vec::new();
    for start in &starts {
        for up in start.ancestors().take(MAX_UP + 1) {
            if up.join(APPROVED).is_dir() && !folders.iter().any(|f| f == up) {
                folders.push(up.to_path_buf());
                break;
            }
        }
    }
    if part.is_none() {
        part = folders.first().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned());
    }
    // Else the part folder by its number, in any customer's folder (only where the shop named
    // its customers folder).
    if let Some(number) = part.as_deref()
        && folders.iter().all(|f| !same_name(f, number))
        && let Some(customers) = &customers
        && let Ok(entries) = std::fs::read_dir(customers)
    {
        for customer in entries.flatten().take(MAX_CUSTOMERS) {
            let candidate = customer.path().join(number);
            if candidate.join(APPROVED).is_dir() && !folders.contains(&candidate) {
                folders.push(candidate);
            }
        }
    }

    let Some(number) = part.clone() else {
        return Ok(PrintFound {
            why: Some("no part to look for: the design was not opened for a job, and is not saved in a part folder".into()),
            ..PrintFound::default()
        });
    };
    // The part's own folder first; prints named for another part are left aside.
    folders.sort_by_key(|f| !same_name(f, &number));
    let mut prints: Vec<(PathBuf, Option<String>)> = Vec::new();
    for folder in &folders {
        let Ok(entries) = std::fs::read_dir(folder.join(APPROVED)) else { continue };
        for e in entries.flatten().take(MAX_PRINTS) {
            let path = e.path();
            let is_pdf = path.extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf"));
            if is_pdf && path.is_file() {
                let rev = path.file_stem().and_then(|n| rev_of(&n.to_string_lossy(), &number));
                prints.push((path, rev));
            }
        }
    }
    let folder = folders.first().map(|f| f.join(APPROVED).display().to_string());
    let base = PrintFound { part: Some(number.clone()), folder: folder.clone(), ..PrintFound::default() };
    if prints.is_empty() {
        let why = if folders.is_empty() {
            format!("no folder for part {number} with an {APPROVED} folder was found")
        } else {
            format!("there is no PDF in {}", folder.unwrap_or_default())
        };
        return Ok(PrintFound { why: Some(why), ..base });
    }
    let named: Vec<&(PathBuf, Option<String>)> = prints.iter().filter(|(_, r)| r.is_some()).collect();
    let pick = |path: &Path, rev: Option<&String>, how: &str| PrintFound {
        path: Some(path.display().to_string()),
        how: Some(how.to_owned()),
        revision: rev.cloned(),
        ..base.clone()
    };
    if let Some(want) = &revision {
        let same: Vec<_> = named.iter().filter(|(_, r)| r.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(want))).collect();
        if let [(path, rev)] = same.as_slice() {
            return Ok(pick(path, rev.as_ref(), "revision"));
        }
    }
    let choices: Vec<String> = prints.iter().map(|(p, _)| p.display().to_string()).collect();
    // The job wants a revision there is no print for: a person picks, never another revision's
    // tolerances read by themselves (Vera).
    if let Some(want) = &revision {
        return Ok(PrintFound { choices, why: Some(format!("there is no print for revision {want}: pick the one to read")), ..base });
    }
    if named.len() == 1 || (!named.is_empty() && distinct_newest(&named)) {
        let (path, rev) = named.iter().max_by(|a, b| rev_order(a.1.as_deref(), b.1.as_deref())).copied().unwrap_or(named[0]);
        let how = if named.len() == 1 && prints.len() == 1 { "only" } else { "newest" };
        return Ok(pick(path, rev.as_ref(), how));
    }
    if prints.len() == 1 {
        return Ok(pick(&prints[0].0, None, "only"));
    }
    Ok(PrintFound { choices, why: Some("more than one print could be the one: pick it".into()), ..base })
}

fn same_name(folder: &Path, part: &str) -> bool {
    folder.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(part))
}

/// The revision in a print's file name `<part>_Rev_<rev>` (any letter case), for this part only.
fn rev_of(stem: &str, part: &str) -> Option<String> {
    let lower = stem.to_ascii_lowercase();
    let at = lower.rfind("_rev_")?;
    if !stem[..at].eq_ignore_ascii_case(part) {
        return None;
    }
    let rev = stem[at + 5..].trim();
    (!rev.is_empty()).then(|| rev.to_owned())
}

/// Revisions in order: numbers by value, letters by length then alphabet (Z before AA).
fn rev_order(a: Option<&str>, b: Option<&str>) -> std::cmp::Ordering {
    let key = |r: Option<&str>| {
        let r = r.unwrap_or("").to_ascii_uppercase();
        let number = r.parse::<u64>().ok();
        (number.is_some(), number.unwrap_or(0), r.len(), r)
    };
    key(a).cmp(&key(b))
}

/// Whether the newest named revision is one print (not two files of the same revision).
fn distinct_newest(named: &[&(PathBuf, Option<String>)]) -> bool {
    let Some(top) = named.iter().max_by(|a, b| rev_order(a.1.as_deref(), b.1.as_deref())) else {
        return false;
    };
    named.iter().filter(|(_, r)| rev_order(r.as_deref(), top.1.as_deref()).is_eq()).count() == 1
}
