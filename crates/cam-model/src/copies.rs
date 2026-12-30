//! One op programmed for more than one machine (George, 2026-12-27: "if we wanted to add it to a new
//! machine, we should just have a new version of the op for that machine"). Each version is a setup
//! of its own, tied to the first by [`Setup::copy_of`]. Nothing links them: a change of one stays
//! there until a person brings it over, and [`differing`] says where they differ.

use crate::{FeedsSource, Operation, Setup};

impl Setup {
    /// The id that all versions of this op share: the first one's, also once that is deleted.
    pub fn op_id(&self) -> &str {
        self.copy_of.as_deref().unwrap_or(&self.id)
    }
}

impl Operation {
    /// The id that all copies of this operation share.
    pub fn first_id(&self) -> &str {
        self.copy_of.as_deref().unwrap_or(&self.id)
    }
}

/// The versions of `setup`'s op in the program's order, itself among them.
pub fn versions<'a>(setups: &'a [Setup], setup: &'a Setup) -> impl Iterator<Item = &'a Setup> {
    setups.iter().filter(|x| x.op_id() == setup.op_id())
}

/// Whether `setups[at]` is one the op's other versions stand behind: the first of them in the program.
pub fn stands_first(setups: &[Setup], at: usize) -> bool {
    setups.get(at).is_some_and(|x| !setups.iter().take(at).any(|o| o.op_id() == x.op_id()))
}

/// How one toolpath differs between two versions of an op.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Differs {
    /// What it cuts, or how: the geometry, depths and steps, what it keeps off, its hand edits.
    pub cut: bool,
    /// Its tool, speeds, feeds or coolant, which each machine keeps for itself.
    pub feeds: bool,
}

impl Differs {
    pub fn any(self) -> bool {
        self.cut || self.feeds
    }
}

/// How `a` and `b` differ. Their names, their notes to the
/// person at the machine and where their speeds came from say nothing of the cut.
pub fn differs(a: &Operation, b: &Operation) -> Differs {
    let feeds =
        |o: &Operation| (o.tool.clone(), o.preset, [o.spindle_rpm, o.cutting_feed, o.plunge_feed], o.free_feed, o.coolant, o.speed_up_light_cuts);
    // The same toolpath with all that is not the cut taken alike.
    let cut = |o: &Operation| Operation {
        id: String::new(),
        name: String::new(),
        tool: String::new(),
        preset: None,
        spindle_rpm: 0.0,
        cutting_feed: 0.0,
        plunge_feed: 0.0,
        free_feed: None,
        coolant: crate::Coolant::Off,
        speed_up_light_cuts: true,
        feeds_source: FeedsSource::Typed,
        feeds_filled: Vec::new(),
        copy_of: None,
        note: String::new(),
        ..o.clone()
    };
    Differs { cut: cut(a) != cut(b), feeds: feeds(a) != feeds(b) }
}

/// One toolpath that two versions of an op don't have alike.
#[derive(Clone, Debug, PartialEq)]
pub enum Difference<'a> {
    /// Both have it, and it differs.
    Changed { here: &'a Operation, there: &'a Operation, how: Differs },
    /// Only the setup asked about has it.
    OnlyHere(&'a Operation),
    /// Only the other one has it.
    OnlyThere(&'a Operation),
}

/// Where the toolpaths of `here` differ from those of `there`, another version of its op, in the
/// order they run; those only `there` has come last.
pub fn differing<'a>(here: &'a Setup, there: &'a Setup) -> Vec<Difference<'a>> {
    let of = |setup: &'a Setup, o: &Operation| setup.operations.iter().find(|x| x.first_id() == o.first_id());
    let mine = here.operations.iter().filter_map(|o| match of(there, o) {
        None => Some(Difference::OnlyHere(o)),
        Some(t) => Some(differs(o, t)).filter(|how| how.any()).map(|how| Difference::Changed { here: o, there: t, how }),
    });
    let theirs = there.operations.iter().filter(|o| of(here, o).is_none()).map(Difference::OnlyThere);
    mine.chain(theirs).collect()
}
