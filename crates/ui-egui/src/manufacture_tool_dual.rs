//! A tool's size as the shop says it: its own size first, the other unit in brackets
//! (`5mm [.1969]`, `.75 [19.05]`, `#7 .201 [5.11]`).
//!
//! A library that keeps its sizes in inches holds a 5 mm drill as .1969, so the number alone does
//! not say what the tool was made as. Its description does, and is believed when the size it says
//! is the tool's own; the text itself is never shown for the size.

use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::manufacture::model::{Tool, ToolKind};

use crate::length_input;

/// How far a size written in a description may be from the tool's: half of the last place of an
/// inch size to three places.
const AGREES_MM: f64 = 0.0005 * 25.4;

/// What a tool was made as.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Made {
    /// A metric size, mm.
    Metric(f64),
    /// An inch size, with its fraction, letter or number where the description has one.
    Inch(Option<String>),
}

/// What a tool of `kind`, `mm` across and described so was made as. Without a size that agrees in
/// the description, a whole tenth of a millimetre that is no whole thousandth of an inch is metric.
pub(crate) fn made(kind: ToolKind, mm: f64, description: &str) -> Made {
    // What is in brackets says what the tool is for: `DR 5mm (M6 tap)`.
    let lead = description.split('(').next().unwrap_or_default();
    let agrees = |v: f64| v > 0.0 && (v - mm).abs() <= AGREES_MM;
    let words: Vec<&str> = lead.split_whitespace().collect();
    for (i, word) in words.iter().enumerate() {
        let lower = word.trim_end_matches([',', ';']).to_lowercase();
        let (number, unit) = lower.split_at(lower.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(lower.len()));
        let next = words.get(i + 1).map(|w| w.to_lowercase());
        let metric = unit.starts_with("mm") || (unit.is_empty() && next.is_some_and(|n| n.starts_with("mm")));
        if metric
            && let Ok(size) = number.parse::<f64>()
            && agrees(size)
        {
            return Made::Metric(size);
        }
        // A metric thread: M6, M6X1.0.
        let thread = matches!(kind, ToolKind::Tap | ToolKind::ThreadMill).then(|| lower.strip_prefix('m')).flatten();
        if let Some(size) = thread.and_then(|t| t.split(['x', '-']).next()).and_then(|t| t.parse::<f64>().ok()).filter(|v| agrees(*v)) {
            return Made::Metric(size);
        }
    }
    let named = match kind {
        ToolKind::Drill | ToolKind::Reamer => words.iter().find_map(|w| named_size(w).filter(|(_, size)| agrees(*size)).map(|(name, _)| name)),
        _ => None,
    };
    match named {
        Some(name) => Made::Inch(Some(name)),
        None if whole_metric(mm) => Made::Metric(mm),
        None => Made::Inch(None),
    }
}

/// A whole tenth of a millimetre that is not also a whole thousandth of an inch (12.7 is .500).
fn whole_metric(mm: f64) -> bool {
    let whole = |v: f64| (v - v.round()).abs() < 1e-6;
    mm > 0.0 && whole(mm * 10.0) && !whole(mm / 25.4 * 1000.0)
}

/// The drill sizes of the number gauge, #1 to #60, in ten-thousandths of an inch.
const NUMBERS: [u32; 60] = [
    2280, 2210, 2130, 2090, 2055, 2040, 2010, 1990, 1960, 1935, 1910, 1890, 1850, 1820, 1800, 1770, 1730, 1695, 1660, 1610, 1590, 1570, 1540, 1520,
    1495, 1470, 1440, 1405, 1360, 1285, 1200, 1160, 1130, 1110, 1100, 1065, 1040, 1015, 995, 980, 960, 935, 890, 860, 820, 810, 785, 760, 730, 700,
    670, 635, 595, 550, 520, 465, 430, 420, 410, 400,
];

/// The letter sizes, A to Z, in thousandths of an inch.
const LETTERS: [u32; 26] =
    [234, 238, 242, 246, 250, 257, 261, 266, 272, 277, 281, 290, 295, 302, 316, 323, 332, 339, 348, 358, 368, 377, 386, 397, 404, 413];

