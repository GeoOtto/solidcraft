//! The shop's own speeds and feeds (`shop-feeds.json`): a table of the numbers the shop really
//! runs, by work material, tool type, kind of cut and tool size, read from its past programs. A new
//! operation, or one whose tool or setup material changes, starts from the table's row for it; a
//! value a person typed is never filled over.
//!
//! The file sits beside the tool libraries and stays the shop's: it is never part of SolidCraft.
//! Its rows are written in shop units, as the summary that makes them reads: `size_in` inches,
//! `sfm` surface feet per minute, `chip` inches per tooth (`"chip_is": "ipt"`) or per revolution
//! (`"ipr"`), `woc_x_dia` / `doc_x_dia` the width and depth of cut as a share of the tool's
//! diameter. Everything this module answers is SI (mm, m/min, mm/min, rpm), as the operation is.
//!
//! In order, each value comes from:
//! 1. the row for this material, tool, cut and size ([`FeedFrom::ShopRow`]),
//! 2. else the row for the nearest size the table has for that material, tool and cut, within a
//!    factor of two, its chip load scaled to this tool's size ([`FeedFrom::NearestDiameter`]),
//! 3. else, where the shop's materials file has the material, worked out from it ([`from_materials`]),
//! 4. else built-in starting values ([`FeedFrom::BuiltIn`]), so no value is ever left blank.
//!
//! The file is hostile input: a damaged row is left out and named, never a panic, and the rest of
//! the table still reads.

use serde_json::Value;
use solidcraft_cam_model::{FeedFrom, Tool, ToolKind};

use crate::feeds;
use crate::materials::{Material, Materials, ToolMaterial};

/// The file's name in the tool library folder.
pub const FILE: &str = "shop-feeds.json";
/// The format tag a file may carry; a file with another tag is refused.
pub const FORMAT: &str = "solidcraft-shop-feeds";
/// The newest version this build reads.
pub const VERSION: u64 = 1;
/// A larger file is refused unread.
pub const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;
/// Rows past this many are left out.
pub const MAX_ROWS: usize = 20_000;
/// The nearest size is used only this far from the tool's size, either way.
pub const NEAREST_RATIO: f64 = 2.0;
/// Two sizes this close (as a share) are the same size.
const SAME_SIZE: f64 = 0.01;
/// Built-in plunge feed as a share of the cutting feed, for milling tools.
pub const PLUNGE_SHARE: f64 = 0.5;

/// Built-in steps for clearing by adaptive passes, as shares of the tool's diameter: a light width
/// at one diameter deep.
const ADAPTIVE_WIDTH: f64 = 0.1;
const ADAPTIVE_DEPTH: f64 = 1.0;
/// The same for a face mill, whatever it cuts: its inserts take a wide, shallow pass, and half its
/// diameter would be the whole insert at once.
pub const FACE_MILL_DEPTH: f64 = 0.02;
/// The heaviest built-in chip load, inches.
const MAX_BUILT_IN_CHIP: f64 = 0.010;
/// The fastest spindle speed ever answered, when the machine's own is not known.
const TOP_RPM: f64 = 100_000.0;

const MM_PER_IN: f64 = 25.4;
const M_PER_FT: f64 = 0.3048;

/// How a row's chip load is counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipIs {
    PerTooth,
    PerRev,
}

/// One row of the shop's table, in the file's shop units.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub group: String,
    pub band: String,
    pub tool: String,
    pub cut: String,
    /// Tool size, inches.
    pub size_in: f64,
    /// Flutes, when the row is for one flute count only.
    pub flutes: Option<u32>,
    /// Surface feet per minute.
    pub sfm: f64,
    /// Inches per tooth or per revolution ([`Row::chip_is`]).
    pub chip: f64,
    pub chip_is: ChipIs,
    pub woc_x_dia: Option<f64>,
    pub doc_x_dia: Option<f64>,
    /// How many of the shop's parts the row was read from (more wins a tie).
    pub parts: u32,
}

impl Row {
    /// The row's words, as the form and the setup sheet show them.
    pub fn words(&self) -> String {
        let flutes = self.flutes.map(|f| format!(" · {f} flutes")).unwrap_or_default();
        format!("{} · {} · {} · {} · {}{flutes}", self.group, self.band, self.tool, self.cut, size_words(self.size_in))
    }
}

