//! The fixture library editor's commands: save a fixture (add or change one), remove one, copy a
//! model file into the library folder, and measure a seat or a station from faces picked on a
//! fixture's model. They read and write the library folder only, never the design.
//!
//! A shared folder (K: on the shop's PCs, over WebDAV) can be saved from two PCs at once. A save
//! re-reads the library and changes only its own fixture, by id; it is refused when that fixture
//! changed since the person started editing it (its entry's hash, `was`, from
//! `cam.fixtures.library`). The old file is kept as `library.json.bak`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
pub use solidcraft_cam_fixture::edit::seat_centered;
use solidcraft_cam_fixture::edit::{self, FlatFace, HoleAxis};
use solidcraft_cam_fixture::{self as fixture, LIBRARY_FILE};
use solidcraft_doc::manufacture::model::{FixtureDef, FixtureKind, FixtureLibrary};

use super::CommandSpec;
use super::manufacture_fixture_solids::{MAX_MODEL_TEXT, sha256_hex};
use super::manufacture_fixtures::{library_bytes, library_path, library_text, read_library};
use super::manufacture_true_shape as true_shape;
use crate::params::bad;
use crate::schema::manufacture_fixtures::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

/// How many times a save is redone when another PC saved the library between its read and its
/// write (each time only this fixture is changed again on the fresh file).
const SAVE_TRIES: usize = 3;
/// The old library file kept beside the new one.
pub const BACKUP_FILE: &str = "library.json.bak";
/// The folder, inside the library folder, where every save also keeps the old library under the
/// time it was replaced (`library <UTC yyyy-mm-dd hhmmss>.json`).
pub const BACKUPS_FOLDER: &str = "backups";
/// How many dated copies [`BACKUPS_FOLDER`] keeps; the oldest go first.
pub const BACKUPS_KEPT: usize = 50;

const SAVE: TypedContract<FixtureSaveParams> = TypedContract::new();
const REMOVE: TypedContract<FixtureRemoveParams> = TypedContract::new();
const IMPORT: TypedContract<FixtureImportModelParams> = TypedContract::new();
const SEAT: TypedContract<FixtureSeatFromFacesParams> = TypedContract::new();
const STATION: TypedContract<FixtureStationFromHolesParams> = TypedContract::new();
const PICK: TypedContract<FixturePickParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.fixtures.save", "Save Fixture", crate::checked!("cam.fixtures.save", save))
        .icon("save")
        .contract(&SAVE)
        .output(output_schema_for::<FixtureSaved>)
        .noundo()
        .doc_only()
        .params("folder; fixture: CAM-model fixture; was?: its entry's hash as listed (omit for a new fixture); make_default? → fixture, replaced, sha256, entry"),
    CommandSpec::new("cam.fixtures.remove", "Remove Fixture", crate::checked!("cam.fixtures.remove", remove))
        .icon("delete")
        .contract(&REMOVE)
        .output(output_schema_for::<FixtureRemoved>)
        .noundo()
        .doc_only()
        .params("folder; id; was?: its entry's hash as listed → removed (the model file stays)"),
    CommandSpec::new("cam.fixtures.import_model", "Copy Fixture Model", crate::checked!("cam.fixtures.import_model", import_model))
        .icon("import")
        .contract(&IMPORT)
        .output(output_schema_for::<FixtureModelImported>)
        .noundo()
        .doc_only()
        .params("folder; from: a STEP file; kind: vise|plate|dovetail|custom → path (in the folder), sha256, bodies, copied"),
    CommandSpec::new("cam.fixtures.seat_from_faces", "Fixture Seat From Faces", crate::checked!("cam.fixtures.seat_from_faces", seat_from_faces))
        .icon("cam_fixture")
        .contract(&SEAT)
        .output(output_schema_for::<FixtureSeatFound>)
        .noundo()
        .read_only()
        .doc_only()
        .params("folder; path: the model in the folder; jaw: {body, face}: the fixed jaw's clamping face; floor: {body, face}; moving?: {body, face}: the moving jaw's clamping face → seat, slide_axis, model_opening?"),
    CommandSpec::new("cam.fixtures.station_from_holes", "Fixture Station From Holes", crate::checked!("cam.fixtures.station_from_holes", station_from_holes))
        .icon("cam_fixture")
        .contract(&STATION)
        .output(output_schema_for::<FixtureStationFound>)
        .noundo()
        .read_only()
        .doc_only()
        .params("folder; path; top: {body, face}; holes: [{body, face}] (1 to 4 round faces) → frame, centres, warnings"),
    CommandSpec::new("cam.fixtures.pick", "Pick On Fixture Model", crate::checked!("cam.fixtures.pick", pick_cmd))
        .icon("cam_fixture")
        .contract(&PICK)
        .output(output_schema_for::<FixturePicked>)
        .noundo()
        .read_only()
        .doc_only()
        .params("folder; path; origin, direction: a ray in the model's coordinates → hit: {body, face, surface: plane|round|other, point} or null"),
];

