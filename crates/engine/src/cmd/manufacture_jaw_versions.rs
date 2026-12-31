//! A vise's jaw versions for the setup form's picker (George 2026-12-09: "an easy way to choose
//! between one vise's configurations, like the version with the soft jaws or with the DT jaws"):
//! which version Automatic would fit now, whether each one fits the form's stock, and a small
//! picture of the fixture with each version fitted. Read only: nothing in the design changes.
//! Plan `Plan - Jaw versions of a vise (2026-12-09).md`.

use std::path::Path;

use serde::Serialize;
use solidcraft_cam_fixture::place;
use solidcraft_doc::manufacture::model::{FixtureDef, JawGrip, SetupFinding, Stock};

use super::manufacture_fixture_solids::{frame_matrix, read_model_for_picture};
use super::manufacture_gripper_step::{cut_in as cut_step, jaw_with_step};
use crate::Session;

/// One jaw version as the picker shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct JawVersion {
    /// The set's name in the library: also its id (names are unique per fixture).
    pub name: String,
    /// `plain`, `gripper` or `dovetail`.
    pub grip: &'static str,
    /// It is placed on the form's stock with nothing to say about it.
    pub fits: bool,
    /// What placing it says, in the sheet's words, when it does not fit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// Key for its picture: the fixture model's hash, the set's own model hash (empty when it is
    /// part of the fixture's model), and its name.
    pub picture_key: String,
}

/// A fixture use's jaw versions, for the picker's cards.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct JawVersions {
    /// The version Automatic would fit now (`None`: the jaws the model shows).
    pub picked_auto: Option<String>,
    pub versions: Vec<JawVersion>,
}

pub use solidcraft_cam_fixture::pair::{NotCut, STEP, fit, fit_step, gripper_step, own_jaws_can_be_cut, sides_of, step_of, without_picks};
pub use solidcraft_cam_fixture::place::dovetail_of;
/// Two different jaws on one vise, as the setup form picks them.
pub use solidcraft_cam_fixture::soft_blank::{blank_set, blanks_of, fit_blanks};

/// The jaw versions of fixture use `use_id` in the setup the form's parameters `params` make
/// (as the preview takes them), each placed on that setup's stock.
///
/// # Errors
/// In words: the parameters refused, or `use_id` not in the workholding.
pub fn jaw_versions(s: &Session, params: &serde_json::Value, use_id: &str) -> Result<JawVersions, String> {
    let setup = super::manufacture::setup_preview(s, params).map_err(|e| e.to_string())?;
    let stock_box = match &setup.stock {
        Stock::Body { .. } | Stock::FromSetup { .. } => super::manufacture::held_box("cam.setup.create", s, &setup).ok(),
        _ => None,
    };
    let at = setup.workholding.iter().position(|u| u.use_id() == use_id).ok_or_else(|| format!("fixture {use_id:?} is not in this setup"))?;
    let units = super::manufacture_output::display_units(s);
    let with = |jaw_set: Option<String>| {
        let mut holding = setup.workholding.clone();
        holding[at].config.jaw_set = jaw_set;
        holding[at].config.plain_jaws = false;
        holding
    };
    let auto = place(&with(None), &setup.stock, stock_box).ok();
    let picked_auto = auto.and_then(|p| p.fixtures.into_iter().find(|f| f.id == use_id).and_then(|f| f.jaw_set));
    let def = &setup.workholding[at].def;
    let versions = def
        .jaw_sets
        .iter()
        .filter(|set| set.pair.is_none())
        .map(|set| {
            let why = match place(&with(Some(set.name.clone())), &setup.stock, stock_box) {
                Err(e) => Some(e.to_string()),
                Ok(p) => p
                    .findings
                    .iter()
                    .find(|f| names_fixture(f, use_id) && !matches!(f, SetupFinding::JawSetPicked { .. }))
                    .map(|f| solidcraft_cam_sheet::setup_finding(f, units).text),
            };
            JawVersion {
                name: set.name.clone(),
                grip: match set.grips {
                    JawGrip::Plain => "plain",
                    JawGrip::Gripper => "gripper",
                    JawGrip::Dovetail { .. } => "dovetail",
                },
                fits: why.is_none(),
                why,
                picture_key: picture_key(def, Some(&set.name)),
            }
        })
        .collect();
    Ok(JawVersions { picked_auto, versions })
}