/// A size in inches as a shop says it: a common fraction when it is one, else three decimals.
pub fn size_words(inches: f64) -> String {
    for den in [2u32, 4, 8, 16, 32, 64] {
        let n = inches * f64::from(den);
        if (n - n.round()).abs() < 1e-6 {
            let n = n.round();
            let whole = (n / f64::from(den)).floor();
            let rest = n - whole * f64::from(den);
            return match (whole as i64, rest as i64) {
                (w, 0) => format!("{w}\""),
                (0, r) => format!("{r}/{den}\""),
                (w, r) => format!("{w}-{r}/{den}\""),
            };
        }
    }
    format!("{inches:.3}\"")
}

/// The table as read, and what was left out of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub rows: Vec<Row>,
    /// One line per row left out, naming it by its place and why.
    pub left_out: Vec<String>,
}

fn text_of(v: &Value, key: &str) -> Result<String, String> {
    match v.get(key).and_then(Value::as_str).map(str::trim) {
        Some(t) if !t.is_empty() && t.len() <= 80 => Ok(t.to_string()),
        _ => Err(format!("`{key}` must be a short text")),
    }
}

fn positive(v: &Value, key: &str, high: f64) -> Result<f64, String> {
    match v.get(key).and_then(Value::as_f64) {
        Some(x) if x.is_finite() && x > 0.0 && x <= high => Ok(x),
        _ => Err(format!("`{key}` must be a number above 0 and at most {high}")),
    }
}

fn share(v: &Value, key: &str, high: f64) -> Result<Option<f64>, String> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => positive(v, key, high).map(Some),
    }
}

fn row_of(v: &Value) -> Result<Row, String> {
    let chip_is = match v.get("chip_is").and_then(Value::as_str) {
        Some("ipt") => ChipIs::PerTooth,
        Some("ipr") => ChipIs::PerRev,
        _ => return Err("`chip_is` must be \"ipt\" or \"ipr\"".into()),
    };
    let flutes = match v.get("flutes") {
        None | Some(Value::Null) => None,
        Some(f) => match f.as_u64() {
            Some(n @ 1..=40) => u32::try_from(n).ok(),
            _ => return Err("`flutes` must be a whole number from 1 to 40".into()),
        },
    };
    let parts = v.get("parts").and_then(Value::as_u64).map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX));
    Ok(Row {
        group: text_of(v, "group")?,
        band: text_of(v, "band")?,
        tool: text_of(v, "tool")?,
        cut: text_of(v, "cut")?,
        size_in: positive(v, "size_in", 40.0)?,
        flutes,
        sfm: positive(v, "sfm", 10_000.0)?,
        chip: positive(v, "chip", 0.5)?,
        chip_is,
        woc_x_dia: share(v, "woc_x_dia", 1.0)?,
        doc_x_dia: share(v, "doc_x_dia", 10.0)?,
        parts,
    })
}

/// Reads a table file. The whole file is refused only when it is not a table at all (too big, not
/// JSON, no `rows`, another format or a newer version); a damaged row is left out and named.
pub fn read(bytes: &[u8]) -> Result<Table, String> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(format!("the shop speeds and feeds file is over {} MB", MAX_FILE_BYTES / (1024 * 1024)));
    }
    let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("the shop speeds and feeds file is not readable: {e}"))?;
    if v.get("format").is_some_and(|f| f.as_str() != Some(FORMAT)) {
        return Err(format!("the shop speeds and feeds file is not a {FORMAT:?} file"));
    }
    if let Some(n) = v.get("version").and_then(Value::as_u64).filter(|n| *n > VERSION) {
        return Err(format!("the shop speeds and feeds file is version {n}, made by a newer build; this one reads version {VERSION}"));
    }
    let rows = v.get("rows").and_then(Value::as_array).ok_or("the shop speeds and feeds file has no `rows` list")?;
    let mut t = Table::default();
    for (i, r) in rows.iter().enumerate() {
        if t.rows.len() >= MAX_ROWS {
            t.left_out.push(format!("rows past {MAX_ROWS} are left out"));
            break;
        }
        match row_of(r) {
            Ok(row) => t.rows.push(row),
            Err(why) => t.left_out.push(format!("row {}: {why}", i + 1)),
        }
    }
    Ok(t)
}

