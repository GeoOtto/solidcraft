//! Which place on the part each dimension of a customer's print is for, settled for a whole print
//! at once (plan: "Print dims to the part, view by view").
//!
//! The caller says what it knows, as plain data: each dimension, the view it is on, every place on
//! the part with its size, and what the print's drawn lines say of each. [`settle`] goes once
//! through: marks, clashes, strikes, answers. Only a drawn line or a person's pick strikes a place
//! from another dimension, and those are known before it starts, so neither the order of the
//! dimensions nor a second run changes an answer.
//!
//! A right size on a wrong place looks right. So nothing here goes by nearness, a dimension nothing
//! tells waits for a person, and one left with a single place only because others were struck waits
//! too, with that place first.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

pub mod labels;
pub mod said;

#[cfg(test)]
mod tests;

/// Two sizes this close are one, mm.
const SAME_MM: f64 = 1e-3;

/// What the print's own lines for a dimension say of a place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Drawn {
    /// They end there.
    Here,
    /// They were read to their ends, and those stand on something else.
    Elsewhere,
    /// None was read, or not to its end.
    #[default]
    Silent,
}

/// A place on the part with a dimension's size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// The place's number: the same for every dimension that could go there.
    pub id: u32,
    pub drawn: Drawn,
    /// One end is what the dimension's view counts from, and its own line stands at the other.
    pub counted: bool,
}

/// A dimension of the print.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dim {
    /// Its number on the print.
    pub number: u32,
    /// The view it is on; none for one on no view laid on the part.
    pub view: Option<u64>,
    /// Its size as printed, mm.
    pub size: f64,
    /// How many places it says it is for: 4 for "4X".
    pub count: usize,
    /// It says it is typical (TYP): its lines may end at any number of places.
    pub typical: bool,
    /// It may be given again elsewhere, so it tells nothing of others: a size in parentheses.
    pub again: bool,
    pub places: Vec<Place>,
    /// The part may have more places of its size than these.
    pub cut: bool,
    /// The place a person picked.
    pub picked: Option<u32>,
}

/// Why a dimension is at its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Picked,
    /// Its own line ends there.
    Drawn,
    /// Its view counts from there, and its own line stands at the other end.
    Counted,
    /// The part has its size nowhere else.
    Only,
    /// It is for every place the part has.
    All,
}

/// Why a dimension waits for a person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Waits {
    /// The part has no place of its size, or its own line stands at none of them.
    Nowhere,
    /// Nothing tells which.
    Which,
    /// Other dimensions of its size have the other places: likely this one, but the print may give
    /// a size twice, or show what the model lacks.
    Left,
    /// Its lines tell more than it can be for, or one place has another size as well: these
    /// dimensions' numbers, its own with them.
    Clash(Vec<u32>),
}

/// Where a dimension goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    At {
        places: Vec<u32>,
        why: Why,
    },
    /// `left` are the places it could still be for, the likely one first where one is.
    Waits {
        left: Vec<u32>,
        why: Waits,
    },
}

/// A dimension's marks: where its strongest evidence puts it.
struct Marks {
    at: BTreeSet<u32>,
    why: Why,
}

impl Marks {
    /// A person's pick, else its drawn line, else what its view counts from.
    fn of(dim: &Dim) -> Option<Self> {
        if let Some(id) = dim.picked {
            return Some(Self { at: BTreeSet::from([id]), why: Why::Picked });
        }
        let with = |wanted: &dyn Fn(&Place) -> bool| -> BTreeSet<u32> { dim.places.iter().filter(|p| wanted(p)).map(|p| p.id).collect() };
        let drawn = with(&|p| p.drawn == Drawn::Here);
        if !drawn.is_empty() {
            return Some(Self { at: drawn, why: Why::Drawn });
        }
        let counted = with(&|p| p.counted && p.drawn != Drawn::Elsewhere);
        (!counted.is_empty()).then_some(Self { at: counted, why: Why::Counted })
    }

    /// Whether it may take its places off other dimensions' lists.
    fn strikes(&self) -> bool {
        matches!(self.why, Why::Picked | Why::Drawn)
    }
}

