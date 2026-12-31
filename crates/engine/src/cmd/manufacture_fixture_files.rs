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
//!
//! With the shop's folder out of reach, or a file gone from it, a fixture the design has as a
//! component is read from the file's text the design holds, and has the stamp of that file: a
//! toolpath made at the shop is as current at home.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use solidcraft_doc::manufacture::model::{FixtureDef, FixtureLibrary, FixtureUse, ModelRef};

use super::manufacture_fixture_from_file::{held_text, may_hold, offer};
use super::manufacture_fixture_solids::{MAX_MODEL_TEXT, sha256_hex};
use crate::Session;

/// The largest fixture model file read whole each time to be known by what it holds. A bigger one is
/// read again only when its size or time is another.
const MODEL_HASH_BYTES: u64 = 8 * 1024 * 1024;

/// The folder of a design with none set.
const NO_FOLDER: &str = "";

/// The folder the fixtures of `s` are read from: the one set, or with none set and `files` from the
/// design ([`stamps_now`]) none that can be reached.
pub(crate) fn folder_of<'a>(s: &'a Session, files: Option<&Stamps>) -> Option<&'a Path> {
    s.cam_fixture_folder.as_deref().or(files.map(|_| NO_FOLDER)).map(Path::new)
}

/// A name for the content of the library file and of each model file, by its path in the folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Stamps {
    pub(crate) library: String,
    /// The library as it was read; `None` when it couldn't be.
    pub(crate) fixtures: Option<Arc<FixtureLibrary>>,
    models: BTreeMap<String, String>,
    /// Those of `models` that are out of reach and that the design holds.
    from_design: BTreeSet<String>,
}

impl Stamps {
    /// The stamps of the library in `folder` and of the files of `models`, read now.
    pub(crate) fn read<'a>(folder: &Path, models: impl IntoIterator<Item = &'a ModelRef>) -> Stamps {
        #[cfg(test)]
        READS.lock().unwrap_or_else(PoisonError::into_inner).push(folder.to_path_buf());
        let set = !folder.as_os_str().is_empty();
        let (library, fixtures) = if set { library_stamp(&folder.join(solidcraft_cam_fixture::LIBRARY_FILE)) } else { (MISSING.to_string(), None) };
        let mut read = Stamps { library, fixtures, ..Stamps::default() };
        for m in models {
            let path = m.path.as_str();
            let known = read.models.contains_key(path);
            // Setups can hold a fixture as it was at different times: the one the design has counts.
            if known && !(is_blank(read.model(path)) && !read.from_design.contains(path)) {
                continue;
            }
            let mut stamp = if known {
                read.model(path).to_string()
            } else if set && solidcraft_cam_fixture::model_path_is_valid(path) {
                model_stamp(&folder.join(path))
            } else {
                MISSING.to_string()
            };
            if is_blank(&stamp) && out_of_reach(folder, path) && held_text(&m.sha256).is_some() {
                stamp = m.sha256.clone();
                read.from_design.insert(path.to_string());
            }
            read.models.insert(path.to_string(), stamp);
        }
        read
    }

    /// The stamp of model file `path`; one never read is as none that was.
    pub(crate) fn model(&self, path: &str) -> &str {
        self.models.get(path).map_or("not read", String::as_str)
    }

    /// The stamp of model file `path` where something was read from it: what nobody could read says
    /// nothing of what it holds.
    pub(crate) fn told(&self, path: &str) -> Option<&str> {
        self.models.get(path).map(String::as_str).filter(|stamp| !is_blank(stamp))
    }
}

/// The model files fixture `u` can put on the table: its own, and each jaw set's that has one (which
/// set is fitted depends on where it is placed; the key takes the fitted ones).
pub(crate) fn models_of(u: &FixtureUse) -> impl Iterator<Item = &ModelRef> {
    let jaws = u.def.jaw_sets.iter().filter_map(|j| j.model.as_ref());
    // One that is a component of the design, or a plate only in it, has no file: its name says what
    // it is.
    let own = Some(&u.def.model).filter(|m| super::manufacture_new_plate::is_a_file(m));
    own.into_iter().chain(jaws)
}

/// Whether model file `path` can't be had from `folder`: the folder is out of reach or none is set,
/// or the file is gone from it. One that is there and can't be read is not.
pub(crate) fn out_of_reach(folder: &Path, path: &str) -> bool {
    if folder.as_os_str().is_empty() {
        return true;
    }
    match std::fs::metadata(folder.join(path)) {
        Ok(_) => false,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound || std::fs::metadata(folder).is_err(),
    }
}

/// Whether `path` is no longer in `folder`, which is there itself.
pub(crate) fn is_gone(folder: &Path, path: &str) -> bool {
    !folder.as_os_str().is_empty() && std::fs::metadata(folder.join(path)).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) && folder.is_dir()
}