/// The material group and hardness band the table is kept by, from a material's words (ProShop's
/// Material and Grade, or a materials-file name). `None`: not a material the table knows.
pub fn material_group(text: &str) -> Option<(&'static str, &'static str)> {
    let t = format!(" {} ", text.to_lowercase().replace(['-', '/', ',', '(', ')'], " "));
    let has = |w: &str| t.contains(&format!(" {w} "));
    let any = |ws: &[&str]| ws.iter().any(|w| t.contains(w));
    let group = if any(&["stainless", " 303", " 304", " 316", " 17 4", " 15 5", " 416 ", " 420 ", " 440"]) {
        "Stainless steel"
    } else if any(&[
        "plastic", "nylon", "delrin", "acetal", "uhmw", "hdpe", "nylatron", "urethane", "peek", "polycarb", "acrylic", "pvc", "ptfe", "teflon",
    ]) {
        "Plastic"
    } else if any(&["bronze", "brass", "copper", "ampco"]) || has("c110") || has("c932") || has("c954") {
        // Asked before aluminum: "Aluminum Bronze" is a bronze.
        "Bronze and copper"
    } else if any(&["alum", " 6061", " 6063", " 7075", " 2024", " 5052", " mic 6", "tooling plate"]) {
        "Aluminum"
    } else if any(&[
        "steel", "1018", "1020", "1045", "1060", "4140", "4340", "8620", " a36 ", " hrs ", " crs ", " dom ", "tgps", " p20 ", " o1 ", " a2 ", " d2 ",
        " s7 ", " h13 ",
    ]) || has("p") && has("20")
    {
        "Steel"
    } else {
        return None;
    };
    Some((group, band_of(group, &t)))
}

/// The hardness band the stock is machined in. Only steels are banded; a number of 28-40 HRC is
/// pre-hard, over 40 hardened.
fn band_of(group: &str, t: &str) -> &'static str {
    if group != "Steel" && group != "Stainless steel" {
        return "as supplied";
    }
    let words: Vec<&str> = t.split_whitespace().collect();
    for (i, w) in words.iter().enumerate() {
        let rc = |x: &str| matches!(x, "rc" | "hrc" | "r c");
        let n = w.trim_start_matches("hrc").trim_start_matches("rc").parse::<u32>().ok();
        let near = (i > 0 && rc(words[i - 1])) || words.get(i + 1).is_some_and(|x| rc(x)) || w.starts_with("rc") || w.starts_with("hrc");
        if let (Some(n), true) = (n, near) {
            if n > 40 && n < 75 {
                return "hardened (over 40 HRC)";
            }
            if (28..=40).contains(&n) {
                return "pre-hard (28-40 HRC)";
            }
        }
    }
    if t.contains("pre hard")
        || t.contains("prehard")
        || t.contains("heat treat")
        || t.contains(" ht ")
        || t.contains(" p20 ")
        || t.contains(" p 20 ")
        // "4140 PH", "4140 PHT", "4140 HTSR". On a stainless "PH" is the grade's own name (17-4 PH).
        || group == "Steel" && [" ph ", " pht ", " htsr "].iter().any(|w| t.contains(w))
    {
        return "pre-hard (28-40 HRC)";
    }
    "as supplied"
}

/// The table's word for a tool type; `None` for a probe, which has no cutting speed.
pub fn tool_words(kind: ToolKind) -> Option<&'static str> {
    Some(match kind {
        ToolKind::FlatEndMill | ToolKind::BullNoseEndMill | ToolKind::TaperedMill | ToolKind::LollipopMill => "end mill",
        ToolKind::BallEndMill => "ball mill",
        ToolKind::FaceMill => "face mill",
        ToolKind::ChamferMill | ToolKind::CounterSink => "chamfer mill",
        ToolKind::DovetailMill => "dovetail mill",
        ToolKind::SlotMill => "slot mill",
        ToolKind::Drill | ToolKind::SpotDrill | ToolKind::CenterDrill | ToolKind::CounterBore => "drill",
        ToolKind::Reamer => "reamer",
        ToolKind::BoringBar => "boring bar",
        ToolKind::ThreadMill => "thread mill",
        ToolKind::Tap => "tap",
        ToolKind::Other => "other tool",
        ToolKind::Probe => return None,
    })
}

/// What a tool is made of: its record's words, else what its kind usually is. A drill, reamer or
/// tap that doesn't say is taken for high-speed steel, the slower guess; a mill for carbide.
pub fn tool_material(tool: &Tool) -> ToolMaterial {
    use ToolKind::{CenterDrill, CounterBore, CounterSink, Drill, Reamer, SpotDrill, Tap};
    tool.material.as_deref().and_then(ToolMaterial::from_text).unwrap_or(match tool.kind {
        Drill | SpotDrill | CenterDrill | CounterBore | CounterSink | Reamer | Tap => ToolMaterial::Hss,
        _ => ToolMaterial::Carbide,
    })
}

