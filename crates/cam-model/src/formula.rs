//! Math kept with an operation's numbers: `-flute + .02` typed for the bottom stays beside the
//! number it came to. Every reader of an operation goes on reading the number.

use serde::{Deserialize, Serialize};

use crate::{DrillCycle, HeightFrom, HeightRef, HoleChamfer, Operation, OperationKind, Passes, Strategy};

/// The most characters of math kept for one number.
pub const LONGEST: usize = 200;

/// What was typed for one of an operation's numbers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FieldFormula {
    /// Which number, one of [`FIELDS`].
    pub field: String,
    /// The math, with the tool's sizes in the spelling that is always the tool's.
    pub text: String,
    /// The design's length unit when it was typed: a bare number in `text` is in it.
    pub unit: String,
}

/// What a field's math has to come to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    /// mm.
    Length,
    /// Radians.
    Angle,
}

/// Every number that keeps its math, and what it is.
pub const FIELDS: &[(&str, FieldKind)] = {
    use FieldKind::{Angle, Length};
    &[
        ("top", Length),
        ("bottom", Length),
        ("clearance", Length),
        ("retract", Length),
        ("stepdown", Length),
        ("stepover", Length),
        ("radial_stock", Length),
        ("axial_stock", Length),
        ("ramp_angle", Angle),
        ("lead_radius", Length),
        ("overlap", Length),
        ("optimal_load", Length),
        ("fine_stepdown", Length),
        ("corner_to_leave", Length),
        ("past_part", Length),
        ("finish_stepover", Length),
        ("finish_depth", Length),
        ("tolerance", Length),
        ("cusp", Length),
        ("angle", Angle),
        ("slope", Angle),
        ("slope_from", Angle),
        ("slope_to", Angle),
        ("shallow_angle", Angle),
        ("extension", Length),
        ("chamfer_width", Length),
        ("tip_offset", Length),
        ("axial_offset", Length),
        ("peck", Length),
        ("break_through", Length),
        ("feed_height", Length),
        ("pitch", Length),
        ("thread_depth", Length),
        ("letter_height", Length),
        ("depth", Length),
    ]
};

/// What `field` has to come to; `None` for one this version doesn't know.
pub fn kind_of(field: &str) -> Option<FieldKind> {
    FIELDS.iter().find(|(name, _)| *name == field).map(|(_, kind)| *kind)
}

impl Passes {
    fn height(&mut self, field: &str) -> Option<(&mut f64, Option<&mut HeightRef>)> {
        let refs = self.height_refs.as_deref_mut();
        Some(match field {
            "top" => (&mut self.top, refs.map(|r| &mut r.top)),
            "bottom" => (&mut self.bottom, refs.map(|r| &mut r.bottom)),
            "clearance" => (&mut self.clearance_height, refs.map(|r| &mut r.clearance)),
            "retract" => (&mut self.retract_height, refs.map(|r| &mut r.retract)),
            _ => return None,
        })
    }

    fn number(&mut self, field: &str) -> Option<&mut f64> {
        match field {
            "stepdown" => Some(&mut self.stepdown),
            "stepover" => Some(&mut self.stepover),
            "radial_stock" => Some(&mut self.radial_stock_to_leave),
            "axial_stock" => Some(&mut self.axial_stock_to_leave),
            "ramp_angle" => self.ramp_angle.as_mut(),
            "lead_radius" => Some(&mut self.lead_radius),
            "overlap" => Some(&mut self.overlap),
            _ => None,
        }
    }
}

impl Strategy {
    fn passes_mut(&mut self) -> Option<&mut Passes> {
        match self {
            Strategy::Face { passes, .. }
            | Strategy::Contour2d { passes, .. }
            | Strategy::Pocket2d { passes, .. }
            | Strategy::Adaptive2d { passes, .. }
            | Strategy::Slot { passes, .. }
            | Strategy::Bore { passes, .. }
            | Strategy::Trace { passes, .. }
            | Strategy::Adaptive3d { passes, .. }
            | Strategy::Parallel3d { passes, .. }
            | Strategy::Flow3d { passes, .. }
            | Strategy::Blend3d { passes, .. }
            | Strategy::Scallop3d { passes, .. }
            | Strategy::Pencil3d { passes, .. }
            | Strategy::Contour3d { passes, .. }
            | Strategy::SteepShallow3d { passes, .. }
            | Strategy::Scribe { passes, .. }
            | Strategy::DovetailFlanks { passes, .. } => Some(passes),
            Strategy::Chamfer2d { .. }
            | Strategy::Drill { .. }
            | Strategy::ThreadMill { .. }
            | Strategy::Engrave(_)
            | Strategy::Probe(_)
            | Strategy::Locked(_)
            | Strategy::ManualNc(_) => None,
        }
    }

