//! A setup's workholding as exact solids: each fixture's bodies read from its model file in the
//! fixture library folder and moved where `cam-fixture` places them, the parallels as boxes, and
//! the check that a part body reaches into what the jaws or a dovetail fixture hold.
//!
//! Everything here is in the setup's WCS, the frame `cam-sim` checks toolpaths in. A fixture
//! whose model can't be read (no library folder, the file missing, changed since it was added,
//! not STEP, or without a body the fixture names) is listed in [`FixtureSolids::unchecked`] and
//! has no solid: a simulation must say its fixtures were not checked, never treat them as absent
//! (`cam-plan/INTERFACES.md`, workholding).
//!
//! Reading a model and building its solids is slow (a STEP import, then per-face bounds): call
//! this off the window thread, with a cancel the caller's Cancel button sets. The last
//! [`MODELS_KEPT`] models read (up to [`MODELS_KEPT_BYTES`] of text) are kept by path and hash, so a check run again (each press of
//! Post) imports none of them again; a file that changed has another hash and is read afresh.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

pub use solidcraft_cam_fixture::StockBox;
use solidcraft_cam_fixture::{PlacedParallel, place, place_runs};
use solidcraft_cam_part::PartSolid;
use solidcraft_cam_sim::{BoxSolid, Obstacle};
use solidcraft_doc::manufacture::model::{
    FixtureConfig, FixtureDef, FixtureUse, Frame, JAWS_IN_DOUBT, JawSet, LIBRARY_GONE, LIBRARY_NEWER, ModelRef, PieceRead, Setup, SetupFinding,
    Slide, Stock, Wcs, ZeroPick, holding_use,
};
use solidcraft_kernel::{Body, BoolOp};
use solidcraft_math::Vec3;

use super::manufacture_fixture_files::Stamps;
use super::manufacture_gripper_step::{changes_own_jaws, cut_in as cut_step, jaw_with_step, misses};
use super::manufacture_same_part::same_part;

/// Common volume over which a part body counts as reaching into the workholding, mm³.
pub const PART_IN_WORKHOLDING_VOLUME: f64 = 1e-3;

/// The largest fixture model file read, in bytes.
pub const MAX_MODEL_TEXT: u64 = 256 << 20;

/// How many fixture models stay read between calls.
pub const MODELS_KEPT: usize = 8;

/// The most STEP text, in bytes, whose imports stay read between calls (an import holds several
/// times its text): the oldest go first.
pub const MODELS_KEPT_BYTES: usize = 128 << 20;

/// A model kept: the file, its hash, its text's size, its import.
type Kept<T> = (PathBuf, String, usize, T);

/// The models read lately. Newest last.
static MODELS: Mutex<Vec<Kept<Arc<solidcraft_kernel::StepImport>>>> = Mutex::new(Vec::new());

/// Drop the oldest kept models until at most [`MODELS_KEPT`] are kept, holding at most
/// [`MODELS_KEPT_BYTES`] of text. One model bigger than that is not kept at all.
fn trim_kept<T>(kept: &mut Vec<Kept<T>>) {
    let mut bytes: usize = kept.iter().map(|k| k.2).sum();
    let mut drop = 0;
    while drop < kept.len() && (kept.len() - drop > MODELS_KEPT || bytes > MODELS_KEPT_BYTES) {
        bytes -= kept[drop].2;
        drop += 1;
    }
    kept.drain(..drop);
}

/// The files being imported now, so that a second asker waits for the first instead of taking as
/// long again beside it.
static IMPORTING: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// Told when one of [`IMPORTING`] is done.
static IMPORTED: Condvar = Condvar::new();

/// Its file is in [`IMPORTING`] until this is dropped.
struct Importing<'a>(&'a Path);

impl<'a> Importing<'a> {
    /// Waits until nobody else imports `file`. A poisoned lock only means nobody waits.
    fn begin(file: &'a Path) -> Self {
        if let Ok(mut now) = IMPORTING.lock().and_then(|now| IMPORTED.wait_while(now, |now| now.iter().any(|f| f == file))) {
            now.push(file.to_path_buf());
        }
        Importing(file)
    }
}

impl Drop for Importing<'_> {
    fn drop(&mut self) {
        if let Ok(mut now) = IMPORTING.lock() {
            now.retain(|f| f != self.0);
        }
        IMPORTED.notify_all();
    }
}

/// The models [`read_ahead`] was asked for, with their hashes: each is read ahead once, or one that
/// doesn't read would be tried again after every change to the design.
static AHEAD: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());

/// Reads the models of `models` in `folder` into the kept ones, as many as are kept, so the first
/// toolpath, probe or check that needs one finds it there: a vise's takes some 10 s to read (Bill
/// on small-47, 2026-12-25). One that can't be read is said by whoever needs it.
pub(crate) fn read_ahead(folder: &Path, models: &[ModelRef]) {
    let mut bytes = 0;
    for model in models.iter().take(MODELS_KEPT) {
        let asked = (folder.join(&model.path), model.sha256.clone());
        // Away: looked for again with the next read of the files.
        let Some((size, _)) = file_stamp(&asked.0) else { continue };
        bytes += size;
        let Ok(mut before) = AHEAD.lock() else { return };
        if bytes > MODELS_KEPT_BYTES as u64 {
            return;
        }
        if before.contains(&asked) {
            continue;
        }
        before.push(asked);
        drop(before);
        let _ = read_model(folder, model, true);
    }
}

/// The models the window's thread wanted and found not in memory, each with its library folder:
/// [`models_waiting`] hands them out to be read beside the window.
static WAITING: Mutex<Vec<(PathBuf, ModelRef)>> = Mutex::new(Vec::new());

/// Why a model read beside the window can't be used, by its library folder, until it can.
static REFUSED: Mutex<Vec<(PathBuf, ModelRef, Miss)>> = Mutex::new(Vec::new());

/// How often a read beside the window gave another answer than before.
static READ_BESIDE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// What a fixture's model that is still to be read beside the window is refused with.
pub(crate) const NOT_READ: &str = "is still being read";

/// What one larger than all the models kept in memory is refused with there.
const TOO_BIG: &str = "is too big to look at while you work; Generate and Post read it";

/// The models still to be read for the window, to be read on any thread.
#[derive(Clone)]
pub struct ModelsWaiting(Vec<(PathBuf, ModelRef)>);

/// The models the window waits for, once: `None` when it waits for none.
pub fn models_waiting() -> Option<ModelsWaiting> {
    let waiting = std::mem::take(&mut *WAITING.lock().ok()?);
    (!waiting.is_empty()).then_some(ModelsWaiting(waiting))
}

/// The models of `folder` at one of `paths` that were missing when last read beside the window, to
/// be looked for again: the folder coming back changes nothing in the design.
pub(crate) fn models_missing(folder: &Path, paths: &std::collections::BTreeSet<&str>) -> Option<ModelsWaiting> {
    let refused = REFUSED.lock().ok()?;
    let missing = refused.iter().filter(|(f, m, why)| f == folder && matches!(why, Miss::Missing(_)) && paths.contains(m.path.as_str()));
    let missing: Vec<_> = missing.map(|(f, m, _)| (f.clone(), m.clone())).collect();
    (!missing.is_empty()).then_some(ModelsWaiting(missing))
}

/// Why `model` of `folder` was refused when last read beside the window.
fn refused_before(folder: &Path, model: &ModelRef) -> Option<Miss> {
    let refused = REFUSED.lock().ok()?;
    refused.iter().find(|(f, m, _)| f == folder && m.path == model.path && m.sha256 == model.sha256).map(|r| r.2.clone())
}

/// Another number whenever what the window can say of a fixture's model may have changed: one it
/// waited for was read or refused, or a file was found changed.
pub fn models_beside_changed() -> u64 {
    READ_BESIDE.load(std::sync::atomic::Ordering::Relaxed) + super::manufacture_fixture_files::fixture_files_changed()
}

impl ModelsWaiting {
    #[cfg(test)]
    pub(crate) fn of(folder: &Path, model: &ModelRef) -> Self {
        ModelsWaiting(vec![(folder.to_path_buf(), model.clone())])
    }

    /// Waits again: no thread could be started to read them.
    pub fn put_back(self) {
        let Ok(mut waiting) = WAITING.lock() else { return };
        for one in self.0 {
            if !waiting.contains(&one) {
                waiting.push(one);
            }
        }
    }

