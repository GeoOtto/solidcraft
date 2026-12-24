//! The job file: what the shop's system knows about the Work Order a design is opened for,
//! written fresh by its "Open in SolidCraft" button and named with `--job <path>`. Our own
//! format (`"format": "solidcraft-job"`, version 1), described for whoever writes it in
//! `JOB-FILE.md` beside this crate. Its keys are general shop words, never one system's field
//! names; the values (a resource name, a record link) are kept as plain text.
//!
//! The file adds to the command line's job options and must agree with them: a flag that names
//! something the file also gives (the Work Order, part, revision, sheet folder, an op's machine or
//! name) with another value refuses the whole job, naming both values. Every value is hostile
//! input. A bad identity value (Work Order, part, revision, folder) refuses the job; a bad row or
//! detail is dropped and said in [`JobContext::notes`], and the rest loads.
//!
//! Plan: `cam-plan/Plan - Job file from the shop (2026-12-09).md`, with Verify Vera's conditions
//! (plan check of #332).

use std::io::Read;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::job::{self, JobContext, PlannedMachine, PlannedOp};

/// The `format` a job file names.
pub const JOB_FILE_FORMAT: &str = "solidcraft-job";
/// The one version this build reads.
pub const JOB_FILE_VERSION: u64 = 1;
/// The largest job file read, in bytes (enforced while reading, not from the file's size).
pub const MAX_JOB_FILE_BYTES: u64 = 1 << 20;
/// The most stock rows, ops and fixtures read; the rest are dropped with a note.
pub const MAX_STOCK_ROWS: usize = 64;
pub const MAX_JOB_OPS: usize = 200;
/// The most letters after an OP number (`50.a`).
const MAX_OP_LETTERS: usize = 4;
pub const MAX_JOB_FIXTURES: usize = 200;
/// The longest free text (an op's description, a status, a note, a material) kept, in characters.
pub const MAX_TEXT_LEN: usize = 256;
/// A job file written longer ago than this, in seconds, may be out of date: it still loads, with
/// a red line (Vera, plan check 4).
pub const STALE_AFTER_SECS: i64 = 10 * 60;
/// The largest length a stock size may have, mm (a 10 m bar).
pub const MAX_STOCK_LENGTH_MM: f64 = 10_000.0;
/// The largest Work Order quantity read.
pub const MAX_QUANTITY: u64 = 1_000_000_000;
/// The largest planned minutes read (a year).
pub const MAX_MINUTES: f64 = 525_600.0;

/// The shape of a rough stock row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StockShape {
    Plate,
    BarRound,
    BarSquare,
    Tube,
    #[default]
    Other,
}

impl StockShape {
    fn read(word: &str) -> StockShape {
        match word.trim().to_ascii_lowercase().as_str() {
            "plate" => StockShape::Plate,
            "bar_round" => StockShape::BarRound,
            "bar_square" => StockShape::BarSquare,
            "tube" => StockShape::Tube,
            _ => StockShape::Other,
        }
    }
}

/// One rough stock line of the Work Order. Lengths in mm, converted from the file's
/// `length_unit`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StockRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grade: Option<String>,
    #[serde(default)]
    pub shape: StockShape,
    /// A block's three sizes, as written (not yet matched to the part's axes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diameter: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wall: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inventory_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The OP numbers this stock is for; empty when the file doesn't say.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ops: Vec<u32>,
}

/// One op of the Work Order, as planned.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct JobOp {
    pub op: u32,
    /// The letters after the number, for an op the shop numbers like `50.a`. OP50 and OP50.a are
    /// two ops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub letter: Option<String>,
    /// Whether the op is cut on a machine, as the shop's system says. `false` gives no setup its
    /// name; `None` when the file doesn't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machining: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_minutes: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_minutes: Option<f64>,
}

impl JobOp {
    /// The op as the shop writes it: `50`, or `50.a`.
    pub fn number(&self) -> String {
        match &self.letter {
            Some(l) => format!("{}.{l}", self.op),
            None => self.op.to_string(),
        }
    }

