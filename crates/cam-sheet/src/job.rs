//! The job a design was opened for: the shop's Work Order, part number, revision and op, given on
//! the command line by whatever opened SolidCraft (the shop's "Open in SolidCraft" button):
//!
//! ```text
//! solidcraft --work-order 26-1177 --part "ACME-1234" --rev B --op 50 --sheet-folder "K:\...\G-Code" \
//!     --machine OP50=VF-2SS --op-name "OP40=DT Dovetail" --job-link "https://.../workorders/26-1177" part.step
//! ```
//!
//! Every value is checked as hostile input: a value with a control character or over its length
//! limit is refused with a message, never trusted.

use serde::{Deserialize, Serialize};

/// The longest Work Order, part number or revision accepted, in characters.
pub const MAX_ID_LEN: usize = 64;
/// The longest sheet folder accepted, in characters.
pub const MAX_FOLDER_LEN: usize = 1024;
/// The longest job link accepted, in characters.
pub const MAX_LINK_LEN: usize = 2048;
/// The longest op description accepted, in characters.
pub const MAX_OP_NAME_LEN: usize = 128;

/// What the design was opened for. Every field is optional: a design opened by hand has none.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct JobContext {
    pub work_order: Option<String>,
    pub part_number: Option<String>,
    pub revision: Option<String>,
    /// The shop's op number (the `<n>` of `OP<n>`) the programmer is working on, when known.
    pub op_number: Option<u32>,
    /// The part's G-Code folder, when the caller chose one; `cam.post` writes each op into its
    /// `OP<n>` folder inside it ([`op_folder`]).
    pub sheet_folder: Option<String>,
    /// The machine (ProShop resource or work center, such as `VF-2SS`) the Work Order plans for
    /// an op, from `--machine OP50=VF-2SS`, or for every op from `--machine VF-2SS`. `cam.post`
    /// warns when a setup's machine is not the planned one ([`JobContext::planned_machine`]).
    #[serde(default)]
    pub machines: Vec<PlannedMachine>,
    /// What each op is, as the Work Order describes it (`--op-name "OP40=DT Dovetail"`): Name
    /// Setups gives a dovetail op its own setup.
    #[serde(default)]
    pub op_names: Vec<PlannedOp>,
    /// The Work Order's own page, from `--job-link`, for the Open Work Order command: opened
    /// only when the person presses it. Never written anywhere (not the design, not the sheet),
    /// so a shared file can't carry a link to open (Vera, plan check of #201).
    #[serde(skip)]
    pub link: Option<String>,
    /// The job file named by `--job`, when one was: what the shop's system knows about the Work
    /// Order beyond the flags ([`crate::job_file`]). Lengths in mm. Like the link, these are kept
    /// in the window's session only: not in the design, and not on the setup sheet, which names
    /// what it shows of them field by field (plan step 3).
    #[serde(skip)]
    pub quantity: Option<u32>,
    /// The Work Order's due and must-leave-by dates, `YYYY-MM-DD`.
    #[serde(skip)]
    pub due: Option<String>,
    #[serde(skip)]
    pub leave_by: Option<String>,
    #[serde(skip)]
    pub status: Option<String>,
    #[serde(skip)]
    pub part_name: Option<String>,
    #[serde(skip)]
    pub stock: Vec<crate::job_file::StockRow>,
    /// The Work Order's ops as planned. Their machines and descriptions also fill
    /// [`JobContext::machines`] and [`JobContext::op_names`].
    #[serde(skip)]
    pub ops: Vec<crate::job_file::JobOp>,
    #[serde(skip)]
    pub fixtures: Vec<crate::job_file::JobFixture>,
    /// The part's own folder and the folder its designs are kept in.
    #[serde(skip)]
    pub part_folder: Option<String>,
    #[serde(skip)]
    pub designs_folder: Option<String>,
    /// What the person should read about the job: rows the job file dropped, a file that may be
    /// out of date. Each is said in red.
    #[serde(skip)]
    pub notes: Vec<String>,
}

