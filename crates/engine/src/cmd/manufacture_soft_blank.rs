//! Soft jaws as blanks of their own size ([`solidcraft_cam_fixture::soft_blank`]): the hard jaw each
//! goes in place of is read off the vise's own model, so the fixture library needs no numbers for
//! it, and the block is made where every reader of a fixture's metal gets its bodies from.

use std::path::Path;
use std::sync::Mutex;

use serde_json::{Value, json};

use solidcraft_cam_fixture::pair::NotCut;
use solidcraft_cam_fixture::place::frame_of;
use solidcraft_cam_fixture::soft_blank::{self, JawExtent};
use solidcraft_doc::manufacture::model::{FixtureDef, FixtureUse, JawBlank, JawSet, ModelRef, OwnJaw, PartRole};
use solidcraft_kernel::Body;
use solidcraft_kernel_api::record::{Loop2, Plane, Region2, Vec2};
use solidcraft_math::{Rigid3, Vec3, Vec3Geom};

use super::CommandSpec;
use super::manufacture_fixture_edit::{change_library, entry_hash, keep_model, same_as_listed};
use super::manufacture_fixture_solids::{frame_matrix, read_model_for_picture, sha256_hex};
use super::manufacture_fixtures::read_library;
use super::manufacture_new_plate::{file_for, step_named};
use crate::params::bad;
use crate::schema::manufacture_fixtures::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const SAVE: TypedContract<SoftJawsSaveParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] =
    &[CommandSpec::new("cam.fixtures.soft_jaws.save", "Save Soft Jaws to the Library", crate::checked!("cam.fixtures.soft_jaws.save", save))
        .icon("save")
        .contract(&SAVE)
        .output(output_schema_for::<SoftJawsSaved>)
        .noundo()
        .doc_only()
        .params("folder; fixture: the vise's id; name; fixed, moving: {thickness, height, width} in mm, 0 for the usual size → fixture: the vise as the library has it now")];

/// What the two soft jaws of a saved pair are called in their file.
const BODIES: [&str; 2] = ["Soft jaw, fixed", "Soft jaw, moving"];

/// How many vises' hard jaws are kept read.
const KEPT: usize = 32;
type Jaws = [Option<OwnJaw>; 2];
/// Hard jaws read, by what they were read from, newest last.
static READ: Mutex<Vec<(String, Jaws)>> = Mutex::new(Vec::new());

/// The hard jaws of `def`, the fixed and the moving one; `None` when its model can't be read now.
fn hard_jaws(folder: &Path, def: &FixtureDef) -> Option<Jaws> {
    let key =
        sha256_hex(format!("{}\n{}", folder.display(), serde_json::to_string(&(&def.model, &def.parts, &def.seat, &def.slide)).ok()?).as_bytes());
    if let Some(jaws) = READ.lock().ok().and_then(|kept| kept.iter().find(|(k, _)| *k == key).map(|(_, j)| j.clone())) {
        return Some(jaws);
    }
    let model = read_model_for_picture(folder, &def.model)?;
    let grip = def.seat?.jaw_height;
    let side = |moving: bool| {
        let (at, [into, up, _]) = soft_blank::face_of(def, moving)?;
        let role = if moving { PartRole::MovingJaw } else { PartRole::FixedJaw };
        let names = def.parts.iter().filter(|p| p.role == role).flat_map(|p| &p.bodies);
        let found = names.filter_map(|n| model.bodies.iter().find(|b| &b.name == n));
        let bodies: Vec<JawExtent> = found.filter_map(|b| Some((b.name.clone(), extent(&b.body, at, into, up)?))).collect();
        soft_blank::own_jaw(&bodies, grip)
    };
    let jaws = [side(false), side(true)];
    if let Ok(mut kept) = READ.lock() {
        kept.push((key, jaws.clone()));
        let over = kept.len().saturating_sub(KEPT);
        kept.drain(..over);
    }
    Some(jaws)
}

/// From where to where `body` runs along `into`, `up` and the third way, from `at`.
fn extent(body: &Body, at: Vec3, into: Vec3, up: Vec3) -> Option<[[f64; 2]; 3]> {
    let here = Rigid3 { x: into, y: up, z: into.cross(up), shift: at };
    let b = solidcraft_kernel::transform_matrix(body, frame_matrix(&frame_of(&here.inverse()))).ok()?.exact_bounds().ok()?;
    Some([[b.min.x, b.max.x], [b.min.y, b.max.y], [b.min.z, b.max.z]])
}

/// Reads the hard jaws every pair of soft blanks in `workholding` goes in place of off the vise's
/// model, and fills in the sizes nobody typed. One whose model can't be read now stays as it is.
pub(super) fn settle(s: &Session, workholding: &mut [FixtureUse]) {
    let folder = s.cam_fixture_folder.clone().unwrap_or_default();
    for u in workholding {
        let Some(blanks) = u.def.jaw_sets.iter().find_map(soft_blank::blanks_of) else { continue };
        let mut blanks = blanks.clone();
        if let Some(jaws) = hard_jaws(Path::new(&folder), &u.def) {
            for (blank, own) in blanks.iter_mut().zip(jaws) {
                blank.own = own;
            }
        }
        let was = u.def.jaw_sets.iter().find(|j| soft_blank::blanks_of(j).is_some()).map(|j| j.name.clone());
        if let Ok(name) = soft_blank::fit_blanks(&mut u.def, &blanks)
            && u.config.jaw_set == was
        {
            u.config.jaw_set = Some(name);
        }
    }
}

/// Said of a vise whose own jaws the soft ones can't take the place of.
const NO_HARD_JAW: &str = "its own jaws can't be told from the rest of the vise, so no soft jaw can go in their place";

