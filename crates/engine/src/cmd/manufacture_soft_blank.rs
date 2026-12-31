//! Soft jaws as blanks of their own size ([`solidcraft_cam_fixture::soft_blank`]): the hard jaw each
//! goes in place of is read off the vise's own model, so the fixture library needs no numbers for
//! it, and the block is made where every reader of a fixture's metal gets its bodies from.

use std::path::Path;
use std::sync::Mutex;

use solidcraft_cam_fixture::place::frame_of;
use solidcraft_cam_fixture::soft_blank::{self, JawExtent};
use solidcraft_doc::manufacture::model::{FixtureDef, FixtureUse, JawSet, OwnJaw, PartRole};
use solidcraft_kernel::Body;
use solidcraft_kernel_api::record::{Loop2, Plane, Region2, Vec2};
use solidcraft_math::{Rigid3, Vec3, Vec3Geom};

use super::manufacture_fixture_solids::{frame_matrix, read_model_for_picture, sha256_hex};
use crate::Session;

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

/// Said of blanks on a vise whose model has none of the jaws they go in place of.
pub(super) const MISSES: &str = "its model has no jaws for the soft jaws to go in place of";

/// What stands for body `name` of the fixed or the `moving` jaw of `def` with the blanks of `set`
/// on: the block for the hard jaw, nothing for its screws, any other body as it is (`Ok(None)`).
///
/// # Errors
/// Why there is no block, in words.
pub(super) fn in_place_of(def: &FixtureDef, set: &JawSet, moving: bool, name: &str, body: &Body) -> Option<Result<Option<Body>, String>> {
    let blank = soft_blank::blanks_of(set)?.get(usize::from(moving))?;
    let Some(own) = &blank.own else {
        return Some(Err("its own jaws can't be told from the rest of the vise, so no soft jaw can go in their place".into()));
    };
    match own.takes.iter().position(|t| t == name) {
        None => None,
        Some(0) => Some(block(def, set, moving).map(|b| Some(b.with_color(body.color())))),
        Some(_) => Some(Ok(None)),
    }
}

fn block(def: &FixtureDef, set: &JawSet, moving: bool) -> Result<Body, String> {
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
