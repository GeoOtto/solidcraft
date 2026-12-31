//! What the fixture library's files hold, read once and shared by every toolpath's key.
//!
//! A toolpath is out of date once the fixture library file or a vise's model file changes, so its
//! key names their content ([`super::manufacture_fixture_keepout::fixture_keepout_key`]). The files
//! are on the shop's shared folder and the view asks which toolpaths are current on every repaint:
//! reading them for each key made George's window stand still while a form was open (2026-12-23).
//!
//! Two ways to ask. What makes or hands out toolpaths (Generate, an open form's draft, Post, a
//! command) asks [`stamps_now`]: read for the design's revision, here if they were not yet, and each
//! generate reads them again as it starts ([`read_again`]). What only draws asks [`stamps_held`]:
//! those held, never the disk; the window reads them again beside itself after each change to the
//! design ([`begin_read`]) and draws what follows from the new ones. With no window doing that
//! ([`Session::cam_fixture_files_beside`]) the view reads them where it stands, as before.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use solidcraft_doc::manufacture::model::{FixtureUse, ModelRef};

use super::manufacture_fixture_design::sought_model_file;
use super::manufacture_fixture_solids::sha256_hex;
use crate::Session;

/// The largest fixture model file read whole to be known by what it holds.
const MODEL_HASH_BYTES: u64 = 8 * 1024 * 1024;

/// A name for the content of the library file and of each model file, by its path in the folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stamps {
    pub(crate) library: String,
    models: BTreeMap<String, String>,
}

impl Stamps {
    /// The stamps of the library in `folder` and of its model files `models`, read now. A model
    /// that isn't at its path is known by the file the checks take instead, once a search of the
    /// library by its fingerprint has found one ([`sought_model_file`]): not looked for while the
    /// library itself can't be read, when nothing would be found.
    pub(crate) fn read<'a>(folder: &Path, models: impl IntoIterator<Item = &'a ModelRef>) -> Stamps {
        #[cfg(test)]
        READS.lock().unwrap_or_else(PoisonError::into_inner).push(folder.to_path_buf());
        let library = stamp(&folder.join(solidcraft_cam_fixture::LIBRARY_FILE), solidcraft_cam_fixture::MAX_FILE_BYTES as u64);
        let model = |m: &ModelRef| {
            let named = solidcraft_cam_fixture::model_path_is_valid(&m.path).then(|| stamp(&folder.join(&m.path), MODEL_HASH_BYTES));
            let named = named.unwrap_or_else(|| MISSING.to_string());
            if named != MISSING || is_blank(&library) {
                return named;
            }
            sought_model_file(folder, m).map_or(named, |f| format!("{} {}", f.display(), stamp(&f, MODEL_HASH_BYTES)))
        };
        let models = models.into_iter().map(|m| (m.path.clone(), model(m))).collect();
        Stamps { library, models }
    }

    /// The stamp of model file `path`; one never read is as none that was.
    pub(crate) fn model(&self, path: &str) -> &str {
        self.models.get(path).map_or("not read", String::as_str)
    }

    /// The stamp of model file `path` where something was read from it: what nobody could read says
    /// nothing of what it holds.
    pub(crate) fn told(&self, path: &str) -> Option<&str> {
        // One found by its fingerprint has its own path before its stamp.
        self.models.get(path).map(String::as_str).filter(|stamp| ![MISSING, UNREADABLE].iter().any(|b| stamp.ends_with(b)))
    }
}

/// The model files fixture `u` can put on the table: its own, and each jaw set's that has one.
pub(crate) fn models_of(u: &FixtureUse) -> impl Iterator<Item = &ModelRef> {
    std::iter::once(&u.def.model).chain(u.def.jaw_sets.iter().filter_map(|j| j.model.as_ref()))
}

/// The stamps of a file that isn't there, and of one that is but can't be read: no content's.
const MISSING: &str = "missing";
const UNREADABLE: &str = "can't be read";

/// Whether `stamp` names a file nothing could be read from.
fn is_blank(stamp: &str) -> bool {
    [MISSING, UNREADABLE].contains(&stamp)
}