    /// Reads each into memory, or keeps why it can't be used.
    pub fn run(self) {
        for (folder, model) in self.0 {
            let file = folder.join(&model.path);
            let read = read_model(&folder, &model, true).err();
            let kept = || kept_model(&file, &model.sha256).is_some();
            let too_big = || file_stamp(&file).is_some_and(|(size, _)| size > MODELS_KEPT_BYTES as u64);
            let read = read.or_else(|| (!kept() && too_big()).then(|| Miss::Other(TOO_BIG.into())));
            let Ok(mut refused) = REFUSED.lock() else { return };
            let here = |r: &(PathBuf, ModelRef, Miss)| r.0 == folder && r.1.path == model.path && r.1.sha256 == model.sha256;
            let before = refused.iter().position(here).map(|i| refused.remove(i).2);
            let same = read.is_some() && read == before;
            // One that made way for others since is not in memory after all: the window goes on waiting.
            let news = !same && (read.is_some() || kept());
            if let Some(why) = read {
                refused.push((folder, model, why));
                let over = refused.len().saturating_sub(MOST_REFUSED);
                refused.drain(..over);
            }
            drop(refused);
            if news {
                READ_BESIDE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
}

/// How many refused models are remembered; the oldest go first.
const MOST_REFUSED: usize = 64;

/// `model` from memory only, without a look at the disk: the window's thread never waits for the
/// shop's folder (Verify Vera, 2026-12-29). One not there is asked for ([`models_waiting`]) and
/// refused with what the last read of it said, or with [`NOT_READ`].
fn model_in_memory(folder: &Path, model: &ModelRef) -> Result<Arc<solidcraft_kernel::StepImport>, Miss> {
    if let Some(in_design) = model_in_design(model) {
        return in_design;
    }
    let file = folder.join(&model.path);
    if let Some(import) = kept_model(&file, &model.sha256) {
        return Ok(import);
    }
    let refused = refused_before(folder, model);
    if refused != Some(Miss::Other(TOO_BIG.into()))
        && let Ok(mut waiting) = WAITING.lock()
        && !waiting.iter().any(|(f, m)| f == folder && m == model)
    {
        waiting.push((folder.to_path_buf(), model.clone()));
    }
    Err(refused.unwrap_or_else(|| Miss::Other(NOT_READ.into())))
}

/// A model that is no file of the library: a component of the design, or a plate made from its sizes.
fn model_in_design(model: &ModelRef) -> Option<Result<Arc<solidcraft_kernel::StepImport>, Miss>> {
    let read = super::manufacture_fixture_piece::kept(model).or_else(|| super::manufacture_new_plate::made_from(model))?;
    Some(read.map_err(Miss::Other))
}

/// The model at `file` with hash `sha256`, read again only when it isn't kept.
pub(crate) fn import_model(file: &Path, sha256: &str, text: &[u8]) -> Result<Arc<solidcraft_kernel::StepImport>, String> {
    let _alone = Importing::begin(file);
    if let Some(import) = kept_model(file, sha256) {
        return Ok(import);
    }
    let import = solidcraft_kernel::step_import_shared(&String::from_utf8_lossy(text)).map_err(|e| e.to_string())?;
    // A poisoned lock only means nothing is kept this time.
    if let Ok(mut kept) = MODELS.lock() {
        kept.retain(|(f, _, _, _)| f != file);
        kept.push((file.to_path_buf(), sha256.to_string(), text.len(), import.clone()));
        trim_kept(&mut kept);
    }
    Ok(import)
}

/// The kept import of `file` as it was with hash `sha256`.
fn kept_model(file: &Path, sha256: &str) -> Option<Arc<solidcraft_kernel::StepImport>> {
    MODELS.lock().ok()?.iter().find(|(f, h, _, _)| f == file && h == sha256).map(|k| k.3.clone())
}

/// A file's size and modified time.
type Stamp = (u64, std::time::SystemTime);

/// Files that read with a hash at a stamp, newest last: [`MODELS_KEPT`] of them.
static STAMPS: Mutex<Vec<(PathBuf, Stamp, String)>> = Mutex::new(Vec::new());

/// `file`'s size and modified time, when the drive gives them.
fn file_stamp(file: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(file).ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// Remember that `file` at `stamp` read with hash `sha256`.
fn keep_stamp(file: &Path, stamp: Stamp, sha256: &str) {
    if let Ok(mut s) = STAMPS.lock() {
        s.retain(|(f, _, _)| f != file);
        s.push((file.to_path_buf(), stamp, sha256.to_string()));
        let over = s.len().saturating_sub(MODELS_KEPT);
        s.drain(..over);
    }
}

/// The kept import of `file` when it still has the stamp it had when it read with hash `sha256`.
fn kept_unchanged(file: &Path, stamp: Stamp, sha256: &str) -> Option<Arc<solidcraft_kernel::StepImport>> {
    let same = STAMPS.lock().ok()?.iter().any(|(f, st, h)| f == file && *st == stamp && h == sha256);
    if !same {
        return None;
    }
    kept_model(file, sha256)
}

/// What a cancelled check leaves a fixture.
const CANCELLED: &str = "the check was cancelled";

/// One body of a fixture, in the WCS.
pub struct FixtureSolid {
    pub fixture: String,
    /// The body's name in the fixture's model.
    pub body: String,
    pub solid: Body,
}

/// A fixture with no solids, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Unchecked {
    pub fixture: String,
    pub reason: String,
}

/// A setup's workholding as solids.
pub struct FixtureSolids {
    pub solids: Vec<FixtureSolid>,
    pub parallels: Vec<PlacedParallel>,
    /// Placement findings, then a `ModelMissing` or `ModelChanged` per fixture whose file is so.
    pub findings: Vec<SetupFinding>,
    pub unchecked: Vec<Unchecked>,
    /// Fixtures that are there as the setup draws them, and what is not sure of each: the library
    /// has other numbers for it now, or no longer has it. Only when reading what to keep a tool
    /// off; everywhere else such a fixture is in `unchecked`.
    pub(crate) as_drawn: Vec<Unchecked>,
    /// The jaw version in each fixture that has one fitted, by its name in the setup.
    pub fitted: Vec<(String, String)>,
    /// The vises each holding a copy of the part, with the motion from the holding vise's.
    pub(crate) copies: Vec<(String, Frame)>,
}

/// The column-major matrix of a frame: model coordinates to the frame's parent.
pub fn frame_matrix(f: &Frame) -> [[f64; 4]; 4] {
    let (x, z) = (f.x_axis, f.z_axis);
    let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
    [[x[0], x[1], x[2], 0.0], [y[0], y[1], y[2], 0.0], [z[0], z[1], z[2], 0.0], [f.origin[0], f.origin[1], f.origin[2], 1.0]]
}

/// The column-major matrix taking design coordinates into the WCS.
pub fn design_to_wcs(w: &Wcs) -> [[f64; 4]; 4] {
    let (x, z) = (w.x_axis, w.z_axis);
    let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let o = w.origin;
    // Rows of the rotation are the WCS axes; the shift takes the WCS origin to 0.
    [[x[0], y[0], z[0], 0.0], [x[1], y[1], z[1], 0.0], [x[2], y[2], z[2], 0.0], [-dot(x, o), -dot(y, o), -dot(z, o), 1.0]]
}

/// The SHA-256 of `bytes`, in lower-case hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The setup's workholding as solids in its WCS. `folder` is the fixture library folder (`None`
/// when none is set: every fixture is unchecked); `stock_box` the stock's box in the WCS for a
/// body or earlier-setup stock. `cancel` is asked before each fixture's model is read and each
/// body moved; once it answers true, the fixtures not done are unchecked, "the check was
/// cancelled".
///
/// # Errors
/// The placement's refusal (`cam-fixture`'s [`place`]), in words.
pub fn fixture_solids(setup: &Setup, folder: Option<&Path>, stock_box: Option<StockBox>, cancel: &dyn Fn() -> bool) -> Result<FixtureSolids, String> {
    solids_of(setup, folder, stock_box, cancel, false)
}

/// The library in `folder` as it is now; `None` when it has none or it can't be read (a
/// fixture is then held to its own copy alone, as before the library had one).
fn library_now(folder: &Path) -> Option<solidcraft_doc::manufacture::model::FixtureLibrary> {
    let bytes = crate::slicer_icon::read_capped(&folder.join(solidcraft_cam_fixture::LIBRARY_FILE), solidcraft_cam_fixture::MAX_FILE_BYTES as u64)?;
    solidcraft_cam_fixture::read(&bytes).ok().map(|i| i.library)
}

/// The library's entry is what the setup copied, in everything that places or shapes the
/// fixture. Its name, where its numbers come from and its ProShop link are words about it, and
/// its saved configurations are other setups' (a setup holds its own): none of them changes
/// what this setup holds, so a renamed fixture or a link added to it stays checked.
///
/// Its joint points may be more or fewer at the end of the list: a new one is only ever added
/// there, and one more place to stand on moves nothing that stands already. One that was moved,
/// or taken out from between others, is another fixture.
///
/// Jaws added to it since change nothing either: the setup holds with the ones it copied, on Automatic
/// too. Those must still be there, by name, as they were.
///
/// Nor does a longer opening: where the jaws stand comes from the stock, and the most they open to is
/// only ever a warning, which the copy's shorter one gives sooner. A shorter one is news.
///
/// Every field is named here, so a field added to [`FixtureDef`] must be put on one side.
pub(crate) fn same_fixture(library: &FixtureDef, copy: &FixtureDef) -> bool {
    let copy = &*solidcraft_cam_fixture::pair::without_picks(copy);
    let held = |def: &FixtureDef| {
        let FixtureDef {
            id,
            name: _,
            kind,
            source: _,
            model,
            parts,
            slide: _,
            jaw_sets: _,
            seat,
            mounts,
            stations: _,
            min_grip,
            dovetail,
            configs: _,
            proshop: _,
            datums,
            nickname: _,
        } = def.clone();
        (id, kind, model, parts, seat, mounts, min_grip, dovetail, datums)
    };
    let joints = library.stations.iter().zip(&copy.stations).all(|(a, b)| a == b);
    let jaws = copy.jaw_sets.iter().all(|j| library.jaw_sets.contains(j));
    let slide = match (&library.slide, &copy.slide) {
        (Some(now), Some(was)) => now.open_max >= was.open_max && Slide { open_max: was.open_max, ..*now } == *was,
        (now, was) => now == was,
    };
    joints && jaws && slide && held(library) == held(copy)
}

/// The most any size or place of `u` differs from what `library` has of it now, mm. `None` when
/// anything else differs, such as its model, its bodies, which way something faces or a joint
/// point taken out, and when it can't be told.
pub(super) fn differs_by(library: &solidcraft_doc::manufacture::model::FixtureLibrary, u: &FixtureUse) -> Option<f64> {
    let copy = super::manufacture_fixture_piece::as_in_library(u)?;
    let now = library.fixtures.iter().find(|f| f.id == u.def.id)?;
    let was = solidcraft_cam_fixture::pair::without_picks(&copy).into_owned();
    let jaw_sets = was.jaw_sets.iter().map(|w| now.jaw_sets.iter().find(|n| n.name == w.name).cloned()).collect::<Option<Vec<_>>>()?;
    let stations = now.stations.get(..was.stations.len())?.to_vec();
    // A longer opening is no news ([`same_fixture`]).
    let mut slide = now.slide;
    if let (Some(now), Some(was)) = (&mut slide, &was.slide) {
        now.open_max = now.open_max.min(was.open_max);
    }
    // Words about it, and what only other setups go by.
    let now = FixtureDef {
        name: was.name.clone(),
        source: was.source.clone(),
        configs: was.configs.clone(),
        proshop: was.proshop.clone(),
        nickname: was.nickname.clone(),
        jaw_sets,
        slide,
        stations,
        ..now.clone()
    };
    let by = most_apart(&serde_json::to_value(&now).ok()?, &serde_json::to_value(&was).ok()?, "")?;
    by.is_finite().then_some(by)
}

/// The most two saved fixtures' lengths differ; `None` when anything but a length does. `key` is
/// what the value is saved under: a direction and an angle are no length.
fn most_apart(a: &serde_json::Value, b: &serde_json::Value, key: &str) -> Option<f64> {
    use serde_json::Value;
    if a == b {
        return Some(0.0);
    }
    match (a, b) {
        (Value::Number(a), Value::Number(b)) if !matches!(key, "x_axis" | "z_axis" | "axis" | "angle") => Some((a.as_f64()? - b.as_f64()?).abs()),
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            a.iter().zip(b).try_fold(0.0, |most: f64, (a, b)| Some(most.max(most_apart(a, b, key)?)))
        }
        (Value::Object(a), Value::Object(b)) if a.len() == b.len() => {
            a.iter().try_fold(0.0, |most: f64, (k, a)| Some(most.max(most_apart(a, b.get(k)?, k)?)))
        }
        _ => None,
    }
}

/// [`same_fixture`] with no jaws added to the library's and no longer opening either: `copy` can take
/// its place there without taking any of that back.
pub(crate) fn can_replace(library: &FixtureDef, copy: &FixtureDef) -> bool {
    let own = copy.jaw_sets.iter().filter(|j| j.pair.is_none()).count();
    library.jaw_sets.len() == own && library.slide == copy.slide && same_fixture(library, copy)
}

/// The last joint point of use `id` that something in the workholding stands on, counted from 1;
/// 0 when nothing does (a free place on it is none of its joint points).
fn stood_on(workholding: &[FixtureUse], id: &str) -> usize {
    let on = |u: &FixtureUse| u.config.on.as_ref().filter(|m| m.fixture == id && m.at.is_none()).map(|m| m.station as usize);
    workholding.iter().filter_map(on).max().unwrap_or(0)
}

/// Said of a library fixture with no folder to read it from.
const NO_FOLDER_SET: &str = "no fixture library folder is set, choose it in Preferences";

/// What the library has of a fixture that a setup's copy of it isn't.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LibrarySays {
    Gone,
    Newer,
    /// Only the joint point something stands on was taken out.
    JointGone,
}

/// Whether a person changed bodies of `u`'s fixture in the design: what it looks like is then the
/// setup's own, and only what the library says of it in numbers can be newer there.
pub(super) fn own_bodies(u: &FixtureUse) -> bool {
    !super::manufacture_fixture_from_file::changed_parts(u).is_empty()
}

/// Whether the library's `now` says of itself what `copy` does, whatever bodies either has.
pub(crate) fn same_but_bodies(now: &FixtureDef, copy: &FixtureDef) -> bool {
    let with_its = |c: &JawSet| {
        let n = now.jaw_sets.iter().find(|n| n.name == c.name)?;
        Some(JawSet {
            model: c.model.clone(),
            fixed_bodies: c.fixed_bodies.clone(),
            moving_bodies: c.moving_bodies.clone(),
            replaces: c.replaces.clone(),
            ..n.clone()
        })
    };
    let copy = &*solidcraft_cam_fixture::pair::without_picks(copy);
    let jaw_sets = copy.jaw_sets.iter().filter_map(with_its).collect();
    same_fixture(&FixtureDef { model: copy.model.clone(), parts: copy.parts.clone(), jaw_sets, ..now.clone() }, copy)
}

/// What `library` says of fixture `u` of `workholding`; `None` when it has it as the setup does, or
/// has no say in it: a piece changed in the design, or a plate only in it, is a person's own.
pub(crate) fn library_says(
    library: &solidcraft_doc::manufacture::model::FixtureLibrary,
    workholding: &[FixtureUse],
    u: &FixtureUse,
) -> Option<LibrarySays> {
    let as_added = super::manufacture_fixture_piece::as_in_library(u)?;
    if super::manufacture_new_plate::is_recipe(&as_added.model) {
        return None;
    }
    match library.fixtures.iter().find(|f| f.id == u.def.id) {
        None => Some(LibrarySays::Gone),
        Some(now) if !same_fixture(now, &as_added) && !(own_bodies(u) && same_but_bodies(now, &as_added)) => Some(LibrarySays::Newer),
        // Its last joint points may be gone (`same_fixture`), but not one something stands on.
        Some(now) if stood_on(workholding, u.use_id()) > now.stations.len() => Some(LibrarySays::JointGone),
        Some(_) => None,
    }
}

/// The fixtures of `workholding` the library has something newer of than the setup's copy.
pub(super) fn newer_in<'a>(library: &solidcraft_doc::manufacture::model::FixtureLibrary, workholding: &'a [FixtureUse]) -> Vec<&'a FixtureUse> {
    // A plate that is only in the design is none of the library's, whatever that calls its own.
    let differs = |u: &&FixtureUse| {
        !super::manufacture_new_plate::only_in_design(&u.def)
            && matches!(library_says(library, workholding, u), Some(LibrarySays::Newer | LibrarySays::JointGone))
    };
    workholding.iter().filter(differs).collect()
}