/// A library entry's hash: SHA-256 of its JSON. `cam.fixtures.library` lists it as each
/// fixture's `hash`; a save or remove given it refuses when the entry has changed since.
pub fn entry_hash(def: &FixtureDef) -> String {
    sha256_hex(&serde_json::to_vec(def).unwrap_or_default())
}

/// A fixture's model file in the library folder, read and imported (kept: a second read of the
/// same file is not imported again), with its hash.
///
/// # Errors
/// A path outside the folder, not STEP, a file that can't be read or does not import, in words.
pub fn model(folder: &Path, path: &str) -> std::result::Result<(Arc<solidcraft_kernel::StepImport>, String), String> {
    if !fixture::model_path_is_valid(path) {
        return Err("the model's path must be relative to the library folder".into());
    }
    let lower = path.to_ascii_lowercase();
    if !(lower.ends_with(".step") || lower.ends_with(".stp")) {
        return Err("only STEP fixture models are read so far".into());
    }
    let file = folder.join(path);
    let bytes = crate::slicer_icon::read_capped(&file, MAX_MODEL_TEXT)
        .ok_or_else(|| format!("can't read {path:?} (missing, unreadable or over {} MB)", MAX_MODEL_TEXT >> 20))?;
    let sha = sha256_hex(&bytes);
    let imported = super::manufacture_fixture_solids::import_model(&file, &sha, &bytes).map_err(|e| format!("{path:?} does not read: {e}"))?;
    Ok((imported, sha))
}

/// [`model`] for a command, the folder checked first.
fn load_model(cmd: &str, folder: &str, path: &str) -> Result<(Arc<solidcraft_kernel::StepImport>, String)> {
    library_path(cmd, folder)?;
    model(Path::new(folder), path).map_err(|e| bad(cmd, e))
}

/// What a ray from the view meets first on a fixture's model: the body, the face, what kind of
/// face it is, and where. Exact: the kernel fires the ray at each body's faces.
#[derive(Clone, Debug, PartialEq)]
pub struct Picked {
    pub body: String,
    pub face: usize,
    /// `plane`, `round` (a cylinder: a hole or stud) or `other`.
    pub surface: &'static str,
    pub point: [f64; 3],
}

/// The nearest face of `imported` a ray from `origin` along `direction` meets; `None` for none.
pub fn pick(imported: &solidcraft_kernel::StepImport, origin: [f64; 3], direction: [f64; 3]) -> Option<Picked> {
    let mut best: Option<(f64, Picked)> = None;
    for b in &imported.bodies {
        let Some((along, hit)) = pick_on(&b.name, &b.body, origin, direction) else { continue };
        if best.as_ref().is_none_or(|(t, _)| along < *t) {
            best = Some((along, hit));
        }
    }
    best.map(|(_, p)| p)
}

/// Where the ray first meets `body` (named `name`), and how far along it: [`pick`] for one body.
pub(super) fn pick_on(name: &str, body: &solidcraft_kernel::Body, origin: [f64; 3], direction: [f64; 3]) -> Option<(f64, Picked)> {
    use solidcraft_kernel::api::record::Vec3;
    let o = Vec3::new(origin[0], origin[1], origin[2]);
    let d = Vec3::new(direction[0], direction[1], direction[2]);
    let hit = body.fire_ray(o, d).ok().flatten()?;
    let along = (hit.point.x - o.x) * d.x + (hit.point.y - o.y) * d.y + (hit.point.z - o.z) * d.z;
    let surface = match true_shape::face_surface(body, hit.face) {
        Some(solidcraft_kernel::FaceSurface::Plane { .. }) => "plane",
        Some(solidcraft_kernel::FaceSurface::Cylinder { .. }) => "round",
        _ => "other",
    };
    Some((along, Picked { body: name.to_string(), face: hit.face, surface, point: arr(hit.point) }))
}