    /// Whether this is an op with a letter, written `op` (`50.a`, in any case).
    pub(crate) fn is_lettered_op(&self, op: &str) -> bool {
        self.letter.is_some() && self.number().eq_ignore_ascii_case(op)
    }

    /// Whether this op has a letter and would name a setup if it had none: cut on a machine, or a
    /// dovetail op, by the rule `open::propose_setup_names` has for the others.
    pub(crate) fn names_a_setup(&self) -> bool {
        let cut = self.machining.unwrap_or(self.resource.is_some());
        self.letter.is_some() && (cut || self.description.as_deref().is_some_and(crate::open::is_dovetail))
    }

    fn is_same_op(&self, other: &JobOp) -> bool {
        self.op == other.op && self.letter.as_deref().map(str::to_ascii_lowercase) == other.letter.as_deref().map(str::to_ascii_lowercase)
    }
}

/// A fixture the Work Order names.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobFixture {
    pub id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ops: Vec<u32>,
    /// Its record page, opened only on a press. Never written anywhere, like the job's own link.
    #[serde(skip)]
    pub link: Option<String>,
}

/// What a job file holds, read and checked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct JobFile {
    pub work_order: Option<String>,
    pub quantity: Option<u32>,
    pub due: Option<String>,
    pub leave_by: Option<String>,
    pub status: Option<String>,
    pub link: Option<String>,
    pub part_number: Option<String>,
    pub revision: Option<String>,
    pub part_name: Option<String>,
    pub stock: Vec<StockRow>,
    pub ops: Vec<JobOp>,
    pub fixtures: Vec<JobFixture>,
    pub part_folder: Option<String>,
    pub designs_folder: Option<String>,
    pub programs_folder: Option<String>,
    /// When the file was written, as written (ISO 8601 with its UTC offset).
    pub written: Option<String>,
    /// The same, in seconds since 1970 UTC.
    pub written_at: Option<i64>,
    /// What was dropped or doubted, for the person to read.
    pub notes: Vec<String>,
}

/// Reads the job file at `path`: a regular file of at most [`MAX_JOB_FILE_BYTES`] (the cap is
/// enforced while reading), then [`from_json`].
pub fn read_job_file(path: &str) -> Result<JobFile, String> {
    let unread = |e: std::io::Error| format!("the job file {path} could not be read: {e}");
    let not_a_file = || format!("the job file {path} is not a file");
    // Looked at before it is opened, since opening a pipe can wait for ever, and again once open,
    // so one swapped in between is refused too.
    if !std::fs::metadata(path).map_err(unread)?.is_file() {
        return Err(not_a_file());
    }
    let file = std::fs::File::open(path).map_err(unread)?;
    if !file.metadata().map_err(unread)?.is_file() {
        return Err(not_a_file());
    }
    let mut bytes = Vec::new();
    file.take(MAX_JOB_FILE_BYTES + 1).read_to_end(&mut bytes).map_err(unread)?;
    from_bytes(&bytes)
}

/// [`from_json`] on raw bytes, refused past [`MAX_JOB_FILE_BYTES`] or when not UTF-8.
pub fn from_bytes(bytes: &[u8]) -> Result<JobFile, String> {
    if bytes.len() as u64 > MAX_JOB_FILE_BYTES {
        return Err(format!("the job file is larger than {} KiB", MAX_JOB_FILE_BYTES / 1024));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "the job file is not UTF-8 text".to_string())?;
    from_json(text)
}

