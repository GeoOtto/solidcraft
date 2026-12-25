//! Library fixtures shown in the design (plan "Library fixtures linked into Design", 2026-12-21):
//! which design bodies are workholding. A setup's [`solidcraft_cam_model::FixtureLink`]s name the
//! design components that show its fixtures; every body placed through one of them is a fixture's,
//! so it is never the part (`part_bodies`, stock around the part), never in an export, a mass or a
//! part's drawing. On opening a design, each linked fixture finds its model in the shop's fixture
//! library again by the model's fingerprint ([`find_library_links`]).

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use solidcraft_cam_fixture::StockBox;
use solidcraft_doc::manufacture::model::{FixtureLink, FixtureUse, ModelRef, Setup, SetupFinding, Stock};
use solidcraft_doc::{Document, Mat, mat_mul};

use super::CommandSpec;
use crate::Session;
use crate::cmd::manufacture_fixture_solids::{MAX_MODEL_TEXT, frame_matrix, sha256_hex};
use crate::cmd::manufacture_fixture_view::wcs_to_design;
use crate::params::bad;
use crate::schema::manufacture_fixtures::{FixturesInDesign, FixturesInDesignParams};
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result};

const IN_DESIGN: TypedContract<FixturesInDesignParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] =
    &[CommandSpec::new("cam.setup.fixtures_in_design", "Fixtures in Design", crate::checked!("cam.setup.fixtures_in_design", fixtures_in_design))
        .contract(&IN_DESIGN)
        .output(output_schema_for::<FixturesInDesign>)
        .params(
            "setup: id; folder?: the fixture library folder (default: the session's); stock_box?: [[min], [max]] for a body stock → \
     fixtures: [{use, jaw_set, component, occurrences}], unshown: [{fixture, reason}]. Shows the setup's library fixtures in the \
     design as linked components placed where the setup puts them (one undo step); run again, they follow the setup",
        )];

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
    let folder = folder_key(folder);
    if let Ok(mut f) = FOUND.lock() {
        f.retain(|((dir, _), found)| *dir != folder || matches!(found, Found::Seeking));
    }
}

/// The library folder as the kept answers name it: without separators at its end, so
/// `K:\Fixtures` and `K:\Fixtures\` are one folder (Verify Vera, #594).
fn folder_key(folder: &Path) -> PathBuf {
    let text = folder.to_string_lossy();
    let trimmed = text.trim_end_matches(['/', '\\']);
    PathBuf::from(if trimmed.is_empty() { text.as_ref() } else { trimmed })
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
    let key = (folder_key(folder), model.sha256.clone());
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
    let dir = folder.to_path_buf();
    let started = std::thread::Builder::new().name("fixture-model-search".into()).spawn(move || {
        let mut budget = (MAX_FILES_SOUGHT, MAX_BYTES_SOUGHT);
        let found = seek(&dir, &sha, 0, &mut budget);
        keep_found(key, found.as_ref().map_or(Found::Nowhere, |f| Found::At(f.clone(), stamp_of(f))));
    });
    if started.is_err() {
        // No thread: the answer stays unknown, and the next caller tries again.
        if let Ok(mut f) = FOUND.lock() {
            f.retain(|(k, found)| !(k.0 == folder_key(folder) && k.1 == model.sha256 && matches!(found, Found::Seeking)));
        }
    }
    None
}

/// Whether a search of `folder` for the model is running ([`sought_model_file`]).
pub(crate) fn seeking(folder: &Path, model: &ModelRef) -> bool {
    matches!(kept_found(&(folder_key(folder), model.sha256.clone())), Some(Found::Seeking))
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

/// The model file a fixture link shows: its jaw set's own, else the fixture's.
fn link_model<'a>(u: &'a FixtureUse, link: &FixtureLink) -> Option<&'a ModelRef> {
    match &link.jaw_set {
        None => Some(&u.def.model),
        Some(name) => u.def.jaw_sets.iter().find(|j| &j.name == name).and_then(|j| j.model.as_ref()),
    }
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
            let Some(model) = setup.workholding.iter().find(|u| u.use_id() == link.use_id).and_then(|u| link_model(u, link)) else { continue };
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
                None => {
                    lost.push(format!("setup {:?}: fixture {:?}'s model {:?} is not in the fixture library", setup.name, link.use_id, model.path))
                }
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

/// How close two placements of one fixture's bodies must be to count as one (matrix entries):
/// bodies placed alike share an occurrence.
const SAME_PLACE: f64 = 1e-9;

