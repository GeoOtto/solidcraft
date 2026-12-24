//! A vise's soft jaws, as cut to the part, kept in the design as a component of their own (George,
//! 2026-12-24: "i want the pieces I make in the setup to be components, not bodies").
//!
//! Until a person changes them the checks cut the library's blank jaws to the part as they always
//! did ([`super::manufacture_soft_jaws`]), and the component is made again from that cut whenever
//! the setup is saved. Changed in Design, they are read from there and never cut again; the setup
//! still says when the part is not the one they were cut to.

use std::path::Path;
use std::sync::Arc;

use solidcraft_cam_fixture::PlacedFixture;
use solidcraft_cam_fixture::place::{frame_of, rigid};
use solidcraft_doc::FeatureKind;
use solidcraft_doc::manufacture::model::{DesignPiece, FixtureUse, PieceRead, Setup};
use solidcraft_kernel::{Body, ExportBody, ExportProduct, StepHeader};

use super::manufacture_fixture_piece::{PieceNow, bodies_of, in_the_design_itself, keep, kept, piece_now, stand, take_out};
use super::manufacture_fixture_solids::{FixtureSolid, frame_matrix, solids_where};
use super::manufacture_soft_jaws::{cut_to_part, held, jaws_of};
use crate::params::bad;
use crate::{Result, Session};

/// How far the vise may open differently than when its jaws were cut and changed ones still fit, mm.
const SAME_OPENING: f64 = 0.01;

/// What the bodies of changed jaws are called among a fixture's solids ([`put_in`]).
const CHANGED: &str = "soft jaw ";

/// Whether `body`, of a fixture whose jaws are [`changed`], is one of them.
pub(super) fn is_changed_jaw(body: &str) -> bool {
    body.starts_with(CHANGED)
}

/// Whether `u` holds stock in jaws cut to it.
fn has_cut_jaws(u: &FixtureUse) -> bool {
    u.config.cut.is_some() && !u.idle && u.at.is_none()
}

/// Whether a person changed the soft jaws of `u` in the design, in a setup read by
/// [`super::manufacture_stock_joint::follow`].
pub(super) fn changed(u: &FixtureUse) -> bool {
    has_cut_jaws(u) && matches!(u.jaws.as_ref().and_then(|j| j.read.as_ref()), Some(PieceRead::Jaws { edited: true, .. }))
}

/// Puts the soft jaws of `u` that a person changed in the design among `mine`, its solids, for the
/// blank ones. `drawing`: jaws nobody read are then drawn as the library has them.
///
/// # Errors
/// Why the jaws, and so the fixture, are not checked, in words.
pub(super) fn put_in(mine: &mut Vec<FixtureSolid>, u: &FixtureUse, at: &PlacedFixture, drawing: bool) -> std::result::Result<(), String> {
    let Some(jaws) = u.jaws.as_ref().filter(|_| has_cut_jaws(u)) else { return Ok(()) };
    let model = match &jaws.read {
        Some(PieceRead::Jaws { edited: true, model }) => model,
        Some(PieceRead::Jaws { edited: false, .. }) => return Ok(()),
        Some(PieceRead::Lost { why }) => return Err(format!("its soft jaws: {why}")),
        None if drawing => return Ok(()),
        _ => return Err("its soft jaws in the design were not read".into()),
    };
    if jaws.opening.zip(at.opening).is_none_or(|(was, now)| (was - now).abs() > SAME_OPENING) {
        return Err("its soft jaws were changed in this design, and the vise is open by another amount now: cut them again".into());
    }
    let model = kept(model).unwrap_or_else(|| Err("they were not read".into())).map_err(|why| format!("its soft jaws: {why}"))?;
    let blank = jaws_of(u, at.jaw_set.as_deref());
    mine.retain(|s| !blank.contains(&s.body.as_str()));
    for b in &model.bodies {
        let solid = solidcraft_kernel::transform_matrix(&b.body, frame_matrix(&at.frame))
            .map_err(|e| format!("its soft jaws can't be moved into place: {e}"))?;
        mine.push(FixtureSolid { fixture: u.use_id().to_string(), body: format!("{CHANGED}{}", b.name), solid });
    }
    Ok(())
}