/// What the table is asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct Query {
    /// The material's group and band ([`material_group`]); `None` when the material is not known.
    pub material: Option<(String, String)>,
    /// The table's tool word ([`tool_words`]).
    pub tool: String,
    /// The kind of cut: `"holes"`, `"adaptive"`, `"3D finishing"` or `"2D and other"`.
    pub cut: String,
    /// Tool diameter, mm.
    pub diameter: f64,
    pub flutes: u32,
    /// What the tool is made of ([`tool_material`]), for the built-in speeds.
    pub made_of: ToolMaterial,
    /// What the tool's own record says of its material ([`record_says`]).
    pub says: RecordSays,
    /// A tap's thread pitch, mm: it feeds exactly one pitch a turn, whatever a row says.
    pub tap_pitch: Option<f64>,
    /// The machine's top spindle speed, when known.
    pub max_rpm: Option<f64>,
}

/// One value the table gives, and where it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Given {
    pub value: f64,
    pub from: FeedFrom,
}

/// The table's answer for one operation. Speeds and feeds are always given, and an adaptive cut's
/// steps; another cut's steps only where the row has them.
#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    /// m/min.
    pub surface_speed: f64,
    /// mm per tooth or per revolution.
    pub chip: f64,
    pub chip_is: ChipIs,
    /// The feed for each turn of the spindle, mm: the feed that goes with a speed typed by hand.
    pub feed_per_rev: f64,
    pub spindle_rpm: Given,
    /// mm/min.
    pub cutting_feed: Given,
    /// mm/min.
    pub plunge_feed: Given,
    /// mm.
    pub stepover: Option<Given>,
    /// mm.
    pub stepdown: Option<Given>,
    /// The table row the speeds came from; `None` for built-in ones.
    pub row: Option<Row>,
    /// Whether the row's speed was held for a high-speed steel or cobalt tool; `None` where there
    /// was nothing to hold.
    pub hold: Option<Hold>,
    /// Plain notes: the speed held to the machine's top speed, a material not known.
    pub notes: Vec<String>,
}

/// Whether a row is for this query's material, tool and cut (and flutes, when the row names any).
fn same_kind(r: &Row, q: &Query, group: &str, band: &str) -> bool {
    r.group.eq_ignore_ascii_case(group)
        && r.band.eq_ignore_ascii_case(band)
        && r.tool.eq_ignore_ascii_case(&q.tool)
        && r.cut.eq_ignore_ascii_case(&q.cut)
        && r.flutes.is_none_or(|f| f == q.flutes)
}

/// The best row: the same size if the table has it, else the nearest size within
/// [`NEAREST_RATIO`]; a row for this flute count beats one for any, then more parts.
/// What a tool's record says of what the tool is made of, as far as its speed goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordSays {
    /// Nothing: a guess from its kind never slows a tool without a word.
    Nothing,
    /// High-speed steel or cobalt: slower than the carbide the table's speeds are for.
    Slow(ToolMaterial),
    /// Carbide, carbide tipped, inserts, diamond, or words not known: the row's speed is its own.
    Other,
}

/// What `tool`'s record says of its material, from that field alone.
#[must_use]
pub fn record_says(tool: &Tool) -> RecordSays {
    let words = tool.material.as_deref().unwrap_or_default().to_lowercase();
    if words.trim().is_empty() {
        return RecordSays::Nothing;
    }
    let faster = ["carbide", "tipped", "insert", "index", "diamond", "pcd", "cbn", "ceramic", "cermet"].iter().any(|w| words.contains(w));
    match ToolMaterial::from_text(&words) {
        Some(m @ (ToolMaterial::Hss | ToolMaterial::Cobalt)) if !faster => RecordSays::Slow(m),
        _ => RecordSays::Other,
    }
}

/// What became of a table row's speed for a tool the row's speed may be too fast for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    /// Held down to this material's speed.
    Held(ToolMaterial),
    /// Such a tool, but no speed is known to hold it to: the row's stands.
    NotKnown(ToolMaterial),
    /// The tool's record doesn't say what it is made of: the row's stands.
    NotSaid,
}