/// What a setup's workholding is, as a key for anything worked out from it (fixture checks,
/// toolpaths that keep out of the fixtures): SHA-256 of every fixture's whole definition and
/// configuration, so any edit to any of them gives another key.
pub fn workholding_key(setup: &Setup) -> String {
    sha256_hex(&super::manufacture_fixture_piece::uses_text(&setup.workholding))
}

/// [`fixture_solids`]; with `by_stamp`, a model whose file still has the size and time it had when
/// it last read with the right hash is taken from the kept models without reading it again (for
/// drawing only: checks always read and hash the file).
pub(crate) fn solids_of(
    setup: &Setup,
    folder: Option<&Path>,
    stock_box: Option<StockBox>,
    cancel: &dyn Fn() -> bool,
    by_stamp: bool,
) -> Result<FixtureSolids, String> {
    let zero = setup.zero_from.as_deref().unwrap_or_default();
    let held = if by_stamp { Held::Drawn } else { Held::ToLibrary };
    solids_held((&setup.workholding, &copy_vises(setup)), (&setup.stock, zero), (folder, None), stock_box, cancel, held, &|_| true)
}

/// The vises that each hold a copy of the part `setup`'s holding vise holds ([`Setup::runs`]).
pub(crate) fn copy_vises(setup: &Setup) -> Vec<String> {
    setup.runs().into_iter().skip(1).map(|r| r.use_id).collect()
}

/// [`solids_of`] for a workholding and stock that are in no setup yet (what a form would make),
/// reading the models of the uses `wanted` picks only. All are placed, those in `runs` closed on
/// a copy of what the holding vise holds ([`copy_vises`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn solids_where(
    workholding: &[FixtureUse],
    stock: &Stock,
    folder: Option<&Path>,
    stock_box: Option<StockBox>,
    cancel: &dyn Fn() -> bool,
    by_stamp: bool,
    wanted: &dyn Fn(&FixtureUse) -> bool,
    runs: &[String],
) -> Result<FixtureSolids, String> {
    solids_held((workholding, runs), (stock, &[]), (folder, None), stock_box, cancel, if by_stamp { Held::Drawn } else { Held::ToLibrary }, wanted)
}

