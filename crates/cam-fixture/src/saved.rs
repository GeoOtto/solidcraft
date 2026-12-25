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
    /// SHA-256 of the model file's bytes, 64 lower-case hex digits.
    pub sha256: String,
    /// True when it replaced the entry's model (other jobs see "changed"); false for a new entry.
    pub replaced: bool,
    /// When it was saved, UTC, ISO 8601 (`2026-12-21T14:05:09Z`).
    pub saved: String,
    /// True for a fixture built from other fixtures: `model` is then its recipe
    /// (`built/<id>.json`), not a model to attach.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub built: bool,
    /// What was asked of ProShop with this save beyond attaching the model; `None`: nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<NumberAsk>,
    /// The fixtures a built one stands on, one level down.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pieces: Vec<Piece>,
}

/// The ProShop fixture number a save asks for (George, 2026-12-22: "be able to save that as a
/// fixture number in proshop"). ProShop gives a new record the next number itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "snake_case")]
pub enum NumberAsk {
    /// Make a new fixture record with this description, which ends in [`library_mark`] so a run
    /// stopped halfway finds the record it made instead of making a second.
    NewRecord { description: String },
    /// Use the fixture record that has this number already, as it was typed.
    Existing { fixture_number: String },
}

/// One fixture a built fixture is made of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Piece {
    /// The library entry's id and name.
    pub fixture: String,
    pub name: String,
    /// The piece's own ProShop record page, `https://` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proshop: Option<String>,
    /// How many of it are in the fixture, 1 or more.
    pub count: u32,
}

/// The most different pieces one record lists.
pub const MAX_PIECES: usize = 200;

/// Whether `t` is a time as every file here writes it: UTC to the second,
/// `2026-12-21T14:05:09Z`. One form only, so times compare as text.
#[must_use]
pub fn is_time(t: &str) -> bool {
    const FORM: &[u8] = b"0000-00-00T00:00:00Z";
    let shaped = t.len() == FORM.len() && t.bytes().zip(FORM).all(|(c, f)| if *f == b'0' { c.is_ascii_digit() } else { c == *f });
    let part = |from: usize| t.get(from..from + 2).and_then(|d| d.parse::<u32>().ok()).unwrap_or(u32::MAX);
    shaped && (1..=12).contains(&part(5)) && (1..=31).contains(&part(8)) && part(11) < 24 && part(14) < 60 && part(17) < 60
}

/// What a new record's description ends with, to find the record again by: the library id and
/// `first_asked`, the time of the save that first asked for the number ([`is_time`]). An id alone
/// is used again when a fixture is deleted and another saved under its name; the two never share
/// the time.
#[must_use]
pub fn library_mark(fixture: &str, first_asked: &str) -> String {
    format!("[millmold {fixture} {first_asked}]")
}

/// Whether `description` ends in a [`library_mark`] of `fixture`.
fn is_marked(description: &str, fixture: &str) -> bool {
    let time = description.strip_suffix(']').and_then(|d| d.rsplit_once(' ')).map(|(_, time)| time);
    time.is_some_and(|time| is_time(time) && description.ends_with(&library_mark(fixture, time)))
}

/// The ask for a new ProShop record of the library entry `fixture`, described as typed.
/// `first_asked` is the time of the entry's first save that asked for a number: the same one each
/// time it is asked again, so asking twice makes one record.
#[must_use]
pub fn new_record(fixture: &str, first_asked: &str, description: &str) -> NumberAsk {
    let mark = library_mark(fixture, first_asked);
    let room = MAX_TEXT_CHARS.saturating_sub(mark.chars().count() + 1);
    let words: String = description.trim().chars().take(room).collect();
    NumberAsk::NewRecord { description: format!("{} {mark}", words.trim_end()).trim_start().to_string() }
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
            built: false,
            number: None,
            pieces: Vec::new(),
        }
    }

    /// Why it can't be written, in plain words, or `None`: a known format and version, short text
    /// with no control characters, a link the library keeps, a plain relative model path and a
    /// SHA-256 of 64 lower-case hex digits.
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
        if self.sha256.len() != 64 || !self.sha256.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)) {
            return Some("its SHA-256 is not 64 lower-case hex digits".into());
        }
        match &self.number {
            Some(NumberAsk::NewRecord { .. }) if self.proshop.is_some() => {
                return Some("it has a ProShop record already, so it can't ask for a new one".into());
            }
            Some(NumberAsk::NewRecord { description }) if !plain(description) || !is_marked(description, &self.fixture) => {
                return Some("its description for ProShop is too long, holds control characters or has lost its library id and time".into());
            }
            Some(NumberAsk::Existing { fixture_number }) if !plain(fixture_number) => {
                return Some("its ProShop fixture number is empty, too long or holds control characters".into());
            }
            _ => {}
        }
        if self.pieces.len() > MAX_PIECES {
            return Some(format!("it lists more than {MAX_PIECES} pieces"));
        }
        let bad =
            |p: &&Piece| !plain(&p.fixture) || !plain(&p.name) || p.count == 0 || p.proshop.as_deref().is_some_and(|l| !proshop_link_is_valid(l));
        self.pieces.iter().find(bad).map(|p| format!("its piece {:?} has a bad name, count or ProShop link", p.fixture))
    }
}