/// The stamps of a file that isn't there, and of one that is but can't be read: no content's.
const MISSING: &str = "missing";
const UNREADABLE: &str = "can't be read";

/// Whether `stamp` names a file nothing could be read from.
fn is_blank(stamp: &str) -> bool {
    [MISSING, UNREADABLE].contains(&stamp)
}

/// The stamp of the library file at `path`, the same whatever nicknames its fixtures have: a name
/// moves no metal, and one typed must not make every toolpath held in a library fixture again
/// (Verify Vera, 2026-12-24).
fn library_stamp(path: &Path) -> (String, Option<Arc<FixtureLibrary>>) {
    let whole = solidcraft_cam_fixture::MAX_FILE_BYTES as u64;
    let named = std::fs::metadata(path).is_ok_and(|m| m.len() <= whole).then(|| crate::slicer_icon::read_capped(path, whole)).flatten();
    let Some(text) = named.and_then(|b| String::from_utf8(b).ok()) else { return (stamp(path, whole), None) };
    let stamp = sha256_hex(without_nicknames(&text).as_bytes());
    let mut last = LIBRARY.lock().unwrap_or_else(PoisonError::into_inner);
    if last.as_ref().is_none_or(|(of, _)| *of != stamp) {
        *last = Some((stamp.clone(), solidcraft_cam_fixture::read(text.as_bytes()).ok().map(|i| Arc::new(i.library))));
    }
    let fixtures = last.as_ref().and_then(|(_, library)| library.clone());
    (stamp, fixtures)
}

/// The library read last, by its stamp.
static LIBRARY: Mutex<Option<(String, Option<Arc<FixtureLibrary>>)>> = Mutex::new(None);

/// Bigger model files by their size and time, with their hashes; the newest last.
static BIG: Mutex<Vec<(std::path::PathBuf, (u64, std::time::SystemTime), String)>> = Mutex::new(Vec::new());

/// How many of [`BIG`] are kept.
const MAX_BIG: usize = 64;

/// The stamp of the model file `file`: its hash also when it is a big one, since a design that holds
/// its text has no size and time of it. That one is read whole once for each size and time.
fn model_stamp(file: &Path) -> String {
    let when = std::fs::metadata(file).ok().filter(|m| m.len() > MODEL_HASH_BYTES && m.len() <= MAX_MODEL_TEXT);
    let Some(now) = when.and_then(|m| Some((m.len(), m.modified().ok()?))) else { return stamp(file, MODEL_HASH_BYTES) };
    let big = || BIG.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(hash) = big().iter().find(|(f, at, _)| f == file && *at == now).map(|b| b.2.clone()) {
        return hash;
    }
    let read = stamp(file, MAX_MODEL_TEXT);
    if !is_blank(&read) {
        let mut big = big();
        big.retain(|(f, ..)| f != file);
        let over = (big.len() + 1).saturating_sub(MAX_BIG);
        big.drain(..over);
        big.push((file.to_path_buf(), now, read.clone()));
    }
    read
}

