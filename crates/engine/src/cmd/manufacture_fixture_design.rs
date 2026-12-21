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

/// Where a library model is now: the library's own path when its file still has the setup's
/// fingerprint (SHA-256), else the first STEP file under `folder` that has it (a model moved or
/// renamed in the library), sought by name order and never through a link out of the folder.
/// `None`: no file in the library has it.
pub(crate) fn library_model_file(folder: &Path, model: &ModelRef) -> Option<PathBuf> {
    if solidcraft_cam_fixture::model_path_is_valid(&model.path) {
        let named = folder.join(&model.path);
        if sha_of(&named).as_deref() == Some(model.sha256.as_str()) {
            return Some(named);
        }
    }
    let mut budget = (MAX_FILES_SOUGHT, MAX_BYTES_SOUGHT);
    seek(folder, &model.sha256, 0, &mut budget)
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
/// library again by the model's fingerprint. A model the library no longer has leaves the link
/// as it was: it then reads as missing, and the fixture is named as not checked. Gives one line
/// for each fixture whose model was not found; nothing without a folder.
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
