//! The part's stock sizes from ProShop, read from a small file its tools leave on the shop's
//! drive (`PART-STOCK.md`; proshop-project issue #49). George, 2026-12-23, on New Setup's fixed
//! size stock: "they should fill from proshop". Millmold only reads it: nothing goes back to
//! ProShop, and with no file, or a damaged one, a setup works as it does without.
//!
//! The file is found by folder, never by matching part numbers: with the shop's customers folder
//! `K:\Jobs`, the part at `K:\Jobs\<customer>\<part>` has `K:\<app> Part Stock\<customer>\<part>.json`.
//! Reading a network drive can take seconds, so call [`read`] off the window thread.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::JobContext;

/// The `format` a part stock file must carry.
pub const PART_STOCK_FORMAT: &str = "millmold-part-stock";
/// The newest `version` this reader knows.
pub const PART_STOCK_VERSION: u64 = 1;
/// The largest file read, in bytes.
const MAX_BYTES: u64 = 1024 * 1024;
/// The most stock rows kept from each list.
pub const MAX_ROWS: usize = 64;
/// The most notes kept from a row.
const MAX_NOTES: usize = 16;
/// The longest text kept, in characters.
const MAX_TEXT: usize = 200;
/// The largest size believed, in mm (about 65 ft): more is a typing slip.
const MAX_SIZE: f64 = 20_000.0;

/// A part's stock as ProShop has it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PartStock {
    /// ProShop's part number, for showing.
    pub part: String,
    /// When it was read from ProShop (ISO 8601), as the file says.
    pub read_at: String,
    /// The Part's own stock rows, in ProShop's order.
    pub part_rows: Vec<StockRow>,
    /// The Work Order the file was written for, and that Work Order's rows.
    pub work_order: Option<(String, Vec<StockRow>)>,
}

/// The shape of a stock row, sizes in mm. A size that ProShop doesn't have, or that couldn't be
/// read, is `None`: never 0 and never guessed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StockShape {
    /// Plate, flat or square bar. Which way it sits on the machine isn't said.
    Box {
        height: Option<f64>,
        width: Option<f64>,
        length: Option<f64>,
    },
    Round {
        diameter: Option<f64>,
        length: Option<f64>,
    },
    Tube {
        diameter: Option<f64>,
        wall: Option<f64>,
        length: Option<f64>,
    },
    /// Angle, hex, custom: [`StockRow::words`] says what the planner typed.
    Other,
}

/// One Part Stock row: the stock as planned, as bought or sawn. Nearly always for one part, but
/// nothing in ProShop holds it to that: a sheet for many parts reads the same, so show
/// [`StockRow::words`] and [`StockRow::parts_per_length`] with it.
#[derive(Clone, Debug, PartialEq)]
pub struct StockRow {
    pub shape: StockShape,
    /// The sizes as the planner typed them.
    pub typed: String,
    /// ProShop's stock type, such as `Rectangular Bar`.
    pub stock_type: String,
    pub material: String,
    pub grade: String,
    pub spec: String,
    /// How many parts one length makes, when the planner said; hardly ever filled.
    pub parts_per_length: String,
    /// The row's own note.
    pub row_note: String,
    /// False when ProShop's side wasn't sure how to read the row, or a size was left out here.
    pub sure: bool,
    /// Why it isn't sure.
    pub notes: Vec<String>,
}

impl StockRow {
    /// The row in a few words for a list or a hover: `0.75 x 5.625 x 8.0, Rectangular Bar, 1018`.
    pub fn words(&self) -> String {
        let material = if self.grade.is_empty() { &self.material } else { &self.grade };
        let parts: Vec<&str> =
            [&self.typed, &self.stock_type, material, &self.row_note].into_iter().map(String::as_str).filter(|t| !t.is_empty()).collect();
        parts.join(", ")
    }
}

impl PartStock {
    /// The rows that count for a design opened for `job`, and where they are from: its Work
    /// Order's own when the file has them, else the Part's. None when the job names another part
    /// than the file, or the file names none: it is named after the part's folder, which alone
    /// doesn't prove the part. A design opened by hand has no job to check, so show
    /// [`PartStock::part`] and [`PartStock::read_at`] with the rows.
    pub fn rows_for(&self, job: &JobContext) -> (RowsFrom, &[StockRow]) {
        let same = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
        if self.part.is_empty() || job.part_number.as_deref().is_some_and(|p| !same(p, &self.part)) {
            return (RowsFrom::Part, &[]);
        }
        match (&self.work_order, job.work_order.as_deref()) {
            (Some((number, rows)), Some(asked)) if !rows.is_empty() && same(number, asked) => (RowsFrom::WorkOrder, rows),
            _ => (RowsFrom::Part, &self.part_rows),
        }
    }
}

/// Which record's rows [`PartStock::rows_for`] gave. A Work Order's row is the one that gets
/// ordered, so a design opened for a Work Order that got the Part's should say so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowsFrom {
    WorkOrder,
    Part,
}

/// Where the part's stock file would be: from the job's sheet folder when the design was opened
/// from ProShop, else from `design`, the path of the design or model that is open. `customers` is
/// the shop's folder of customers (Preferences), whose folders hold a folder per part; the stock
/// files are in `<app> Part Stock` beside it, laid out the same way (`app` is the same for a preview of it). `None` when no customers
/// folder is set or neither path is in a part's folder there. Whether the file is there is
/// [`read`]'s question.
pub fn find(job: &JobContext, design: Option<&str>, customers: &str, app: &str) -> Option<PathBuf> {
    let file = |path| file_for(path, customers, app);
    job.sheet_folder.as_deref().and_then(file).or_else(|| design.and_then(file)).map(PathBuf::from)
}