/// [`solids_where`] for the window's thread: from the models in memory only.
pub(crate) fn solids_in_memory(
    setup: &Setup,
    folder: Option<&Path>,
    stock_box: Option<StockBox>,
    wanted: &dyn Fn(&FixtureUse) -> bool,
) -> Result<FixtureSolids, String> {
    solids_held(
        (&setup.workholding, &copy_vises(setup)),
        (&setup.stock, setup.zero_from.as_deref().unwrap_or_default()),
        (folder, None),
        stock_box,
        &|| false,
        Held::InMemory,
        wanted,
    )
}

/// [`fixture_solids`] for keeping a tool off: what the setup draws is there, also when the library
/// has newer numbers for it or no longer has it, which [`FixtureSolids::as_drawn`] says. Running
/// through a vise a person sees there is worse than keeping off old numbers (Verify Vera,
/// 2026-12-24). `files` is what the folder's files held when this toolpath was started, where that
/// was read: a model that held then what is kept of it isn't read from the shared folder twice.
pub(crate) fn solids_to_keep_off(
    setup: &Setup,
    (folder, files): (Option<&Path>, Option<&Stamps>),
    stock_box: Option<StockBox>,
    cancel: &dyn Fn() -> bool,
) -> Result<FixtureSolids, String> {
    let zero = setup.zero_from.as_deref().unwrap_or_default();
    solids_held((&setup.workholding, &copy_vises(setup)), (&setup.stock, zero), (folder, files), stock_box, cancel, Held::ToSetup, &|_| true)
}

/// What the fixtures of a setup are held to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Held {
    /// Nothing: a picture, its models taken from the kept ones.
    Drawn,
    /// Nothing, and no file is looked at: only models in memory ([`model_in_memory`]).
    InMemory,
    /// The library as it is now: one that changed there is not checked.
    ToLibrary,
    /// The setup's own copy, saying where the library's is another or gone.
    ToSetup,
}

fn solids_held(
    (workholding, runs): (&[FixtureUse], &[String]),
    (stock, zero): (&Stock, &[ZeroPick]),
    (folder, files): (Option<&Path>, Option<&Stamps>),
    stock_box: Option<StockBox>,
    cancel: &dyn Fn() -> bool,
    held: Held,
    wanted: &dyn Fn(&FixtureUse) -> bool,
) -> Result<FixtureSolids, String> {
    let by_stamp = matches!(held, Held::Drawn | Held::InMemory);
    // A file that held what is kept of it when this was started isn't read again.
    let held_kept = |file: &Path, m: &ModelRef| files.filter(|f| f.model(&m.path) == m.sha256).and_then(|_| kept_model(file, &m.sha256));
    let read = |folder: &Path, m: &ModelRef| match held_kept(&folder.join(&m.path), m) {
        Some(import) => Ok(import),
        None if held == Held::InMemory => model_in_memory(folder, m),
        // One this was started with that is another file by now, or away: the design's copy of it.
        None => read_model(folder, m, by_stamp)
            .or_else(|miss| files.filter(|f| f.model(&m.path) == m.sha256).and_then(|_| from_design(&folder.join(&m.path), m)).unwrap_or(Err(miss))),
    };
    let placed = place_runs(workholding, stock, stock_box, runs).map_err(|e| e.to_string())?;
    let mut out = FixtureSolids {
        solids: Vec::new(),
        parallels: placed.parallels.clone(),
        findings: placed.findings.clone(),
        unchecked: Vec::new(),
        as_drawn: Vec::new(),
        fitted: placed.fixtures.iter().filter_map(|f| f.jaw_set.clone().map(|j| (f.id.clone(), j))).collect(),
        copies: placed.runs.iter().map(|r| (r.fixture.clone(), r.motion)).collect(),
    };
    // Checks hold each fixture to the library's entry as it is now (drawing does not).
    let library = if by_stamp { None } else { folder.and_then(library_now) };
    for u in workholding.iter().filter(|u| wanted(u)) {
        // A vise holding a copy of the part has in it what the holding one has: its jaws, cut and
        // changed in the design as they are there.
        let copied = placed.runs.iter().any(|r| r.fixture == u.use_id());
        let from = holding_use(workholding).filter(|_| copied).unwrap_or(u);
        // Named by its use in the setup (one fixture can stand in it several times); held to the
        // library by the fixture's own id.
        let id = &u.use_id().to_string();
        let skip = |out: &mut FixtureSolids, reason: String| out.unchecked.push(Unchecked { fixture: id.clone(), reason });
        if cancel() {
            skip(&mut out, CANCELLED.into());
            continue;
        }
        // A second fixture on the first one's stock stands where it really is not: nothing here
        // checks anything against the real one (Verify Vera). Unknown, never placed in the check.
        if let Some(first) = placed.findings.iter().find_map(|f| match f {
            SetupFinding::StockHeldTwice { fixture, first } if fixture == id => Some(first),
            _ => None,
        }) {
            skip(&mut out, format!("it is placed on the same stock as {first}: give it its place on the table"));
            continue;
        }
        // A component of the design is read from the design, never quietly from the library.
        if let Some(piece) = &from.piece {
            match &piece.read {
                Some(PieceRead::Read { .. } | PieceRead::Jaws { .. } | PieceRead::FromFile { .. }) => {}
                // The library's is where the setup has it all the same: drawn and kept off, and said.
                Some(PieceRead::Lost { why }) if piece.is_from_file() && held != Held::ToLibrary => {
                    out.as_drawn.push(Unchecked { fixture: id.clone(), reason: why.clone() });
                }
                Some(PieceRead::Lost { why }) => {
                    skip(&mut out, why.clone());
                    continue;
                }
                None if by_stamp => {}
                None => {
                    skip(&mut out, "its component in the design was not read".into());
                    continue;
                }
            }
        }
        // A plate that was never put in the library is made from its sizes, not read from a file.
        let not_saved = super::manufacture_new_plate::is_recipe(&from.def.model);
        let in_design = not_saved
            || super::manufacture_fixture_piece::is_in_design(&from.def.model)
            || super::manufacture_fixture_from_file::may_hold(&from.def.model.sha256);
        let set = folder.filter(|f| !f.as_os_str().is_empty());
        let Some(folder) = set.or(in_design.then_some(Path::new(""))) else {
            skip(&mut out, NO_FOLDER_SET.into());
            continue;
        };
        if let Some(says) = library.as_ref().and_then(|lib| library_says(lib, workholding, u)) {
            if held == Held::ToSetup {
                let reason = match says {
                    LibrarySays::Gone => format!("{LIBRARY_GONE}: pick a fixture again"),
                    _ => format!("{LIBRARY_NEWER}: open the setup and press \"Use the library's copy\" on it"),
                };
                out.as_drawn.push(Unchecked { fixture: id.clone(), reason });
            } else {
                let why = match says {
                    LibrarySays::Gone => "it was removed from the fixture library; pick a fixture again",
                    LibrarySays::Newer => {
                        "it was changed in the fixture library since it was added: open the setup and press \"Use the library's copy\" on it"
                    }
                    LibrarySays::JointGone => {
                        "a joint point something stands on was taken out in the fixture library; stand it on another, or add the fixture again"
                    }
                };
                skip(&mut out, why.into());
                continue;
            }
        }
        // One read from the design's copy with the folder within reach is gone from the library.
        let said_gone = |m: &ModelRef, out: &mut FixtureSolids| {
            if !by_stamp && super::manufacture_new_plate::is_a_file(m) && super::manufacture_fixture_files::is_gone(folder, &m.path) {
                out.findings.push(SetupFinding::ModelFromDesign { fixture: id.clone(), path: m.path.clone() });
            }
        };
        let imported = match read(folder, &from.def.model) {
            Ok(i) => i,
            // The design held another file after all.
            Err(Miss::Missing(_)) if set.is_none() => {
                skip(&mut out, NO_FOLDER_SET.into());
                continue;
            }
            Err(miss) => {
                miss.say(id, &mut out, "its model");
                continue;
            }
        };
        said_gone(&from.def.model, &mut out);
        // A fitted jaw version drawn in its own file (`JawSet::model`): read it as the fixture's
        // own, and hold it to its place on the jaws it stands in for (Verify Vera, #376).
        let fitted = placed.fixtures.iter().find(|f| &f.id == id).and_then(|f| f.jaw_set.as_ref());
        let set = fitted.and_then(|n| from.def.jaw_sets.iter().find(|s| &s.name == n));
        // Two jaws picked one by one can be of two files, one a side.
        let mut set_imports: Vec<(JawSet, std::sync::Arc<solidcraft_kernel::StepImport>)> = Vec::new();
        let mut unread = false;
        for half in set.map(|s| solidcraft_cam_fixture::pair::halves(&from.def, s)).unwrap_or_default() {
            let Some(m) = half.model.clone() else { continue };
            match read(folder, &m) {
                Ok(i) => {
                    said_gone(&m, &mut out);
                    set_imports.push((half, i));
                }
                Err(miss) => {
                    miss.say(id, &mut out, &format!("its {} jaws' model", half.name));
                    unread = true;
                    break;
                }
            }
        }
        if unread {
            continue;
        }
        let fits = |(s, jaws): &(JawSet, std::sync::Arc<solidcraft_kernel::StepImport>)| jaw_version_fits(&imported, s, jaws, cancel).err();
        if !by_stamp && let Some(reason) = set_imports.iter().find_map(fits) {
            // Drawn where the setup has them, so kept off there, and said.
            if held != Held::ToSetup || cancel() {
                skip(&mut out, reason);
                continue;
            }
            out.as_drawn.push(Unchecked { fixture: id.clone(), reason: format!("{JAWS_IN_DOUBT}: {reason}") });
        }
        let mut mine = Vec::new();
        let mut of = Vec::new();
        let mut why = None;
        // Which of its own jaws a gripper step was cut out of.
        let mut stepped = [false; 2];
        for b in placed.bodies.iter().filter(|b| &b.fixture == id) {
            if cancel() {
                why = Some(CANCELLED.to_string());
                break;
            }
            // A body of a fitted set's own file is looked for there.
            let of_set = b.model.as_ref().map(|m| set_imports.iter().find(|(s, _)| s.model.as_ref() == Some(m)));
            let (model, what) = match of_set {
                Some(Some((s, jaws))) => (jaws, format!("its {} jaws' model", s.name)),
                Some(None) => {
                    why = Some(format!("body {:?} is in a jaw set's own model, which is not fitted", b.body));
                    break;
                }
                None => (&imported, "its model".to_string()),
            };
            let same = model.bodies.iter().filter(|i| i.name == b.body).count();
            if same > 1 {
                why = Some(format!("{same} bodies of {what} are named {:?}; give each its own name", b.body));
                break;
            }
            let Some(found) = model.bodies.iter().find(|i| i.name == b.body) else {
                let names: Vec<&str> = model.bodies.iter().take(12).map(|i| i.name.as_str()).collect();
                why = Some(format!("{what} has no body named {:?} (it has {})", b.body, names.join(", ")));
                break;
            };
            let step = set.filter(|_| b.model.is_none()).and_then(|s| Some((s, jaw_with_step(&from.def, set, &b.body)?)));
            let cut = step.map(|(s, moving)| cut_step(&from.def, s, moving, (&from.def.model.sha256, &b.body), &found.body).map(|c| (moving, c)));
            let body = match cut {
                None => Cow::Borrowed(&found.body),
                Some(Err(e)) => {
                    why = Some(e);
                    break;
                }
                Some(Ok((moving, c))) => {
                    stepped[usize::from(moving)] |= c.cut;
                    let Some(left) = c.body else { continue };
                    Cow::Owned(left)
                }
            };
            match solidcraft_kernel::transform_matrix(&body, frame_matrix(&b.frame)) {
                Ok(solid) => {
                    mine.push(FixtureSolid { fixture: id.clone(), body: b.body.clone(), solid });
                    of.push(b);
                }
                Err(e) => {
                    why = Some(format!("body {:?} can't be moved into place: {e}", b.body));
                    break;
                }
            }
        }
        if why.is_none()
            && let Some(set) = set.filter(|s| changes_own_jaws(s))
            && stepped != [true; 2]
        {
            why = Some(misses(set).into());
        }
        // What a person changed in the design, for what the library has of it.
        let changed = !super::manufacture_fixture_from_file::changed_parts(u).is_empty();
        let was: Vec<Body> = if changed && !by_stamp { mine.iter().map(|m| m.solid.clone()).collect() } else { Vec::new() };
        let place = placed.fixtures.iter().find(|f| &f.id == id);
        if why.is_none()
            && let Some(Err(reason)) = place.map(|at| super::manufacture_fixture_from_file::put_in(&mut mine, &of, u, at))
        {
            // Both the changed part and the library's stand in `mine`: kept off, and said.
            match held {
                Held::Drawn => {}
                Held::ToSetup => out.as_drawn.push(Unchecked { fixture: id.clone(), reason }),
                Held::ToLibrary | Held::InMemory => why = Some(reason),
            }
        }
        // Jaws cut to the part hold it by its own shape.
        if why.is_none()
            && !was.is_empty()
            && u.config.cut.is_none()
            && let Ok(b) = solidcraft_cam_fixture::stock_bounds(stock, stock_box)
        {
            let lines = solidcraft_cam_fixture::place::grip_lines(workholding, &placed, id, &b);
            out.findings.extend(super::manufacture_fixture_from_file::grip_moved(id, &lines, &was, &mine));
        }
        // A named place this setup's zero is taken from, whose face was cut away or came out.
        if why.is_none() && !was.is_empty() {
            let now: Vec<Body> = mine.iter().map(|m| m.solid.clone()).collect();
            for d in u.def.datums.iter().filter(|d| super::manufacture_zero::names_datum(zero, id, &d.id)) {
                let at = workholding.iter().position(|o| o.use_id() == id);
                let stands = at.map(|at| super::manufacture_zero::datum_stands(workholding, at, d, &placed));
                if let Some(Ok(stands)) = stands
                    && let Some(by) = super::manufacture_fixture_from_file::face_moved(stands, &was, &now)
                {
                    out.findings.push(SetupFinding::PieceDatumMoved { fixture: id.clone(), datum: d.name.clone(), by });
                }
            }
        }
        let why = why.or_else(|| place.and_then(|at| super::manufacture_soft_jaw_piece::put_in(&mut mine, from, at, by_stamp).err()));
        match why {
            Some(reason) => skip(&mut out, reason),
            // Nothing of it placed is never "checked and clear".
            None if mine.is_empty() => skip(&mut out, "none of its model's bodies were placed".into()),
            None => out.solids.extend(mine),
        }
    }
    // What could not be read after all is not kept off, and is said once.
    let FixtureSolids { as_drawn, unchecked, .. } = &mut out;
    as_drawn.retain(|d| unchecked.iter().all(|u| u.fixture != d.fixture));
    Ok(out)
}