/// The speed (surface feet per minute) a tool of high-speed steel or cobalt is held to in a
/// material of the table; `None` where none is known. A tap has none: a row's speed for one is
/// already such a tap's.
fn slow_speed(group: &str, band: &str, tool: &str, made_of: ToolMaterial) -> Option<f64> {
    const KNOWN: [&str; 5] = ["Aluminum", "Plastic", "Bronze and copper", "Steel", "Stainless steel"];
    (tool != "tap" && KNOWN.contains(&group)).then(|| built_in(Some(group), band, tool, made_of, false).0)
}

/// `sfm` of a table row as `q`'s tool may run it.
fn held(sfm: f64, group: &str, band: &str, q: &Query) -> (f64, Option<Hold>) {
    match q.says {
        _ if q.tool == "tap" => (sfm, None),
        RecordSays::Other => (sfm, None),
        RecordSays::Nothing => (sfm, Some(Hold::NotSaid)),
        RecordSays::Slow(m) => match slow_speed(group, band, &q.tool, m) {
            Some(slow) if slow < sfm => (slow, Some(Hold::Held(m))),
            Some(_) => (sfm, None),
            None => (sfm, Some(Hold::NotKnown(m))),
        },
    }
}

fn rpm_at(sfm: f64, diameter: f64) -> f64 {
    sfm * M_PER_FT * 1000.0 / (std::f64::consts::PI * diameter)
}

/// The spindle speed `tool` would get now where `from` (a row of the table, as it was filled in)
/// gave it a faster one; `None` where the row's speed is the tool's own, or nothing is known to
/// hold it to. Reads no file: the row's words hold its material.
#[must_use]
pub fn held_rpm(tool: &Tool, from: &FeedFrom, max_rpm: Option<f64>) -> Option<(ToolMaterial, f64)> {
    let RecordSays::Slow(m) = record_says(tool) else { return None };
    let (FeedFrom::ShopRow { row } | FeedFrom::NearestDiameter { row, .. }) = from else { return None };
    let mut words = row.split(" · ");
    let slow = slow_speed(words.next()?, words.next()?, tool_words(tool.kind)?, m)?;
    let rpm = rpm_at(slow, tool.diameter);
    let top = max_rpm.filter(|r| r.is_finite() && *r > 0.0).unwrap_or(f64::INFINITY);
    (rpm.is_finite() && rpm > 0.0).then_some((m, rpm.min(top)))
}

fn best_row<'a>(table: &'a Table, q: &Query, group: &str, band: &str) -> Option<(&'a Row, bool)> {
    let size_in = q.diameter / MM_PER_IN;
    let mut best: Option<(&Row, f64)> = None;
    for r in table.rows.iter().filter(|r| same_kind(r, q, group, band)) {
        let ratio = (r.size_in / size_in).max(size_in / r.size_in);
        if ratio > NEAREST_RATIO {
            continue;
        }
        let better = match best {
            None => true,
            Some((b, br)) => {
                let (same, bsame) = (ratio - 1.0 < SAME_SIZE, br - 1.0 < SAME_SIZE);
                if same != bsame {
                    same
                } else if !same && (ratio - br).abs() > 1e-9 {
                    ratio < br
                } else if r.flutes.is_some() != b.flutes.is_some() {
                    r.flutes.is_some()
                } else {
                    r.parts > b.parts
                }
            }
        };
        if better {
            best = Some((r, ratio));
        }
    }
    best.map(|(r, ratio)| (r, ratio - 1.0 < SAME_SIZE))
}

/// Built-in starting values for a material group: (surface speed sfm, chip load as a share of the
/// diameter per tooth for milling, per revolution for holes). Generic starting points for the
/// tool's own material, meant to be safe rather than fast.
fn built_in(group: Option<&str>, band: &str, tool: &str, made_of: ToolMaterial, holes: bool) -> (f64, f64) {
    let (sfm, mill, hole) = match group {
        Some("Aluminum") => (800.0, 0.008, 0.015),
        Some("Plastic") => (600.0, 0.008, 0.015),
        Some("Bronze and copper") => (400.0, 0.005, 0.010),
        Some("Steel") => (350.0, 0.004, 0.008),
        Some("Stainless steel") => (250.0, 0.003, 0.006),
        // A material not known may be titanium or Inconel: slow and light.
        _ => (100.0, 0.003, 0.006),
    };
    let hard = match band {
        b if b.starts_with("pre-hard") => 0.7,
        b if b.starts_with("hardened") => 0.4,
        _ => 1.0,
    };
    // Drills run slower than end mills, reamers slower still, and taps slowest.
    let slower = match tool {
        "drill" => 0.6,
        "reamer" => 0.3,
        "tap" => 0.1,
        _ => 1.0,
    };
    // High-speed steel runs at about a third of carbide's speed. A tap's share above is already a
    // high-speed steel tap's.
    let made_of = match made_of {
        _ if tool == "tap" => 1.0,
        ToolMaterial::Carbide | ToolMaterial::Insert => 1.0,
        ToolMaterial::Cobalt => 0.45,
        ToolMaterial::Hss => 0.35,
    };
    (sfm * hard * slower * made_of, if holes { hole } else { mill } * hard)
}

