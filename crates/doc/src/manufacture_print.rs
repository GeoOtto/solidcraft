//! The customer prints whose callouts were put on the model (`print.to_model`), saved beside the
//! machining program as `manufacture.prints`: for each print its key (part, revision, the file's
//! SHA-256), the annotation plane holding its notes, and per balloon number the note that stands
//! for an unaccepted row, the annotation an accepted one became, and where its tolerance came from
//! (cam-plan "Print callouts onto the model"; Vera's rules on #555).
//!
//! Notes and annotations are named by id only. An id the design no longer has (deleted by hand,
//! undone) means "not on the model": readers never fail on it. Nothing in CAM reads these notes.
use serde::{Deserialize, Serialize};

/// Most prints one design keeps, and most rows one print keeps (bounds hostile input).
pub const MAX_PRINTS: usize = 64;
pub const MAX_PRINT_ROWS: usize = 2000;
/// Longest part, revision, file or SHA-256 text kept.
pub const MAX_PRINT_TEXT: usize = 200;

/// One print put on the model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PrintRecord {
    /// The part number the print is of.
    pub part: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// The print file's name as read (no folder), and its SHA-256 when known: a different
    /// SHA-256 for the same part and revision is a changed print, with a plane of its own.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// The annotation plane holding its notes (and, once accepted, its annotations).
    pub plane: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<PrintRow>,
}

/// One balloon of a print, as it stands on the model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PrintRow {
    /// The feature list's balloon number (`F<n>`).
    pub number: u32,
    /// The note standing for it while not accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<u64>,
    /// What it became once accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation: Option<PrintAnnotation>,
    /// Where its tolerance comes from, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance_from: Option<ToleranceFrom>,
    /// A person accepted it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub accepted: bool,
}

/// Where a row's tolerance comes from: printed beside the value, or the title block's default
/// for the value's decimal places as printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToleranceFrom {
    Print,
    TitleBlock,
}

/// The annotation an accepted row became: a plane's driven dimension (its constraint id), a
/// feature control frame or a datum feature (their ids).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PrintAnnotation {
    Dimension { constraint: String },
    Frame { id: u64 },
    Datum { id: u64 },
}

/// Keeps what a design read from elsewhere may hold within bounds: past [`MAX_PRINTS`] prints or
/// [`MAX_PRINT_ROWS`] rows a print are dropped, over-long text is cut, and a SHA-256 that is not
/// 64 hex digits is cleared. Returns what was changed, in words.
pub fn tidy_prints(prints: &mut Vec<PrintRecord>) -> Vec<String> {
    let mut changed = Vec::new();
    if prints.len() > MAX_PRINTS {
        changed.push(format!("{} prints past the first {MAX_PRINTS} dropped", prints.len() - MAX_PRINTS));
        prints.truncate(MAX_PRINTS);
    }
    for p in prints.iter_mut() {
        for text in [&mut p.part, &mut p.file] {
            cut(text, &mut changed);
        }
        if let Some(rev) = p.revision.as_mut() {
            cut(rev, &mut changed);
        }
        if p.sha256.as_deref().is_some_and(|h| !is_sha256(h)) {
            p.sha256 = None;
            changed.push(format!("print {}: its SHA-256 was not one, cleared", p.part));
        }
        if p.rows.len() > MAX_PRINT_ROWS {
            changed.push(format!("print {}: rows past the first {MAX_PRINT_ROWS} dropped", p.part));
            p.rows.truncate(MAX_PRINT_ROWS);
        }
        for row in &mut p.rows {
            if let Some(PrintAnnotation::Dimension { constraint }) = row.annotation.as_mut() {
                cut(constraint, &mut changed);
            }
        }
    }
    changed
}

/// Whether `h` is 64 hex digits.
pub fn is_sha256(h: &str) -> bool {
    h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())
}

fn cut(text: &mut String, changed: &mut Vec<String>) {
    if text.chars().count() > MAX_PRINT_TEXT {
        *text = text.chars().take(MAX_PRINT_TEXT).collect();
        changed.push("a print's text was cut to its longest".to_owned());
    }
}