/// A job file's text, read and checked. Refused: not JSON, another format or version, a bad
/// Work Order, part, revision or folder. Anything else that is bad is dropped and noted.
pub fn from_json(text: &str) -> Result<JobFile, String> {
    if text.len() as u64 > MAX_JOB_FILE_BYTES {
        return Err(format!("the job file is larger than {} KiB", MAX_JOB_FILE_BYTES / 1024));
    }
    let root: Value = serde_json::from_str(text).map_err(|e| format!("the job file is not readable JSON: {e}"))?;
    let root = root.as_object().ok_or("the job file is not a JSON object")?;
    if root.get("format").and_then(Value::as_str) != Some(JOB_FILE_FORMAT) {
        return Err(format!("the job file is not a {JOB_FILE_FORMAT} file"));
    }
    match root.get("version").and_then(Value::as_u64) {
        Some(JOB_FILE_VERSION) => {}
        Some(v) => return Err(format!("the job file is version {v}; this build reads version {JOB_FILE_VERSION}")),
        None => return Err("the job file has no version".into()),
    }
    let mut out = JobFile::default();
    let notes = &mut out.notes;
    // The unit every length is in: required whenever a length is given, never assumed.
    let unit = match root.get("length_unit") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_str().map(|u| u.trim().to_ascii_lowercase()) {
            Some(u) if u == "in" => Some(25.4),
            Some(u) if u == "mm" => Some(1.0),
            _ => {
                notes.push(format!("length_unit {v} is not \"in\" or \"mm\", so no stock sizes are read"));
                None
            }
        },
    };
    if let Some(wo) = object(root, "work_order", notes) {
        out.work_order = identity(wo, "number", "work_order.number")?;
        out.quantity = quantity(wo.get("quantity"), notes);
        out.due = date(wo, "due", notes);
        out.leave_by = date(wo, "leave_by", notes);
        out.status = text_of(wo, "status", MAX_TEXT_LEN, notes);
        out.link = match wo.get("link") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => match job::check_link("work_order.link", s) {
                Ok(l) => Some(l),
                Err(e) => {
                    notes.push(e);
                    None
                }
            },
            Some(_) => {
                notes.push("work_order.link is not text, so it is left out".into());
                None
            }
        };
    }
    if let Some(part) = object(root, "part", notes) {
        out.part_number = identity(part, "number", "part.number")?;
        out.revision = identity(part, "rev", "part.rev")?;
        out.part_name = text_of(part, "name", MAX_TEXT_LEN, notes);
    }
    if let Some(rows) = list(root, "stock", MAX_STOCK_ROWS, notes) {
        let mut lengths_dropped = false;
        for (i, row) in rows.iter().enumerate() {
            match stock_row(i + 1, row, unit, &mut lengths_dropped, notes) {
                Some(r) => out.stock.push(r),
                None => notes.push(format!("stock row {} is not an object, so it is left out", i + 1)),
            }
        }
        if lengths_dropped {
            notes.push("The job file gives stock sizes without a usable length_unit, so the sizes are left out".into());
        }
    }
    if let Some(rows) = list(root, "ops", MAX_JOB_OPS, notes) {
        for (i, row) in rows.iter().enumerate() {
            match job_op(row, notes) {
                Some(op) if out.ops.iter().any(|o| o.is_same_op(&op)) => {
                    notes.push(format!("OP{} is listed twice; the second is left out", op.number()))
                }
                Some(op) => out.ops.push(op),
                None => notes.push(format!("op row {} has no usable op number, so it is left out", i + 1)),
            }
        }
    }
    if let Some(rows) = list(root, "fixtures", MAX_JOB_FIXTURES, notes) {
        for (i, row) in rows.iter().enumerate() {
            match fixture(row, notes) {
                Some(f) => out.fixtures.push(f),
                None => notes.push(format!("fixture row {} has no usable id, so it is left out", i + 1)),
            }
        }
    }
    if let Some(folders) = object(root, "folders", notes) {
        out.part_folder = folder_of(folders, "part")?;
        out.designs_folder = folder_of(folders, "designs")?;
        out.programs_folder = folder_of(folders, "programs")?;
    }
    match root.get("written") {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) => match parse_timestamp(s.trim()) {
            Some(t) => {
                out.written = Some(s.trim().to_string());
                out.written_at = Some(t);
            }
            None => out.notes.push(format!("written {s:?} is not a time with its UTC offset, such as 2026-12-09T08:15:00-05:00")),
        },
        Some(_) => out.notes.push("written is not text".into()),
    }
    Ok(out)
}

