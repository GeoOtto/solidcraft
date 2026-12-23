//! The job a design was opened for: the shop's Work Order, part number, revision and op, given on
//! the command line by whatever opened SolidCraft (the shop's "Open in SolidCraft" button):
//!
//! ```text
//! solidcraft --work-order 26-1177 --part "ACME-1234" --rev B --op 50 --sheet-folder "K:\...\OP50" part.step
//! ```
//!
//! Every value is checked as hostile input: a value with a control character or over its length
//! limit is refused with a message, never trusted.

use serde::{Deserialize, Serialize};

/// The longest Work Order, part number or revision accepted, in characters.
pub const MAX_ID_LEN: usize = 64;
/// The longest sheet folder accepted, in characters.
pub const MAX_FOLDER_LEN: usize = 1024;

/// What the design was opened for. Every field is optional: a design opened by hand has none.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
}

/// One planned machine: for one op, or for every op when `op` is `None`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedMachine {
    pub op: Option<u32>,
    pub resource: String,
}

impl JobContext {
    /// The machine the Work Order plans for `op`: the entry naming that op, else the one for
    /// every op; `None` when nothing was given for it.
    pub fn planned_machine(&self, op: Option<u32>) -> Option<&str> {
        let exact = op.and_then(|n| self.machines.iter().find(|m| m.op == Some(n)));
        exact.or_else(|| self.machines.iter().find(|m| m.op.is_none())).map(|m| m.resource.as_str())
    }

    /// Where a design opened for this job is saved (George, 2026-12-22: "i want files to
    /// automatically save into the correct folder when opened from proshop"): the part's `CAM_Data`
    /// folder beside the job's `G-Code` sheet folder, and the part's name for the file. `None` when
    /// the sheet folder is not a part's `G-Code` folder.
    pub fn design_save(&self) -> Option<(String, String)> {
        let folder = crate::naming::cam_data_folder(self.sheet_folder.as_deref()?)?;
        let name = crate::naming::part_for_name(self.sheet_folder.as_deref(), self.part_number.as_deref())?;
        Some((folder, name))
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
pub const JOB_OPTIONS: [&str; 6] = ["--work-order", "--part", "--rev", "--op", "--sheet-folder", "--machine"];

/// The most `--machine` options one command line may carry.
pub const MAX_MACHINES: usize = 200;

/// Takes the job options out of a command line and returns them with every other argument, in
/// order, for the caller's own parsing. `--name value` and `--name=value` are both accepted.
/// A job option given twice (`--machine` excepted, once per op), with no value, or with a bad
/// value is an error naming it.
pub fn take_job_args<I: IntoIterator<Item = String>>(args: I) -> Result<(JobContext, Vec<String>), String> {
    let mut job = JobContext::default();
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
        set(&mut job, &name, &value)?;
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

/// A folder path: printable, not empty. Whether it exists is the writer's question.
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
