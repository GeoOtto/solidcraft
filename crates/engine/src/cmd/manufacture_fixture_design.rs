//! Library fixtures shown in the design (plan "Library fixtures linked into Design", 2026-12-21):
//! which design bodies are workholding. A setup's [`solidcraft_cam_model::FixtureLink`]s name the
//! design components that show its fixtures; every body placed through one of them is a fixture's,
//! so it is never the part (`part_bodies`, stock around the part), never in an export, a mass or a
//! part's drawing. On opening a design, each linked fixture finds its model in the shop's fixture
//! library again by the model's fingerprint ([`find_library_links`]).

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use solidcraft_doc::Document;
use solidcraft_doc::manufacture::model::ModelRef;

use crate::Session;
use crate::cmd::manufacture_fixture_solids::{MAX_MODEL_TEXT, sha256_hex};

/// The design components that show a library fixture of any setup.
pub fn fixture_components(doc: &Document) -> BTreeSet<u64> {
    doc.manufacture.setups.iter().flat_map(|s| s.fixture_links.iter().map(|l| l.component)).filter(|c| *c != 0).collect()
}

/// Whether a body placed at the occurrence `path` (its occurrence ids from the top), of
/// `component`, is a fixture's: its component or one around it shows a library fixture.
pub fn placed_in_fixture(doc: &Document, fixtures: &BTreeSet<u64>, component: u64, path: &[u64]) -> bool {
    fixtures.contains(&component)
        || path.iter().any(|occ| doc.occurrences.iter().find(|o| o.id == *occ).is_some_and(|o| fixtures.contains(&o.component)))
}

/// The world names of the design's fixture bodies; empty (and nothing evaluated) when no setup
/// shows a fixture in the design.
pub fn fixture_body_names(s: &Session) -> HashSet<String> {
    let fixtures = fixture_components(&s.doc);
    if fixtures.is_empty() {
        return HashSet::new();
    }
    s.placed_document()
        .body_frames(&s.model.state())
        .into_iter()
        .filter(|(_, component, path, _)| placed_in_fixture(&s.doc, &fixtures, *component, path))
        .map(|(name, ..)| name)
        .collect()
}

/// The most STEP files read, and the most bytes, when a fixture's model is sought by its
/// fingerprint across the fixture library folder ([`library_model_file`]).
pub const MAX_FILES_SOUGHT: usize = 2000;
/// See [`MAX_FILES_SOUGHT`].
pub const MAX_BYTES_SOUGHT: u64 = 2 << 30;
/// How many folders deep the search goes.
const MAX_DEPTH_SOUGHT: usize = 8;

/// Where a library model is now, without waiting: the library's own path when a file is there
/// (the checks hold it to the model's fingerprint and name it changed when it isn't), else the
/// STEP file under `folder` with the model's fingerprint (a model moved or renamed in the
/// library) when a search has found it ([`sought_model_file`]). Design and
/// CAM take the model from the same file this way (Verify Vera, #594). `None`: not found, or
/// still being looked for ([`seeking`]).
pub(crate) fn library_model_file(folder: &Path, model: &ModelRef) -> Option<PathBuf> {
    let named = solidcraft_cam_fixture::model_path_is_valid(&model.path).then(|| folder.join(&model.path)).filter(|f| f.is_file());
    named.or_else(|| sought_model_file(folder, model))
}

/// A file's size and time.
type Stamp = (u64, std::time::SystemTime);

