//! What a fixture saved back to the library from a design tells the ProShop side
//! (`cam.fixtures.save_from_design`, plan "Library fixtures linked into Design", piece 5;
//! proshop-project issue #26: every fixture links to its ProShop record page).
//!
//! Millmold never writes to ProShop. After a save, it leaves one small file per save in the
//! library folder's [`PENDING_FOLDER`], in our own neutral format ([`FixtureSaved`],
//! `"millmold-fixture-saved"` version 1, described in `SAVED.md`), and the ProShop project's tools
//! attach the new model to the fixture's record under their own rules. This module also holds the
//! rule for which ProShop link a saved fixture keeps ([`proshop_for_save`]).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use solidcraft_cam_model::FixtureDef;

use crate::edit::proshop_link_is_valid;

/// The folder, inside the fixture library's folder, the records are left in.
pub const PENDING_FOLDER: &str = "proshop-pending";
/// The record's format tag.
pub const FORMAT: &str = "millmold-fixture-saved";
/// The record's version. A reader refuses a higher one; fields may be added within it.
pub const VERSION: u32 = 1;
/// The longest name, id or path a record keeps, in characters.
pub const MAX_TEXT_CHARS: usize = 500;

/// One save of a fixture to the library, for the ProShop side.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FixtureSaved {
    pub format: String,
    pub version: u32,
    /// The library entry's id and name, as saved.
    pub fixture: String,
    pub name: String,
    /// The fixture's ProShop record page (`https://` only); `None` when it has none, and then the
    /// ProShop side has nothing to attach the model to.
    #[serde(default)]
    pub proshop: Option<String>,
    /// The model file written, relative to the library folder, with `/` between folders.
    pub model: String,
    /// SHA-256 hex of the model file's bytes.
    pub sha256: String,
    /// True when it replaced the entry's model (other jobs see "changed"); false for a new entry.
    pub replaced: bool,
    /// When it was saved, UTC, ISO 8601 (`2026-12-21T14:05:09Z`).
    pub saved: String,
}

impl FixtureSaved {
    /// A record with the format and version filled in.
    #[must_use]
    pub fn new(fixture: &FixtureDef, proshop: Option<String>, model: String, sha256: String, replaced: bool, saved: String) -> Self {
        Self {
            format: FORMAT.into(),
            version: VERSION,
            fixture: fixture.id.clone(),
            name: fixture.name.clone(),
            proshop,
            model,
            sha256,
            replaced,
            saved,
        }
    }

    /// Why it can't be written, in plain words, or `None`: a known format and version, short text
    /// with no control characters, a link the library keeps, a plain relative model path and a
    /// SHA-256 of 64 hex digits.
    #[must_use]
    pub fn problem(&self) -> Option<String> {
        let plain = |t: &str| !t.is_empty() && t.chars().count() <= MAX_TEXT_CHARS && !t.chars().any(char::is_control);
        if self.format != FORMAT || self.version != VERSION {
            return Some(format!("it is not a {FORMAT} version {VERSION} record"));
        }
        if !plain(&self.fixture) || !plain(&self.name) || !plain(&self.saved) {
            return Some("its fixture id, name or time is empty, too long or holds control characters".into());
        }
        if self.proshop.as_deref().is_some_and(|l| !proshop_link_is_valid(l)) {
            return Some("its ProShop link is not an https:// link the library keeps".into());
        }
        let parts_ok = self.model.split('/').all(|p| !p.is_empty() && p != "." && p != ".." && !p.contains(['\\', ':']));
        if !plain(&self.model) || self.model.starts_with('/') || !parts_ok {
            return Some(format!("its model path {:?} is not a plain path inside the library folder", self.model));
        }
        if self.sha256.len() != 64 || !self.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some("its SHA-256 is not 64 hex digits".into());
        }
        None
    }
}

/// The ProShop link a fixture saved from a design keeps: the one `given` with the save when there
/// is one (it must be a link the library keeps), else the link of the entry it `replaced`, else
/// the link of the library entry the design's copy came `from`. `Err` names a bad given link.
/// `Ok(None)` means no link: the caller says so (George's rule is that every fixture has one).
pub fn proshop_for_save(given: Option<&str>, replaced: Option<&FixtureDef>, from: Option<&FixtureDef>) -> Result<Option<String>, String> {
    if let Some(link) = given.map(str::trim).filter(|l| !l.is_empty()) {
        return if proshop_link_is_valid(link) {
            Ok(Some(link.to_string()))
        } else {
            Err("the ProShop link must start with https:// and have no spaces".into())
        };
    }
    let kept = |d: Option<&FixtureDef>| d.and_then(|d| d.proshop.clone()).filter(|l| proshop_link_is_valid(l));
    Ok(kept(replaced).or_else(|| kept(from)))
}

/// The file name a record is written under: its UTC time with `:` taken out, then the fixture id
/// with anything but letters, digits, `-` and `_` made `_`, so two saves never share a name and
/// the name is safe on every system.
#[must_use]
pub fn file_name(record: &FixtureSaved) -> String {
    let stamp: String = record.saved.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    let id: String = record.fixture.chars().take(80).map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    format!("{stamp} {id}.json")
}

/// Writes `record` into `library`'s [`PENDING_FOLDER`] (made when missing), whole or not at all
/// (a temporary file renamed into place), and never over another record. Returns the file
/// written.
///
/// # Errors
/// [`FixtureSaved::problem`], an existing record of the same name, or what the file system says.
pub fn write(library: &Path, record: &FixtureSaved) -> Result<PathBuf, String> {
    if let Some(why) = record.problem() {
        return Err(why);
    }
    let folder = library.join(PENDING_FOLDER);
    std::fs::create_dir_all(&folder).map_err(|e| format!("the folder {} could not be made: {e}", folder.display()))?;
    let path = folder.join(file_name(record));
    if path.exists() {
        return Err(format!("{} is already there", path.display()));
    }
    let text = serde_json::to_string_pretty(record).map_err(|e| e.to_string())?;
    let temp = folder.join(format!(".{}.tmp", file_name(record)));
    std::fs::write(&temp, text).map_err(|e| format!("{} could not be written: {e}", temp.display()))?;
    std::fs::rename(&temp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        format!("{} could not be written: {e}", path.display())
    })?;
    Ok(path)
}

#[cfg(test)]
#[path = "saved_tests.rs"]
mod tests;