    /// The height `field` and what it is measured from: one of the passes', or a drill's set start.
    fn height(&mut self, field: &str) -> Option<(&mut f64, Option<&mut HeightRef>)> {
        match (field, self) {
            ("top", Strategy::Drill { top: Some(top), .. }) => Some((&mut top.z, top.from.as_deref_mut())),
            (_, strategy) => strategy.passes_mut()?.height(field),
        }
    }

    /// The strategy's own number `field`, when it has one and it is set.
    fn number(&mut self, field: &str) -> Option<&mut f64> {
        match (field, self) {
            ("optimal_load", Strategy::Adaptive2d { optimal_load, .. } | Strategy::Adaptive3d { optimal_load, .. }) => Some(optimal_load),
            ("fine_stepdown", Strategy::Adaptive3d { fine_stepdown, .. }) => fine_stepdown.as_mut(),
            ("corner_to_leave", Strategy::Adaptive2d { corner_to_leave, .. } | Strategy::Adaptive3d { corner_to_leave, .. }) => {
                corner_to_leave.as_mut()
            }
            ("finish_stepover", Strategy::Contour2d { finish_stepover, .. }) => Some(finish_stepover),
            ("finish_depth", Strategy::Face { finish_depth, .. }) => Some(finish_depth),
            (
                "tolerance",
                Strategy::Adaptive3d { tolerance, .. }
                | Strategy::Parallel3d { tolerance, .. }
                | Strategy::Flow3d { tolerance, .. }
                | Strategy::Blend3d { tolerance, .. }
                | Strategy::Scallop3d { tolerance, .. }
                | Strategy::Pencil3d { tolerance, .. }
                | Strategy::Contour3d { tolerance, .. }
                | Strategy::SteepShallow3d { tolerance, .. },
            ) => Some(tolerance),
            ("cusp", Strategy::Chamfer2d { cusp, .. }) => Some(cusp),
            (
                "cusp",
                Strategy::Flow3d { cusp, .. }
                | Strategy::Blend3d { cusp, .. }
                | Strategy::Contour3d { cusp, .. }
                | Strategy::SteepShallow3d { cusp, .. },
            ) => cusp.as_mut(),
            ("angle", Strategy::Parallel3d { angle, .. }) => Some(angle),
            ("angle", Strategy::Engrave(e)) => Some(&mut e.angle),
            ("slope", Strategy::Contour3d { slope, .. } | Strategy::SteepShallow3d { slope, .. }) => Some(slope),
            ("slope_from", Strategy::Parallel3d { slope_from, .. } | Strategy::SteepShallow3d { slope_from, .. }) => Some(slope_from),
            (
                "slope_to",
                Strategy::Parallel3d { slope_to, .. } | Strategy::Contour3d { slope_to, .. } | Strategy::SteepShallow3d { slope_to, .. },
            ) => Some(slope_to),
            (
                "past_part",
                Strategy::Adaptive3d { past_part, .. } | Strategy::Contour3d { past_part, .. } | Strategy::SteepShallow3d { past_part, .. },
            ) => past_part.as_mut(),
            ("shallow_angle", Strategy::SteepShallow3d { shallow_angle, .. }) => shallow_angle.as_mut(),
            ("extension", Strategy::Flow3d { extension, .. } | Strategy::Blend3d { extension, .. }) => Some(extension),
            ("chamfer_width", Strategy::Chamfer2d { width, .. }) => Some(width),
            ("chamfer_width", Strategy::Trace { chamfer: Some(c), .. }) => Some(&mut c.width),
            (
                "chamfer_width",
                Strategy::Drill { chamfer: Some(HoleChamfer::Width { width: size } | HoleChamfer::TopDiameter { diameter: size }), .. },
            ) => Some(size),
            ("tip_offset", Strategy::Chamfer2d { tip_offset, .. }) => Some(tip_offset),
            ("lead_radius", Strategy::Chamfer2d { leads: Some(leads), .. }) => Some(&mut leads.radius),
            ("axial_offset", Strategy::Trace { axial_offset, .. }) => Some(axial_offset),
            ("peck", Strategy::Drill { cycle: DrillCycle::Peck { peck } | DrillCycle::ChipBreak { peck }, .. }) => Some(peck),
            ("break_through", Strategy::Drill { break_through, .. }) => Some(break_through),
            ("break_through", Strategy::Bore { break_through, .. }) => break_through.as_mut(),
            ("feed_height", Strategy::Drill { feed_height, .. }) => feed_height.as_mut(),
            ("pitch", Strategy::ThreadMill { pitch, .. }) => Some(pitch),
            ("pitch", Strategy::Bore { pitch, .. }) => pitch.as_mut(),
            ("thread_depth", Strategy::ThreadMill { thread_depth, .. }) => thread_depth.as_mut(),
            ("letter_height", Strategy::Engrave(e)) => Some(&mut e.height),
            ("depth", Strategy::Engrave(e)) => Some(&mut e.depth),
            (_, strategy) => strategy.passes_mut()?.number(field),
        }
    }
}