fn pick_cmd(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.pick";
    let r: FixturePickParams = crate::schema::read(CMD, p)?;
    if !(r.origin.iter().chain(&r.direction).all(|c| c.is_finite()) && r.direction.iter().any(|c| *c != 0.0)) {
        return Err(bad(CMD, "`origin` and `direction` must be finite, and `direction` not zero"));
    }
    let (imported, _) = load_model(CMD, &r.folder, &r.path)?;
    let hit = pick(&imported, r.origin, r.direction);
    Ok(json!({"hit": hit.map(|h| json!({"body": h.body, "face": h.face, "surface": h.surface, "point": h.point}))}))
}

/// The one body of the model with this name. A name that several bodies have is refused with
/// them listed: the fixture would pick one of them at random.
fn body_named<'a>(imported: &'a solidcraft_kernel::StepImport, name: &str) -> std::result::Result<&'a solidcraft_kernel::Body, String> {
    let mut hits = imported.bodies.iter().filter(|b| b.name == name);
    match (hits.next(), hits.next()) {
        (Some(b), None) => Ok(&b.body),
        (Some(_), Some(_)) => {
            let n = imported.bodies.iter().filter(|b| b.name == name).count();
            Err(format!("{n} bodies of the model are named {name:?}; give each its own name in the model (or use a copy with renamed bodies)"))
        }
        (None, _) => {
            let names: Vec<&str> = imported.bodies.iter().take(12).map(|b| b.name.as_str()).collect();
            Err(format!("the model has no body named {name:?} (it has {})", names.join(", ")))
        }
    }
}

/// Every body name the fixture uses is the name of exactly one body of its model.
fn check_body_names(def: &FixtureDef, imported: &solidcraft_kernel::StepImport) -> std::result::Result<(), String> {
    // A jaw version with a file of its own names that file's bodies, checked by `jaw_files`.
    let jaw_bodies = def.jaw_sets.iter().filter(|j| j.model.is_none()).flat_map(|j| j.fixed_bodies.iter().chain(&j.moving_bodies));
    for name in def.parts.iter().flat_map(|p| &p.bodies).chain(jaw_bodies) {
        body_named(imported, name)?;
    }
    Ok(())
}

/// Each jaw version with a file of its own: the file read, its hash taken as it is now (the save
/// records the file the person saw), and the bodies it names found in it.
fn jaw_files(cmd: &str, folder: &str, def: &mut FixtureDef) -> Result<()> {
    for set in &mut def.jaw_sets {
        let Some(model) = &mut set.model else { continue };
        let (imported, sha) = load_model(cmd, folder, &model.path).map_err(|e| bad(cmd, format!("jaws {:?}: {e}", set.name)))?;
        model.sha256 = sha;
        for name in set.fixed_bodies.iter().chain(&set.moving_bodies) {
            body_named(&imported, name).map_err(|e| bad(cmd, format!("jaws {:?}: {e}", set.name)))?;
        }
    }
    Ok(())
}

fn arr(p: solidcraft_kernel::api::record::Vec3) -> [f64; 3] {
    [p.x, p.y, p.z]
}

/// A picked face, which must be flat: its plane (normal out of the material) and its corners.
pub(super) fn flat_face(imported: &solidcraft_kernel::StepImport, r: &FaceRef, what: &str) -> std::result::Result<FlatFace, String> {
    let body = body_named(imported, &r.body)?;
    if r.face >= body.face_count() {
        return Err(format!("the {what} is not a face of {:?}", r.body));
    }
    let Some(solidcraft_kernel::FaceSurface::Plane { normal, point }) =
        true_shape::direction_surface(body, r.face).map_err(|e| format!("the {what}: {e}"))?
    else {
        return Err(format!("the {what} must be a flat face"));
    };
    Ok(FlatFace { point: arr(point), normal: arr(normal.vec()), corners: face_corners(body, r.face) })
}

/// A face's corners: the ends of its edges.
pub(super) fn face_corners(body: &solidcraft_kernel::Body, face: usize) -> Vec<[f64; 3]> {
    let topo = body.topology();
    let mut corners = Vec::new();
    for l in topo.face_loops(face).unwrap_or_default() {
        let vertices: Vec<u32> = match l {
            solidcraft_kernel::topology::TopoLoop::Edges(edges) => {
                edges.iter().filter_map(|(e, _)| topo.edge_vertices(*e as usize)).flatten().collect()
            }
            solidcraft_kernel::topology::TopoLoop::Vertex(v) => vec![v],
        };
        corners.extend(vertices.into_iter().filter_map(|v| body.vertex_point(v as usize)).map(arr));
    }
    corners
}