/// Said of soft jaws too short to hold anything.
const UNDER_FLOOR: &str = "soft jaws this tall end under the vise's floor, so they can't hold stock: make them taller";

type Words<T> = std::result::Result<T, String>;

/// Said of blanks on a vise whose model has none of the jaws they go in place of.
pub(super) const MISSES: &str = "its model has no jaws for the soft jaws to go in place of";

/// What stands for body `name` of the fixed or the `moving` jaw of `def` with the blanks of `set`
/// on: the block for the hard jaw, nothing for its screws, any other body as it is (`Ok(None)`).
///
/// # Errors
/// Why there is no block, in words.
pub(super) fn in_place_of(def: &FixtureDef, set: &JawSet, moving: bool, name: &str, body: &Body) -> Option<Words<Option<Body>>> {
    let blank = soft_blank::blanks_of(set)?.get(usize::from(moving))?;
    let Some(own) = &blank.own else {
        return Some(Err(NO_HARD_JAW.into()));
    };
    match own.takes.iter().position(|t| t == name) {
        None => None,
        Some(0) => Some(block(def, set, moving).map(|b| Some(b.with_color(body.color())))),
        Some(_) => Some(Ok(None)),
    }
}

/// A pair of soft jaws of these sizes, uncut, as one more jaw set the library's vise has.
fn save(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.soft_jaws.save";
    let r: SoftJawsSaveParams = crate::schema::read(CMD, p)?;
    let name = r.name.trim();
    let library = read_library(CMD, &r.folder, false)?.imported.library;
    let mut def =
        library.fixtures.into_iter().find(|f| f.id == r.fixture).ok_or_else(|| bad(CMD, format!("no fixture {:?} in the library", r.fixture)))?;
    if def.jaw_sets.iter().any(|j| j.name.trim().eq_ignore_ascii_case(name)) {
        return Err(bad(CMD, format!("{} already has jaws named {name:?}: give these another name", def.name)));
    }
    let was = entry_hash(&def);
    let folder = Path::new(&r.folder);
    let hard = hard_jaws(folder, &def).ok_or_else(|| bad(CMD, format!("the model of {} can't be read now", def.name)))?;
    let mut sizes = [r.fixed, r.moving].into_iter();
    let blanks = hard.map(|own| {
        let SoftJawSize { thickness, height, width } = sizes.next().unwrap_or_default();
        JawBlank { thickness, height, width, own }
    });
    if blanks.iter().any(|b| b.own.is_none()) {
        return Err(bad(CMD, NO_HARD_JAW));
    }
    let set = soft_blank::blank_set(&def, &blanks).map_err(|why| bad(CMD, if why == NotCut::UnderFloor { UNDER_FLOOR } else { NO_HARD_JAW }))?;
    solidcraft_cam_fixture::check_fixture(&FixtureDef { jaw_sets: vec![set.clone()], configs: Vec::new(), ..def.clone() })
        .map_err(|e| bad(CMD, e))?;
    let bodies = [block(&def, &set, false).map_err(|e| bad(CMD, e))?, block(&def, &set, true).map_err(|e| bad(CMD, e))?];
    let names = BODIES.map(str::to_string);
    let called = format!("{} {name}", def.name);
    let text = step_named(&called, bodies.iter().zip(names.clone())).map_err(|e| bad(CMD, e))?;
    let file = file_for(&called).ok_or_else(|| bad(CMD, "give the jaws a name with letters or digits"))?;
    let [fixed, moving] = names;
    let mut made = JawSet {
        name: name.to_string(),
        fixed_bodies: vec![fixed],
        moving_bodies: vec![moving],
        model: Some(ModelRef { path: format!("vises/{file}"), sha256: sha256_hex(text.as_bytes()) }),
        replaces: blanks.iter().filter_map(|b| b.own.as_ref()).flat_map(|o| o.takes.clone()).collect(),
        pair: None,
        ..set
    };
    def.jaw_sets.push(made.clone());
    solidcraft_cam_fixture::check_fixture(&def).map_err(|e| bad(CMD, e))?;
    if let Some(model) = &mut made.model {
        model.path = keep_model(CMD, folder, def.kind, &file, text.as_bytes())?.0;
    }
    let now = change_library(CMD, &r.folder, |library| {
        let at = library.fixtures.iter_mut().find(|f| f.id == r.fixture);
        same_as_listed(&r.fixture, at.as_deref(), Some(&was))?;
        let at = at.ok_or("the vise was removed from the library meanwhile")?;
        at.jaw_sets.push(made.clone());
        Ok(at.clone())
    })?;
    Ok(json!({ "fixture": now }))
}

fn block(def: &FixtureDef, set: &JawSet, moving: bool) -> Words<Body> {
    let (corner, [thick, high, wide]) = soft_blank::block(def, set, moving).ok_or("its soft jaws have no size")?;
    let (deep, tall, long) = (thick.len(), high.len(), wide.len());
    let plane = Plane { origin: corner, x: thick * (1.0 / deep), y: high * (1.0 / tall) };
    let mut corners = vec![[0.0, 0.0], [deep, 0.0], [deep, tall], [0.0, tall]];
    if let Some([ahead, down]) = soft_blank::off_the_bed(set, moving) {
        corners.splice(..1, [[0.0, down], [ahead, down], [ahead, 0.0]]);
    }
    let corners: Vec<Vec2> = corners.into_iter().map(|[a, b]| Vec2::new(a, b)).collect();
    let outer = Loop2::polygon(&corners);
    solidcraft_kernel::extrude_planar_regions(&plane, &[Region2 { outer, holes: Vec::new() }], 0.0, long)
        .map_err(|e| format!("its soft jaws can't be made: {e}"))
}