/// One group of a fixture use's bodies that the setup places alike: shown by one occurrence.
struct Group {
    use_id: String,
    jaw_set: Option<String>,
    model: ModelRef,
    /// Where the group goes in the design (column-major).
    at: Mat,
    bodies: Vec<String>,
}

/// A design placement as `occurrence.move`'s `to_matrix` takes it: rows of a 3×4.
fn rows(m: &Mat) -> Value {
    json!((0..3).map(|r| (0..4).map(|c| m[c][r]).collect::<Vec<f64>>()).collect::<Vec<_>>())
}

fn same_place(a: &Mat, b: &Mat) -> bool {
    a.iter().flatten().zip(b.iter().flatten()).all(|(x, y)| (x - y).abs() <= SAME_PLACE)
}

/// The groups of `setup`'s fixture bodies, each where the setup places it in the design, in
/// the order the placement gives the bodies; and the uses that can't be shown, with why.
fn groups_of(setup: &Setup, stock_box: Option<StockBox>) -> std::result::Result<(Vec<Group>, Vec<(String, String)>), String> {
    let placed = solidcraft_cam_fixture::place(&setup.workholding, &setup.stock, stock_box).map_err(|e| e.to_string())?;
    let to_design = wcs_to_design(&setup.wcs);
    let mut unshown = Vec::new();
    // A second fixture on the first one's stock stands where it really is not (Verify Vera).
    for f in &placed.findings {
        if let SetupFinding::StockHeldTwice { fixture, first } = f {
            unshown.push((fixture.clone(), format!("it is placed on the same stock as {first}: give it its place on the table")));
        }
    }
    let mut groups: Vec<Group> = Vec::new();
    for b in &placed.bodies {
        if unshown.iter().any(|(u, _)| *u == b.fixture) {
            continue;
        }
        let Some(u) = setup.workholding.iter().find(|u| u.use_id() == b.fixture) else { continue };
        let jaw_set = b.model.as_ref().and_then(|_| placed.fixtures.iter().find(|f| f.id == b.fixture).and_then(|f| f.jaw_set.clone()));
        let model = b.model.clone().unwrap_or_else(|| u.def.model.clone());
        let at = mat_mul(&to_design, &frame_matrix(&b.frame));
        match groups.iter_mut().find(|g| g.use_id == b.fixture && g.jaw_set == jaw_set && same_place(&g.at, &at)) {
            Some(g) => g.bodies.push(b.body.clone()),
            None => groups.push(Group { use_id: b.fixture.clone(), jaw_set, model, at, bodies: vec![b.body.clone()] }),
        }
    }
    Ok((groups, unshown))
}

fn alive(s: &Session, o: u64) -> bool {
    s.doc.occurrences.iter().any(|x| x.id == o)
}

/// The design commands `cam.setup.fixtures_in_design` runs nested.
struct Commands {
    insert: &'static CommandSpec,
    copy: &'static CommandSpec,
    mover: &'static CommandSpec,
    delete: &'static CommandSpec,
    remove: &'static CommandSpec,
}

/// What one use's try made, so a try that fails takes it away again.
#[derive(Default)]
struct Made {
    component: Option<u64>,
    occurrences: Vec<u64>,
}

impl Made {
    /// Takes away what a failed try made; what can't be taken away places nothing new.
    fn undo(&self, s: &mut Session, cmds: &Commands) {
        let made: Vec<u64> = self.occurrences.iter().copied().filter(|o| alive(s, *o)).collect();
        if !made.is_empty() {
            let _ = cmds.delete.run_nested(s, &json!({"occurrences": made}));
        }
        if let Some(c) = self.component.filter(|c| !s.doc.occurrences.iter().any(|o| o.component == *c)) {
            let _ = cmds.remove.run_nested(s, &json!({"component": c}));
        }
    }
}