/// The edges round `face`, by number.
fn edges_of(body: &solidcraft_kernel::Body, face: usize) -> Vec<u32> {
    let loops = body.topology().face_loops(face).unwrap_or_default().into_iter();
    loops
        .flat_map(|l| match l {
            solidcraft_kernel::topology::TopoLoop::Edges(edges) => edges.iter().map(|(e, _)| *e).collect(),
            solidcraft_kernel::topology::TopoLoop::Vertex(_) => Vec::new(),
        })
        .collect()
}

/// Whether the round face `face` is one of a hole or stud: with the other faces of its round, it
/// goes all the way round ([`edit::goes_round`]).
pub(super) fn is_hole(body: &solidcraft_kernel::Body, face: usize) -> bool {
    let round = |f: usize| match true_shape::face_surface(body, f) {
        Some(solidcraft_kernel::FaceSurface::Cylinder { origin, axis, radius }) => Some((HoleAxis { origin: arr(origin), axis: arr(axis.vec()) }, radius)),
        _ => None,
    };
    let Some((hole, radius)) = round(face) else { return false };
    // Each piece of a hole a file drew free-form is fitted by itself, so two can be off either
    // way, and so can one drawn free-form and one drawn round.
    let exact = |f: usize| solidcraft_kernel::face_surface(body, f).is_some();
    let picked_exact = exact(face);
    let same = |f: usize| {
        round(f).is_some_and(|(h, r)| {
            let within = if picked_exact && exact(f) { edit::SAME_ROUND } else { 2.0 * solidcraft_cam_toolpath::resolve::TRUE_SHAPE };
            edit::same_round((&hole, radius), (&h, r), within)
        })
    };
    let mut edges: Vec<u32> = (0..body.face_count()).filter(|f| same(*f)).flat_map(|f| edges_of(body, f)).collect();
    edges.sort_unstable();
    // An edge met twice is between two of them, or one face's own seam.
    let outer = edges.chunk_by(|a, b| a == b).filter(|c| c.len() == 1).flatten();
    let topo = body.topology();
    let ends: Option<Vec<[[f64; 3]; 2]>> = outer
        .map(|e| {
            let [a, b] = topo.edge_vertices(*e as usize)?;
            Some([arr(body.vertex_point(a as usize)?), arr(body.vertex_point(b as usize)?)])
        })
        .collect();
    ends.is_some_and(|ends| edit::goes_round(&hole, &ends))
}

/// The round face the click at `on`, looking along `seen`, went down to reach `face`
/// ([`edit::went_down_hole`]), of those that share an edge with it.
pub(super) fn hole_down_to(body: &solidcraft_kernel::Body, face: usize, on: [f64; 3], seen: [f64; 3]) -> Option<usize> {
    let rim = edges_of(body, face);
    (0..body.face_count()).filter(|f| *f != face && edges_of(body, *f).iter().any(|e| rim.contains(e))).find(|f| match true_shape::face_surface(body, *f) {
        Some(solidcraft_kernel::FaceSurface::Cylinder { origin, axis, radius }) => {
            edit::went_down_hole(&HoleAxis { origin: arr(origin), axis: arr(axis.vec()) }, radius, &face_corners(body, *f), on, seen) && is_hole(body, *f)
        }
        _ => false,
    })
}

/// A picked hole or stud: a round face's axis.
pub(super) fn hole_axis(imported: &solidcraft_kernel::StepImport, r: &FaceRef, n: usize) -> std::result::Result<HoleAxis, String> {
    let body = body_named(imported, &r.body)?;
    match (r.face < body.face_count()).then(|| true_shape::face_surface(body, r.face)).flatten() {
        Some(solidcraft_kernel::FaceSurface::Cylinder { origin, axis, .. }) => Ok(HoleAxis { origin: arr(origin), axis: arr(axis.vec()) }),
        _ => Err(format!("hole {n} must be the round face of a hole or stud")),
    }
}

fn seat_from_faces(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.seat_from_faces";
    let r: FixtureSeatFromFacesParams = crate::schema::read(CMD, p)?;
    let (imported, _) = load_model(CMD, &r.folder, &r.path)?;
    let jaw = flat_face(&imported, &r.jaw, "jaw face").map_err(|e| bad(CMD, e))?;
    let floor = flat_face(&imported, &r.floor, "floor").map_err(|e| bad(CMD, e))?;
    let found = edit::seat_from_faces(&jaw, &floor).map_err(|e| bad(CMD, e))?;
    let model_opening = match &r.moving {
        Some(m) => Some(edit::model_opening(&jaw, &flat_face(&imported, m, "moving jaw's face").map_err(|e| bad(CMD, e))?).map_err(|e| bad(CMD, e))?),
        None => None,
    };
    Ok(json!({"seat": found.seat, "slide_axis": found.slide_axis, "model_opening": model_opening}))
}