/// A word that is a fraction, a number size or a letter size, as it is shown, and its size in mm.
fn named_size(word: &str) -> Option<(String, f64)> {
    let word = word.trim_matches(['"', ',', ';']);
    if let Some((above, below)) = word.split_once('/') {
        let (whole, above) = above.split_once('-').map_or((0.0, above), |(w, a)| (w.parse::<f64>().unwrap_or(f64::NAN), a));
        let (above, below) = (above.parse::<u32>().ok()?, below.parse::<u32>().ok().filter(|b| *b > 0)?);
        let size = (whole + f64::from(above) / f64::from(below)) * 25.4;
        return size.is_finite().then(|| (word.to_owned(), size));
    }
    if let Some(n) = word.strip_prefix('#').and_then(|n| n.parse::<usize>().ok()) {
        let size = NUMBERS.get(n.checked_sub(1)?)?;
        return Some((word.to_owned(), f64::from(*size) / 10_000.0 * 25.4));
    }
    let mut letters = word.chars();
    let (Some(letter), None) = (letters.next(), letters.next()) else { return None };
    let at = (letter.to_ascii_uppercase() as usize).checked_sub('A' as usize)?;
    let size = LETTERS.get(at).filter(|_| letter.is_ascii_alphabetic())?;
    Some((letter.to_ascii_uppercase().to_string(), f64::from(*size) / 1000.0 * 25.4))
}

/// A number with no more places than it needs, with no zero before the point in inches.
fn places(v: f64, places: usize, inch: bool) -> String {
    let text = format!("{v:.places$}");
    let text = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    match text.strip_prefix("0.").filter(|_| inch) {
        Some(rest) => format!(".{rest}"),
        None => {
            if text.is_empty() {
                "0".to_owned()
            } else {
                text.to_owned()
            }
        }
    }
}

/// A size of a tool made so, in its own unit: `5mm`, `.201`.
pub(crate) fn own(doc: &Document, made: &Made, mm: f64) -> String {
    match made {
        Made::Metric(_) => format!("{}{}", places(mm, 3, false), if length_input::unit(doc) == "in" { "mm" } else { "" }),
        Made::Inch(_) => places(mm / 25.4, 4, true),
    }
}

/// The diameter in the tool's own unit.
pub(crate) fn across(doc: &Document, made: &Made, mm: f64) -> String {
    own(doc, made, if let Made::Metric(size) = made { *size } else { mm })
}

/// The diameter in the other unit, in brackets: `[.1969]`, `[19.05]`.
pub(crate) fn other(made: &Made, mm: f64) -> String {
    match made {
        Made::Metric(size) => format!("[{}]", places(size / 25.4, 4, true)),
        Made::Inch(_) => format!("[{}]", places(mm, 2, false)),
    }
}

/// The diameter both ways, a drill's fraction, letter or number first: `#7 .201 [5.11]`.
pub(crate) fn both(doc: &Document, made: &Made, mm: f64) -> String {
    let name = if let Made::Inch(Some(name)) = made { format!("{name} ") } else { String::new() };
    format!("{name}{} {}", across(doc, made, mm), other(made, mm))
}

/// What `tool` was made as. In a metric design a size that is no whole ten-thousandth of an inch
/// is metric.
pub(crate) fn of(doc: &Document, tool: &Tool) -> Made {
    read(doc, tool.kind, tool.diameter, &tool.description)
}

/// [`of`] from the parts of a library's record.
pub(crate) fn read(doc: &Document, kind: ToolKind, mm: f64, description: &str) -> Made {
    let tenths = mm / 25.4 * 10_000.0;
    match made(kind, mm, description) {
        Made::Inch(None) if length_input::unit(doc) != "in" && (tenths - tenths.round()).abs() >= 1e-6 => Made::Metric(mm),
        made => made,
    }
}

#[cfg(test)]
#[path = "manufacture_tool_dual_tests.rs"]
mod tests;