/// Whether finding `f` is about fixture use `id` (its `fixture` field).
fn names_fixture(f: &SetupFinding, id: &str) -> bool {
    serde_json::to_value(f).ok().and_then(|v| v.get("fixture").and_then(|x| x.as_str().map(|x| x == id))).unwrap_or(false)
}

/// The key a picture of `def` with jaw set `set` fitted (`None`: the jaws the model shows) is
/// kept under: all that [`jaw_version_picture`] draws from. Two fixtures of one model file that
/// show different bodies have different keys, and a change of the bodies changes the key.
pub fn picture_key(def: &FixtureDef, set: Option<&str>) -> String {
    let bodies: Vec<_> = def.parts.iter().map(|p| &p.bodies).collect();
    let fitted = set.map(|n| {
        let jaws = def.jaw_sets.iter().find(|j| j.name == n);
        (n, jaws.map(|j| (j.model.as_ref().map(|m| &m.sha256), &j.frame, &j.replaces, &j.fixed_bodies, &j.moving_bodies, &j.pair)))
    });
    format!("{}:{bodies:?}:{fitted:?}", def.model.sha256)
}

/// The picker card's picture: fixture `def` at its model opening with jaw set `set` fitted
/// (`None`: the jaws the model shows), in its model's colors, seen as the parts library pictures a
/// design, as PNG.
/// `Ok(None)` when a model can't be read or nothing draws: the card then shows no picture (the
/// placement says why elsewhere), never an error. Slow: call it off the window thread and keep
/// it by [`picture_key`].
///
/// # Errors
/// `set` names no jaw set of `def`.
pub fn jaw_version_picture(folder: &Path, def: &FixtureDef, set: Option<&str>) -> Result<Option<Vec<u8>>, String> {
    let set = match set {
        None => None,
        Some(n) => Some(def.jaw_sets.iter().find(|j| j.name == n).ok_or_else(|| format!("{} has no jaw set named {n:?}", def.name))?),
    };
    let Some(vise) = read_model_for_picture(folder, &def.model) else { return Ok(None) };
    let replaced = |name: &String| set.is_some_and(|j| j.replaces.contains(name));
    let mut bodies: Vec<solidcraft_kernel::Body> = Vec::new();
    for part in &def.parts {
        for name in part.bodies.iter().filter(|n| !replaced(n)) {
            let Some(b) = vise.bodies.iter().find(|i| &i.name == name) else { continue };
            let cut = set.zip(jaw_with_step(def, set, name)).map(|(s, moving)| cut_step(def, s, moving, (&def.model.sha256, name), &b.body));
            // One the step can't be cut in is drawn as it is: placing it says why.
            bodies.extend(cut.and_then(Result::ok).map_or(Some(b.body.clone()), |c| c.body));
        }
    }
    for j in set.map(|j| solidcraft_cam_fixture::pair::halves(def, j)).unwrap_or_default() {
        let own = match &j.model {
            Some(m) => match read_model_for_picture(folder, m) {
                Some(i) => Some(i),
                None => return Ok(None),
            },
            None => None,
        };
        let (from, at) = match &own {
            Some(i) => (i, j.frame.as_ref().map(frame_matrix)),
            None => (&vise, None),
        };
        for name in j.fixed_bodies.iter().chain(&j.moving_bodies) {
            let Some(b) = from.bodies.iter().find(|i| &i.name == name) else { continue };
            let body = match at {
                Some(m) => match solidcraft_kernel::transform_matrix(&b.body, m) {
                    Ok(x) => x,
                    Err(_) => continue,
                },
                None => b.body.clone(),
            };
            bodies.push(body);
        }
    }
    let mut meshes = Vec::new();
    let mut triangles = 0;
    for b in &bodies {
        let chord = (b.size() * 2e-3).max(0.1);
        let Ok(mesh) = b.mesh(&solidcraft_kernel::MeshTolerance::chord(chord)) else { continue };
        triangles += mesh.triangle_count();
        if triangles > super::manufacture_fixture_view::MAX_SHOWN_TRIANGLES {
            break;
        }
        meshes.push(super::manufacture_fixture_view::Look::of(b).pictured(mesh));
    }
    if meshes.is_empty() {
        return Ok(None);
    }
    Ok(crate::thumbnail::render_meshes(meshes, |_, _| true).as_ref().and_then(crate::thumbnail::encode))
}

#[cfg(test)]
#[path = "manufacture_jaw_versions_tests.rs"]
mod tests;