impl Operation {
    /// This operation with the numbers that math makes in it and the same math makes in `other` as
    /// they are there: another tool, not another cut, tells the two apart.
    pub fn with_shared_math(&self, other: &Operation) -> Operation {
        const SAME: f64 = 1e-9;
        let (mut op, mut there) = (Operation { edits: Vec::new(), ..self.clone() }, Operation { edits: Vec::new(), ..other.clone() });
        for f in self.formulas.iter().filter(|f| other.formulas.contains(f)) {
            let Some(value) = there.formula_number(&f.field) else { continue };
            op.set_formula_number(&f.field, value);
            // The height itself, worked out from what it is measured from, to its last digit too.
            let height = |op: &mut Operation| op.strategy_mut().and_then(|s| s.height(&f.field)).map(|(z, _)| *z);
            if let (Some(a), Some(b)) = (height(&mut op), height(&mut there))
                && (a - b).abs() <= SAME
                && let Some((z, _)) = op.strategy_mut().and_then(|s| s.height(&f.field))
            {
                *z = b;
            }
        }
        Operation { edits: self.edits.clone(), ..op }
    }

    fn strategy_mut(&mut self) -> Option<&mut Strategy> {
        match &mut self.kind {
            OperationKind::ThreeAxis(strategy) | OperationKind::Positional { strategy, .. } => Some(strategy),
            OperationKind::MultiAxis(_) => None,
        }
    }

    /// Drops the math that can't be used: of a field this version or this operation doesn't have, a
    /// second one of the same field, and one that is empty or longer than [`LONGEST`].
    pub fn trim_formulas(&mut self) {
        let mut given = std::mem::take(&mut self.formulas);
        // No operation has more: a file with thousands is not read through.
        given.truncate(FIELDS.len());
        for f in given {
            let long = f.text.chars().nth(LONGEST).is_some() || f.unit.len() > 16;
            let usable = !long && !f.text.trim().is_empty() && kind_of(&f.field).is_some() && self.formula_number(&f.field).is_some();
            if usable && !self.formulas.iter().any(|x| x.field == f.field) {
                self.formulas.push(f);
            }
        }
    }

    /// The number `field`'s math makes: a height's is how far it is over what it is measured from.
    /// `None` when this operation has no such number, or it isn't set.
    pub fn formula_number(&self, field: &str) -> Option<f64> {
        let mut op = Operation { edits: Vec::new(), formulas: Vec::new(), ..self.clone() };
        let strategy = op.strategy_mut()?;
        if let Some((z, from)) = strategy.height(field) {
            return Some(from.map_or(*z, |r| if r.from == HeightFrom::Absolute { *z } else { r.offset }));
        }
        strategy.number(field).map(|v| *v)
    }

    /// Puts what `field`'s math came to in the operation; `false` when it has no such number.
    pub fn set_formula_number(&mut self, field: &str, value: f64) -> bool {
        let Some(strategy) = self.strategy_mut() else { return false };
        if let Some((z, from)) = strategy.height(field) {
            match from {
                Some(r) if r.from != HeightFrom::Absolute => {
                    *z += value - r.offset;
                    r.offset = value;
                }
                Some(r) => (*z, r.offset) = (value, value),
                None => *z = value,
            }
            return true;
        }
        let load = field == "optimal_load";
        // A 3D Adaptive's levels are cleared at its load.
        if load && let Strategy::Adaptive3d { passes, .. } = strategy {
            passes.stepover = value;
        }
        let Some(number) = strategy.number(field) else { return false };
        *number = value;
        true
    }
}

#[cfg(test)]
#[path = "formula_tests.rs"]
mod tests;