/// Adds `file` to `job` (what the command line gave). A value both give must agree, or the whole
/// job is refused with both values named. `now` (seconds since 1970 UTC, when the caller has a
/// clock) judges whether the file is out of date.
pub fn merge_into(job: &mut JobContext, file: JobFile, now: Option<i64>) -> Result<(), String> {
    agree(&mut job.work_order, file.work_order, "--work-order", "the Work Order", same_id)?;
    agree(&mut job.part_number, file.part_number, "--part", "the part number", same_id)?;
    agree(&mut job.revision, file.revision, "--rev", "the revision", same_id)?;
    agree(&mut job.sheet_folder, file.programs_folder, "--sheet-folder", "the programs folder", same_folder)?;
    agree(&mut job.link, file.link, "--job-link", "the Work Order link", |a, b| a == b)?;
    // A setup, its folder and its program number are kept by whole OP number, so a lettered op can't
    // fill them: OP50.a's machine must never be read as OP50's.
    let lettered: Vec<String> = file.ops.iter().filter(|o| o.names_a_setup()).map(|o| format!("OP{}", o.number())).collect();
    if !lettered.is_empty() {
        job.notes.push(format!("No setup is named from {}: an op with a letter can't name one yet", lettered.join(", ")));
    }
    for op in file.ops.iter().filter(|o| o.letter.is_none()) {
        if let Some(resource) = &op.resource {
            match job.machines.iter().find(|m| m.op == Some(op.op)) {
                Some(m) if !same_id(&m.resource, resource) => {
                    return Err(disagree("--machine", &format!("OP{}", op.op), &m.resource, resource));
                }
                Some(_) => {}
                None if op.machining == Some(false) => {}
                None => job.machines.push(PlannedMachine { op: Some(op.op), resource: resource.clone() }),
            }
        }
        if let Some(description) = &op.description {
            match job.op_names.iter().find(|o| o.op == op.op) {
                Some(o) if !same_id(&o.name, description) => {
                    return Err(disagree("--op-name", &format!("OP{}", op.op), &o.name, description));
                }
                Some(_) => {}
                None => job.op_names.push(PlannedOp { op: op.op, name: description.clone() }),
            }
        }
    }
    job.quantity = file.quantity;
    job.due = file.due;
    job.leave_by = file.leave_by;
    job.status = file.status;
    job.part_name = file.part_name;
    job.stock = file.stock;
    job.ops = file.ops;
    job.fixtures = file.fixtures;
    job.part_folder = file.part_folder;
    job.designs_folder = file.designs_folder;
    job.notes.extend(file.notes);
    match (file.written_at, now) {
        (Some(at), Some(now)) if (now - at).abs() <= STALE_AFTER_SECS => {}
        (Some(_), None) => {}
        (Some(_), Some(_)) => {
            let when = file.written.unwrap_or_default();
            job.notes.push(format!("The job file was written {when}: it may be out of date"));
        }
        (None, _) => job.notes.push("The job file does not say when it was written: it may be out of date".into()),
    }
    Ok(())
}

/// Both values when both are given: the same, or the job is refused.
fn agree(slot: &mut Option<String>, from_file: Option<String>, flag: &str, what: &str, same: fn(&str, &str) -> bool) -> Result<(), String> {
    match (slot.as_deref(), from_file) {
        (Some(given), Some(file)) if !same(given, &file) => Err(disagree(flag, what, given, &file)),
        (None, Some(file)) => {
            *slot = Some(file);
            Ok(())
        }
        _ => Ok(()),
    }
}

fn disagree(flag: &str, what: &str, given: &str, file: &str) -> String {
    format!("The job was not loaded: {flag} gives {what} as {given:?} but the job file gives {file:?}")
}