fn station_from_holes(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.station_from_holes";
    let r: FixtureStationFromHolesParams = crate::schema::read(CMD, p)?;
    if r.holes.is_empty() || r.holes.len() > edit::MAX_STATION_HOLES {
        return Err(bad(CMD, format!("pick 1 to {} holes", edit::MAX_STATION_HOLES)));
    }
    let (imported, _) = load_model(CMD, &r.folder, &r.path)?;
    let top = flat_face(&imported, &r.top, "top face").map_err(|e| bad(CMD, e))?;
    let holes = r
        .holes
        .iter()
        .enumerate()
        .map(|(i, h)| hole_axis(&imported, h, i + 1))
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| bad(CMD, e))?;
    let found = edit::station_from_holes(&top, &holes).map_err(|e| bad(CMD, e))?;
    Ok(json!({"frame": found.frame, "centres": found.centres, "warnings": found.warnings}))
}

/// What a save found when it went to write.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Wrote {
    Done,
    /// Another PC saved the library between this read and this write: nothing was written.
    ChangedMeanwhile,
}

/// The two disk steps of a save that a shared drive can refuse, so a test can refuse them too.
pub(crate) struct Disk<'a> {
    /// Move the temp file over the library file.
    pub rename: &'a dyn Fn(&Path, &Path) -> std::io::Result<()>,
    /// Write the library file in place.
    pub write: &'a dyn Fn(&Path, &[u8]) -> std::io::Result<()>,
}

/// The real disk.
pub(crate) const DISK: Disk<'static> = Disk { rename: &|from, to| std::fs::rename(from, to), write: &|path, bytes| std::fs::write(path, bytes) };

/// A temp file left by a save or a model copy that never finished is removed by the next one
/// once it is this old.
const STALE_TEMP: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// A temp file's name beside `file`, ending `.ext`: unique to this PC, this run of the program
/// and this call, so two PCs saving into one shared folder at once never write the same temp file
/// (one would then move the other's text into place and report its own save as done).
pub(super) fn temp_beside(file: &Path, ext: &str) -> PathBuf {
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
    let name = file.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    file.with_file_name(format!("{name}.{pc}-{}-{now:x}-{n}.{ext}", std::process::id()))
}

/// Remove the temp files beside `file` (its name, then anything, then `.ext`) that are older than
/// [`STALE_TEMP`]: what a save or copy that was cut off left behind. Never fails.
pub(super) fn remove_stale_temps(file: &Path, ext: &str) {
    let (Some(dir), Some(name)) = (file.parent(), file.file_name().map(|f| f.to_string_lossy().into_owned())) else { return };
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let found = entry.file_name().to_string_lossy().into_owned();
        let ours = found.len() > name.len() + ext.len() + 1 && found.starts_with(&format!("{name}.")) && found.ends_with(&format!(".{ext}"));
        let old = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > STALE_TEMP);
        if ours && old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Write `text` as the library ([`save_over`]).
pub(crate) fn write_text(cmd: &str, folder: &str, before: &Option<Vec<u8>>, text: &str, disk: &Disk<'_>) -> Result<Wrote> {
    let path = library_path(cmd, folder)?;
    let backup = path.with_file_name(BACKUP_FILE);
    save_over(cmd, &Shared { path: &path, backup: &backup, dated: "library", read: &|| library_bytes(cmd, &path) }, before, text, disk)
}

/// A file in a folder every PC saves to.
pub(super) struct Shared<'a> {
    pub path: &'a Path,
    /// Where the file as it was before the last save is kept.
    pub backup: &'a Path,
    /// What the names of its copies in [`BACKUPS_FOLDER`] start with.
    pub dated: &'a str,
    /// Its bytes as they are now; `None` when there is no file.
    pub read: &'a dyn Fn() -> Result<Option<Vec<u8>>>,
}