/// Makes the soft jaws of `u` in `setup` a component standing at `at`, cuts it again when it is as
/// it was made, or takes it out when `u` has none now. Part of the setup's own undo step.
///
/// Jaws that can't be cut leave what is there: the setup says why wherever it is drawn or checked.
pub(super) fn settle(cmd: &str, s: &mut Session, setup: &Setup, u: &FixtureUse, at: [[f64; 4]; 4]) -> Result<()> {
    let set = |s: &mut Session, jaws: Option<DesignPiece>| {
        let setup = super::manufacture::manufacture(s).setup_mut(&setup.id);
        let mine = setup.and_then(|x| x.workholding.iter_mut().find(|x| x.use_id() == u.use_id()));
        mine.ok_or_else(|| bad(cmd, "the vise went away while its soft jaws were made")).map(|m| m.jaws = jaws)
    };
    if !has_cut_jaws(u) {
        if u.jaws.is_some() {
            set(s, None)?;
            take_out(s, std::slice::from_ref(u));
        }
        return Ok(());
    }
    if let Some(jaws) = &u.jaws {
        stand(s, jaws.component, at);
        if piece_now(s, jaws) != PieceNow::AsInLibrary {
            return Ok(());
        }
    }
    let Some((cut, opening)) = cut_now(s, setup, u) else { return Ok(()) };
    let Some(text) = step_of(&cut) else { return Ok(()) };
    let feature = u.jaws.as_ref().and_then(|j| import_of(s, j.component));
    // The same cut, open as it was: nothing to do.
    if u.jaws.as_ref().is_some_and(|j| j.opening == Some(opening)) && feature.as_ref().is_some_and(|(_, was)| **was == *text) {
        return Ok(());
    }
    // Typed work is never refused over the jaws' component: when it can't be made, the setup is
    // saved with the jaws it had, which the checks go on cutting from the blank.
    let Some(jaws) = or_as_it_was(s, |s| {
        let component = match (&u.jaws, feature) {
            (Some(jaws), Some((feature, _))) if bodies_in(s, feature) == cut.len() => {
                write(s, feature, &text);
                jaws.component
            }
            _ => in_the_design_itself(s, |s| bring_in(s, setup, u, cut.len(), &text, at)).ok()?,
        };
        let (made, _) = bodies_of(s, component).and_then(keep).ok()?;
        Some(DesignPiece { component, made, opening: Some(opening), read: None })
    }) else {
        return Ok(());
    };
    let new = u.jaws.as_ref().is_none_or(|was| was.component != jaws.component);
    set(s, Some(jaws))?;
    if new {
        take_out(s, std::slice::from_ref(u));
    }
    Ok(())
}

/// What `make` made; when it made nothing, the design is as it was before the try.
fn or_as_it_was<T>(s: &mut Session, make: impl FnOnce(&mut Session) -> Option<T>) -> Option<T> {
    let (doc, visibility) = (s.doc.clone(), s.visibility.clone());
    let made = make(s);
    if made.is_none() {
        s.visibility = visibility;
        s.set_doc((*doc).clone());
        s.refresh();
    }
    made
}

/// Puts `text` in the import `feature` for what it had.
fn write(s: &mut Session, feature: u64, text: &str) {
    let mut doc = (*s.doc).clone();
    if let Some(f) = doc.feature_mut(feature)
        && let FeatureKind::Import { step, records, .. } = &mut f.kind
    {
        (*step, *records) = (Arc::from(text), None);
    }
    s.set_doc(doc);
    s.refresh();
}