/// Shows one use (its jaw set's model or its own) in the design: the component (the use's own
/// from before, else one already linked to the same file, else a new link to `file`), one
/// placement per group, each moved where the setup puts it. Gives the link and each placement
/// with the bodies it shows.
///
/// # Errors
/// Why the use can't be shown, in shop words; what this try made is in `made`.
fn show_use(
    s: &mut Session,
    cmds: &Commands,
    old: Option<&FixtureLink>,
    use_id: &str,
    jaw_set: Option<String>,
    mine: &[&Group],
    file: &Path,
    made: &mut Made,
) -> std::result::Result<(FixtureLink, Vec<(u64, Vec<String>)>), String> {
    let whole = file.to_string_lossy().into_owned();
    let component = old.map(|l| l.component).or_else(|| {
        s.doc
            .manufacture
            .setups
            .iter()
            .flat_map(|x| &x.fixture_links)
            .map(|l| l.component)
            .find(|c| s.doc.links.get(c).is_some_and(|d| d.path == whole))
    });
    let mut occurrences: Vec<u64> = old.map(|l| l.occurrences.iter().copied().filter(|o| alive(s, *o)).collect()).unwrap_or_default();
    let component = match component {
        Some(c) => c,
        None => {
            // Bodies keep the solid names the fixture library reads them by.
            let reply = cmds
                .insert
                .run_nested(s, &json!({"path": whole, "name": format!("{use_id} fixture"), "names": "solid"}))
                .map_err(|e| format!("its model {whole:?} could not be read: {e}"))?;
            let c = reply.get("component").and_then(Value::as_u64).ok_or_else(|| format!("its model {whole:?} gave no part to show"))?;
            made.component = Some(c);
            if let Some(o) = reply.get("occurrence").and_then(Value::as_u64) {
                made.occurrences.push(o);
                occurrences.push(o);
            }
            c
        }
    };
    while occurrences.len() < mine.len() {
        let source = occurrences.first().copied().or_else(|| s.doc.occurrences.iter().find(|o| o.component == component).map(|o| o.id));
        let reply = match source {
            Some(o) => cmds.copy.run_nested(s, &json!({"occurrence": o})),
            None => cmds.copy.run_nested(s, &json!({"component": component})),
        }
        .map_err(|e| format!("its moving parts could not be given their own place: {e}"))?;
        let o = reply.get("occurrence").and_then(Value::as_u64).ok_or("its moving parts could not be given their own place")?;
        made.occurrences.push(o);
        occurrences.push(o);
    }
    let surplus: Vec<u64> = occurrences.split_off(mine.len());
    if !surplus.is_empty() {
        cmds.delete.run_nested(s, &json!({"occurrences": surplus})).map_err(|e| format!("its extra placements could not be taken out: {e}"))?;
    }
    let mut placed = Vec::new();
    for (o, g) in occurrences.iter().zip(mine) {
        // Where the setup puts it, grounded or not: the setup's placement is the truth.
        cmds.mover
            .run_nested(s, &json!({"occurrence": o, "to_matrix": rows(&g.at), "move_grounded": true}))
            .map_err(|e| format!("it could not be moved to where the setup holds it: {e}"))?;
        placed.push((*o, g.bodies.clone()));
    }
    Ok((FixtureLink { use_id: use_id.to_string(), component, jaw_set, occurrences }, placed))
}