fn stamp_of(file: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(file).ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// What a search of a library folder for a fingerprint found: a file (with its stamp when
/// found), or nothing; or that the search is running.
#[derive(Clone)]
enum Found {
    At(PathBuf, Option<Stamp>),
    Nowhere,
    Seeking,
}

type FoundKey = (PathBuf, String);

/// The searches' answers, kept for the session by (library folder, fingerprint) so a model that
/// is gone does not search the library again on every open or every check (Verify Vera, #594).
/// Saving the library forgets them ([`forget_library_finds`]).
static FOUND: std::sync::Mutex<Vec<(FoundKey, Found)>> = std::sync::Mutex::new(Vec::new());

/// The most search answers kept.
const FOUND_KEPT: usize = 256;

/// Forgets every kept search answer of the library in `folder`: it changed, so a model it lacked
/// may be in it now. A search still running keeps its place, so it is not started twice.
pub fn forget_library_finds(folder: &Path) {
    if let Ok(mut f) = FOUND.lock() {
        f.retain(|((dir, _), found)| dir != folder || matches!(found, Found::Seeking));
    }
}

fn kept_found(key: &FoundKey) -> Option<Found> {
    FOUND.lock().ok()?.iter().find(|(k, _)| k == key).map(|(_, found)| found.clone())
}

fn keep_found(key: FoundKey, found: Found) {
    if let Ok(mut f) = FOUND.lock() {
        f.retain(|(k, _)| *k != key);
        f.push((key, found));
        let over = f.len().saturating_sub(FOUND_KEPT);
        f.drain(..over);
    }
}

/// The STEP file under `folder` with the model's fingerprint, sought once a session
/// ([`FOUND`]): a kept file is taken again while it keeps its size and time; a kept "nowhere"
/// is the answer until the library is saved or the app restarts. An unknown answer (or a kept
/// file whose size or time changed) starts one search beside the caller and answers `None`
/// until it ends ([`seeking`]): over the shop's network drive one search of the whole library
/// takes minutes (89 files, 115 MB: 93 s on ShopPC-04, 2026-12-21), so opening a job, drawing
/// and checking never wait for it (Verify Vera, #594). The library's own path is not looked at
/// first ([`library_model_file`] does).
pub(crate) fn sought_model_file(folder: &Path, model: &ModelRef) -> Option<PathBuf> {
    let key = (folder.to_path_buf(), model.sha256.clone());
    match kept_found(&key) {
        Some(Found::Nowhere | Found::Seeking) => return None,
        Some(Found::At(file, stamp)) => {
            let now = stamp_of(&file);
            if now.is_some() && now == stamp {
                return Some(file);
            }
        }
        None => {}
    }
    keep_found(key.clone(), Found::Seeking);
    let sha = model.sha256.clone();
    let started = std::thread::Builder::new().name("fixture-model-search".into()).spawn(move || {
        let mut budget = (MAX_FILES_SOUGHT, MAX_BYTES_SOUGHT);
        let found = seek(&key.0, &sha, 0, &mut budget);
        keep_found(key, found.as_ref().map_or(Found::Nowhere, |f| Found::At(f.clone(), stamp_of(f))));
    });
    if started.is_err() {
        // No thread: the answer stays unknown, and the next caller tries again.
        if let Ok(mut f) = FOUND.lock() {
            f.retain(|(k, found)| !(k.0 == folder && k.1 == model.sha256 && matches!(found, Found::Seeking)));
        }
    }
    None
}

/// Whether a search of `folder` for the model is running ([`sought_model_file`]).
pub(crate) fn seeking(folder: &Path, model: &ModelRef) -> bool {
    matches!(kept_found(&(folder.to_path_buf(), model.sha256.clone())), Some(Found::Seeking))
}

/// Waits (up to a minute) until no search of the library runs.
#[cfg(test)]
pub(crate) fn wait_for_searches() {
    for _ in 0..600 {
        if FOUND.lock().is_ok_and(|f| !f.iter().any(|(_, found)| matches!(found, Found::Seeking))) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// A file's SHA-256 (lower-case hex), when it can be read within the model size cap.
fn sha_of(file: &Path) -> Option<String> {
    crate::slicer_icon::read_capped(file, MAX_MODEL_TEXT).map(|bytes| sha256_hex(&bytes))
}

fn is_step(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("step") || e.eq_ignore_ascii_case("stp"))
}

/// The first STEP file under `dir` with fingerprint `sha`: a folder's files by name, then its
/// folders by name, within `budget` (files, bytes) left.
fn seek(dir: &Path, sha: &str, depth: usize, budget: &mut (usize, u64)) -> Option<PathBuf> {
    if depth > MAX_DEPTH_SOUGHT {
        return None;
    }
    let mut entries: Vec<std::fs::DirEntry> = std::fs::read_dir(dir).ok()?.filter_map(std::result::Result::ok).collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    let mut folders = Vec::new();
    for entry in entries {
        // A link is never followed: the search stays inside the library folder.
        let Ok(kind) = entry.file_type() else { continue };
        let path = entry.path();
        if kind.is_dir() {
            folders.push(path);
        } else if kind.is_file() && is_step(&path) {
            let len = entry.metadata().map_or(u64::MAX, |m| m.len());
            if budget.0 == 0 || len > budget.1 || len > MAX_MODEL_TEXT {
                continue;
            }
            budget.0 -= 1;
            budget.1 -= len;
            if sha_of(&path).as_deref() == Some(sha) {
                return Some(path);
            }
        }
    }
    folders.into_iter().find_map(|f| seek(&f, sha, depth + 1, budget))
}

/// Points each library fixture's linked design part at its model in the fixture library
/// `folder` (on opening a design, before its linked parts are read): a link keeps a whole path,
/// so a design opened on another PC, or after the library's folder moved, finds the shop's
/// library again ([`library_model_file`]): a search for a model moved or renamed in the library
/// never holds the open up; its answer is used from the next open, and by the checks once it
/// ends. A model not found leaves the link as it
/// was: it then reads as missing, and the fixture is named as not checked. Gives one line for
/// each fixture whose model was not found (or is still being looked for); nothing without a folder.
pub fn find_library_links(doc: &mut Document, folder: Option<&str>) -> Vec<String> {
    let Some(folder) = folder.filter(|f| !f.trim().is_empty()) else { return Vec::new() };
    let folder = Path::new(folder);
    let mut moves: Vec<(u64, String)> = Vec::new();
    let mut lost = Vec::new();
    for setup in &doc.manufacture.setups {
        for link in &setup.fixture_links {
            let Some(model) = setup.workholding.iter().find(|u| u.use_id() == link.use_id).map(|u| &u.def.model) else { continue };
            let Some(design_link) = doc.links.get(&link.component) else { continue };
            if moves.iter().any(|(c, _)| *c == link.component) {
                continue;
            }
            match library_model_file(folder, model) {
                Some(file) => {
                    let whole = file.to_string_lossy().into_owned();
                    if design_link.path != whole {
                        moves.push((link.component, whole));
                    }
                }
                None if seeking(folder, model) => lost.push(format!(
                    "setup {:?}: fixture {:?}'s model {:?} is not where the fixture library keeps it; looking for it there",
                    setup.name, link.use_id, model.path
                )),
                None => lost.push(format!("setup {:?}: fixture {:?}'s model {:?} is not in the fixture library", setup.name, link.use_id, model.path)),
            }
        }
    }
    for (component, path) in moves {
        if let Some(l) = doc.links.get_mut(&component) {
            l.path = path;
        }
    }
    lost
}

#[cfg(test)]
#[path = "manufacture_fixture_design_tests.rs"]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