/// The ProShop link a fixture saved from a design keeps, and what was passed over.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SaveLink {
    /// The link kept; `None` means no link, which the caller says (George's rule is that every
    /// fixture has one).
    pub link: Option<String>,
    /// One plain line per stored link passed over because the library would not keep it, for the
    /// reply to show beside "no ProShop record is linked".
    pub notes: Vec<String>,
}

/// The ProShop link a fixture saved from a design keeps: the one `given` with the save when there
/// is one (it must be a link the library keeps), else the link of the entry it `replaced`, else
/// the link of the library entry the design's copy came `from`. A stored link the library would
/// not keep is passed over and named in [`SaveLink::notes`]. `Err` names a bad given link.
pub fn proshop_for_save(given: Option<&str>, replaced: Option<&FixtureDef>, from: Option<&FixtureDef>) -> Result<SaveLink, String> {
    if let Some(link) = given.map(str::trim).filter(|l| !l.is_empty()) {
        return if proshop_link_is_valid(link) {
            Ok(SaveLink { link: Some(link.to_string()), notes: Vec::new() })
        } else {
            Err("the ProShop link must start with https:// and have no spaces".into())
        };
    }
    let mut out = SaveLink::default();
    for d in [replaced, from].into_iter().flatten() {
        let Some(stored) = d.proshop.as_deref() else { continue };
        if proshop_link_is_valid(stored) {
            if out.link.is_none() {
                out.link = Some(stored.to_string());
            }
        } else {
            let name: String = d.name.chars().filter(|c| !c.is_control()).take(80).collect();
            let note = format!("{name}'s ProShop link is not an https:// link, so it was not kept");
            if !out.notes.contains(&note) {
                out.notes.push(note);
            }
        }
    }
    Ok(out)
}

/// The most names [`write`] tries for one record (`<name>.json`, `<name> 2.json` ...) before it
/// gives up.
pub const MAX_SAME_NAME: u32 = 100;

/// The file name a record is written under: its UTC time with `:` taken out, then the fixture id
/// with anything but letters, digits, `-` and `_` made `_`, so the name is safe on every system.
/// Two saves of one fixture in the same second share it; [`write`] then adds ` 2`, ` 3` ...
#[must_use]
pub fn file_name(record: &FixtureSaved) -> String {
    numbered_name(record, 1)
}

fn numbered_name(record: &FixtureSaved, n: u32) -> String {
    let stamp: String = record.saved.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    let id: String = record.fixture.chars().take(80).map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    if n <= 1 { format!("{stamp} {id}.json") } else { format!("{stamp} {id} {n}.json") }
}

/// A temporary file's name in `folder`, starting with `.`: unique to this PC, this run of the
/// program and this call, so two PCs writing into one shared folder at once never share it.
fn temp_in(folder: &Path, name: &str) -> PathBuf {
    static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let pc: String = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(32)
        .collect();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    folder.join(format!(".{name}.{pc}-{}-{now:x}-{n}.tmp", std::process::id()))
}

/// Puts `temp` at `path` only when nothing is there: a hard link refuses a taken name in one
/// step; where the folder can't hold hard links, a check then a rename. `Ok(false)` = taken.
fn place_new(temp: &Path, path: &Path) -> Result<bool, std::io::Error> {
    match std::fs::hard_link(temp, path) {
        Ok(()) => {
            let _ = std::fs::remove_file(temp);
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(_) if path.exists() => Ok(false),
        Err(_) => std::fs::rename(temp, path).map(|()| true),
    }
}

/// Writes `record` into `library`'s [`PENDING_FOLDER`] (made when missing), whole or not at all
/// (a temporary file put into place), and never over another record: when its name is taken it
/// is written as `<name> 2.json`, `<name> 3.json` ... up to [`MAX_SAME_NAME`]. Returns the file
/// written.
///
/// # Errors
/// [`FixtureSaved::problem`], every name up to the cap taken, or what the file system says.
pub fn write(library: &Path, record: &FixtureSaved) -> Result<PathBuf, String> {
    if let Some(why) = record.problem() {
        return Err(why);
    }
    let folder = library.join(PENDING_FOLDER);
    std::fs::create_dir_all(&folder).map_err(|e| format!("the folder {} could not be made: {e}", folder.display()))?;
    let text = serde_json::to_string_pretty(record).map_err(|e| e.to_string())?;
    let temp = temp_in(&folder, &file_name(record));
    std::fs::write(&temp, text).map_err(|e| format!("{} could not be written: {e}", temp.display()))?;
    for n in 1..=MAX_SAME_NAME {
        let path = folder.join(numbered_name(record, n));
        match place_new(&temp, &path) {
            Ok(true) => return Ok(path),
            Ok(false) => {}
            Err(e) => {
                let _ = std::fs::remove_file(&temp);
                return Err(format!("{} could not be written: {e}", path.display()));
            }
        }
    }
    let _ = std::fs::remove_file(&temp);
    Err(format!("{MAX_SAME_NAME} records named {} are already there", file_name(record)))
}

#[cfg(test)]
#[path = "saved_tests.rs"]
mod tests;
