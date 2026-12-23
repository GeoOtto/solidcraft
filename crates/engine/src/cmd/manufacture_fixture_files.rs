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
    /// The stamps of the library in `folder` and of its model files `models`, read now.
    pub(crate) fn read<'a>(folder: &Path, models: impl IntoIterator<Item = &'a str>) -> Stamps {
        #[cfg(test)]
        READS.with(|n| n.set(n.get() + 1));
        let library =
            crate::slicer_icon::read_capped(&folder.join(solidcraft_cam_fixture::LIBRARY_FILE), solidcraft_cam_fixture::MAX_FILE_BYTES as u64);
        Stamps {
            library: sha256_hex(&library.unwrap_or_default()),
            models: models.into_iter().map(|m| (m.to_string(), model_stamp(folder, m))).collect(),
        }
    }

    /// The stamp of model file `path`; one never read is as none that was.
    pub(crate) fn model(&self, path: &str) -> &str {
        self.models.get(path).map_or("not read", String::as_str)
    }
}

/// A model file up to [`MODEL_HASH_BYTES`] is known by what it holds (a copy tool can keep the
/// time: Verify Vera, 2026-12-19); a bigger one by its size and time.
fn model_stamp(folder: &Path, model: &str) -> String {
    let path = folder.join(model);
    let meta = if solidcraft_cam_fixture::model_path_is_valid(model) { std::fs::metadata(&path).ok() } else { None };
    match meta {
        Some(m) if m.len() <= MODEL_HASH_BYTES => {
            crate::slicer_icon::read_capped(&path, MODEL_HASH_BYTES).map_or_else(|| format!("{:?}", (m.len(), m.modified().ok())), |b| sha256_hex(&b))
        }
        Some(m) => format!("{:?}", (m.len(), m.modified().ok())),
        None => "None".to_string(),
    }
}

/// The stamps held for one open design.
struct Held {
    session: u64,
    folder: String,
    stamps: Arc<Stamps>,
    /// The design revisions they were read for, newest last.
    read_for: Vec<u64>,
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

#[cfg(test)]
thread_local! {
    /// How often this thread read the files (tests).
    pub(crate) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The files to read for the design of `s`: the folder and the models of its setups' fixtures.
/// `None` when no folder is set or no setup holds a library fixture.
fn wanted(s: &Session) -> Option<(&str, BTreeSet<&str>)> {
    let folder = s.cam_fixture_folder.as_deref()?;
    let models: BTreeSet<&str> = s.doc.manufacture.setups.iter().flat_map(|su| &su.workholding).map(|u| u.def.model.path.as_str()).collect();
    (!models.is_empty()).then_some((folder, models))
}

/// Keeps `read` as the files of design `session` at `revision`. Files that hold what they did keep
/// the stamps they had, so what was worked out from those still stands.
fn keep(session: u64, folder: &str, revision: u64, read: Stamps) -> Arc<Stamps> {
    let mut held = held();
    if let Some(h) = held.iter_mut().find(|h| h.session == session && h.folder == folder) {
        // Models read before and not asked for now stay: an undo brings their fixture back.
        let mut merged = Stamps { library: read.library, models: h.stamps.models.clone() };
        merged.models.extend(read.models);
        if *h.stamps != merged {
            h.stamps = Arc::new(merged);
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
    let stamps = Arc::new(read);
    held.push(Held { session, folder: folder.to_string(), stamps: stamps.clone(), read_for: vec![revision] });
    CHANGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    stamps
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
        _ => Some(keep(s.uid, folder, s.doc_revision(), Stamps::read(Path::new(folder), models))),
    }
}

/// Reads the files again, whatever is held: a generate starting, so what it makes is named by the
/// files as they are.
pub(crate) fn read_again(s: &Session) {
    if let Some((folder, models)) = wanted(s) {
        keep(s.uid, folder, s.doc_revision(), Stamps::read(Path::new(folder), models));
    }
}

/// The files for drawing, and whether they were read for the design as it is now: those held,
/// without a look at the disk, when the window reads them beside itself; else [`stamps_now`].
pub(crate) fn stamps_held(s: &Session) -> (Option<Arc<Stamps>>, bool) {
    if !s.cam_fixture_files_beside {
        return (stamps_now(s), true);
    }
    let Some((folder, models)) = wanted(s) else { return (None, true) };
    look(s, folder, &models).map_or_else(|| (Some(Arc::default()), false), |(stamps, read)| (Some(stamps), read))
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
    models: Vec<String>,
}

/// The read due for the design of `s` as it is now: `None` when its files were read for it already,
/// or it has none.
pub fn begin_read(s: &Session) -> Option<FixtureRead> {
    let (folder, models) = wanted(s)?;
    if look(s, folder, &models).is_some_and(|(_, read)| read) {
        return None;
    }
    Some(FixtureRead {
        session: s.uid,
        revision: s.doc_revision(),
        folder: folder.to_string(),
        models: models.into_iter().map(str::to_string).collect(),
    })
}

impl FixtureRead {
    pub fn run(self) {
        let read = Stamps::read(Path::new(&self.folder), self.models.iter().map(String::as_str));
        keep(self.session, &self.folder, self.revision, read);
    }
}

#[cfg(test)]
#[path = "manufacture_fixture_files_tests.rs"]
mod tests;
