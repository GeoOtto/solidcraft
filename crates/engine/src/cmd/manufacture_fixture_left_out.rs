//! Workholding stays out of what is made from the whole design: an exported file, the design's
//! mass and its drawings. A plate or cut soft jaws made in a setup are components of the design
//! ([`super::manufacture_fixture_piece`]), and a customer's file is of the part. A body named in
//! an export's `bodies` is written as named.

use std::borrow::Cow;
use std::collections::BTreeSet;

use serde_json::{Value, json};
use solidcraft_doc::Document;

use crate::params::bad;
use crate::{Result, Session};

/// The design components that are or show a fixture, or cut jaws, of any setup.
pub fn fixture_components(doc: &Document) -> BTreeSet<u64> {
    let uses = doc.manufacture.setups.iter().flat_map(|s| &s.workholding);
    let own = uses.flat_map(|u| [&u.piece, &u.jaws]).flatten().map(|p| p.component);
    let linked = doc.manufacture.setups.iter().flat_map(|s| &s.fixture_links).map(|l| l.component);
    own.chain(linked).filter(|c| *c != 0).collect()
}

/// The components the design places, the design itself (0) included.
fn placed(doc: &Document) -> BTreeSet<u64> {
    let mut reached = BTreeSet::from([0]);
    let mut children = std::collections::BTreeMap::<u64, Vec<u64>>::new();
    for o in doc.active_occurrences() {
        children.entry(o.parent).or_default().push(o.component);
    }
    let mut next = vec![0];
    while let Some(parent) = next.pop() {
        for child in children.get(&parent).into_iter().flatten() {
            if reached.insert(*child) {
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