/// Write `text` as `file`: to a temp file of this save's own, a last look that the file is
/// still `before`, the old file copied to its backup and into [`BACKUPS_FOLDER`], then the temp
/// renamed over it. Where the rename is refused (some WebDAV mounts will not rename over a file),
/// the text is written into the file itself and read back.
pub(super) fn save_over(cmd: &str, file: &Shared<'_>, before: &Option<Vec<u8>>, text: &str, disk: &Disk<'_>) -> Result<Wrote> {
    use std::io::Write as _;
    let path = file.path;
    remove_stale_temps(path, "saving");
    let tmp = temp_beside(path, "saving");
    let written = std::fs::File::create(&tmp).and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()));
    let gone = |e: String| {
        let _ = std::fs::remove_file(&tmp);
        bad(cmd, e)
    };
    if let Err(e) = written {
        return Err(gone(format!("can't save {path:?}: {e}")));
    }
    let changed = || (file.read)().map(|now| now != *before).inspect_err(|_| drop(std::fs::remove_file(&tmp)));
    if changed()? {
        let _ = std::fs::remove_file(&tmp);
        return Ok(Wrote::ChangedMeanwhile);
    }
    let kept = file.backup.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if let Some(old) = before {
        std::fs::write(file.backup, old).map_err(|e| gone(format!("can't keep the old file as {kept}: {e}")))?;
        keep_dated(path, file.dated, old).map_err(gone)?;
        // The backups take a moment on a shared drive.
        if changed()? {
            let _ = std::fs::remove_file(&tmp);
            return Ok(Wrote::ChangedMeanwhile);
        }
    }
    if (disk.rename)(&tmp, path).is_ok() {
        return Ok(Wrote::Done);
    }
    let _ = std::fs::remove_file(&tmp);
    (disk.write)(path, text.as_bytes()).map_err(|e| bad(cmd, format!("can't save {path:?}: {e} (the old file is in {kept})")))?;
    match (file.read)()? {
        Some(now) if now == text.as_bytes() => Ok(Wrote::Done),
        _ => Err(bad(cmd, format!("{path:?} did not read back as saved; the old file is in {kept}"))),
    }
}

/// Keep `old` (the library as it was before this save) in [`BACKUPS_FOLDER`] beside `library`,
/// named `name` and the time, and keep only the newest [`BACKUPS_KEPT`] of that name there.
fn keep_dated(library: &Path, name: &str, old: &[u8]) -> std::result::Result<(), String> {
    let Some(dir) = library.parent().map(|d| d.join(BACKUPS_FOLDER)) else { return Ok(()) };
    std::fs::create_dir_all(&dir).map_err(|e| format!("can't make the backups folder {dir:?}: {e}"))?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let stamp = utc_stamp(secs);
    let mut file = dir.join(format!("{name} {stamp}.json"));
    for n in 2..=99 {
        if !file.exists() {
            break;
        }
        file = dir.join(format!("{name} {stamp} ({n}).json"));
    }
    std::fs::write(&file, old).map_err(|e| format!("can't keep the old file as {file:?}: {e}"))?;
    // Names sort by time: the oldest beyond the kept number are removed. Never fails the save.
    let ours = format!("{name} ");
    let mut dated: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|r| r.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&ours))).collect())
        .unwrap_or_default();
    dated.sort();
    let extra = dated.len().saturating_sub(BACKUPS_KEPT);
    for p in dated.into_iter().take(extra) {
        let _ = std::fs::remove_file(p);
    }
    Ok(())
}

/// `secs` since 1970 as `yyyy-mm-dd hhmmss` in UTC (civil-from-days).
pub(crate) fn utc_stamp(secs: u64) -> String {
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rest = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}{:02}{:02}", rest / 3600, rest % 3600 / 60, rest % 60)
}

/// Change the library by `change`, which sees the file as it is now, re-reading and redoing it
/// when another PC saved in between. `change` refuses with the person's words.
pub(super) fn change_library<T>(cmd: &str, folder: &str, mut change: impl FnMut(&mut FixtureLibrary) -> std::result::Result<T, String>) -> Result<T> {
    for _ in 0..SAVE_TRIES {
        let read = read_library(cmd, folder, false)?;
        if !read.imported.problems.is_empty() {
            return Err(bad(
                cmd,
                format!("{LIBRARY_FILE} has {} fixtures this build can't read; fix them first, or they would be lost", read.imported.problems.len()),
            ));
        }
        if read.imported.newer.is_some() {
            return Err(bad(cmd, format!("{LIBRARY_FILE} was saved by a newer SolidCraft; saving here would drop what it added")));
        }
        let mut library = read.imported.library.clone();
        let out = change(&mut library).map_err(|e| bad(cmd, e))?;
        // Two different jaws are one setup's pick, made of the jaw sets the library has.
        for f in library.fixtures.iter_mut().filter(|f| f.jaw_sets.iter().any(|j| j.pair.is_some())) {
            let picks: Vec<&str> = f.jaw_sets.iter().filter(|j| j.pair.is_some()).map(|j| j.name.as_str()).collect();
            if f.configs.iter().any(|c| c.jaw_set.as_deref().is_some_and(|n| picks.contains(&n))) {
                return Err(bad(cmd, "a saved setup of a vise can't hold two different jaws: put the same jaws on both sides, or pick them in each job"));
            }
            *f = fixture::pair::without_picks(f).into_owned();
        }
        let text = library_text(&library, read.bytes.as_deref()).map_err(|e| bad(cmd, e.to_string()))?;
        match write_text(cmd, folder, &read.bytes, &text, &DISK)? {
            Wrote::Done => return Ok(out),
            Wrote::ChangedMeanwhile => {}
        }
    }
    Err(bad(cmd, format!("{LIBRARY_FILE} kept changing while this was saved (another PC is saving it); nothing was written, try again")))
}

