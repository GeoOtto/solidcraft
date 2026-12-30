//! Workholding stays out of what is made from the whole design: an exported file, the design's
//! mass and its drawings. A plate or cut soft jaws made in a setup are components of the design
//! ([`super::manufacture_fixture_piece`]), and a customer's file is of the part. A body named in
//! an export's `bodies` is written as named.

use std::borrow::Cow;
use std::collections::BTreeSet;

use serde_json::{Value, json};
use solidcraft_doc::{Document, ModelBody};

use crate::params::bad;
use crate::{Result, Session};

/// The design components that are or show a fixture, cut jaws or the stock of any setup.
pub fn fixture_components(doc: &Document) -> BTreeSet<u64> {
    doc.manufacture.workholding()
}

/// Every component that is workholding: the fixtures, and what stands only inside one.
pub(super) fn workholding_components(doc: &Document) -> BTreeSet<u64> {
    let fixtures = fixture_components(doc);
    if fixtures.is_empty() {
        return fixtures;
    }
    let outside = reached_from(doc, [0], &fixtures);
    &reached_from(doc, fixtures, &BTreeSet::new()) - &outside
}

/// Whether `component` is a setup's fixture or stands inside one.
pub fn is_workholding(doc: &Document, component: u64) -> bool {
    component != 0 && workholding_components(doc).contains(&component)
}

/// The components the design places, the design itself (0) included.
fn placed(doc: &Document) -> BTreeSet<u64> {
    reached_from(doc, [0], &BTreeSet::new())
}

/// `from` and every component placed somewhere inside them, going into none of `but`.
fn reached_from(doc: &Document, from: impl IntoIterator<Item = u64>, but: &BTreeSet<u64>) -> BTreeSet<u64> {
    let mut next: Vec<u64> = from.into_iter().collect();
    let mut reached: BTreeSet<u64> = next.iter().copied().collect();
    let mut children = std::collections::BTreeMap::<u64, Vec<u64>>::new();
    for o in doc.active_occurrences() {
        children.entry(o.parent).or_default().push(o.component);
    }
    while let Some(parent) = next.pop() {
        for child in children.get(&parent).into_iter().flatten() {
            if !but.contains(child) && reached.insert(*child) {
                next.push(*child);
            }
        }
    }
    reached
}

/// `doc` with none of the setups' fixtures placed in it, nor what stands only inside one, and the
/// names of the fixtures taken out; none (and `doc` as it is) when it places no fixture.
pub fn without_fixtures(doc: &Document) -> (Cow<'_, Document>, Vec<String>) {
    let fixtures = fixture_components(doc);
    if fixtures.is_empty() {
        return (Cow::Borrowed(doc), Vec::new());
    }
    let before = placed(doc);
    let names: Vec<String> = doc.components.iter().filter(|c| fixtures.contains(&c.id) && before.contains(&c.id)).map(|c| c.name.clone()).collect();
    if names.is_empty() {
        return (Cow::Borrowed(doc), names);
    }
    let mut left = doc.clone();
    left.remove_occurrences(&doc.occurrences.iter().filter(|o| fixtures.contains(&o.component)).map(|o| o.id).collect());
    // What stood only inside a fixture: nothing places its parent any more.
    let still = placed(&left);
    left.remove_occurrences(&left.occurrences.iter().filter(|o| before.contains(&o.parent) && !still.contains(&o.parent)).map(|o| o.id).collect());
    (Cow::Owned(left), names)
}

/// Whether the component being worked on is a fixture, or stands inside one.
pub(super) fn works_on_fixture(s: &Session) -> bool {
    s.active_component != 0 && workholding_components(&s.doc).contains(&s.active_component)
}

/// Takes the setups' fixtures out of the `bodies` a feature that names none works on, also one with
/// its eye on: it is not the part, unless it is what is worked on.
pub(super) fn leave_out_fixtures(s: &Session, bodies: &mut Vec<&ModelBody>) {
    let fixtures = not_the_part(s);
    bodies.retain(|b| !fixtures.contains(&b.name));
}

/// The bodies a check or list that names none leaves out: the setups' fixtures and stock, also with
/// their eyes on, unless one of them is what is worked on.
pub(super) fn not_the_part(s: &Session) -> std::collections::HashSet<String> {
    if works_on_fixture(s) { Default::default() } else { super::manufacture_fixture_piece::fixture_piece_bodies(s) }
}