/// Why a model can't be used: missing (a `ModelMissing` finding), changed (`ModelChanged`), or
/// another reason in words. Each leaves its fixture not checked.
#[derive(Clone, PartialEq)]
enum Miss {
    Missing(String),
    Changed(String),
    Other(String),
}

impl Miss {
    /// Says it on `out` for fixture use `id`; `what` names the model in words ("its model").
    fn say(self, id: &str, out: &mut FixtureSolids, what: &str) {
        let reason = match self {
            Miss::Missing(path) => {
                out.findings.push(SetupFinding::ModelMissing { fixture: id.to_string(), path: path.clone() });
                format!("{what} {path:?} is missing or can't be read")
            }
            Miss::Changed(path) => {
                out.findings.push(SetupFinding::ModelChanged { fixture: id.to_string(), path: path.clone() });
                format!("{what} {path:?} changed since it was added; add it again")
            }
            Miss::Other(why) => format!("{what} {why}"),
        };
        out.unchecked.push(Unchecked { fixture: id.to_string(), reason });
    }
}

/// A model of the library folder read and held to its hash (with `by_stamp`, taken from the kept
/// models while its file keeps its size and time).
fn read_model(folder: &Path, model: &ModelRef, by_stamp: bool) -> Result<Arc<solidcraft_kernel::StepImport>, Miss> {
    if let Some(in_design) = model_in_design(model) {
        return in_design;
    }
    let path = &model.path;
    if !solidcraft_cam_fixture::model_path_is_valid(path) {
        return Err(Miss::Other(format!("path {path:?} is not inside the library folder")));
    }
    let file = folder.join(path);
    let stamp = file_stamp(&file);
    if by_stamp && let Some(i) = stamp.and_then(|st| kept_unchanged(&file, st, &model.sha256)) {
        return Ok(i);
    }
    let away = || super::manufacture_fixture_files::out_of_reach(folder, path);
    let set = !folder.as_os_str().is_empty();
    let Some(bytes) = set.then_some(&file).and_then(|f| crate::slicer_icon::read_capped(f, MAX_MODEL_TEXT)) else {
        let held = if away() { from_design(&file, model) } else { None };
        return held.unwrap_or_else(|| Err(Miss::Missing(path.clone())));
    };
    if sha256_hex(&bytes) != model.sha256 {
        return Err(Miss::Changed(path.clone()));
    }
    let lower = path.to_ascii_lowercase();
    if !(lower.ends_with(".step") || lower.ends_with(".stp")) {
        return Err(Miss::Other(format!("{path:?} is not a STEP file; only STEP models are read so far")));
    }
    let i = import_model(&file, &model.sha256, &bytes).map_err(|e| Miss::Other(format!("{path:?} does not read: {e}")))?;
    if let Some(st) = stamp {
        keep_stamp(&file, st, &model.sha256);
    }
    Ok(i)
}