/// `was` against the entry as it is now.
pub(super) fn same_as_listed(id: &str, now: Option<&FixtureDef>, was: Option<&str>) -> std::result::Result<(), String> {
    match (now, was) {
        (None, None) => Ok(()),
        (Some(_), None) => Err(format!("the library already has a fixture {id:?}; edit that one, or give this one another id")),
        (None, Some(_)) => Err(format!("fixture {id:?} was removed from the library by someone else meanwhile")),
        (Some(d), Some(w)) if entry_hash(d) == w => Ok(()),
        (Some(_), Some(_)) => Err(format!("fixture {id:?} was changed by someone else meanwhile; open it again to see their change")),
    }
}

fn save(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.save";
    let r: FixtureSaveParams = crate::schema::read(CMD, p)?;
    let mut def: FixtureDef = serde_json::from_value(r.fixture).map_err(|e| bad(CMD, format!("`fixture`: {e}")))?;
    let (imported, sha) = load_model(CMD, &r.folder, &def.model.path).map_err(|e| bad(CMD, format!("`fixture.model`: {e}")))?;
    def.model.sha256 = sha;
    jaw_files(CMD, &r.folder, &mut def)?;
    fixture::check_fixture(&def).map_err(|e| bad(CMD, format!("`fixture`: {e}")))?;
    check_body_names(&def, &imported).map_err(|e| bad(CMD, format!("`fixture`: {e}")))?;
    let replaced = change_library(CMD, &r.folder, |library| {
        let at = library.fixtures.iter().position(|f| f.id == def.id);
        same_as_listed(&def.id, at.and_then(|i| library.fixtures.get(i)), r.was.as_deref())?;
        let full = library.fixtures.len() >= fixture::MAX_FIXTURES;
        match at.and_then(|i| library.fixtures.get_mut(i)) {
            Some(old) => *old = def.clone(),
            None if full => return Err("the library is full".into()),
            None => library.fixtures.push(def.clone()),
        }
        if r.make_default {
            library.default_fixture = Some(def.id.clone());
        }
        Ok(at.is_some())
    })?;
    Ok(json!({"fixture": def.id, "replaced": replaced, "sha256": def.model.sha256, "entry": entry_hash(&def)}))
}

fn remove(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.remove";
    let r: FixtureRemoveParams = crate::schema::read(CMD, p)?;
    change_library(CMD, &r.folder, |library| {
        let Some(at) = library.fixtures.iter().position(|f| f.id == r.id) else { return Err(format!("no fixture {:?} in the library", r.id)) };
        if let Some(was) = &r.was {
            same_as_listed(&r.id, library.fixtures.get(at), Some(was))?;
        }
        if library.default_fixture.as_deref() == Some(r.id.as_str()) {
            // Its star goes with it: else a library's last fixture could never be removed.
            library.default_fixture = None;
        }
        library.fixtures.remove(at);
        Ok(())
    })?;
    Ok(json!({"removed": r.id}))
}

/// The folder a kind of fixture's model is copied into.
fn kind_folder(kind: FixtureKind) -> &'static str {
    match kind {
        FixtureKind::Vise => "vises",
        FixtureKind::Plate => "plates",
        FixtureKind::Dovetail => "dovetails",
        FixtureKind::Custom => "custom",
    }
}