/// The jaws of `u` cut to the part as it is now, in the vise's own frame, and how far it is open.
/// `None` when they can't be cut.
fn cut_now(s: &Session, setup: &Setup, u: &FixtureUse) -> Option<(Vec<Body>, f64)> {
    let folder = s.cam_fixture_folder.clone()?;
    let stock_box = super::manufacture_toolpath::fixture_stock_box(s, setup);
    let go = || false;
    let mine = |x: &FixtureUse| x.use_id() == u.use_id();
    let mut solids = solids_where(&setup.workholding, &setup.stock, Some(Path::new(&folder)), stock_box, &go, true, &mine).ok()?;
    let st = s.world_state().ok()?;
    let cut = cut_to_part(&mut solids, setup, &held(setup, &st), &go);
    if !cut.done.iter().any(|f| f == u.use_id()) {
        return None;
    }
    let placed = solidcraft_cam_fixture::place(&setup.workholding, &setup.stock, stock_box).ok()?;
    let at = placed.fixtures.iter().find(|f| f.id == u.use_id())?;
    let back = frame_matrix(&frame_of(&rigid(&at.frame, "vise").ok()?.inverse()));
    let jaws = jaws_of(u, at.jaw_set.as_deref());
    let bodies: Option<Vec<Body>> = solids
        .solids
        .iter()
        .filter(|x| x.fixture == u.use_id() && jaws.contains(&x.body.as_str()))
        .map(|x| solidcraft_kernel::transform_matrix(&x.solid, back).ok())
        .collect();
    bodies.filter(|b| !b.is_empty()).zip(at.opening)
}

/// `bodies` as the text of a STEP file.
fn step_of(bodies: &[Body]) -> Option<String> {
    let bodies = bodies.iter().enumerate().map(|(i, body)| ExportBody { name: format!("Soft jaw {}", i + 1), body, color: None }).collect();
    let product = ExportProduct { name: "Soft jaws".into(), bodies, children: Vec::new() };
    solidcraft_kernel::step_export_products(&[product], 0, &StepHeader::default()).ok()
}

/// The import that made component `id`, and its file's text.
fn import_of(s: &Session, id: u64) -> Option<(u64, Arc<str>)> {
    s.doc.features.iter().filter(|f| f.component == id).find_map(|f| match &f.kind {
        FeatureKind::Import { step, .. } => Some((f.id, step.clone())),
        _ => None,
    })
}

/// How many bodies feature `id` was brought in with.
fn bodies_in(s: &Session, id: u64) -> usize {
    s.doc.features.iter().find(|f| f.id == id).map_or(0, |f| f.body_names.len())
}

/// A new component, named for the part, of the jaws in `text`, standing at `at` and hidden.
fn bring_in(s: &mut Session, setup: &Setup, u: &FixtureUse, count: usize, text: &str, at: [[f64; 4]; 4]) -> Result<u64> {
    const CMD: &str = "cam.setup.update";
    let part = setup.part_bodies.first().map_or(u.def.name.as_str(), String::as_str);
    let mut doc = (*s.doc).clone();
    let name = format!("{part} soft jaws");
    let kind =
        FeatureKind::Import { file: name.clone(), step: Arc::from(text), components: Vec::new(), skip: Vec::new(), records: None, body_index: None };
    let feature = doc.add_feature(kind, Some(&name))?;
    let component = doc.add_component(Some(&name), 0)?;
    if let Some(o) = doc.occurrences.iter_mut().find(|o| o.component == component) {
        o.transform = at;
    }
    let mut names: Vec<String> = Vec::new();
    for _ in 0..count {
        let taken = |n: &str| s.model.state().body(n).is_some() || names.iter().any(|x| x == n);
        let wanted = format!("{part} soft jaw");
        names.push(if taken(&wanted) { solidcraft_doc::copy_name(&wanted, taken) } else { wanted });
    }
    if let Some(f) = doc.feature_mut(feature) {
        f.component = component;
        f.body_names.clone_from(&names);
    }
    s.set_doc(doc);
    s.refresh();
    if let Some(e) = s.model.result(feature).and_then(|r| r.error.clone()) {
        return Err(bad(CMD, format!("the soft jaws could not be brought in: {e}")));
    }
    s.execute("browser.visibility", &serde_json::json!({ "items": names, "visible": false }))?;
    Ok(component)
}

#[cfg(test)]
#[path = "manufacture_soft_jaw_piece_tests.rs"]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