/// Where each dimension goes, in the order given.
pub fn settle(dims: &[Dim]) -> Vec<Answer> {
    let marks: Vec<Option<Marks>> = dims.iter().map(Marks::of).collect();
    let clashes = clashes(dims, &marks);
    // For each view: the places taken, with the size of the dimension that has them.
    let mut taken: BTreeMap<u64, Vec<(u32, f64)>> = BTreeMap::new();
    for ((dim, marks), clash) in dims.iter().zip(&marks).zip(&clashes) {
        if let (Some(view), Some(marks)) = (dim.view, marks)
            && marks.strikes()
            && clash.is_empty()
            && !dim.again
            && !dim.typical
        {
            taken.entry(view).or_default().extend(marks.at.iter().map(|id| (*id, dim.size)));
        }
    }
    let answer = |((dim, marks), clash): ((&Dim, &Option<Marks>), &BTreeSet<u32>)| {
        let could: BTreeSet<u32> = dim.places.iter().filter(|p| p.drawn != Drawn::Elsewhere).map(|p| p.id).collect();
        let waits = |left: &BTreeSet<u32>, why| Answer::Waits { left: left.iter().copied().collect(), why };
        if !clash.is_empty() {
            return waits(&could, Waits::Clash(clash.iter().copied().collect()));
        }
        let everywhere: BTreeSet<u32> = dim.places.iter().map(|p| p.id).collect();
        // No more places than it says it is for: it is for all of them.
        let all = !dim.cut && everywhere.len() == could.len() && could.len() <= dim.count.max(1);
        if let Some(marks) = marks {
            // A leader ends at one of its four holes, and it is for the other three as well.
            let at = if all && marks.why != Why::Picked { &could } else { &marks.at };
            return Answer::At { places: at.iter().copied().collect(), why: marks.why };
        }
        if could.is_empty() {
            return waits(&could, Waits::Nowhere);
        }
        if all {
            let why = if could.len() == 1 { Why::Only } else { Why::All };
            return Answer::At { places: could.into_iter().collect(), why };
        }
        let others = dim.view.and_then(|v| taken.get(&v)).map(Vec::as_slice).unwrap_or_default();
        let is_taken = |id: &u32| others.iter().any(|(at, size)| at == id && same(*size, dim.size));
        let (gone, left): (BTreeSet<u32>, BTreeSet<u32>) = could.into_iter().partition(is_taken);
        if left.len() == 1 && !dim.cut {
            // The likely one first, and those struck after it: a person may still mean one.
            return Answer::Waits { left: left.into_iter().chain(gone).collect(), why: Waits::Left };
        }
        Answer::Waits { left: left.into_iter().chain(gone).collect(), why: Waits::Which }
    };
    dims.iter().zip(&marks).zip(&clashes).map(answer).collect()
}

/// The dimensions of different sizes that stand at one place of one view, by their answers from
/// [`settle`]: one of them is wrong, though only one may have a line to say so.
pub fn sharing(dims: &[Dim], answers: &[Answer]) -> Vec<Vec<u32>> {
    let mut at: BTreeMap<(u64, u32), Vec<&Dim>> = BTreeMap::new();
    for (dim, answer) in dims.iter().zip(answers) {
        if let (Some(view), Answer::At { places, .. }) = (dim.view, answer) {
            places.iter().for_each(|id| at.entry((view, *id)).or_default().push(dim));
        }
    }
    let differ = |here: &Vec<&Dim>| here.iter().any(|d| here.first().is_some_and(|first| !same(d.size, first.size)));
    let numbers: BTreeSet<Vec<u32>> = at.into_values().filter(differ).map(|here| here.iter().map(|d| d.number).collect()).collect();
    numbers.into_iter().collect()
}

fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= SAME_MM
}

/// The dimensions each one clashes with, its own number with them; empty for one that doesn't.
fn clashes(dims: &[Dim], marks: &[Option<Marks>]) -> Vec<BTreeSet<u32>> {
    // Who is marked at each place of each view.
    let mut at: BTreeMap<(u64, u32), Vec<&Dim>> = BTreeMap::new();
    for (dim, marks) in dims.iter().zip(marks) {
        if let (Some(view), Some(marks)) = (dim.view, marks) {
            marks.at.iter().for_each(|id| at.entry((view, *id)).or_default().push(dim));
        }
    }
    let of = |(dim, marks): (&Dim, &Option<Marks>)| {
        let Some(marks) = marks else { return BTreeSet::new() };
        // A person's pick is taken as it is.
        if marks.why == Why::Picked {
            return BTreeSet::new();
        }
        let here = marks.at.iter().filter_map(|id| at.get(&(dim.view?, *id))).flatten();
        let mut with: BTreeSet<u32> = here.filter(|o| !same(o.size, dim.size)).map(|o| o.number).collect();
        if !with.is_empty() || !dim.typical && marks.at.len() > dim.count.max(1) {
            with.insert(dim.number);
        }
        with
    };
    dims.iter().zip(marks).map(of).collect()
}
