//! One op programmed for more than one machine (George, 2026-12-27: "if we wanted to add it to a new
//! machine, we should just have a new version of the op for that machine"). Each version is a setup
//! of its own, tied to the first by [`Setup::copy_of`]. Nothing links them: a change of one stays
//! there until a person brings it over, and [`differing`] says where they differ.

use crate::{ImportedFrom, Operation, Setup, Stock, ZeroPick};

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

/// The makers in front of a machine's name that its short name leaves out: "VF-2SS".
const MAKERS: [&str; 2] = ["Haas ", "Mazak "];

/// A machine's name without its maker, as the op's versions are told apart by it.
pub fn short_machine(name: &str) -> &str {
    MAKERS.iter().find_map(|maker| name.strip_prefix(maker)).unwrap_or(name)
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
/// person at the machine and where their speeds came from say nothing of the cut, nor does a number
/// that the same math makes for each one's own tool.
pub fn differs(a: &Operation, b: &Operation) -> Differs {
    let feeds = |o: &Operation| (o.preset, [o.spindle_rpm, o.cutting_feed, o.plunge_feed], o.free_feed, o.coolant, o.speed_up_light_cuts);
    Differs { cut: !same_cut(a, b), feeds: a.tool != b.tool || feeds(a) != feeds(b) }
}

/// Whether `a` and `b` cut the same way. Asked of every toolpath while the panel is drawn, so nothing
/// is copied but a toolpath that has math.
fn same_cut(a: &Operation, b: &Operation) -> bool {
    // Every field is named, so a new one has to be put on one side or the other.
    let Operation {
        id: _,
        name: _,
        tool: _,
        preset: _,
        spindle_rpm: _,
        cutting_feed: _,
        plunge_feed: _,
        coolant: _,
        compensation,
        kind,
        suppressed,
        fixture_avoid,
        fixtures_ignored,
        model,
        speed_up_light_cuts: _,
        both_ways,
        free_feed: _,
        note: _,
        formulas,
        edits,
        feeds_source: _,
        feeds_filled: _,
        imported,
        copy_of: _,
    } = a;
    // Each version has its own original of an imported toolpath, and its own comparison with that.
    let from = |i: &Option<ImportedFrom>| i.as_ref().map(|i| (i.source.clone(), i.gaps.clone()));
    let same_kind = || *kind == b.kind || (!formulas.is_empty() && *kind == b.with_shared_math(a).kind);
    *compensation == b.compensation
        && *suppressed == b.suppressed
        && *fixture_avoid == b.fixture_avoid
        && *fixtures_ignored == b.fixtures_ignored
        && *model == b.model
        && *both_ways == b.both_ways
        && *formulas == b.formulas
        && *edits == b.edits
        && from(imported) == from(&b.imported)
        && same_kind()
}

/// What two versions of an op don't have alike beside their toolpaths. A depth measured from the zero
/// lands elsewhere then, so a cut brought over is another one there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StandsApart {
    pub zero: bool,
    pub stock: bool,
    pub fixtures: bool,
}

/// How `a` and `b` stand apart. Their work offsets and what their machines have for their own is left out.
pub fn stands_apart(a: &Setup, b: &Setup) -> StandsApart {
    /// mm, and of a direction's length.
    const SAME: f64 = 1e-6;
    let same = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= SAME);
    let held = |x: &Setup| x.workholding.iter().map(|u| (u.def.id.clone(), u.config.clone(), u.at, u.idle, u.joined.clone())).collect::<Vec<_>>();
    StandsApart {
        zero: !(same(a.wcs.origin, b.wcs.origin) && same(a.wcs.x_axis, b.wcs.x_axis) && same(a.wcs.z_axis, b.wcs.z_axis)),
        stock: a.stock != b.stock || a.typed_stock() != b.typed_stock(),
        fixtures: a.fixture_bodies != b.fixture_bodies || held(a) != held(b),
    }
}

/// Whether `x` goes on from what setup `id` leaves, or has its zero from it.
pub fn goes_on_from(x: &Setup, id: &str) -> bool {
    fn names(p: &ZeroPick, id: &str) -> bool {
        match p {
            ZeroPick::Setup { setup } => setup == id,
            ZeroPick::Axes { pick, .. } | ZeroPick::Away { pick, .. } => names(pick, id),
            _ => false,
        }
    }
    matches!(&x.stock, Stock::FromSetup { setup, .. } if setup == id) || x.zero_from.iter().flatten().any(|p| names(p, id))
}

/// The version of its op that later setups go on from once setup `id` is deleted: the first other one
/// that stands before all of them, since a result is made before it is used. `None` where nothing goes
/// on from `id`, or no other version stands there.
pub fn takes_over<'a>(setups: &'a [Setup], id: &str) -> Option<&'a Setup> {
    let of = setups.iter().find(|x| x.id == id)?;
    let first = setups.iter().position(|x| goes_on_from(x, id))?;
    setups.iter().take(first).find(|x| x.id != id && x.op_id() == of.op_id())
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
