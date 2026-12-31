//! The numbers of an operation nobody typed ([`Operation::auto`]). Each stays saved as a number, which
//! every reader reads; the form that worked it out does so again when what it goes by changes.

use crate::{Operation, OperationKind, Strategy, formula};

/// How many roughing passes a 2D contour takes: the one number here that no math is kept for.
pub const ROUGH_PASSES: &str = "rough_passes";

/// A height says for itself whether it follows ([`crate::HeightRef::follows`]).
const HEIGHTS: [&str; 4] = ["top", "bottom", "clearance", "retract"];

fn known(name: &str) -> bool {
    name == ROUGH_PASSES || formula::kind_of(name).is_some() && !HEIGHTS.contains(&name)
}

impl Operation {
    /// Whether nobody typed its number `name`, one of [`formula::FIELDS`] or [`ROUGH_PASSES`].
    #[must_use]
    pub fn follows(&self, name: &str) -> bool {
        self.auto.iter().any(|n| n == name)
    }

    /// Its number `name`; `None` where it has none.
    #[must_use]
    pub fn auto_number(&self, name: &str) -> Option<f64> {
        match &self.kind {
            OperationKind::ThreeAxis(Strategy::Contour2d { stepovers, .. })
            | OperationKind::Positional { strategy: Strategy::Contour2d { stepovers, .. }, .. }
                if name == ROUGH_PASSES =>
            {
                Some(f64::from(*stepovers))
            }
            _ => self.formula_number(name),
        }
    }

    /// Drops the names it has no number for, those its own math makes and any said twice, and puts
    /// them in one order.
    pub fn trim_auto(&mut self) {
        let mut names = std::mem::take(&mut self.auto);
        // No operation has more: a file with thousands is not read through.
        names.truncate(formula::FIELDS.len() + 1);
        names.retain(|n| known(n) && self.auto_number(n).is_some() && !self.formulas.iter().any(|f| f.field == *n));
        names.sort_unstable();
        names.dedup();
        self.auto = names;
    }

    /// After somebody wrote other numbers over `was` without saying which are automatic: what changed
    /// was given, so it follows nothing now.
    pub fn given_over(&mut self, was: &Operation) {
        let mut names = std::mem::take(&mut self.auto);
        names.retain(|n| match (self.auto_number(n), was.auto_number(n)) {
            (Some(now), Some(then)) => (now - then).abs() <= 1e-9,
            _ => false,
        });
        self.auto = names;
    }
}
