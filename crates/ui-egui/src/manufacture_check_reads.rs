//! What the background check of one setup reads of the design, so that its answer holds until any
//! of that changes and not until anything does: saving a second setup took the green marks off
//! every toolpath of the first (George's first part, 2026-12-25).
//!
//! Read are the model and where its bodies stand, the design's units, the machines and tools, the
//! setup itself, every setup before it (its stock may come from them), and one after it that is
//! linked to it as its pre-op (`Setup::made_by`). The toolpaths, and the library fixtures through
//! their keys, are compared beside this ([`crate::manufacture_actions::is_current`]).

use std::sync::{Arc, Weak};

use solidcraft_engine::Session;
use solidcraft_engine::doc::joints::Assembly;
use solidcraft_engine::doc::manufacture::Manufacture;
use solidcraft_engine::doc::manufacture::model::{Setup, Tool};
use solidcraft_engine::doc::{Component, Mat, ModelState, Occurrence};

use crate::manufacture_actions::Revision;

/// What a check reads of a design, as it was at one moment.
pub(crate) struct Design {
    manufacture: Arc<Manufacture>,
    /// Only to tell it from another: a design that was closed is not kept in memory for this.
    model: Weak<ModelState>,
    units: String,
    components: Vec<Component>,
    occurrences: Vec<Occurrence>,
    assembly: Assembly,
    body_components: std::collections::BTreeMap<String, u64>,
    body_offsets: std::collections::BTreeMap<String, Mat>,
}

impl Design {
    fn of(s: &Session) -> Self {
        let d = &s.doc;
        Self {
            manufacture: d.manufacture.clone(),
            model: Arc::downgrade(&s.model.state()),
            units: d.units.clone(),
            components: d.components.clone(),
            occurrences: d.occurrences.clone(),
            assembly: d.assembly.clone(),
            body_components: d.body_components.clone(),
            body_offsets: d.body_offsets.clone(),
        }
    }

    /// Whether a check of `setup` reads the same in `s` as in this design.
    fn reads_the_same(&self, s: &Session, setup: &str) -> bool {
        let d = &s.doc;
        Weak::ptr_eq(&self.model, &Arc::downgrade(&s.model.state()))
            && self.units == d.units
            && self.occurrences == d.occurrences
            && self.components == d.components
            && self.assembly == d.assembly
            && self.body_components == d.body_components
            && self.body_offsets == d.body_offsets
            && (Arc::ptr_eq(&self.manufacture, &d.manufacture) || same_program(&self.manufacture, &d.manufacture, setup))
    }
}

/// Whether what a check of `setup` reads of the program is the same in both. A tool or a machine
/// added for another setup changes nothing for this one, unless it shares a number or an offset
/// with a tool that was there.
fn same_program(was: &Manufacture, now: &Manufacture, setup: &str) -> bool {
    let (Some(a), Some(b)) = (setups_read(was, setup), setups_read(now, setup)) else { return false };
    let clash =
        |x: &Tool| was.tools.iter().any(|t| t.number == x.number || t.length_offset == x.length_offset || t.diameter_offset == x.diameter_offset);
    a.len() == b.len()
        && a.iter().zip(&b).all(|(a, b)| same_but_named(a, b))
        && was.tools.iter().all(|t| now.tool(&t.id) == Some(t))
        && now.tools.iter().all(|t| was.tool(&t.id).is_some() || !clash(t))
        && was.machines.iter().all(|m| now.machines.iter().find(|x| x.id == m.id) == Some(m))
}

/// Whether two setups are the same but for what they are called, as OP50 is once it is OP50 rough
/// beside a new OP50-2. One linked with its pre-op is spoken of by its name.
fn same_but_named(a: &Setup, b: &Setup) -> bool {
    a == b || a.name != b.name && a.id == b.id && a.made_by.is_none() && *a == Setup { name: a.name.clone(), ..b.clone() }
}

/// The setups a check of `setup` reads; `None` when the program has no such setup.
fn setups_read<'a>(m: &'a Manufacture, setup: &str) -> Option<Vec<&'a Setup>> {
    let at = m.setups.iter().position(|s| s.id == setup)?;
    let its_pre_op = m.setups.get(at).and_then(|s| s.made_by.as_deref());
    let linked = |s: &Setup| s.made_by.as_deref() == Some(setup) || its_pre_op == Some(s.id.as_str());
    Some(m.setups.iter().enumerate().filter(|(i, s)| *i <= at || linked(s)).map(|(_, s)| s).collect())
}