/// A file up to `whole` bytes is known by what it holds (a copy tool can keep the time: Verify
/// Vera, 2026-12-19); a bigger one by its size and time.
fn stamp(path: &Path, whole: u64) -> String {
    match std::fs::metadata(path) {
        Ok(m) if m.len() <= whole => crate::slicer_icon::read_capped(path, whole).map_or_else(|| UNREADABLE.to_string(), |b| sha256_hex(&b)),
        Ok(m) => format!("{:?}", (m.len(), m.modified().ok())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => MISSING.to_string(),
        Err(_) => UNREADABLE.to_string(),
    }
}

/// The stamps held for one open design.
struct Held {
    session: u64,
    folder: String,
    stamps: Arc<Stamps>,
    /// Another number each time the stamps changed ([`fixture_files_of`]).
    changed: u64,
    /// The design revisions they were read for, newest last.
    read_for: Vec<u64>,
    /// When the read they come from began ([`begins`]).
    began: u64,
    /// The model files that held something at any read, and the library if it did: blank since,
    /// they are out of reach ([`fixture_folder_away`]).
    had: BTreeSet<String>,
    had_library: bool,
}

impl Held {
    fn new(session: u64, folder: &str, revision: u64, began: u64, read: Stamps) -> Held {
        let mut h = Held {
            session,
            folder: folder.to_string(),
            stamps: Arc::new(read),
            changed: changes(),
            read_for: vec![revision],
            began,
            had: BTreeSet::new(),
            had_library: false,
        };
        h.note_had();
        h
    }

    fn note_had(&mut self) {
        self.had_library |= !is_blank(&self.stamps.library);
        self.had.extend(self.stamps.models.iter().filter(|(_, stamp)| !is_blank(stamp)).map(|(m, _)| m.clone()));
    }

    /// Whether the library or one of `models` can't be read now and could before.
    fn away(&self, models: &Models<'_>) -> bool {
        let gone = |m: &&str| self.had.contains(*m) && is_blank(self.stamps.model(m));
        self.had_library && is_blank(&self.stamps.library) || models.keys().any(gone)
    }
}

/// The order reads began in: one that began before the read held ended late (a slow drive), and
/// never replaces it.
static BEGAN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn begins() -> u64 {
    BEGAN.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

static HELD: Mutex<Vec<Held>> = Mutex::new(Vec::new());

/// How many designs' stamps, and revisions of each, are held; the oldest go first.
const MAX_HELD: usize = 64;
const MAX_REVISIONS: usize = 32;

/// How often the stamps held changed ([`fixture_files_changed`]).
static CHANGED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The stamps of a design changed: a number no other change has had.
fn changes() -> u64 {
    CHANGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

fn held() -> MutexGuard<'static, Vec<Held>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The folder of every read made, on any thread (tests).
#[cfg(test)]
static READS: Mutex<Vec<std::path::PathBuf>> = Mutex::new(Vec::new());

/// Model files by their path in the library.
type Models<'a> = BTreeMap<&'a str, &'a ModelRef>;

/// The files to read for the design of `s`: the folder and the models of its setups' fixtures.
/// `None` when no folder is set or no setup holds a library fixture.
fn wanted(s: &Session) -> Option<(&str, Models<'_>)> {
    let folder = s.cam_fixture_folder.as_deref()?;
    let used = s.doc.manufacture.setups.iter().flat_map(|su| &su.workholding).flat_map(models_of);
    let models: Models<'_> = used.map(|m| (m.path.as_str(), m)).collect();
    (!models.is_empty()).then_some((folder, models))
}

/// Keeps `read`, begun at `began`, as the files of design `session` at `revision`, and answers with
/// the newest. Files that hold what they did keep the stamps they had, so what was worked out from
/// those still stands.
fn keep(session: u64, folder: &str, revision: u64, began: u64, read: Stamps) -> Arc<Stamps> {
    let mut held = held();
    if let Some(h) = held.iter_mut().find(|h| h.session == session && h.folder == folder) {
        if h.began > began && read.models.keys().all(|m| h.stamps.models.contains_key(m)) {
            return h.stamps.clone();
        }
        h.began = began;
        // Models read before and not asked for now stay: an undo brings their fixture back.
        let mut merged = Stamps { library: read.library, models: h.stamps.models.clone() };
        merged.models.extend(read.models);
        if *h.stamps != merged {
            h.stamps = Arc::new(merged);
            h.note_had();
            h.changed = changes();
        }
        h.read_for.retain(|r| *r != revision);
        if h.read_for.len() >= MAX_REVISIONS {
            h.read_for.remove(0);
        }
        h.read_for.push(revision);
        return h.stamps.clone();
    }
    held.retain(|h| h.session != session);
    if held.len() >= MAX_HELD {
        held.remove(0);
    }
    let new = Held::new(session, folder, revision, began, read);
    let stamps = new.stamps.clone();
    held.push(new);
    stamps
}

/// Whether a fixture file the design of `s` uses can't be read now and could before: the shop's
/// folder can't be reached (on Windows a drive that is gone reads as a missing file). Live updates
/// then make nothing: it would keep clear of no vise and replace a toolpath that does (Verify Vera).
pub fn fixture_folder_away(s: &Session) -> bool {
    let Some((folder, models)) = wanted(s) else { return false };
    held().iter().find(|h| h.session == s.uid && h.folder == folder).is_some_and(|h| h.away(&models))
}

/// With [`fixture_folder_away`], the file that is gone when the folder itself is within reach: another
/// of its files was read. `None` when none could be.
pub fn fixture_file_gone(s: &Session) -> Option<String> {
    let (folder, models) = wanted(s)?;
    let held = held();
    let h = held.iter().find(|h| h.session == s.uid && h.folder == folder)?;
    let reached = !is_blank(&h.stamps.library) || models.keys().any(|m| !is_blank(h.stamps.model(m)));
    let gone = models.keys().find(|m| h.had.contains(**m) && is_blank(h.stamps.model(m)));
    reached.then(|| gone.map_or(solidcraft_cam_fixture::LIBRARY_FILE, |m| *m).to_string())
}

/// Whether live updates can start on the design of `s` as it is now: its files are within reach,
/// and what the window reads beside itself is in.
pub fn fixture_files_ready(s: &Session) -> bool {
    !fixture_folder_away(s) && (!s.cam_fixture_files_beside || begin_read(s).is_none())
}

/// The stamps held for `s`, and whether they were read for its design as it is now.
fn look(s: &Session, folder: &str, models: &Models<'_>) -> Option<(Arc<Stamps>, bool)> {
    let held = held();
    let h = held.iter().find(|h| h.session == s.uid && h.folder == folder)?;
    let read = h.read_for.contains(&s.doc_revision()) && models.keys().all(|m| h.stamps.models.contains_key(*m));
    Some((h.stamps.clone(), read))
}

/// The files as read for the design of `s` as it is now, read here if they were not. `None` when
/// the design has none to read.
pub(crate) fn stamps_now(s: &Session) -> Option<Arc<Stamps>> {
    let (folder, models) = wanted(s)?;
    match look(s, folder, &models) {
        Some((stamps, true)) => Some(stamps),
        _ => {
            let began = begins();
            Some(keep(s.uid, folder, s.doc_revision(), began, Stamps::read(Path::new(folder), models.into_values())))
        }
    }
}

/// Reads the files again, whatever is held: a Generate, a Post or a Simulate starting goes by the
/// files as they are, also when one was swapped with no change to the design (Verify Vera).
pub(crate) fn read_again(s: &Session) {
    if let Some((folder, models)) = wanted(s) {
        let began = begins();
        keep(s.uid, folder, s.doc_revision(), began, Stamps::read(Path::new(folder), models.into_values()));
    }
}

static NONE_YET: std::sync::OnceLock<Arc<Stamps>> = std::sync::OnceLock::new();

/// The files for drawing, and whether they were read for the design as it is now: those held,
/// without a look at the disk, when the window reads them beside itself; else [`stamps_now`]. With
/// none held yet, always the same empty ones: the toolpaths' keys are kept by the stamps they were
/// worked out from.
pub(crate) fn stamps_held(s: &Session) -> (Option<Arc<Stamps>>, bool) {
    if !s.cam_fixture_files_beside {
        return (stamps_now(s), true);
    }
    let Some((folder, models)) = wanted(s) else { return (None, true) };
    look(s, folder, &models).map_or_else(|| (Some(NONE_YET.get_or_init(Arc::default).clone()), false), |(stamps, read)| (Some(stamps), read))
}

/// Another number whenever a fixture file was found to hold something else: what the view worked
/// out from the files is worked out again. Cheap enough for each frame.
pub fn fixture_files_changed() -> u64 {
    CHANGED.load(std::sync::atomic::Ordering::Relaxed)
}

/// The number of what the fixture files of design `session` ([`Session::uid`]) were last found to
/// hold: another one whenever a read finds a file changed, with or without an edit to the design,
/// and 0 before the first read. No look at the disk.
pub fn fixture_files_of(session: u64) -> u64 {
    held().iter().find(|h| h.session == session).map_or(0, |h| h.changed)
}

/// The fixture files of one design, to be read on any thread.
pub struct FixtureRead {
    session: u64,
    revision: u64,
    folder: String,
    models: Vec<ModelRef>,
    began: u64,
}

/// A finished [`FixtureRead`], for [`take_read`].
pub struct FixtureReadDone(FixtureRead, Stamps);

/// The read due for the design of `s` as it is now: `None` when its files were read for it already,
/// or it has none.
pub fn begin_read(s: &Session) -> Option<FixtureRead> {
    let (folder, models) = wanted(s)?;
    (!look(s, folder, &models).is_some_and(|(_, read)| read)).then(|| read_of(s, folder, models))
}

/// Another read of the files of `s`, due or not: to find a folder that was away back.
pub fn begin_read_again(s: &Session) -> Option<FixtureRead> {
    let (folder, models) = wanted(s)?;
    Some(read_of(s, folder, models))
}

fn read_of(s: &Session, folder: &str, models: Models<'_>) -> FixtureRead {
    FixtureRead {
        session: s.uid,
        revision: s.doc_revision(),
        folder: folder.to_string(),
        models: models.into_values().cloned().collect(),
        began: begins(),
    }
}

impl FixtureRead {
    pub fn run(self) -> FixtureReadDone {
        let read = Stamps::read(Path::new(&self.folder), &self.models);
        FixtureReadDone(self, read)
    }
}

/// Takes a finished read into the design of `s`. One for another design, an older revision or
/// another folder is dropped: the next read is due already.
pub fn take_read(s: &Session, done: FixtureReadDone) {
    let FixtureReadDone(asked, read) = done;
    if asked.session == s.uid && asked.revision == s.doc_revision() && s.cam_fixture_folder.as_deref() == Some(asked.folder.as_str()) {
        keep(asked.session, &asked.folder, asked.revision, asked.began, read);
    }
}

#[cfg(test)]
#[path = "manufacture_fixture_files_tests.rs"]
mod tests;
