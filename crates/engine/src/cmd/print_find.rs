//! `print.find`: the part's approved print, found where ProShop keeps it, so Read print needs
//! no browsing (George, 2026-12-21: "it should be reading it directly from proshop not need me to
//! navigate to it"). ProShop files a part's approved print on its file server as `<customers folder>\<customer>\<part>\Approved_Prints\<part>_Rev_<rev>.pdf`. The part
//! folder is found from the job the design was opened for (its sheet folder sits in the part
//! folder), from where the design is saved (the part folder or a folder in it, such as
//! `CAM_Data`), else by the part number under the customers folder the shop names in
//! Preferences. Of the prints there the one
//! for the job's revision is taken, else the newest revision, else the only PDF; when that does
//! not settle it the choices are listed for a person. Nothing is read, written or copied here.
//!
//! A folder on the server that doesn't answer is not a folder without the print: it is counted in
//! `unread` and named in `why`, never passed over (a print there "was not found" one minute and
//! was found the next, 2026-12-24). The customer folders are looked in several at a time: one after
//! another, a share answering in 50 ms took seconds.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;

use super::CommandSpec;
use super::print_progress::{self, PRINT_STOPPED, PrintStep};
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
/// Customer folders looked in at the same time: the wait is the share's, not this computer's.
const LOOKERS: usize = 8;
/// Most of them at once over every search: a Stop can't call back one that waits on a dead share,
/// so searching again and again would otherwise leave more and more waiting.
const MOST_LOOKERS: usize = 16;
static LOOKING: AtomicUsize = AtomicUsize::new(0);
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
         revision?, folder? (its Approved_Prints folder), choices: [paths] (when a person must pick), why? (when none was found, or a newer one may have been missed), \
         unread: [folders that didn't answer or can't be opened, so a print in them would not have been seen]. \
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

/// Whether an error says there is nothing there, rather than that the folder couldn't be asked.
fn is_missing(e: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    // Windows calls a server that went away "not found" too: bad network path (53), name deleted
    // (64), bad network name (67), network unreachable (1231).
    let server_gone = cfg!(windows) && matches!(e.raw_os_error(), Some(53 | 64 | 67 | 1231));
    !server_gone && matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::InvalidFilename)
}

/// A folder a print could be in that couldn't be looked in: it didn't answer, or (`closed`) this
/// login may not open it, which asking again won't change.
struct Unread {
    path: PathBuf,
    closed: bool,
}

impl Unread {
    fn new(path: PathBuf, e: &std::io::Error) -> Self {
        Self { path, closed: e.kind() == std::io::ErrorKind::PermissionDenied }
    }
}

/// One of the threads looking in the customers' folders, counted until it is done.
struct Looker;

impl Looker {
    /// `None` when enough are waiting already.
    fn start() -> Option<Self> {
        LOOKING.try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < MOST_LOOKERS).then_some(n + 1)).ok().map(|_| Self)
    }
}