/// Since when what a check of one setup reads has been as it is.
struct Since {
    setup: String,
    /// The design as last looked at, and its revision.
    design: Arc<Design>,
    seen: Revision,
    /// The first revision at which it read as it does in `design`.
    since: Revision,
}

/// [`Since`] of every setup of the design shown.
#[derive(Default)]
pub(crate) struct Reads {
    setups: Vec<Since>,
    /// The design last looked at: its session, its work revision and its model.
    last: Option<(u64, u64, Weak<ModelState>)>,
    /// How often another model came in with no edit: after Finish Sketch the design is drawn with
    /// the old model in until the new one is worked out (Vera, 2026-12-26).
    swaps: u64,
}

impl Reads {
    /// Looks at the design again when it changed, once a frame.
    pub(crate) fn look(&mut self, s: &Session) {
        let now = self.whole(s);
        let setups = &s.doc.manufacture.setups;
        if self.setups.len() == setups.len() && self.setups.iter().zip(setups).all(|(a, b)| a.seen == now && a.setup == b.id) {
            return;
        }
        let design = Arc::new(Design::of(s));
        let since = setups.iter().map(|x| (x.id.clone(), self.of(s, &x.id))).collect::<Vec<_>>();
        self.setups = since.into_iter().map(|(setup, since)| Since { setup, design: design.clone(), seen: now, since }).collect();
        self.swaps = now.1.wrapping_sub(s.work_revision());
        self.last = Some((s.uid, s.work_revision(), design.model.clone()));
    }

    /// The revision a check of `setup` goes by: the design's own as it was when what the check
    /// reads last changed. The design's own now for a setup not looked at yet.
    pub(crate) fn of(&self, s: &Session, setup: &str) -> Revision {
        let now = self.whole(s);
        self.setups
            .iter()
            .find(|x| x.setup == setup && x.seen.0 == now.0 && (x.seen == now || x.design.reads_the_same(s, setup)))
            .map_or(now, |x| x.since)
    }

    /// The whole design's revision: another one too when its model is another with no edit.
    pub(crate) fn whole(&self, s: &Session) -> Revision {
        let work = s.work_revision();
        let swapped = self
            .last
            .as_ref()
            .is_some_and(|(uid, at, model)| *uid == s.uid && *at == work && !Weak::ptr_eq(model, &Arc::downgrade(&s.model.state())));
        (s.uid, work.wrapping_add(self.swaps).wrapping_add(u64::from(swapped)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// OP50 split into OP50 and OP50-2 (George, 2026-12-26): what was checked of OP50 holds, also
    /// under a new name, and OP60, which starts from OP50-2 now, is checked again.
    #[test]
    fn a_split_op_keeps_its_check_and_the_op_after_it_is_checked_again() {
        let mut s = Session::default();
        let run = |s: &mut Session, id: &str, p: serde_json::Value| s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"));
        run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "body_name": "Part"}));
        let id = |v: serde_json::Value| v["setup"].as_str().unwrap().to_string();
        let first = id(run(&mut s, "cam.setup.create", json!({"name": "OP50", "part_bodies": ["Part"]})));
        let after = id(run(&mut s, "cam.setup.create", json!({"name": "OP60", "part_bodies": ["Part"], "stock": {"kind": "from_setup", "setup": first}})));
        let mut reads = Reads::default();
        reads.look(&s);
        let was = (reads.of(&s, &first), reads.of(&s, &after));
        let second = id(run(&mut s, "cam.setup.next_part", json!({"setup": first})));
        run(&mut s, "cam.setup.update", json!({"setup": first, "name": "OP50 rough"}));
        reads.look(&s);
        assert_eq!(reads.of(&s, &first), was.0);
        assert_ne!(reads.of(&s, &after), was.1);
        // Work on the second part leaves the first's check standing too.
        let (one, two) = (reads.of(&s, &first), reads.of(&s, &second));
        run(&mut s, "cam.setup.update", json!({"setup": second, "material_text": "17-4"}));
        reads.look(&s);
        assert_eq!(reads.of(&s, &first), one);
        assert_ne!(reads.of(&s, &second), two);
    }
}