/// `model`, whose file can't be had from the library, read from the file's text the design holds:
/// the same bytes read the same way, so the same bodies, names and order as from `file`. `None` when no
/// open design holds it.
fn from_design(file: &Path, model: &ModelRef) -> Option<Result<Arc<solidcraft_kernel::StepImport>, Miss>> {
    let text = super::manufacture_fixture_from_file::held_text(&model.sha256)?;
    Some(import_model(file, &model.sha256, text.as_bytes()).map_err(|e| Miss::Other(format!("{:?} does not read: {e}", model.path))))
}

/// A model read for a picture: taken from the kept models while its file keeps its size and time,
/// else read and held to its hash; `None` when it can't be used.
pub(crate) fn read_model_for_picture(folder: &Path, model: &ModelRef) -> Option<Arc<solidcraft_kernel::StepImport>> {
    read_model(folder, model, true).ok()
}

/// How far a jaw version's plates may stand from the jaw bodies they replace, mm (Verify Vera).
pub const JAW_VERSION_GAP: f64 = 0.5;

/// How much a jaw version's plate may have in common with a fixture body it does not replace,
/// mm³ (Verify Vera).
pub const JAW_VERSION_OVERLAP: f64 = 0.1;

/// How much of a jaw nut may be in the plate and the plate still be in its place: it reaches into
/// the plate's slot. Both are then checked, so nothing of the vise is left out. Only a body smaller
/// than the plate counts as a nut: against the bed or a jaw carrier a plate this far in stands in
/// the wrong place (Verify Vera, 2026-12-24).
pub const JAW_VERSION_NUT: f64 = 0.01;

/// A jaw version from its own file sits where the plates it replaces sit: in the fixture model's
/// frame, at its model opening, its bodies' box touches the replaced bodies' box (within
/// [`JAW_VERSION_GAP`]) and none of its bodies has more than [`JAW_VERSION_OVERLAP`] in common
/// with a fixture body it does not replace, beyond what a jaw nut in its slot has
/// ([`JAW_VERSION_NUT`]). A wrong `frame` would put the jaws, and every check
/// read from them, in the wrong place.
///
/// # Errors
/// Why not, in words (the fixture is then not checked).
pub(crate) fn jaw_version_fits(
    vise: &solidcraft_kernel::StepImport,
    set: &JawSet,
    jaws: &solidcraft_kernel::StepImport,
    cancel: &dyn Fn() -> bool,
) -> Result<(), String> {
    let name = &set.name;
    let to_vise =
        set.frame.as_ref().map_or(frame_matrix(&Frame { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] }), frame_matrix);
    let mut plates = Vec::new();
    for b in set.fixed_bodies.iter().chain(&set.moving_bodies) {
        let Some(found) = jaws.bodies.iter().find(|i| &i.name == b) else {
            return Err(format!("its {name} jaws' model has no body named {b:?}"));
        };
        let placed = solidcraft_kernel::transform_matrix(&found.body, to_vise)
            .map_err(|e| format!("its {name} jaws: body {b:?} can't be moved into place: {e}"))?;
        plates.push((b, placed));
    }
    let boxes = |bodies: &mut dyn Iterator<Item = &Body>| -> Result<Option<([f64; 3], [f64; 3])>, String> {
        let mut out: Option<([f64; 3], [f64; 3])> = None;
        for b in bodies {
            let a = b.exact_bounds().map_err(|e| format!("its {name} jaws can't be measured: {e}"))?;
            let (lo, hi) = ([a.min.x, a.min.y, a.min.z], [a.max.x, a.max.y, a.max.z]);
            out = Some(match out {
                None => (lo, hi),
                Some((l, h)) => ([l[0].min(lo[0]), l[1].min(lo[1]), l[2].min(lo[2])], [h[0].max(hi[0]), h[1].max(hi[1]), h[2].max(hi[2])]),
            });
        }
        Ok(out)
    };
    // The set must stand where the jaws it replaces stood; a set that replaces nothing (plates
    // added onto the vise) must at least touch the vise's own bodies. Either way a wrong frame
    // that puts the jaws somewhere clear of the vise is never read as checked.
    let replaced: Vec<&Body> = vise.bodies.iter().filter(|i| set.replaces.contains(&i.name)).map(|i| &i.body).collect();
    let (theirs, what) = if replaced.is_empty() {
        (boxes(&mut vise.bodies.iter().map(|i| &i.body))?, "the vise they go on")
    } else {
        (boxes(&mut replaced.iter().copied())?, "the jaws they replace")
    };
    let mine = boxes(&mut plates.iter().map(|(_, b)| b))?;
    if let (Some((l1, h1)), Some((l2, h2))) = (mine, theirs)
        && (0..3).any(|k| l1[k] > h2[k] + JAW_VERSION_GAP || l2[k] > h1[k] + JAW_VERSION_GAP)
    {
        return Err(format!("its {name} jaws stand away from {what}: check the jaw set's place (frame) in the fixture library"));
    }
    for (b, plate) in &plates {
        let Some((pl, ph)) = boxes(&mut std::iter::once(plate))? else { continue };
        for other in vise.bodies.iter().filter(|i| !set.replaces.contains(&i.name)) {
            if cancel() {
                return Err(CANCELLED.into());
            }
            let Some((ol, oh)) = boxes(&mut std::iter::once(&other.body))? else { continue };
            if (0..3).any(|k| pl[k] >= oh[k] || ol[k] >= ph[k]) {
                continue;
            }
            let common = solidcraft_kernel::boolean(plate, &other.body, BoolOp::Intersect).map_err(|e| format!("its {name} jaws: {e}"))?;
            let Some(common) = common else { continue };
            let v = common.volume_at(0.0).ok_or_else(|| format!("its {name} jaws: a common volume can't be measured"))?;
            if v <= JAW_VERSION_OVERLAP {
                continue;
            }
            let nut = plate.volume_at(0.0).zip(other.body.volume_at(0.0)).filter(|(plate, body)| body < plate).map(|(_, body)| body);
            if nut.is_none_or(|all| v > JAW_VERSION_NUT * all) {
                return Err(format!(
                    "its {name} jaws' body {b:?} sits inside fixture body {:?} ({v:.1} mm³ in common): name it in the set's `replaces`, or check the set's place",
                    other.name
                ));
            }
        }
    }
    Ok(())
}

/// One body of a library fixture as it stands in the setup, in design coordinates, to take exact
/// faces, edges and corners from (a zero picked on the fixture). `fixture` is the use's id
/// ([`FixtureUse::use_id`]), `body` the body's name in the fixture's model; a body of a moving
/// jaw is where the jaw is. The model is read and held to its hash and to the library's entry as
/// for any check. The body is named as in the model, so its face names (`<body>:face:<n>`, by
/// the model's own face order) do not change when the stock, the opening or the WCS does.
///
/// # Errors
/// In words: no folder, the fixture or the body is not there, the placement's refusal, or why
/// the fixture's model can't be used (missing, changed, changed in the library).
pub fn fixture_body(
    workholding: &[FixtureUse],
    stock: &Stock,
    stock_box: Option<StockBox>,
    wcs: &Wcs,
    folder: Option<&Path>,
    fixture: &str,
    body: &str,
) -> Result<solidcraft_doc::ModelBody, String> {
    let Some(u) = workholding.iter().find(|u| u.use_id() == fixture) else {
        return Err(format!("fixture {fixture:?} is no longer in this setup"));
    };
    let name = &u.def.name;
    // Only this fixture's model is read; the others are placed, since one can stand on another.
    let read = |o: &FixtureUse| o.use_id() == fixture;
    let solids = solids_where(workholding, stock, folder, stock_box, &|| false, false, &read, &[])?;
    if let Some(why) = solids.unchecked.iter().find(|x| x.fixture == fixture) {
        return Err(format!("fixture {name:?} can't be read: {}", why.reason));
    }
    let Some(found) = solids.solids.iter().find(|s| s.fixture == fixture && s.body == body) else {
        let names: Vec<&str> = solids.solids.iter().filter(|s| s.fixture == fixture).take(12).map(|s| s.body.as_str()).collect();
        return Err(format!("fixture {name:?} has no body {body:?} in this setup (it has {})", names.join(", ")));
    };
    let placed = solidcraft_kernel::transform_matrix(&found.solid, super::manufacture_fixture_view::wcs_to_design(wcs))
        .map_err(|e| format!("fixture {name:?}, body {body:?}: {e}"))?;
    Ok(solidcraft_doc::ModelBody::new(body.to_string(), placed, 0))
}

/// Gap left between two fixtures standing side by side on the table (mm, about 1 in).
pub const TABLE_GAP: f64 = 25.4;

/// How far along X one fixture's place moves another of the same size, when its model can't be
/// read to measure it (mm, about 10 in).
pub const TABLE_STEP_UNMEASURED: f64 = 254.0;