/// One op as the Work Order describes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedOp {
    pub op: u32,
    pub name: String,
}

/// One planned machine: for one op, or for every op when `op` is `None`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedMachine {
    pub op: Option<u32>,
    pub resource: String,
}

/// The host of a web link.
pub fn host_of(link: &str) -> Option<&str> {
    let host = link.split_once("://")?.1.split(['/', '?', '#']).next()?;
    (!host.is_empty()).then_some(host)
}

impl JobContext {
    /// The machine the Work Order plans for `op`: the entry naming that op, else the one for
    /// every op; `None` when nothing was given for it.
    pub fn planned_machine(&self, op: Option<u32>) -> Option<&str> {
        let exact = op.and_then(|n| self.machines.iter().find(|m| m.op == Some(n)));
        exact.or_else(|| self.machines.iter().find(|m| m.op.is_none())).map(|m| m.resource.as_str())
    }

    /// The job link's host (`millmold.example.com`), for the Open Work Order button's hover, so
    /// a wrong link is seen before it is opened.
    pub fn link_host(&self) -> Option<&str> {
        host_of(self.link.as_deref()?)
    }

    /// Where a design opened for this job is saved (George, 2026-12-22: "i want files to
    /// automatically save into the correct folder when opened from proshop"): the part's `CAM_Data`
    /// folder beside the job's `G-Code` sheet folder, and the file's name, the part with its revision
    /// ([`crate::naming::design_name`]). `None` when the sheet folder is not a part's `G-Code` folder.
    pub fn design_save(&self) -> Option<(String, String)> {
        let folder = crate::naming::cam_data_folder(self.sheet_folder.as_deref()?)?;
        Some((folder, crate::naming::design_name(&self.design_part()?, self.revision.as_deref())))
    }

    /// Whether a design's file name (without its ending) says it is this job's part at another
    /// revision than the job's.
    pub fn is_another_rev(&self, stem: &str) -> bool {
        self.design_part().is_some_and(|part| crate::naming::names_another_rev(stem, &part, self.revision.as_deref()))
    }

    /// Whether `stem` is the job's part with no revision, the name designs were saved under before.
    pub fn is_part_alone(&self, stem: &str) -> bool {
        self.design_part().is_some_and(|part| stem.trim().eq_ignore_ascii_case(&part))
    }

    fn design_part(&self) -> Option<String> {
        crate::naming::part_for_name(self.sheet_folder.as_deref(), self.part_number.as_deref())
    }

    /// True when nothing was given.
    pub fn is_empty(&self) -> bool {
        *self == JobContext::default()
    }