/// What the table gives for `q`. Without a table to read, `table` is why, in plain words.
pub fn suggest(table: Result<&Table, &str>, q: &Query) -> Suggestion {
    let mut notes = Vec::new();
    let diameter = if q.diameter.is_finite() && q.diameter > 0.0 { q.diameter } else { 1.0 };
    let size_in = diameter / MM_PER_IN;
    let holes = q.cut == "holes";
    let flutes = f64::from(q.flutes.max(1));
    let found = match (&q.material, table) {
        (Some((g, b)), Ok(t)) => best_row(t, q, g, b),
        _ => None,
    };
    let mut hold = None;
    let (sfm, chip_in, chip_is, from, steps) = match found {
        Some((r, same)) => {
            let from = if same {
                FeedFrom::ShopRow { row: r.words() }
            } else {
                FeedFrom::NearestDiameter { row: r.words(), row_diameter: r.size_in * MM_PER_IN }
            };
            // A chip load grows with the tool: the nearest size's is scaled to this one.
            let chip = if same { r.chip } else { r.chip * size_in / r.size_in };
            let (sfm, how) = held(r.sfm, &r.group, &r.band, q);
            hold = how;
            (sfm, chip, r.chip_is, from, Some((r.woc_x_dia, r.doc_x_dia)))
        }
        None => {
            let (group, band) = match &q.material {
                Some((g, b)) => (Some(g.as_str()), b.as_str()),
                None => (None, "as supplied"),
            };
            let why = match (&q.material, table) {
                (_, Err(why)) => why.to_string(),
                (None, _) => "the setup's material is not known to the table; careful starting values".to_string(),
                (Some((g, b)), Ok(_)) => format!("the shop's table has no {} {} row near {} for {g} ({b})", q.tool, q.cut, size_words(size_in)),
            };
            let (sfm, share) = built_in(group, band, &q.tool, q.made_of, holes);
            let chip_is = if holes { ChipIs::PerRev } else { ChipIs::PerTooth };
            (sfm, (share * size_in).min(MAX_BUILT_IN_CHIP), chip_is, FeedFrom::BuiltIn { why }, None)
        }
    };
    let surface_speed = sfm * M_PER_FT;
    let chip = chip_in * MM_PER_IN;
    let mut rpm = rpm_at(sfm, diameter);
    if let Some(max) = q.max_rpm.filter(|m| m.is_finite() && *m > 0.0 && rpm > *m) {
        notes.push(format!("held to the machine's top speed, {max:.0} rpm, with the chip load kept"));
        rpm = max;
    }
    // Whole rpm, but never rounded down to a stopped spindle.
    let rpm = if rpm.is_finite() { rpm.round().clamp(1.0, TOP_RPM) } else { 1.0 };
    let pitch = q.tap_pitch.filter(|p| p.is_finite() && *p > 0.0);
    let (chip, chip_is) = pitch.map_or((chip, chip_is), |p| (p, ChipIs::PerRev));
    let per_rev = match chip_is {
        ChipIs::PerTooth => chip * flutes,
        ChipIs::PerRev => chip,
    };
    let feed = rpm * per_rev;
    let (plunge, plunge_from) =
        if holes { (feed, from.clone()) } else { (feed * PLUNGE_SHARE, FeedFrom::BuiltIn { why: "half the cutting feed".into() }) };
    // An adaptive cut always gets its steps, so a changed tool never keeps the last tool's; other
    // cuts only where the table has them.
    let adaptive = q.cut == "adaptive";
    let step = |share: Option<f64>, start: f64, words: &str| match share {
        Some(s) => Some(Given { value: s * diameter, from: from.clone() }),
        None if adaptive => Some(Given { value: start * diameter, from: FeedFrom::BuiltIn { why: words.into() } }),
        None => None,
    };
    let (woc, doc) = steps.unwrap_or((None, None));
    // The shop's depth for a face mill stands on its adaptive rows alone, and holds for any cut.
    let faces = q.tool == "face mill";
    let deep = (faces && doc.is_none())
        .then(|| {
            let (Some((g, b)), Ok(t)) = (&q.material, table) else { return None };
            let of = Query { cut: "adaptive".into(), ..q.clone() };
            let (r, _) = best_row(t, &of, g, b)?;
            Some(Given { value: r.doc_x_dia? * diameter, from: FeedFrom::ShopRow { row: r.words() } })
        })
        .flatten();
    let stepover = step(woc, ADAPTIVE_WIDTH, "a tenth of the tool's diameter");
    let stepdown = match (step(doc, ADAPTIVE_DEPTH, "one tool diameter deep"), deep) {
        (_, Some(d)) => Some(d),
        (_, None) if faces && doc.is_none() => {
            Some(Given { value: FACE_MILL_DEPTH * diameter, from: FeedFrom::BuiltIn { why: "a fiftieth of the face mill's diameter".into() } })
        }
        (s, None) => s,
    };
    Suggestion {
        surface_speed,
        chip,
        chip_is,
        feed_per_rev: per_rev,
        spindle_rpm: Given { value: rpm, from: from.clone() },
        cutting_feed: Given { value: feed, from: from.clone() },
        plunge_feed: Given { value: plunge, from: plunge_from },
        stepover,
        stepdown,
        row: found.map(|(r, _)| r.clone()),
        hold,
        notes,
    }
}