/// The fixtures' bodies no step has worked on since they were brought in or made; never a setup's stock.
pub(super) fn as_they_came(s: &Session) -> std::collections::HashSet<String> {
    let fixtures = workholding_components(&s.doc);
    if fixtures.is_empty() {
        return Default::default();
    }
    let stock: BTreeSet<u64> = s.doc.manufacture.setups.iter().filter_map(|x| x.stock_piece.as_ref()).map(|p| p.component).collect();
    let st = s.model.state();
    let owners = s.doc.model_body_components(&st);
    let touched: BTreeSet<&str> = st.bodies_changed_since_made().into_iter().collect();
    let brought = |b: &ModelBody| s.doc.feature(b.feature).is_some_and(|f| matches!(f.kind, solidcraft_doc::FeatureKind::Import { .. }));
    let as_came = |b: &ModelBody, owner: u64| fixtures.contains(&owner) && !stock.contains(&owner) && brought(b) && !touched.contains(b.name.as_str());
    st.bodies.iter().zip(owners).filter(|(b, owner)| as_came(b, *owner)).map(|(b, _)| b.name.clone()).collect()
}

/// The bodies a cut or intersect takes that takes every body and names none: all but the
/// fixtures, whose eye is off, so nobody would see one cut. `*` in a design with none, so bodies
/// made later count too.
pub(super) fn every_body_but_fixtures(s: &Session) -> Vec<String> {
    let st = s.model.state();
    let all: Vec<&ModelBody> = st.bodies.iter().filter(|b| !b.envelope).collect();
    let mut left = all.clone();
    leave_out_fixtures(s, &mut left);
    if left.len() == all.len() { vec!["*".to_string()] } else { left.into_iter().map(|b| b.name.clone()).collect() }
}

/// Runs `export` on a copy of the design without its fixtures, when `p` names no bodies and the
/// design places a fixture; `None` when there is nothing to leave out, for the caller to go on.
/// The reply lists the fixtures left out, in `fixtures_left_out`.
pub(super) fn exported_without(cmd: &str, s: &Session, p: &Value, export: fn(&mut Session, &Value) -> Result<Value>) -> Result<Option<Value>> {
    if p.get("bodies").is_some_and(|b| !b.is_null() && b.as_array().is_none_or(|b| !b.is_empty())) {
        return Ok(None);
    }
    let (doc, names) = without_fixtures(&s.doc);
    let Cow::Owned(doc) = doc else { return Ok(None) };
    let still = placed(&doc);
    let mut copy = export_copy(cmd, s, p.get("stamp").and_then(Value::as_bool).unwrap_or(false))?;
    let owners = doc.model_body_components(&copy.model.state());
    let mut owners = owners.iter();
    copy.model.show_only(|_| owners.next().is_none_or(|owner| still.contains(owner)));
    if copy.model.state().bodies.is_empty() && !s.model.state().bodies.is_empty() {
        return Err(bad(cmd, "the design holds only fixtures, which an export leaves out: name the ones to write in `bodies`"));
    }
    copy.set_doc(doc);
    let mut out = export(&mut copy, p)?;
    if let Some(reply) = out.as_object_mut() {
        reply.insert("fixtures_left_out".into(), json!(names));
    }
    Ok(Some(out))
}

/// A scratch copy that writes a file for `s`, with the design as `s` shows it. With `stamped`, a
/// STEP file written from it carries the design's own provenance stamp and not one of the copy,
/// which has no path and may be edited before it is written.
pub(super) fn export_copy(cmd: &str, s: &Session, stamped: bool) -> Result<Session> {
    let stamp = match &s.stamp_as {
        Some(stamp) => Some(stamp.clone()),
        None if stamped => {
            Some(super::export_stamp::design_stamp(s).map_err(|why| bad(cmd, format!("the provenance stamp could not be made: {why}")))?)
        }
        None => None,
    };
    let mut copy = s.scratch();
    copy.stamp_as = stamp;
    // The file shows the poses a previewed motion shows, as an export of the design itself does
    // (`scratch` drops them).
    copy.pending_poses = s.pending_poses.clone();
    // So does the frame a previewed study shows for ordinary joints (`drag_preview`, which `scratch`
    // drops too): its moves go over the copy's own, as `world_state` lays them. The frame itself is
    // not copied: it stands only for the design it was worked out for, and the copy is changed.
    copy.pending_moves.extend(s.drag_moves().iter().map(|(o, m)| (*o, *m)));
    Ok(copy)
}