    /// A short line for a window title or status bar, such as `WO 26-1177 · ACME-1234 rev B · OP50`.
    pub fn title(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(wo) = &self.work_order {
            parts.push(format!("WO {wo}"));
        }
        match (&self.part_number, &self.revision) {
            (Some(p), Some(r)) => parts.push(format!("{p} rev {r}")),
            (Some(p), None) => parts.push(p.clone()),
            (None, Some(r)) => parts.push(format!("rev {r}")),
            (None, None) => {}
        }
        if let Some(op) = self.op_number {
            parts.push(format!("OP{op}"));
        }
        if let Some(m) = self.planned_machine(self.op_number) {
            parts.push(m.to_string());
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

/// The folder `cam.post` writes one op's program, sheet and pictures into: `OP<n>` inside the
/// sheet folder (the part's G-Code folder, as the shop's Open in SolidCraft button passes it).
pub fn op_folder(sheet_folder: &str, op_number: u32) -> std::path::PathBuf {
    std::path::Path::new(sheet_folder).join(format!("OP{op_number}"))
}

/// The job options this module reads, each followed by its value.
pub const JOB_OPTIONS: [&str; 9] = ["--work-order", "--part", "--rev", "--op", "--sheet-folder", "--machine", "--op-name", "--job-link", "--job"];

/// The most `--machine` options one command line may carry; the same for `--op-name`.
pub const MAX_MACHINES: usize = 200;

/// Takes the job options out of a command line and returns them with every other argument, in
/// order, for the caller's own parsing. `--name value` and `--name=value` are both accepted.
/// A job option given twice (`--machine` excepted, once per op), with no value, or with a bad
/// value is an error naming it.
///
/// `--job <path>` names a job file ([`crate::job_file`]): read once, after every flag, and added
/// to them. A flag it disagrees with refuses the whole job.
pub fn take_job_args<I: IntoIterator<Item = String>>(args: I) -> Result<(JobContext, Vec<String>), String> {
    take_job_args_with(args, &crate::job_file::read_job_file, now())
}

/// Seconds since 1970 UTC by this computer's clock; none on the web, which has no command line.
fn now() -> Option<i64> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?;
        i64::try_from(since.as_secs()).ok()
    }
    #[cfg(target_arch = "wasm32")]
    {
        None
    }
}

/// [`take_job_args`] reading a job file with `read`, its age judged against `now`.
pub fn take_job_args_with<I: IntoIterator<Item = String>>(
    args: I,
    read: &dyn Fn(&str) -> Result<crate::job_file::JobFile, String>,
    now: Option<i64>,
) -> Result<(JobContext, Vec<String>), String> {
    let mut job = JobContext::default();
    let mut job_file: Option<String> = None;
    let mut rest = Vec::new();
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) if JOB_OPTIONS.contains(&n) => (n.to_string(), Some(v.to_string())),
            _ if JOB_OPTIONS.contains(&arg.as_str()) => (arg.clone(), None),
            _ => {
                rest.push(arg);
                continue;
            }
        };
        let value = match inline {
            Some(v) => v,
            None => it.next().ok_or_else(|| format!("{name} needs a value"))?,
        };
        if name == "--job" {
            put(&mut job_file, folder(&name, &value)?).ok_or_else(|| format!("{name} was given twice"))?;
            continue;
        }
        set(&mut job, &name, &value)?;
    }
    if let Some(path) = job_file {
        let file = read(&path)?;
        crate::job_file::merge_into(&mut job, file, now)?;
    }
    Ok((job, rest))
}

fn set(job: &mut JobContext, name: &str, value: &str) -> Result<(), String> {
    let twice = || format!("{name} was given twice");
    match name {
        "--work-order" => put(&mut job.work_order, id(name, value)?).ok_or_else(twice),
        "--part" => put(&mut job.part_number, id(name, value)?).ok_or_else(twice),
        "--rev" => put(&mut job.revision, id(name, value)?).ok_or_else(twice),
        "--op" => put(&mut job.op_number, op_number(name, value)?).ok_or_else(twice),
        "--machine" => {
            // `OP50=VF-2SS` (or `50=VF-2SS`) for one op; a plain name for every op.
            let (op, resource) = match value.split_once('=') {
                Some((op, resource)) => (Some(op_number(name, op)?), resource),
                None => (None, value),
            };
            let resource = id(name, resource)?;
            if job.machines.iter().any(|m| m.op == op) {
                return Err(match op {
                    Some(n) => format!("{name} was given twice for OP{n}"),
                    None => twice(),
                });
            }
            if job.machines.len() >= MAX_MACHINES {
                return Err(format!("{name} was given more than {MAX_MACHINES} times"));
            }
            job.machines.push(PlannedMachine { op, resource });
            Ok(())
        }
        "--sheet-folder" => put(&mut job.sheet_folder, folder(name, value)?).ok_or_else(twice),
        "--op-name" => {
            // `OP40=DT Dovetail`: always for one op.
            let Some((op, text)) = value.split_once('=') else {
                return Err(format!("{name} needs an op and its name, such as OP40=DT (got {value:?})"));
            };
            let op = op_number(name, op)?;
            let text = text.trim();
            if text.is_empty() || text.chars().count() > MAX_OP_NAME_LEN || text.chars().any(char::is_control) {
                return Err(format!("{name} for OP{op} must be printable text of at most {MAX_OP_NAME_LEN} characters"));
            }
            if job.op_names.iter().any(|o| o.op == op) {
                return Err(format!("{name} was given twice for OP{op}"));
            }
            if job.op_names.len() >= MAX_MACHINES {
                return Err(format!("{name} was given more than {MAX_MACHINES} times"));
            }
            job.op_names.push(PlannedOp { op, name: text.to_string() });
            Ok(())
        }
        "--job-link" => put(&mut job.link, link(name, value)?).ok_or_else(twice),
        _ => Err(format!("{name} is not a job option")),
    }
}