/// A reamer's share of a drill's surface speed, the one the built-in numbers keep too.
const REAMER_SHARE: f64 = 0.5;

/// The speeds and feeds for `tool` worked out from the shop's materials file, in place of the
/// built-in ones in `s`, whose steps stay. `None` when the file has no numbers for this material
/// cut by what the tool is made of: another tool material's are never taken for it. The file has
/// one surface speed for each, a drill's or an end mill's, so a tap gets nothing from it (that
/// speed breaks taps) and a reamer runs at [`REAMER_SHARE`] of it.
pub fn from_materials(s: &Suggestion, tool: &Tool, material: &Material, materials: &Materials, max_rpm: Option<f64>) -> Option<Suggestion> {
    if tool.kind == ToolKind::Tap {
        return None;
    }
    let made_of = tool_material(tool);
    let near = match made_of {
        ToolMaterial::Cobalt => ToolMaterial::Hss,
        ToolMaterial::Insert => ToolMaterial::Carbide,
        same => same,
    };
    let data = [made_of, near].into_iter().find_map(|m| material.cutting.iter().find(|c| c.tool_material == m))?;
    let mut data = data.clone();
    let mut notes = s.notes.clone();
    if tool.kind == ToolKind::Reamer {
        data.speed.low *= REAMER_SHARE;
        data.speed.high *= REAMER_SHARE;
        notes.push("half the materials file's cutting speed, for a reamer".into());
    }
    let only = Material { cutting: vec![data], ..material.clone() };
    let bare = Tool { presets: Vec::new(), ..tool.clone() };
    let e = feeds::expected(&bare, Some(&only), materials, feeds::Cut::default(), feeds::Limits { max_rpm, max_feed: None })?;
    let good = |v: f64| v.is_finite() && v > 0.0;
    if !(good(e.rpm) && good(e.feed) && good(e.plunge)) {
        return None;
    }
    let rpm = e.rpm.round().clamp(1.0, TOP_RPM);
    let per_rev = e.feed / e.rpm;
    let from = FeedFrom::MaterialsFile { material: material.name.clone() };
    let given = |value: f64| Given { value, from: from.clone() };
    let chip = if s.chip_is == ChipIs::PerTooth { per_rev / f64::from(tool.flutes.max(1)) } else { per_rev };
    Some(Suggestion {
        surface_speed: rpm * std::f64::consts::PI * tool.diameter / 1000.0,
        chip,
        feed_per_rev: per_rev,
        spindle_rpm: given(rpm),
        cutting_feed: given(rpm * per_rev),
        plunge_feed: given(rpm * e.plunge / e.rpm),
        row: None,
        notes,
        ..s.clone()
    })
}

#[cfg(test)]
#[path = "shop_feeds_tests.rs"]
mod tests;