/// The library's text as it would be with no nickname in it. The library is written one key to a
/// line, and a line in it that starts with a key is that key: no text in JSON runs over a line.
fn without_nicknames(text: &str) -> Cow<'_, str> {
    const KEY: &str = "\"nickname\":";
    if !text.contains(KEY) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        if !line.trim_start().starts_with(KEY) {
            out.push_str(line);
        } else if !line.trim_end().ends_with(',') && out.trim_end().ends_with(',') {
            // It was the last of its fixture: the one before it is now.
            let comma = out.trim_end().len() - 1;
            out.remove(comma);
        }
    }
    Cow::Owned(out)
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

    /// Whether the library or one of `models` can't be read now and could before. The library alone
    /// is not missed by fixtures the design holds.
    fn away(&self, models: &BTreeSet<&str>) -> bool {
        let gone = |m: &&str| self.had.contains(*m) && is_blank(self.stamps.model(m));
        let all_held = !models.is_empty() && models.iter().all(|m| self.stamps.from_design.contains(*m));
        self.had_library && is_blank(&self.stamps.library) && !all_held || models.iter().any(gone)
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

fn held() -> MutexGuard<'static, Vec<Held>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The folder of every read made, on any thread (tests).
#[cfg(test)]
static READS: Mutex<Vec<std::path::PathBuf>> = Mutex::new(Vec::new());

/// The files to read for the design of `s`: the folder and the models of its setups' fixtures.
/// `None` when no setup holds a library fixture, or no folder is set and the design holds none of
/// them itself.
fn wanted(s: &Session) -> Option<(&str, BTreeSet<&str>)> {
    offer(s);
    let models = || s.doc.manufacture.setups.iter().flat_map(|su| &su.workholding).flat_map(models_of);
    let folder = match s.cam_fixture_folder.as_deref() {
        Some(folder) => folder,
        None => models().any(|m| may_hold(&m.sha256)).then_some(NO_FOLDER)?,
    };
    let models: BTreeSet<&str> = models().map(|m| m.path.as_str()).collect();
    (!models.is_empty()).then_some((folder, models))
}

/// The models of the fixtures of `s`, each once.
fn refs_of(s: &Session) -> Vec<ModelRef> {
    let mut out: Vec<ModelRef> = Vec::new();
    for m in s.doc.manufacture.setups.iter().flat_map(|su| &su.workholding).flat_map(models_of) {
        if !out.contains(m) {
            out.push(m.clone());
        }
    }
    out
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
        let mut merged = Stamps { library: read.library, fixtures: read.fixtures, ..(*h.stamps).clone() };
        merged.from_design.retain(|m| !read.models.contains_key(m));
        merged.from_design.extend(read.from_design);
        merged.models.extend(read.models);
        if *h.stamps != merged {
            h.stamps = Arc::new(merged);
            h.note_had();
            CHANGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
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
    CHANGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    stamps
}

/// Whether a fixture file the design of `s` uses can't be read now and could before: the shop's
/// folder can't be reached (on Windows a drive that is gone reads as a missing file). Live updates
/// then make nothing: it would keep clear of no vise and replace a toolpath that does (Verify Vera).
pub fn fixture_folder_away(s: &Session) -> bool {
    let Some((folder, models)) = wanted(s) else { return false };
    held().iter().find(|h| h.session == s.uid && h.folder == folder).is_some_and(|h| h.away(&models))
}

/// Whether a fixture of `s` is read from the design because its file can't be had: to be looked for
/// again, though nothing waits for it.
pub fn fixtures_from_design(s: &Session) -> bool {
    let Some((folder, models)) = wanted(s) else { return false };
    let held = held();
    let h = held.iter().find(|h| h.session == s.uid && h.folder == folder);
    !folder.is_empty() && h.is_some_and(|h| models.iter().any(|m| h.stamps.from_design.contains(*m)))
}

/// Whether a model file of `def` is gone from a library within reach and read from the design of
/// `s` in its place, as the files were last read: the form says so on that fixture.
pub fn fixture_read_from_design(s: &Session, def: &FixtureDef) -> bool {
    let Some((folder, models)) = wanted(s) else { return false };
    let held = held();
    let Some(h) = held.iter().find(|h| h.session == s.uid && h.folder == folder) else { return false };
    let reached = !is_blank(&h.stamps.library) || models.iter().any(|m| !h.stamps.from_design.contains(*m) && !is_blank(h.stamps.model(m)));
    let mut own = std::iter::once(&def.model).chain(def.jaw_sets.iter().filter_map(|j| j.model.as_ref()));
    !folder.is_empty() && reached && own.any(|m| h.stamps.from_design.contains(&m.path))
}

/// With [`fixture_folder_away`], the file that is gone when the folder itself is within reach: another
/// of its files was read. `None` when none could be.
pub fn fixture_file_gone(s: &Session) -> Option<String> {
    let (folder, models) = wanted(s)?;
    let held = held();
    let h = held.iter().find(|h| h.session == s.uid && h.folder == folder)?;
    let reached = !is_blank(&h.stamps.library) || models.iter().any(|m| !is_blank(h.stamps.model(m)));
    let gone = models.iter().find(|m| h.had.contains(**m) && is_blank(h.stamps.model(m)));
    reached.then(|| gone.map_or(solidcraft_cam_fixture::LIBRARY_FILE, |m| *m).to_string())
}

/// Whether live updates can start on the design of `s` as it is now: its files are within reach,
/// and what the window reads beside itself is in.
pub fn fixture_files_ready(s: &Session) -> bool {
    !fixture_folder_away(s) && (!s.cam_fixture_files_beside || begin_read(s).is_none())
}

/// The stamps held for `s`, and whether they were read for its design as it is now.
fn look(s: &Session, folder: &str, models: &BTreeSet<&str>) -> Option<(Arc<Stamps>, bool)> {
    let held = held();
    let h = held.iter().find(|h| h.session == s.uid && h.folder == folder)?;
    let read = h.read_for.contains(&s.doc_revision()) && models.iter().all(|m| h.stamps.models.contains_key(*m));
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
            Some(keep(s.uid, folder, s.doc_revision(), began, Stamps::read(Path::new(folder), &refs_of(s))))
        }
    }
}