impl Drop for Looker {
    fn drop(&mut self) {
        LOOKING.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Asks a share twice before saying it didn't answer: one dropped answer is common there.
fn twice<T>(ask: impl Fn() -> std::io::Result<T>) -> std::io::Result<Option<T>> {
    match ask() {
        Ok(v) => Ok(Some(v)),
        Err(e) if is_missing(&e) => Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Err(e),
        Err(_) => match ask() {
            Ok(v) => Ok(Some(v)),
            Err(e) if is_missing(&e) => Ok(None),
            Err(e) => Err(e),
        },
    }
}

/// Whether `folder` is one: an error when it couldn't be asked.
fn is_folder(folder: &Path) -> std::io::Result<bool> {
    Ok(twice(|| std::fs::metadata(folder))?.is_some_and(|m| m.is_dir()))
}

/// A folder's entries, at most `most`: none when there is no such folder, an error when it didn't
/// answer or broke off part way.
fn list(folder: &Path, most: usize) -> std::io::Result<Vec<std::fs::DirEntry>> {
    Ok(twice(|| std::fs::read_dir(folder)?.take(most).collect::<std::io::Result<Vec<_>>>())?.unwrap_or_default())
}

/// The part folders named `number` with approved prints in any customer's folder, in the
/// customers' order; what didn't answer goes on `unread`.
fn in_customers(customers: &Path, number: &str, unread: &mut Vec<Unread>) -> std::result::Result<Vec<PathBuf>, String> {
    print_progress::step(PrintStep::Finding { done: 0, total: 0 });
    let entries = match list(customers, MAX_CUSTOMERS) {
        Ok(entries) => entries,
        Err(e) => {
            unread.push(Unread::new(customers.to_path_buf(), &e));
            return Ok(Vec::new());
        }
    };
    // A file beside the customers' folders is known from the listing: not asked about.
    let mut candidates: Vec<PathBuf> = entries.iter().filter(|e| !e.file_type().is_ok_and(|t| t.is_file())).map(|e| e.path().join(number)).collect();
    candidates.sort();
    let (next, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let total = candidates.len();
    let progress = print_progress::current();
    let look = || {
        let mut seen: Vec<(usize, std::io::Result<bool>)> = Vec::new();
        while !progress.as_ref().is_some_and(|p| p.stopped()) {
            let n = next.fetch_add(1, Ordering::Relaxed);
            let Some(candidate) = candidates.get(n) else { break };
            seen.push((n, is_folder(&candidate.join(APPROVED))));
            let done = done.fetch_add(1, Ordering::Relaxed) + 1;
            if let Some(p) = &progress {
                p.set(PrintStep::Finding { done, total });
            }
        }
        seen
    };
    let mut seen = std::thread::scope(|scope| {
        let lookers: Vec<_> = (1..LOOKERS.min(total))
            .map_while(|n| {
                let counted = Looker::start()?;
                let look = move || {
                    let _counted = counted;
                    look()
                };
                std::thread::Builder::new().name(format!("print-find-{n}")).spawn_scoped(scope, look).ok()
            })
            .collect();
        let mut seen = look();
        for looker in lookers {
            seen.extend(looker.join().unwrap_or_default());
        }
        seen
    });
    if progress.is_some_and(|p| p.stopped()) {
        return Err(PRINT_STOPPED.to_owned());
    }
    seen.sort_unstable_by_key(|(n, _)| *n);
    let mut found = Vec::new();
    for (n, answer) in seen {
        match answer {
            Ok(true) => found.push(candidates[n].clone()),
            Ok(false) => {}
            Err(e) => unread.push(Unread::new(candidates[n].clone(), &e)),
        }
    }
    Ok(found)
}

/// "3 folders didn't answer (K:\x, ...), so the print may be there: press Read print again", for
/// the end of a `why`; `what` is the print that may be there.
fn unread_words(unread: &[Unread], what: &str) -> String {
    let (closed, silent): (Vec<&Unread>, Vec<&Unread>) = unread.iter().partition(|u| u.closed);
    let folders = |of: &[&Unread]| if of.len() == 1 { "1 folder".to_owned() } else { format!("{} folders", of.len()) };
    let named = |of: &[&Unread]| {
        let named: Vec<String> = of.iter().take(2).map(|u| u.path.display().to_string()).collect();
        format!("({}{})", named.join(", "), if of.len() > named.len() { ", ..." } else { "" })
    };
    let mut parts = Vec::new();
    if !silent.is_empty() {
        parts.push(format!("{} didn't answer {}", folders(&silent), named(&silent)));
    }
    if !closed.is_empty() {
        parts.push(format!("{} can't be opened with this Windows login {}", folders(&closed), named(&closed)));
    }
    let then = if silent.is_empty() { "pick the print yourself, or get that login access" } else { "press Read print again" };
    format!("{}, so {what} may be there: {then}", parts.join(" and "))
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
    let mut unread: Vec<Unread> = Vec::new();
    for start in &starts {
        for up in start.ancestors().take(MAX_UP + 1) {
            if print_progress::stopped() {
                return Err(PRINT_STOPPED.to_owned());
            }
            match is_folder(&up.join(APPROVED)) {
                Ok(true) => {
                    if !folders.iter().any(|f| f == up) {
                        folders.push(up.to_path_buf());
                    }
                    break;
                }
                Ok(false) => {}
                Err(e) => unread.push(Unread::new(up.to_path_buf(), &e)),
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
    {
        for candidate in in_customers(Path::new(customers), number, &mut unread)? {
            if !folders.contains(&candidate) {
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
    let mut stamps: Vec<(std::ffi::OsString, u64, std::time::SystemTime)> = Vec::new();
    // A prints folder that didn't answer: the newest print or the only one can't be told then.
    let mut prints_unread = false;
    for folder in &folders {
        let approved = folder.join(APPROVED);
        let entries = match list(&approved, MAX_PRINTS) {
            Ok(entries) => entries,
            Err(e) => {
                unread.push(Unread::new(approved, &e));
                prints_unread = true;
                continue;
            }
        };
        for e in entries {
            let path = e.path();
            // The listing says what is a file, without asking the share again a file at a time.
            if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf")) || e.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            // The same folder reached two ways (K: and the server's own name) lists each print
            // twice: one name, length and modified time is one print, never two to pick from.
            if let Some(stamp) = e.metadata().ok().and_then(|m| Some((e.file_name(), m.len(), m.modified().ok()?))) {
                if folders.len() > 1 && stamps.contains(&stamp) {
                    continue;
                }
                stamps.push(stamp);
            }
            let rev = path.file_stem().and_then(|n| rev_of(&n.to_string_lossy(), &number));
            prints.push((path, rev));
        }
    }
    let folder = folders.first().map(|f| f.join(APPROVED).display().to_string());
    let base = PrintFound {
        part: Some(number.clone()),
        folder: folder.clone(),
        unread: unread.iter().map(|u| u.path.display().to_string()).collect(),
        ..PrintFound::default()
    };
    if prints.is_empty() {
        let why = if !unread.is_empty() {
            format!("no print for part {number} was found, but {}", unread_words(&unread, "the print"))
        } else if folders.is_empty() {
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
        // The newest or only one seen: said when a folder that may hold a newer one wasn't seen.
        why: (how != "revision" && !unread.is_empty())
            .then(|| format!("Read {}, but {}", path.file_name().unwrap_or_default().to_string_lossy(), unread_words(&unread, "a newer print"))),
        revision: rev.cloned(),
        ..base.clone()
    };
    if let Some(want) = &revision {
        let same: Vec<_> = named.iter().filter(|(_, r)| r.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(want))).collect();
        if let [(path, rev)] = same.as_slice() {
            return Ok(pick(path, rev.as_ref(), "revision"));
        }
        if !same.is_empty() {
            let choices = same.iter().map(|(p, _)| p.display().to_string()).collect();
            let why = format!("there are {} prints for revision {want}: pick the one to read", same.len());
            return Ok(PrintFound { choices, why: Some(why), ..base });
        }
    }
    let choices: Vec<String> = prints.iter().map(|(p, _)| p.display().to_string()).collect();
    // The job wants a revision there is no print for: a person picks, never another revision's
    // tolerances read by themselves (Vera).
    if let Some(want) = &revision {
        let why = if unread.is_empty() {
            format!("there is no print for revision {want}: pick the one to read")
        } else {
            format!("no print for revision {want} was found, but {}", unread_words(&unread, "the print"))
        };
        return Ok(PrintFound { choices, why: Some(why), ..base });
    }
    if prints_unread {
        return Ok(PrintFound { choices, why: Some(unread_words(&unread, "the print")), ..base });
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
