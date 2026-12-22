//! What the ProShop side answers to a save that asked for a fixture number
//! ([`crate::saved::NumberAsk`]): one small file per record, left in the library folder's
//! [`ANSWERS_FOLDER`] under the record's own file name (`SAVED.md`). Millmold only reads them.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::edit::proshop_link_is_valid;
use crate::saved::MAX_TEXT_CHARS;

/// The folder, inside the fixture library's folder, the ProShop side leaves its answers in.
pub const ANSWERS_FOLDER: &str = "proshop-answers";
pub const FORMAT: &str = "millmold-fixture-answer";
pub const VERSION: u32 = 1;
/// The largest answer file read, and the most files read from the folder.
const MAX_BYTES: u64 = 64 * 1024;
const MAX_FILES: usize = 5000;

/// The ProShop side's answer to one save.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub format: String,
    pub version: u32,
    /// The library entry's id, as the record had it.
    pub fixture: String,
    /// The ProShop fixture number and its record page; both `None` when `problem` is set.
    #[serde(default)]
    pub fixture_number: Option<String>,
    #[serde(default)]
    pub proshop: Option<String>,
    /// Why there is no number, in plain words.
    #[serde(default)]
    pub problem: Option<String>,
    /// When it was answered, UTC, ISO 8601: the later of two answers for one fixture wins.
    pub answered: String,
}

impl Answer {
    /// The number and link to give the fixture; `None` for an answer that says why not.
    #[must_use]
    pub fn linked(&self) -> Option<(&str, &str)> {
        Some((self.fixture_number.as_deref()?, self.proshop.as_deref()?))
    }

    fn check(&self) -> Result<(), String> {
        let plain = |t: &str| !t.is_empty() && t.chars().count() <= MAX_TEXT_CHARS && !t.chars().any(char::is_control);
        if self.format != FORMAT || self.version != VERSION {
            return Err(format!("it is not a {FORMAT} version {VERSION} file"));
        }
        if !plain(&self.fixture) || !plain(&self.answered) || [&self.fixture_number, &self.problem].into_iter().flatten().any(|t| !plain(t)) {
            return Err("a value is empty, too long or holds control characters".into());
        }
        match (&self.fixture_number, &self.proshop, &self.problem) {
            (Some(_), Some(link), None) if proshop_link_is_valid(link) => Ok(()),
            (Some(_), Some(_), None) => Err("its ProShop link is not an https:// link the library keeps".into()),
            (None, None, Some(_)) => Ok(()),
            _ => Err("it must have a fixture number with its link, or a problem".into()),
        }
    }
}

/// The latest answer for each fixture, by fixture id, and a line for each file that couldn't be
/// read. An empty list when there are none yet.
#[must_use]
pub fn read(library: &Path) -> (Vec<Answer>, Vec<String>) {
    let folder = library.join(ANSWERS_FOLDER);
    let entries = match std::fs::read_dir(&folder) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Vec::new(), Vec::new()),
        Err(e) => return (Vec::new(), vec![format!("{} could not be read: {e}", folder.display())]),
    };
    let mut names: Vec<String> = entries
        .filter_map(|e| Some(e.ok()?.file_name().to_string_lossy().into_owned()))
        .filter(|n| !n.starts_with('.') && n.to_ascii_lowercase().ends_with(".json"))
        .collect();
    // The names start with the save's time: the newest are read when there are too many.
    names.sort_unstable_by(|a, b| b.cmp(a));
    names.truncate(MAX_FILES);
    let mut latest = std::collections::BTreeMap::<String, Answer>::new();
    let mut problems = Vec::new();
    for name in names {
        match read_one(&folder.join(&name)) {
            Ok(a) => {
                let newer = latest.get(&a.fixture).is_none_or(|held| a.answered > held.answered);
                if newer {
                    latest.insert(a.fixture.clone(), a);
                }
            }
            Err(why) => problems.push(format!("{name}: {why}")),
        }
    }
    (latest.into_values().collect(), problems)
}

fn read_one(path: &Path) -> Result<Answer, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("it is not a file".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!("it is larger than {MAX_BYTES} bytes"));
    }
    let answer: Answer = serde_json::from_slice(&bytes).map_err(|e| format!("it does not read: {e}"))?;
    answer.check().map(|()| answer)
}

#[cfg(test)]
#[path = "answers_tests.rs"]
mod tests;