/// `cam.setup.fixtures_in_design`: shows a setup's library fixtures in the design as linked
/// components of their model files in the fixture library, placed where the setup puts them, as
/// one undo step. Each use of a model file gets the occurrences its bodies need (the base and
/// fixed jaw in one, the moving jaw in another), each showing only its own bodies; a model shown
/// already (another use, another setup) is placed again, never read twice. Run again, it moves
/// them to where the setup now puts them and takes away what the setup no longer holds. The
/// setup's placement stays the truth for toolpaths and checks; the design follows it.
pub(crate) fn fixtures_in_design(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setup.fixtures_in_design";
    let r: FixturesInDesignParams = crate::schema::read(CMD, p)?;
    let setup = s.doc.manufacture.setup(&r.setup).cloned().ok_or_else(|| bad(CMD, format!("no setup {:?}", r.setup)))?;
    let folder = r.folder.clone().or_else(|| s.cam_fixture_folder.clone()).filter(|f| !f.trim().is_empty());
    let Some(folder) = folder else { return Err(bad(CMD, "no fixture library folder is set")) };
    let stock_box = match (&setup.stock, r.stock_box) {
        (Stock::Body { .. } | Stock::FromSetup { .. }, Some([min, max])) => Some((min, max)),
        (_, Some(_)) => return Err(bad(CMD, "`stock_box` is only for a body stock or an earlier setup's result")),
        (_, None) => super::manufacture_toolpath::fixture_stock_box(s, &setup),
    };
    let (groups, mut unshown) = groups_of(&setup, stock_box).map_err(|e| bad(CMD, e))?;
    let find = |id: &str| super::find_command(id).ok_or_else(|| EngineError::UnknownCommand(id.into()));
    let cmds = Commands {
        insert: find("file.insert_step")?,
        copy: find("occurrence.copy")?,
        mover: find("occurrence.move")?,
        delete: find("selection.delete")?,
        remove: find("component.delete")?,
    };
    let mut links: Vec<FixtureLink> = Vec::new();
    let mut shown: Vec<(u64, Vec<String>)> = Vec::new();
    let mut keys: Vec<(String, Option<String>)> = Vec::new();
    for g in &groups {
        let key = (g.use_id.clone(), g.jaw_set.clone());
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    // Each use is its own try: one that fails is named and keeps its old placements, and the
    // others are still shown (go-through, Verify Vera #598).
    for (use_id, jaw_set) in keys {
        let mine: Vec<&Group> = groups.iter().filter(|g| g.use_id == use_id && g.jaw_set == jaw_set).collect();
        let Some(first) = mine.first() else { continue };
        let old = setup.fixture_links.iter().find(|l| l.use_id == use_id && l.jaw_set == jaw_set && s.doc.links.contains_key(&l.component)).cloned();
        let Some(file) = library_model_file(Path::new(&folder), &first.model) else {
            let why = if seeking(Path::new(&folder), &first.model) {
                format!("its model {:?} is not where the fixture library keeps it; looking for it there", first.model.path)
            } else {
                format!("its model {:?} is not in the fixture library", first.model.path)
            };
            unshown.push((use_id.clone(), why));
            links.extend(old);
            continue;
        };
        let mut made = Made::default();
        match show_use(s, &cmds, old.as_ref(), &use_id, jaw_set.clone(), &mine, &file, &mut made) {
            Ok((link, placed)) => {
                shown.extend(placed);
                links.push(link);
            }
            Err(why) => {
                made.undo(s, &cmds);
                unshown.push((use_id.clone(), why));
                links.extend(old);
            }
        }
    }
    // What the setup no longer shows goes: its placements, and the component itself once no
    // setup shows anything through it. A placement that can't be removed is named and kept.
    for old in &setup.fixture_links {
        if links.iter().any(|l| l.use_id == old.use_id && l.jaw_set == old.jaw_set) {
            continue;
        }
        let gone: Vec<u64> = old.occurrences.iter().copied().filter(|o| alive(s, *o) && !links.iter().any(|l| l.occurrences.contains(o))).collect();
        if gone.is_empty() {
            continue;
        }
        if let Err(e) = cmds.delete.run_nested(s, &json!({"occurrences": gone})) {
            unshown.push((old.use_id.clone(), format!("it is no longer in the setup, but its model could not be taken out of the design: {e}")));
            links.push(old.clone());
        }
    }
    // Each placement shows only its own group's bodies.
    hide_others(s, &shown);
    let reply_links = links.clone();
    if let Some(x) = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setup_mut(&r.setup) {
        x.fixture_links = links;
    }
    // A fixture's model no setup shows any more, placed nowhere: the component goes too.
    let still = fixture_components(&s.doc);
    let orphans: BTreeSet<u64> = setup
        .fixture_links
        .iter()
        .map(|l| l.component)
        .filter(|c| !still.contains(c) && s.doc.links.contains_key(c) && !s.doc.occurrences.iter().any(|o| o.component == *c))
        .collect();
    for c in orphans {
        // Placed nowhere, it shows nothing: one that can't be removed is harmless.
        let _ = cmds.remove.run_nested(s, &json!({"component": c}));
    }
    Ok(json!({
        "fixtures": reply_links.iter().map(|l| json!({"use": l.use_id, "jaw_set": l.jaw_set, "component": l.component, "occurrences": l.occurrences})).collect::<Vec<_>>(),
        "unshown": unshown.iter().map(|(f, why)| json!({"fixture": f, "reason": why})).collect::<Vec<_>>(),
    }))
}

/// Hides, under each placement in `shown`, the bodies of its model that are not in its group
/// (by their names in the model), and shows the ones that are.
fn hide_others(s: &mut Session, shown: &[(u64, Vec<String>)]) {
    let frames = s.placed_document().body_frames_with_source(&s.model.state());
    let mut hide = Vec::new();
    let mut show = Vec::new();
    for (world, source, _component, path, _) in frames {
        let Some((_, bodies)) = shown.iter().find(|(o, _)| path.first() == Some(o)) else { continue };
        if bodies.contains(&source) {
            show.push(world);
        } else {
            hide.push(world);
        }
    }
    let hidden = &mut s.doc_mut().visibility.hidden_bodies;
    hidden.retain(|n| !show.contains(n));
    for n in hide {
        if !hidden.contains(&n) {
            hidden.push(n);
        }
    }
}

#[cfg(test)]
#[path = "manufacture_fixture_design_tests.rs"]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