/// The same Work Order, part number, revision or name: trimmed, ignoring case.
fn same_id(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// The same folder: ignoring case and a trailing separator, with `/` and `\` the same.
fn same_folder(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.trim().replace('\\', "/").trim_end_matches('/').to_lowercase();
    norm(a) == norm(b)
}

/// The object under `key`; a value of another kind is noted and left out.
fn object<'a>(root: &'a Map<String, Value>, key: &str, notes: &mut Vec<String>) -> Option<&'a Map<String, Value>> {
    match root.get(key) {
        None | Some(Value::Null) => None,
        Some(Value::Object(m)) => Some(m),
        Some(_) => {
            notes.push(format!("{key} is not an object, so it is left out"));
            None
        }
    }
}

/// The list under `key`, cut to `max` rows with a note.
fn list<'a>(root: &'a Map<String, Value>, key: &str, max: usize, notes: &mut Vec<String>) -> Option<&'a [Value]> {
    match root.get(key) {
        None | Some(Value::Null) => None,
        Some(Value::Array(a)) => {
            if a.len() > max {
                notes.push(format!("{key} lists {} rows; only the first {max} are read", a.len()));
            }
            Some(a.get(..max.min(a.len())).unwrap_or_default())
        }
        Some(_) => {
            notes.push(format!("{key} is not a list, so it is left out"));
            None
        }
    }
}

/// A Work Order, part number or revision: checked like its flag; a bad one refuses the job.
fn identity(m: &Map<String, Value>, key: &str, name: &str) -> Result<Option<String>, String> {
    match m.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => job::check_id(name, s).map(Some).map_err(|e| format!("The job was not loaded: {e}")),
        Some(_) => Err(format!("The job was not loaded: {name} is not text")),
    }
}

/// A folder: checked like `--sheet-folder`; a bad one refuses the job (it decides where programs
/// are filed).
fn folder_of(m: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    let name = format!("folders.{key}");
    match m.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => job::check_folder(&name, s).map(Some).map_err(|e| format!("The job was not loaded: {e}")),
        Some(_) => Err(format!("The job was not loaded: {name} is not text")),
    }
}

/// Free text of at most `max` characters, printable; anything else is noted and left out.
fn text_of(m: &Map<String, Value>, key: &str, max: usize, notes: &mut Vec<String>) -> Option<String> {
    match m.get(key) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else if t.chars().count() > max || t.chars().any(char::is_control) {
                notes.push(format!("{key} is not printable text of at most {max} characters, so it is left out"));
                None
            } else {
                Some(t.to_string())
            }
        }
        Some(_) => {
            notes.push(format!("{key} is not text, so it is left out"));
            None
        }
    }
}

/// A whole number of at least 1: `40.0` reads as 40, `40.5` is dropped (Vera, plan check 2).
fn quantity(v: Option<&Value>, notes: &mut Vec<String>) -> Option<u32> {
    let v = v?;
    if v.is_null() {
        return None;
    }
    let whole = v.as_u64().or_else(|| v.as_f64().filter(|f| f.is_finite() && f.fract() == 0.0 && *f >= 0.0).map(|f| f as u64));
    match whole.filter(|q| (1..=MAX_QUANTITY).contains(q)).and_then(|q| u32::try_from(q).ok()) {
        Some(q) => Some(q),
        None => {
            notes.push(format!("work_order.quantity {v} is not a whole number of at least 1, so it is left out"));
            None
        }
    }
}

/// A real calendar date `YYYY-MM-DD`; anything else is noted and left out.
fn date(m: &Map<String, Value>, key: &str, notes: &mut Vec<String>) -> Option<String> {
    let v = m.get(key)?;
    if v.is_null() {
        return None;
    }
    match v.as_str().map(str::trim).filter(|s| parse_date(s).is_some()) {
        Some(s) => Some(s.to_string()),
        None => {
            notes.push(format!("work_order.{key} {v} is not a date such as 2026-12-18, so it is left out"));
            None
        }
    }
}