const SEPARATORS: [char; 2] = ['\\', '/'];

/// The stock file of the part whose folder `path` is inside, with `path`'s own way of writing the
/// customers folder. Folders are compared one by one, whatever their capitals, split at `\` or `/`
/// whatever system reads them.
fn file_for(path: &str, customers: &str, app: &str) -> Option<String> {
    let customers = customers.trim().trim_end_matches(SEPARATORS);
    let wanted = customers.split(SEPARATORS).count();
    let mut names = path.split(SEPARATORS);
    // The customers folder must be the start of the path: a copy of it elsewhere is not it.
    if customers.is_empty() || !customers.split(SEPARATORS).all(|w| names.next().is_some_and(|n| n.eq_ignore_ascii_case(w))) {
        return None;
    }
    // Something must follow the part's name, or it is a file lying in the customer's folder.
    let (customer, part, _) = (names.next()?, names.next()?, names.next()?);
    let plain = |n: &str| !n.trim().is_empty() && n != "." && n != "..";
    if !plain(customer) || !plain(part) {
        return None;
    }
    // Beside the customers folder: its path up to the separator before its last name, which it
    // must have (a whole drive has nothing beside it).
    let (at, sep) = path.match_indices(SEPARATORS).nth(wanted.checked_sub(2)?)?;
    let root = path.get(..at)?;
    Some(format!("{root}{sep}{app} Part Stock{sep}{customer}{sep}{part}.json"))
}

/// Reads a part stock file. `Ok(None)` when there is no such file, the usual case for a part never
/// opened from ProShop. `Err` says why a file that is there can't be used.
pub fn read(path: &Path) -> Result<Option<PartStock>, String> {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("the part's stock file could not be opened: {e}")),
    };
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err("the part's stock file is not a file".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| format!("the part's stock file could not be read: {e}"))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("the part's stock file is too large".into());
    }
    parse(&bytes).map(Some)
}

/// [`read`]'s parsing. A field of the wrong kind is left out; only a file that isn't this format,
/// or is a newer one, is refused.
pub fn parse(bytes: &[u8]) -> Result<PartStock, String> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("the part's stock file is damaged: {e}"))?;
    if v.get("format").and_then(Value::as_str) != Some(PART_STOCK_FORMAT) {
        return Err("this is not a part stock file".into());
    }
    match v.get("version").and_then(Value::as_u64) {
        Some(1..=PART_STOCK_VERSION) => {}
        Some(n) if n > PART_STOCK_VERSION => return Err(format!("the part's stock file is version {n}, newer than this program reads")),
        _ => return Err("the part's stock file has no version".into()),
    }
    let work_order = v.get("work_order").and_then(|w| {
        let number = text(w, "number");
        (!number.is_empty()).then(|| (number, rows(w.get("stock"))))
    });
    Ok(PartStock { part: text(&v, "part"), read_at: text(&v, "read_at"), part_rows: rows(v.get("part_stock")), work_order })
}

fn rows(list: Option<&Value>) -> Vec<StockRow> {
    list.and_then(Value::as_array).into_iter().flatten().filter(|r| r.is_object()).take(MAX_ROWS).map(row).collect()
}

fn row(r: &Value) -> StockRow {
    let mut notes: Vec<String> = r
        .get("notes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(clean)
        .filter(|n| !n.is_empty())
        .take(MAX_NOTES)
        .collect();
    let mut sure = r.get("sure").and_then(Value::as_bool).unwrap_or(false);
    // Without its unit a length means nothing: never taken as inches.
    let unit = match r.get("unit").and_then(Value::as_str) {
        Some("in") => Some(25.4),
        Some("mm") => Some(1.0),
        _ => None,
    };
    let mut size = |name: &str| -> Option<f64> {
        let given = r.get(name).filter(|v| !v.is_null())?;
        let read = given.as_f64().zip(unit).map(|(v, mm)| v * mm).filter(|v| v.is_finite() && *v > 0.0 && *v <= MAX_SIZE);
        if read.is_none() {
            sure = false;
            let why = if unit.is_none() { "its unit is not given" } else { "it is not a size" };
            notes.push(format!("The {name} was left out: {why}."));
        }
        read
    };
    let shape = match r.get("shape").and_then(Value::as_str) {
        Some("box") => StockShape::Box { height: size("height"), width: size("width"), length: size("length") },
        Some("round") => StockShape::Round { diameter: size("diameter"), length: size("length") },
        Some("tube") => {
            let (diameter, wall, length) = (size("diameter"), size("wall"), size("length"));
            // A wall of half the diameter or more leaves no hole.
            let hollow = |w: &f64| diameter.is_none_or(|d| 2.0 * w < d);
            if wall.is_some_and(|w| !hollow(&w)) {
                sure = false;
                notes.push("The wall was left out: it is half the diameter or more.".into());
            }
            StockShape::Tube { diameter, wall: wall.filter(hollow), length }
        }
        _ => StockShape::Other,
    };
    StockRow {
        shape,
        typed: text(r, "typed"),
        stock_type: text(r, "stock_type"),
        material: text(r, "material"),
        grade: text(r, "grade"),
        spec: text(r, "spec"),
        parts_per_length: text(r, "parts_per_length"),
        row_note: text(r, "row_note"),
        sure,
        notes,
    }
}

fn text(v: &Value, name: &str) -> String {
    v.get(name).and_then(Value::as_str).map(clean).unwrap_or_default()
}

/// One line of printable text, no longer than [`MAX_TEXT`].
fn clean(t: &str) -> String {
    let line: String = t.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    line.trim().chars().take(MAX_TEXT).collect()
}

#[cfg(test)]
#[path = "part_stock_tests.rs"]
mod tests;