/// Where a fixture added to stand idle on the table starts: on the table beside use `beside`
/// of the setup the setup form's parameters `params` make, moved along the WCS's X past it until
/// their models (exact boxes, read from `folder`) are [`TABLE_GAP`] apart. `new` is the fixture
/// added; without it, or when its model can't be read, it is taken to be as wide as `beside`,
/// and by [`TABLE_STEP_UNMEASURED`] when that model can't be read either. A place to start
/// from, typed over or dragged afterwards; nothing changes. Never inside a fixture already there.
///
/// # Errors
/// In words: the parameters refused, `beside` not in the workholding, or not placed.
pub fn table_place(
    s: &crate::Session,
    params: &serde_json::Value,
    beside: &str,
    new: Option<&FixtureUse>,
    folder: Option<&Path>,
) -> Result<Frame, String> {
    let setup = super::manufacture::setup_preview(s, params).map_err(|e| e.to_string())?;
    let stock_box = match &setup.stock {
        Stock::Body { .. } | Stock::FromSetup { .. } => super::manufacture::held_box("cam.setup.create", s, &setup).ok(),
        _ => None,
    };
    let placed = place(&setup.workholding, &setup.stock, stock_box).map_err(|e| e.to_string())?;
    let at = solidcraft_cam_fixture::mount_place(&setup.workholding, &placed, beside)
        .ok_or_else(|| format!("fixture {beside:?} is not placed in this setup"))?;
    // The least and greatest X and Y of one use's model as it stands.
    let span = |uses: &[FixtureUse], id: &str| -> Option<[(f64, f64); 2]> {
        let solids = solids_where(uses, &setup.stock, folder, stock_box, &|| false, true, &|o| o.use_id() == id, &[]).ok()?;
        let mut span: Option<[(f64, f64); 2]> = None;
        for b in solids.solids.iter().filter(|x| x.fixture == id) {
            let bb = b.solid.exact_bounds().ok()?;
            let own = [(bb.min.x, bb.max.x), (bb.min.y, bb.max.y)];
            span = Some(span.map_or(own, |s| [0, 1].map(|k| (s[k].0.min(own[k].0), s[k].1.max(own[k].1)))));
        }
        span
    };
    let own = span(&setup.workholding, beside);
    // Stood where `beside` is.
    let there = new.and_then(|n| {
        let there = FixtureUse { at: Some(at), config: FixtureConfig { on: None, ..n.config.clone() }, ..n.clone() };
        span(std::slice::from_ref(&there), there.use_id())
    });
    let mut step = own.map_or(TABLE_STEP_UNMEASURED, |[(lo, hi), _]| hi - there.map_or(lo, |[(near, _), _]| near) + TABLE_GAP);
    // The one after that is past those already standing there, never inside one.
    if let Some([x, y]) = there.or(own) {
        let others: Vec<[(f64, f64); 2]> = setup
            .workholding
            .iter()
            .filter(|o| o.use_id() != beside && new.is_none_or(|n| n.use_id() != o.use_id()))
            .filter_map(|o| span(&setup.workholding, o.use_id()))
            .collect();
        // Each move is past one of them for good, so there are never more moves than fixtures.
        for _ in 0..others.len() {
            let hit = others.iter().find(|[ox, oy]| x.0 + step < ox.1 && ox.0 < x.1 + step && y.0 < oy.1 && oy.0 < y.1);
            let Some([ox, _]) = hit else { break };
            step = ox.1 - x.0 + TABLE_GAP;
        }
    }
    Ok(Frame { origin: [at.origin[0] + step, at.origin[1], at.origin[2]], ..at })
}

/// The workholding of the setup the form's `params` make, with the stock moved into fixture
/// `holder` (one standing idle on the table) and the table left as it stood
/// ([`solidcraft_cam_fixture::hold_stock_in`]): what the setup form shows when a person picks
/// "Holds the stock" on another vise.
///
/// # Errors
/// The setup can't be made from `params`, or the fixtures can't be placed, in words.
pub fn hold_stock_in(s: &crate::Session, params: &serde_json::Value, holder: &str) -> Result<Vec<FixtureUse>, String> {
    let setup = super::manufacture::setup_preview(s, params).map_err(|e| e.to_string())?;
    let stock_box = match &setup.stock {
        Stock::Body { .. } | Stock::FromSetup { .. } => super::manufacture::held_box("cam.setup.create", s, &setup).ok(),
        _ => None,
    };
    solidcraft_cam_fixture::hold_stock_in(&setup.workholding, &setup.stock, stock_box, holder).map_err(|e| e.to_string())
}

/// The workholding as `cam-sim` obstacles: one per fixture (the union of its bodies), then one
/// per parallel, each with the fixture's id.
///
/// # Errors
/// A fixture body the kernel can't measure, in words.
pub fn fixture_obstacles(solids: &FixtureSolids) -> Result<Vec<(String, Box<dyn Obstacle>)>, String> {
    let mut out: Vec<(String, Box<dyn Obstacle>)> = Vec::new();
    let mut ids: Vec<&str> = Vec::new();
    for s in &solids.solids {
        if !ids.contains(&s.fixture.as_str()) {
            ids.push(&s.fixture);
        }
    }
    for id in ids {
        let bodies: Vec<Body> = solids.solids.iter().filter(|s| s.fixture == id).map(|s| s.solid.clone()).collect();
        let solid = PartSolid::new(bodies).map_err(|e| format!("fixture `{id}`: {e}"))?;
        out.push((id.to_owned(), Box::new(solid)));
    }
    for p in &solids.parallels {
        let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
        out.push((p.fixture.clone(), Box::new(BoxSolid { min: v(p.min), max: v(p.max) })));
    }
    Ok(out)
}

/// The zones a part must stay out of, as WCS boxes, each with its fixture: for a fixture with a
/// seat, the stock's width between the jaws over the grip depth from the stock's bottom; for a
/// dovetail stock, the whole box up to the tenon's top.
pub fn held_zones(setup: &Setup, stock_box: Option<StockBox>) -> Result<Vec<(String, StockBox)>, String> {
    let placed = place(&setup.workholding, &setup.stock, stock_box).map_err(|e| e.to_string())?;
    // Nothing grips: nothing is held. Else the stock's box, which a body or an earlier setup's
    // result has only when given: without it the check is not made, never passed.
    if placed.fixtures.iter().all(|f| f.grip.is_none()) {
        return Ok(Vec::new());
    }
    let b = solidcraft_cam_fixture::stock_bounds(&setup.stock, stock_box).map_err(|e| e.to_string())?;
    let mut zones = Vec::new();
    for f in &placed.fixtures {
        let Some(u) = setup.workholding.iter().find(|u| u.use_id() == f.id) else { continue };
        let Some(grip) = f.grip else { continue };
        // Soft jaws hold the part by its own shape: it is in their grip on purpose. What still
        // runs into metal once they are cut is measured on the jaws themselves
        // (`manufacture_soft_jaws::overlaps`).
        if u.config.cut.is_some() {
            continue;
        }
        let top = (b.0[2] + grip).min(b.1[2]);
        if let (Some(t), solidcraft_doc::manufacture::model::FixtureKind::Dovetail) = (setup.stock.tenon(), u.def.kind) {
            zones.push((f.id.clone(), (b.0, [b.1[0], b.1[1], b.0[2] + t.height])));
        } else if top > b.0[2] {
            zones.push((f.id.clone(), (b.0, [b.1[0], b.1[1], top])));
        }
    }
    Ok(zones)
}