/// Days since 1970-01-01 of a real date `YYYY-MM-DD`.
fn parse_date(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r).filter(|t| t.bytes().all(|c| c.is_ascii_digit())).and_then(|t| t.parse::<i64>().ok());
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days_in = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if !(1..=days_in).contains(&d) || y < 1970 {
        return None;
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// Seconds since 1970 UTC of `YYYY-MM-DDTHH:MM:SS[.fff](Z|+HH:MM|-HH:MM)`.
pub fn parse_timestamp(s: &str) -> Option<i64> {
    let (date, rest) = (s.get(..10)?, s.get(10..)?);
    let days = parse_date(date)?;
    let rest = rest.strip_prefix('T').or_else(|| rest.strip_prefix('t'))?;
    let num = |t: &str| t.bytes().all(|c| c.is_ascii_digit()).then(|| t.parse::<i64>().ok()).flatten();
    let (h, mi, sec) = (num(rest.get(0..2)?)?, num(rest.get(3..5)?)?, num(rest.get(6..8)?)?);
    if rest.get(2..3)? != ":" || rest.get(5..6)? != ":" || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let mut zone = rest.get(8..)?;
    if let Some(frac) = zone.strip_prefix('.') {
        let digits = frac.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        zone = frac.get(digits..)?;
    }
    let offset = match zone {
        "Z" | "z" => 0,
        _ => {
            let sign = match zone.get(..1)? {
                "+" => 1,
                "-" => -1,
                _ => return None,
            };
            if zone.len() != 6 || zone.get(3..4)? != ":" {
                return None;
            }
            let (oh, om) = (num(zone.get(1..3)?)?, num(zone.get(4..6)?)?);
            if oh > 23 || om > 59 {
                return None;
            }
            sign * (oh * 3600 + om * 60)
        }
    };
    Some(days * 86_400 + h * 3600 + mi * 60 + sec - offset)
}

/// A length in the file's unit, as mm: finite, above 0 and at most [`MAX_STOCK_LENGTH_MM`].
fn length(v: Option<&Value>, unit: Option<f64>, dropped: &mut bool, bad: &mut bool) -> Option<f64> {
    let v = v.filter(|v| !v.is_null())?;
    let Some(scale) = unit else {
        *dropped = true;
        return None;
    };
    match v.as_f64().map(|x| x * scale).filter(|mm| mm.is_finite() && *mm > 0.0 && *mm <= MAX_STOCK_LENGTH_MM) {
        Some(mm) => Some(mm),
        None => {
            *bad = true;
            None
        }
    }
}

/// The whole OP numbers of a row's `ops`. An entry left out is noted, since an empty list reads as
/// "the file doesn't say".
fn op_list(v: Option<&Value>, row: &str, notes: &mut Vec<String>) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    for x in v.and_then(Value::as_array).into_iter().flatten().take(MAX_JOB_OPS) {
        match op_number(x) {
            Some((op, None)) => out.push(op),
            Some((op, Some(l))) => notes.push(format!("{row} is for OP{op}.{l}: an op with a letter can't be used there yet, so it is left out")),
            None => notes.push(format!("{row} lists an op that is not an OP number, so it is left out")),
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

fn stock_row(n: usize, row: &Value, unit: Option<f64>, lengths_dropped: &mut bool, notes: &mut Vec<String>) -> Option<StockRow> {
    let m = row.as_object()?;
    let mut bad = false;
    let given = |s: &Map<String, Value>, k: &str| s.get(k).is_some_and(|v| !v.is_null());
    if let Some(s) = m.get("size").and_then(Value::as_object)
        && (1..3).contains(&["x", "y", "z"].iter().filter(|k| given(s, k)).count())
    {
        notes.push(format!("stock row {n}: size needs x, y and z, so it is left out"));
    }
    let size = m.get("size").and_then(Value::as_object).and_then(|s| {
        let x = length(s.get("x"), unit, lengths_dropped, &mut bad)?;
        let y = length(s.get("y"), unit, lengths_dropped, &mut bad)?;
        let z = length(s.get("z"), unit, lengths_dropped, &mut bad)?;
        Some([x, y, z])
    });
    let row = StockRow {
        material: text_of(m, "material", MAX_TEXT_LEN, notes),
        grade: text_of(m, "grade", MAX_TEXT_LEN, notes),
        shape: m.get("shape").and_then(Value::as_str).map(StockShape::read).unwrap_or_default(),
        size,
        diameter: length(m.get("diameter"), unit, lengths_dropped, &mut bad),
        length: length(m.get("length"), unit, lengths_dropped, &mut bad),
        wall: length(m.get("wall"), unit, lengths_dropped, &mut bad),
        inventory_id: text_of(m, "inventory_id", job::MAX_ID_LEN, notes),
        note: text_of(m, "note", MAX_TEXT_LEN, notes),
        ops: op_list(m.get("ops"), &format!("stock row {n}"), notes),
    };
    if bad {
        notes.push("a stock size that is not a positive length was left out".into());
    }
    Some(row)
}

fn minutes(v: Option<&Value>, key: &str, op: &str, notes: &mut Vec<String>) -> Option<f64> {
    let v = v.filter(|v| !v.is_null())?;
    match v.as_f64().filter(|x| x.is_finite() && *x >= 0.0 && *x <= MAX_MINUTES) {
        Some(x) => Some(x),
        None => {
            notes.push(format!("OP{op}'s {key} {v} is not a number of minutes, so it is left out"));
            None
        }
    }
}

/// An op as a number (`50`) or as text, with or without letters (`"50"`, `"50.a"`).
fn op_number(v: &Value) -> Option<(u32, Option<String>)> {
    let Value::String(s) = v else {
        return v.as_u64().and_then(|n| u32::try_from(n).ok()).map(|n| (n, None));
    };
    let (digits, letter) = match s.trim().split_once('.') {
        Some((d, l)) => (d, Some(l)),
        None => (s.trim(), None),
    };
    let fits = |l: &str| (1..=MAX_OP_LETTERS).contains(&l.len()) && l.bytes().all(|c| c.is_ascii_alphabetic());
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) || letter.is_some_and(|l| !fits(l)) {
        return None;
    }
    Some((digits.parse().ok()?, letter.map(str::to_string)))
}

fn job_op(row: &Value, notes: &mut Vec<String>) -> Option<JobOp> {
    let m = row.as_object()?;
    let (op, letter) = op_number(m.get("op")?)?;
    let shown = JobOp { op, letter: letter.clone(), ..JobOp::default() }.number();
    let machining = match m.get("machining") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => {
            notes.push(format!("OP{shown}'s machining is not true or false, so it is left out"));
            None
        }
    };
    let resource = match m.get("resource") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => match job::check_id(&format!("OP{shown}'s resource"), s) {
            Ok(r) => Some(r),
            Err(e) => {
                notes.push(e);
                None
            }
        },
        Some(_) => {
            notes.push(format!("OP{shown}'s resource is not text, so it is left out"));
            None
        }
    };
    Some(JobOp {
        op,
        letter,
        machining,
        description: text_of(m, "description", job::MAX_OP_NAME_LEN, notes),
        kind: text_of(m, "kind", MAX_TEXT_LEN, notes),
        resource,
        setup_minutes: minutes(m.get("setup_minutes"), "setup_minutes", &shown, notes),
        run_minutes: minutes(m.get("run_minutes"), "run_minutes", &shown, notes),
    })
}

fn fixture(row: &Value, notes: &mut Vec<String>) -> Option<JobFixture> {
    let m = row.as_object()?;
    let id = job::check_id("fixture id", m.get("id")?.as_str()?).ok()?;
    let link = match m.get("link") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => match job::check_link(&format!("fixture {id}'s link"), s) {
            Ok(l) => Some(l),
            Err(e) => {
                notes.push(e);
                None
            }
        },
        Some(_) => {
            notes.push(format!("fixture {id}'s link is not text, so it is left out"));
            None
        }
    };
    let ops = op_list(m.get("ops"), &format!("fixture {id}"), notes);
    Some(JobFixture { id, ops, link })
}
