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

use crate::Session;
use super::CommandSpec;
use crate::cmd::manufacture_fixture_solids::{MAX_MODEL_TEXT, frame_matrix, sha256_hex};
use crate::cmd::manufacture_fixture_view::wcs_to_design;
use crate::params::bad;
use crate::schema::manufacture_fixtures::{FixturesInDesign, FixturesInDesignParams};
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result};

const IN_DESIGN: TypedContract<FixturesInDesignParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(
    "cam.setup.fixtures_in_design",
    "Fixtures in Design",
    crate::checked!("cam.setup.fixtures_in_design", fixtures_in_design),
)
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
        (_, None) => None,
    };
    let (groups, mut unshown) = groups_of(&setup, stock_box).map_err(|e| bad(CMD, e))?;
    let find = |id: &str| super::find_command(id).ok_or_else(|| EngineError::UnknownCommand(id.into()));
    let (insert, copy, mover, delete) = (find("file.insert_step")?, find("occurrence.copy")?, find("occurrence.move")?, find("selection.delete")?);
    let alive = |s: &Session, o: u64| s.doc.occurrences.iter().any(|x| x.id == o);
    let mut links: Vec<FixtureLink> = Vec::new();
    let mut shown: Vec<(u64, Vec<String>)> = Vec::new();
    let mut keys: Vec<(String, Option<String>)> = Vec::new();
    for g in &groups {
        let key = (g.use_id.clone(), g.jaw_set.clone());
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    for (use_id, jaw_set) in keys {
        let mine: Vec<&Group> = groups.iter().filter(|g| g.use_id == use_id && g.jaw_set == jaw_set).collect();
        let Some(first) = mine.first() else { continue };
        let Some(file) = library_model_file(Path::new(&folder), &first.model) else {
            unshown.push((use_id.clone(), format!("its model {:?} is not in the fixture library", first.model.path)));
            continue;
        };
        let whole = file.to_string_lossy().into_owned();
        let old = setup.fixture_links.iter().find(|l| l.use_id == use_id && l.jaw_set == jaw_set && s.doc.links.contains_key(&l.component));
        // The component: this use's own from before, else one already linked to the same file.
        let component = old.map(|l| l.component).or_else(|| {
            s.doc.manufacture.setups.iter().flat_map(|x| &x.fixture_links).map(|l| l.component).find(|c| s.doc.links.get(c).is_some_and(|d| d.path == whole))
        });
        let mut occurrences: Vec<u64> = old.map(|l| l.occurrences.iter().copied().filter(|o| alive(s, *o)).collect()).unwrap_or_default();
        let component = match component {
            Some(c) => c,
            None => {
                // Bodies keep the solid names the fixture library reads them by.
                let made = insert.run_nested(s, &json!({"path": whole, "name": format!("{use_id} fixture"), "names": "solid"}))?;
                let c = made.get("component").and_then(Value::as_u64).ok_or_else(|| bad(CMD, "the fixture's model made no component"))?;
                if let Some(o) = made.get("occurrence").and_then(Value::as_u64) {
                    occurrences.push(o);
                }
                c
            }
        };
        while occurrences.len() < mine.len() {
            let source = occurrences.first().copied().or_else(|| s.doc.occurrences.iter().find(|o| o.component == component).map(|o| o.id));
            let made = match source {
                Some(o) => copy.run_nested(s, &json!({"occurrence": o}))?,
                None => copy.run_nested(s, &json!({"component": component}))?,
            };
            let o = made.get("occurrence").and_then(Value::as_u64).ok_or_else(|| bad(CMD, "the fixture's placement was not made"))?;
            occurrences.push(o);
        }
        let surplus: Vec<u64> = occurrences.split_off(mine.len());
        if !surplus.is_empty() {
            delete.run_nested(s, &json!({"occurrences": surplus}))?;
        }
        for (o, g) in occurrences.iter().zip(&mine) {
            // Where the setup puts it, grounded or not: the setup's placement is the truth.
            mover.run_nested(s, &json!({"occurrence": o, "to_matrix": rows(&g.at), "move_grounded": true}))?;
            shown.push((*o, g.bodies.clone()));
        }
        links.push(FixtureLink { use_id, component, jaw_set, occurrences });
    }
    // What the setup no longer shows goes: its placements, and the component itself once no
    // setup shows anything through it.
    let gone: Vec<u64> = setup
        .fixture_links
        .iter()
        .flat_map(|l| l.occurrences.iter().copied())
        .filter(|o| !links.iter().any(|l| l.occurrences.contains(o)) && alive(s, *o))
        .collect();
    if !gone.is_empty() {
        delete.run_nested(s, &json!({"occurrences": gone}))?;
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
    if !orphans.is_empty() {
        let remove = find("component.delete")?;
        for c in orphans {
            remove.run_nested(s, &json!({"component": c}))?;
        }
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