/// `PartInWorkholding` for each part body that has more than [`PART_IN_WORKHOLDING_VOLUME`] in
/// common with a held zone: an exact kernel boolean, never a mesh. `parts` are the part bodies by
/// name, in design coordinates.
///
/// # Errors
/// A boolean or volume the kernel can't give, or `cancel` answering true, in words: the check is
/// then not made, never passed.
pub fn part_in_workholding(
    setup: &Setup,
    parts: &[(String, Body)],
    stock_box: Option<StockBox>,
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<SetupFinding>, String> {
    let zones = held_zones(setup, stock_box)?;
    let mut findings = Vec::new();
    if zones.is_empty() {
        return Ok(findings);
    }
    let to_wcs = design_to_wcs(&setup.wcs);
    for (name, body) in parts {
        let part = solidcraft_kernel::transform_matrix(body, to_wcs).map_err(|e| format!("part body {name:?}: {e}"))?;
        for (fixture, (lo, hi)) in &zones {
            if cancel() {
                return Err(CANCELLED.into());
            }
            let zone = solidcraft_kernel::box_solid(Vec3::new(lo[0], lo[1], lo[2]), Vec3::new(hi[0], hi[1], hi[2]))
                .map_err(|e| format!("the zone `{fixture}` holds: {e}"))?;
            let common =
                solidcraft_kernel::boolean(&part, &zone, BoolOp::Intersect).map_err(|e| format!("part body {name:?} in `{fixture}`: {e}"))?;
            let Some(common) = common else { continue };
            let volume = common.volume_at(0.0).ok_or_else(|| format!("part body {name:?} in `{fixture}`: the common volume can't be measured"))?;
            if volume > PART_IN_WORKHOLDING_VOLUME {
                findings.push(SetupFinding::PartInWorkholding { fixture: fixture.clone(), body: name.clone(), volume });
            }
        }
    }
    Ok(findings)
}

/// How deep on average a fixture's metal stands in a box stock before it is said, mm: more than
/// the faces of a real vise and a dovetail are off where they touch.
const STOCK_IN_FIXTURE_DEPTH: f64 = 0.25;

/// Each fixture the stock stands in, with the body of it.
type Inside = Arc<Vec<(String, String)>>;
/// One answer of [`stock_inside`] kept, with what it was found from.
struct KeptInside {
    key: String,
    stock: Vec<Body>,
    found: Inside,
}
/// The answers kept, newest last.
static INSIDE: Mutex<Vec<KeptInside>> = Mutex::new(Vec::new());

/// The fixtures whose metal the stock stands in, each with the first such body: a vise whose
/// numbers in the library are wrong (a self-centering one with its seat on a jaw, 2026-12-24), one
/// placed there, or one joined into a casting. Soft jaws cut to the part are left out, as their
/// blanks are in it. `bodies` are the design's bodies the stock is made of ([`Stock::Body`]), in
/// the design's frame.
///
/// An exact boolean, only for a fixture body whose box reaches into the stock's, and kept until the
/// workholding, the stock or a model changes. Nothing is said of what an earlier setup leaves, whose
/// shape isn't known here (jaws on a machined profile stand in the box around it, and are right), nor
/// of a body the kernel can't compare: the fixture is kept clear of either way (Verify Vera).
pub(crate) fn stock_inside(setup: &Setup, solids: &FixtureSolids, bodies: &[(String, Body)], cancel: &dyn Fn() -> bool) -> Inside {
    let checked = solids.solids.iter().map(|s| (&s.fixture, &s.body)).collect::<Vec<_>>();
    let key = sha256_hex(
        &serde_json::to_vec(&(super::manufacture_fixture_piece::uses_text(&setup.workholding), &setup.stock, &setup.wcs, checked))
            .unwrap_or_default(),
    );
    let same = |k: &KeptInside| k.key == key && k.stock.len() == bodies.len() && k.stock.iter().zip(bodies).all(|(a, (_, b))| same_part(a, b));
    if let Some(kept) = INSIDE.lock().ok().and_then(|k| k.iter().find(|k| same(k)).map(|k| k.found.clone())) {
        return kept;
    }
    let stock = stock_metal(setup, bodies);
    let cut = |id: &str| setup.workholding.iter().any(|u| u.use_id() == id && u.config.cut.is_some());
    let mut found: Vec<(String, String)> = Vec::new();
    for s in &solids.solids {
        if cancel() {
            return Inside::default();
        }
        if cut(&s.fixture) || found.iter().any(|(f, _)| *f == s.fixture) {
            continue;
        }
        if stock.iter().filter_map(|b| metal_in(b, &s.solid)).any(|deep| deep > STOCK_IN_FIXTURE_DEPTH) {
            found.push((s.fixture.clone(), s.body.clone()));
        }
    }
    // Stopped inside the last boolean, that body reads as clear: nothing of it is kept.
    if cancel() {
        return Inside::default();
    }
    let found = Inside::new(found);
    if let Ok(mut kept) = INSIDE.lock() {
        kept.push(KeptInside { key, stock: bodies.iter().map(|(_, b)| b.clone()).collect(), found: found.clone() });
        if kept.len() > MODELS_KEPT {
            kept.remove(0);
        }
    }
    found
}

/// The stock as solids in the setup's WCS. Empty when its own shape isn't known here.
pub(super) fn stock_metal(setup: &Setup, bodies: &[(String, Body)]) -> Vec<Body> {
    let bar = |center: &[f64; 3], radius: f64, z_min: f64, z_max: f64| {
        solidcraft_kernel::cylinder(Vec3::new(center[0], center[1], z_min), Vec3::new(0.0, 0.0, 1.0), radius, z_max - z_min).ok()
    };
    let one = match &setup.stock {
        Stock::Cylinder { center, radius, z_min, z_max } => bar(center, *radius, *z_min, *z_max),
        Stock::Tube { center, outer_radius, inner_radius, z_min, z_max } => bar(center, *outer_radius, *z_min, *z_max).and_then(|outside| {
            let bore = bar(center, *inner_radius, z_min - 1.0, z_max + 1.0)?;
            solidcraft_kernel::boolean(&outside, &bore, BoolOp::Cut).ok()?
        }),
        Stock::Body { .. } => {
            let to_wcs = design_to_wcs(&setup.wcs);
            let mine = |name: &String| {
                let (_, b) = bodies.iter().find(|(n, _)| n == name)?;
                solidcraft_kernel::transform_matrix(b, to_wcs).ok()
            };
            return setup.stock.bodies().iter().filter_map(mine).collect();
        }
        stock => box_stock_solid(stock).ok().flatten(),
    };
    one.into_iter().collect()
}

/// How deep `metal` stands in `stock` on average, mm: what they have in common over the two longest
/// sides of its box. `None` when they can't be compared.
fn metal_in(stock: &Body, metal: &Body) -> Option<f64> {
    let (a, b) = (stock.exact_bounds().ok()?, metal.exact_bounds().ok()?);
    let reach = |lo: f64, hi: f64, lo2: f64, hi2: f64| hi.min(hi2) - lo.max(lo2);
    let deep =
        reach(a.min.x, a.max.x, b.min.x, b.max.x).min(reach(a.min.y, a.max.y, b.min.y, b.max.y)).min(reach(a.min.z, a.max.z, b.min.z, b.max.z));
    if deep <= STOCK_IN_FIXTURE_DEPTH {
        return Some(0.0);
    }
    let Some(common) = solidcraft_kernel::boolean(stock, metal, BoolOp::Intersect).ok()? else { return Some(0.0) };
    let c = common.exact_bounds().ok()?;
    let mut sides = [c.max.x - c.min.x, c.max.y - c.min.y, c.max.z - c.min.z];
    sides.sort_by(f64::total_cmp);
    (sides[1] > 0.0).then_some(common.volume_at(0.0)? / (sides[1] * sides[2]))
}

/// A box stock as an exact solid in the WCS. A dovetail blank's bottom `height` narrows to the
/// tenon (`cam_model::Tenon`): everything of that slab outside the tenon's flanks is gone, the two
/// flank wedges and, when the tenon's foot is narrower than the box, the shoulders beside it.
/// `None` for other stock.
///
/// # Errors
/// The kernel's refusal, in words.
pub fn box_stock_solid(stock: &Stock) -> Result<Option<Body>, String> {
    let Stock::Box { min, max, tenon } = stock else { return Ok(None) };
    let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
    let whole = solidcraft_kernel::box_solid(v(*min), v(*max)).map_err(|e| format!("the stock: {e}"))?;
    let Some(t) = tenon else { return Ok(Some(whole)) };
    let (along, across) = match t.along {
        solidcraft_doc::manufacture::model::StockAxis::X => (0, 1),
        solidcraft_doc::manufacture::model::StockAxis::Y => (1, 0),
    };
    let top = min[2] + t.height;
    let centre = (min[across] + max[across]) / 2.0;
    let big = 4.0 * (0..3).map(|k| max[k] - min[k]).fold(0.0, f64::max);
    // The slab the tenon is cut from, and what of it lies between the two flanks.
    let slab = solidcraft_kernel::box_solid(v(*min), v([max[0], max[1], top])).map_err(|e| format!("the tenon's slab: {e}"))?;
    let mut kept = slab.clone();
    for side in [1.0, -1.0] {
        // A box on the tenon's side of its top edge, then turned about that edge so its face
        // leans out by the flank angle going down.
        let edge = centre + side * t.width / 2.0;
        let (mut lo, mut hi) = ([min[0] - big, min[1] - big, top - big], [max[0] + big, max[1] + big, top + big]);
        if side > 0.0 {
            hi[across] = edge;
        } else {
            lo[across] = edge;
        }
        let keep = solidcraft_kernel::box_solid(v(lo), v(hi)).map_err(|e| format!("the tenon's flank: {e}"))?;
        let mut axis = [0.0; 3];
        axis[along] = 1.0;
        let mut out = [0.0; 3];
        out[across] = side;
        // Turning `out` about `axis` by +angle moves it toward (axis × out); the flank's outward
        // normal leans up (+Z), so turn by the angle's sign that makes (axis × out) point up.
        let up = axis[0] * out[1] - axis[1] * out[0];
        let mut origin = [0.0; 3];
        origin[across] = edge;
        origin[2] = top;
        let keep = solidcraft_kernel::transform(&keep, Vec3::new(0.0, 0.0, 0.0), v(origin), v(axis), t.angle * up.signum())
            .map_err(|e| format!("the tenon's flank: {e}"))?;
        kept = solidcraft_kernel::boolean(&kept, &keep, BoolOp::Intersect)
            .map_err(|e| format!("the tenon: {e}"))?
            .ok_or_else(|| "the tenon has no material between its flanks".to_owned())?;
    }
    let wedges = solidcraft_kernel::boolean(&slab, &kept, BoolOp::Cut).map_err(|e| format!("the flank wedges: {e}"))?;
    match wedges {
        None => Ok(Some(whole)),
        Some(w) => solidcraft_kernel::boolean(&whole, &w, BoolOp::Cut)
            .map_err(|e| format!("the dovetail blank: {e}"))?
            .map(Some)
            .ok_or_else(|| "the dovetail blank has no material".to_owned()),
    }
}

#[cfg(test)]
#[path = "manufacture_fixture_solids_tests.rs"]
pub(crate) mod tests;