/// Reads the files again, whatever is held: a Generate, a Post or a Simulate starting goes by the
/// files as they are, also when one was swapped with no change to the design (Verify Vera).
pub(crate) fn read_again(s: &Session) {
    if let Some((folder, _)) = wanted(s) {
        let began = begins();
        keep(s.uid, folder, s.doc_revision(), began, Stamps::read(Path::new(folder), &refs_of(s)));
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

/// What the fixtures of `operation`'s setup are called that the library has something newer of: why
/// its toolpath is out of date. From what is held, without a look at the disk.
pub fn newer_in_library(s: &Session, operation: &str) -> Vec<String> {
    let setup = s.doc.manufacture.setups.iter().find(|x| x.operations.iter().any(|o| o.id == operation));
    let (Some(setup), Some(stamps)) = (setup, stamps_held(s).0) else { return Vec::new() };
    let Some(library) = &stamps.fixtures else { return Vec::new() };
    let mut names = Vec::new();
    for u in super::manufacture_fixture_solids::newer_in(library, &setup.workholding) {
        let name = u.def.nickname.as_ref().unwrap_or(&u.def.name);
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    names
}

/// Another number whenever a fixture file was found to hold something else: what the view worked
/// out from the files is worked out again. Cheap enough for each frame.
pub fn fixture_files_changed() -> u64 {
    CHANGED.load(std::sync::atomic::Ordering::Relaxed)
}

/// The fixture files of one design, to be read on any thread.
pub struct FixtureRead {
    session: u64,
    revision: u64,
    folder: String,
    models: Vec<ModelRef>,
    /// The fixtures' own models, each once: what [`FixtureRead::ahead`] reads.
    own: Vec<ModelRef>,
    began: u64,
}

/// The fixtures' models of one design, to be read into memory on any thread before they are needed.
pub struct ModelsAhead {
    folder: String,
    own: Vec<ModelRef>,
}

impl ModelsAhead {
    pub fn run(self) {
        super::manufacture_fixture_solids::read_ahead(Path::new(&self.folder), &self.own);
    }
}

/// A finished [`FixtureRead`], for [`take_read`].
pub struct FixtureReadDone(FixtureRead, Stamps);

/// The read due for the design of `s` as it is now: `None` when its files were read for it already,
/// or it has none.
pub fn begin_read(s: &Session) -> Option<FixtureRead> {
    let (folder, models) = wanted(s)?;
    (!look(s, folder, &models).is_some_and(|(_, read)| read)).then(|| read_of(s, folder))
}

/// Another read of the files of `s`, due or not: to find a folder that was away back.
pub fn begin_read_again(s: &Session) -> Option<FixtureRead> {
    let (folder, _) = wanted(s)?;
    Some(read_of(s, folder))
}

/// The models of the fixtures of `s` that were missing when last read for the window, to be looked
/// for again on any thread. `None` when none was.
pub fn models_missing(s: &Session) -> Option<super::manufacture_fixture_solids::ModelsWaiting> {
    let (folder, paths) = wanted(s)?;
    super::manufacture_fixture_solids::models_missing(Path::new(folder), &paths)
}

/// The files the library fixtures of `s` are read from (not their jaws', which are small), each once.
fn own_models(s: &Session) -> Vec<ModelRef> {
    let mut own: Vec<ModelRef> = Vec::new();
    for u in s.doc.manufacture.setups.iter().flat_map(|su| &su.workholding) {
        let m = &u.def.model;
        if super::manufacture_new_plate::is_a_file(m) && !own.contains(m) {
            own.push(m.clone());
        }
    }
    own
}

fn read_of(s: &Session, folder: &str) -> FixtureRead {
    FixtureRead { session: s.uid, revision: s.doc_revision(), folder: folder.to_string(), models: refs_of(s), own: own_models(s), began: begins() }
}

impl FixtureRead {
    /// The same fixtures' models, to be read into memory once the files are looked at.
    #[must_use]
    pub fn ahead(&self) -> ModelsAhead {
        ModelsAhead { folder: self.folder.clone(), own: self.own.clone() }
    }

    pub fn run(self) -> FixtureReadDone {
        let read = Stamps::read(Path::new(&self.folder), &self.models);
        FixtureReadDone(self, read)
    }
}

/// Takes a finished read into the design of `s`. One for another design, an older revision or
/// another folder is dropped: the next read is due already.
pub fn take_read(s: &Session, done: FixtureReadDone) {
    let FixtureReadDone(asked, read) = done;
    if asked.session == s.uid && asked.revision == s.doc_revision() && s.cam_fixture_folder.as_deref().unwrap_or(NO_FOLDER) == asked.folder {
        keep(asked.session, &asked.folder, asked.revision, asked.began, read);
    }
}

#[cfg(test)]
#[path = "manufacture_fixture_files_tests.rs"]
mod tests;