/// A file name safe on every PC: letters, digits, space, `-`, `_`, `.` and `()`, at most 120
/// characters, ending `.step` or `.stp`; `None` when nothing is left of it.
pub(super) fn safe_file_name(from: &Path) -> Option<String> {
    let name = from.file_name()?.to_string_lossy().to_string();
    let lower = name.to_ascii_lowercase();
    let ext = if lower.ends_with(".step") {
        ".step"
    } else if lower.ends_with(".stp") {
        ".stp"
    } else {
        return None;
    };
    let stem: String =
        name[..name.len() - ext.len()].chars().map(|c| if c.is_ascii_alphanumeric() || " -_.()".contains(c) { c } else { '_' }).take(120).collect();
    let stem = stem.trim_matches(|c: char| c == '.' || c == ' ').to_string();
    (!stem.is_empty()).then(|| format!("{stem}{ext}"))
}

/// `from` inside the library folder, as the relative path a fixture names it by; `None` when it
/// is outside.
fn inside(folder: &Path, from: &Path) -> Option<String> {
    let folder = folder.canonicalize().ok()?;
    let from = from.canonicalize().ok()?;
    let rel = from.strip_prefix(&folder).ok()?;
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
    let path = parts.join("/");
    fixture::model_path_is_valid(&path).then_some(path)
}

fn import_model(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.import_model";
    let r: FixtureImportModelParams = crate::schema::read(CMD, p)?;
    library_path(CMD, &r.folder)?;
    let folder = Path::new(&r.folder);
    let from = PathBuf::from(&r.from);
    let bytes = crate::slicer_icon::read_capped(&from, MAX_MODEL_TEXT)
        .ok_or_else(|| bad(CMD, format!("can't read {:?} (missing, unreadable or over {} MB)", r.from, MAX_MODEL_TEXT >> 20)))?;
    let sha = sha256_hex(&bytes);
    let imported = solidcraft_kernel::step_import_shared(&String::from_utf8_lossy(&bytes))
        .map_err(|e| bad(CMD, format!("{:?} does not read as STEP: {e}", r.from)))?;
    let bodies: Vec<String> = imported.bodies.iter().map(|b| b.name.clone()).collect();
    if let Some(path) = inside(folder, &from) {
        return Ok(json!({"path": path, "sha256": sha, "bodies": bodies, "copied": false}));
    }
    let name = safe_file_name(&from).ok_or_else(|| bad(CMD, "the model must be a STEP file (.step or .stp)"))?;
    let (path, copied) = keep_model(CMD, folder, r.kind, &name, &bytes)?;
    Ok(json!({"path": path, "sha256": sha, "bodies": bodies, "copied": copied}))
}

/// Writes a model file into the library folder's own folder for `kind`, as `name` (from
/// [`safe_file_name`]): its path there, and whether it was written. The same file already there is
/// used; a different one is never written over: the new one gets a number.
pub(super) fn keep_model(cmd: &str, folder: &Path, kind: FixtureKind, name: &str, bytes: &[u8]) -> Result<(String, bool)> {
    let sha = sha256_hex(bytes);
    let sub = kind_folder(kind);
    std::fs::create_dir_all(folder.join(sub)).map_err(|e| bad(cmd, format!("can't make the folder {sub:?}: {e}")))?;
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, "step"));
    for n in 1..=99 {
        let file = if n == 1 { name.to_string() } else { format!("{stem} ({n}).{ext}") };
        let path = format!("{sub}/{file}");
        let target = folder.join(sub).join(&file);
        if target.exists() {
            match crate::slicer_icon::read_capped(&target, MAX_MODEL_TEXT) {
                Some(there) if sha256_hex(&there) == sha => return Ok((path, false)),
                _ => continue,
            }
        }
        remove_stale_temps(&target, "copying");
        let tmp = temp_beside(&target, "copying");
        let copied = std::fs::write(&tmp, bytes).and_then(|()| {
            if target.exists() {
                return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "a file of that name appeared meanwhile"));
            }
            std::fs::rename(&tmp, &target)
        });
        let _ = std::fs::remove_file(&tmp);
        copied.map_err(|e| bad(cmd, format!("can't copy the model to {path:?}: {e}")))?;
        return Ok((path, true));
    }
    Err(bad(cmd, format!("{sub:?} already has 99 different files named like {name:?}; rename the model first")))
}

/// Adds `def` to the library as a new fixture.
pub(super) fn add_new(cmd: &str, folder: &str, def: &FixtureDef) -> Result<()> {
    change_library(cmd, folder, |library| {
        same_as_listed(&def.id, library.fixtures.iter().find(|f| f.id == def.id), None)?;
        if library.fixtures.len() >= fixture::MAX_FIXTURES {
            return Err("the library is full".into());
        }
        library.fixtures.push(def.clone());
        Ok(())
    })
}

#[cfg(test)]
#[path = "manufacture_fixture_edit_tests.rs"]
mod tests;