/// An op number: digits, with or without `OP` in front (any case).
fn op_number(name: &str, value: &str) -> Result<u32, String> {
    let digits = value.trim();
    let digits = match digits.get(..2) {
        Some(head) if head.eq_ignore_ascii_case("op") => digits.get(2..).unwrap_or_default(),
        _ => digits,
    };
    digits.trim().parse().map_err(|_| format!("{name} must have a whole op number, such as 50 (got {value:?})"))
}

/// Stores `v` in an empty slot; `None` when the slot was already filled.
fn put<T>(slot: &mut Option<T>, v: T) -> Option<()> {
    if slot.is_some() {
        return None;
    }
    *slot = Some(v);
    Some(())
}

/// A Work Order, part number or revision: printable, trimmed, not empty. A `/` or `\\` is kept
/// (some customer part numbers carry one); a file name made from it maps them to `-`.
pub(crate) fn check_id(name: &str, value: &str) -> Result<String, String> {
    id(name, value)
}

fn id(name: &str, value: &str) -> Result<String, String> {
    let v = value.trim();
    if v.is_empty() {
        return Err(format!("{name} is empty"));
    }
    if v.chars().count() > MAX_ID_LEN {
        return Err(format!("{name} is longer than {MAX_ID_LEN} characters"));
    }
    if let Some(c) = v.chars().find(|c| c.is_control()) {
        return Err(format!("{name} holds a character it cannot ({c:?})"));
    }
    Ok(v.to_string())
}

/// A web link: `http://` or `https://` with a host, no spaces or control characters, at most
/// [`MAX_LINK_LEN`] characters.
pub(crate) fn check_link(name: &str, value: &str) -> Result<String, String> {
    link(name, value)
}

fn link(name: &str, value: &str) -> Result<String, String> {
    let v = value.trim();
    let lower = v.to_ascii_lowercase();
    let scheme_ok = lower.starts_with("https://") || lower.starts_with("http://");
    if !scheme_ok {
        return Err(format!("{name} must be a web link starting with https:// or http://"));
    }
    if v.chars().count() > MAX_LINK_LEN {
        return Err(format!("{name} is longer than {MAX_LINK_LEN} characters"));
    }
    if v.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(format!("{name} holds a space or control character"));
    }
    let host = v.split_once("://").map(|(_, r)| r.split(['/', '?', '#']).next().unwrap_or_default()).unwrap_or_default();
    if host.is_empty() {
        return Err(format!("{name} has no host"));
    }
    if host.contains('@') {
        // `https://good@evil/` opens `evil`: a name in front of the host only misleads.
        return Err(format!("{name} must not carry a user name before its host"));
    }
    Ok(v.to_string())
}

/// A folder path: printable, not empty. Whether it exists is the writer's question.
pub(crate) fn check_folder(name: &str, value: &str) -> Result<String, String> {
    folder(name, value)
}

fn folder(name: &str, value: &str) -> Result<String, String> {
    let v = value.trim();
    if v.is_empty() {
        return Err(format!("{name} is empty"));
    }
    if v.chars().count() > MAX_FOLDER_LEN {
        return Err(format!("{name} is longer than {MAX_FOLDER_LEN} characters"));
    }
    if v.chars().any(char::is_control) {
        return Err(format!("{name} holds a control character"));
    }
    Ok(v.to_string())
}
