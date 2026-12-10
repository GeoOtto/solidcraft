//! Formulas typed into an operation's length boxes, kept so they can be worked out again.
//!
//! George, 2026-12-09: "i use the parameter flutelength a lot when programing". A box may hold
//! text such as `flute - 0.02` or `dia * 0.1`; the operation form works it out at once and the
//! number is saved in the operation as before. This module keeps the text beside the number, so
//! the engine can work it out again when the tool changes. The number in the operation is always
//! the one every strategy, the part check and the post read: a formula never stands in for it.
//!
//! The rules (plan with Verify Vera, 2026-12-09):
//!
//! - Only the boxes in [`formula_fields`] for the operation's strategy may hold a formula. Any
//!   other name is refused by name. A formula whose box went away (the strategy was switched, a
//!   height was made absolute) is dropped by [`drop_stale_formulas`], which names what it dropped
//!   so the engine can say so in a finding.
//! - Heights hold a formula only as the offset of a height measured from a reference (the top,
//!   the model, the stock or a face), never an absolute height: an absolute height moves when
//!   an operation is carried to another setup or its zero is moved, and a formula would put it
//!   back.
//! - The text is read in `unit` (the design's length unit when it was typed). Bare numbers in it
//!   are in that unit; the result is turned into mm. A design in inches and one in mm give the
//!   same mm for the same tool.
//! - The engine works formulas out again on `cam.operation.update`, `cam.tools.edit`,
//!   `cam.tools.take_master` and when the operation's tool is changed, inside that command's undo
//!   step; never when a design is opened. A formula that can't be worked out, or whose answer
//!   the box's own check refuses, keeps the last number and is named in a finding.
//! - The text is short ([`FORMULA_TEXT_MAX`] characters, no control characters) and an operation
//!   holds at most [`MAX_FORMULAS`].

use serde::{Deserialize, Serialize};

use crate::Operation;
use crate::operation::{HeightFrom, HeightRef, MultiAxisStrategy, OperationKind, Passes, Strategy};

/// Most formulas on one operation.
pub const MAX_FORMULAS: usize = 16;
/// Longest formula text, in characters.
pub const FORMULA_TEXT_MAX: usize = 200;

/// The unit a formula's bare numbers are read in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormulaUnit {
    Mm,
    Inch,
}

impl FormulaUnit {
    /// Millimetres in one of this unit.
    #[must_use]
    pub fn mm(self) -> f64 {
        match self {
            FormulaUnit::Mm => 1.0,
            FormulaUnit::Inch => 25.4,
        }
    }
}

/// One box's formula: which box (`field`, a name from [`FORMULA_FIELDS`]), what was typed, and
/// the unit its bare numbers are in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Formula {
    pub field: String,
    pub text: String,
    pub unit: FormulaUnit,
}

/// Every box a formula may be kept for, by its name in refusals.
pub const FORMULA_FIELDS: &[&str] = &[
    "passes.stepdown",
    "passes.stepover",
    "passes.radial_stock_to_leave",
    "passes.axial_stock_to_leave",
    "passes.feed_height",
    "passes.lead_radius",
    "passes.helix_diameter",
    "passes.height_refs.top.offset",
    "passes.height_refs.bottom.offset",
    "passes.height_refs.clearance.offset",
    "passes.height_refs.retract.offset",
];

const PASSES_FIELDS: &[&str] = &[
    "passes.stepdown",
    "passes.stepover",
    "passes.radial_stock_to_leave",
    "passes.axial_stock_to_leave",
    "passes.feed_height",
    "passes.lead_radius",
    "passes.helix_diameter",
];

/// A box's name in shop words, for warnings and the setup sheet ("stepdown", "bottom
/// height"); an unknown name reads "a box".
#[must_use]
pub fn field_words(field: &str) -> &'static str {
    match field {
        "passes.stepdown" => "stepdown",
        "passes.stepover" => "stepover",
        "passes.radial_stock_to_leave" => "stock to leave on walls",
        "passes.axial_stock_to_leave" => "stock to leave on floors",
        "passes.feed_height" => "feed height",
        "passes.lead_radius" => "lead radius",
        "passes.helix_diameter" => "helix diameter",
        "passes.height_refs.top.offset" => "top height",
        "passes.height_refs.bottom.offset" => "bottom height",
        "passes.height_refs.clearance.offset" => "clearance height",
        "passes.height_refs.retract.offset" => "retract height",
        _ => "a box",
    }
}

/// The passes a strategy cuts with, when it has them.
fn passes_of(kind: &OperationKind) -> Option<&Passes> {
    let strategy = match kind {
        OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => s,
        OperationKind::MultiAxis(m) => {
            return match m {
                MultiAxisStrategy::Swarf { passes, .. } => Some(passes),
                MultiAxisStrategy::MultiAxisContour { .. } | MultiAxisStrategy::Flow { .. } | MultiAxisStrategy::Locked(_) => None,
            };
        }
    };
    strategy_passes(strategy)
}

fn passes_mut(kind: &mut OperationKind) -> Option<&mut Passes> {
    let strategy = match kind {
        OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => s,
        OperationKind::MultiAxis(m) => {
            return match m {
                MultiAxisStrategy::Swarf { passes, .. } => Some(passes),
                MultiAxisStrategy::MultiAxisContour { .. } | MultiAxisStrategy::Flow { .. } | MultiAxisStrategy::Locked(_) => None,
            };
        }
    };
    strategy_passes_mut(strategy)
}

macro_rules! passes_arms {
    ($s:expr) => {
        match $s {
            Strategy::Face { passes }
            | Strategy::Contour2d { passes, .. }
            | Strategy::Pocket2d { passes, .. }
            | Strategy::Adaptive2d { passes, .. }
            | Strategy::Slot { passes, .. }
            | Strategy::Bore { passes, .. }
            | Strategy::Trace { passes, .. }
            | Strategy::Adaptive3d { passes, .. }
            | Strategy::Scribe { passes, .. }
            | Strategy::DovetailFlanks { passes, .. }
            | Strategy::Parallel3d { passes, .. }
            | Strategy::Scallop3d { passes, .. }
            | Strategy::Pencil3d { passes, .. }
            | Strategy::Contour3d { passes, .. }
            | Strategy::SteepShallow3d { passes, .. } => Some(passes),
            // No `Passes` of their own: their lengths are not kept as formulas yet.
            Strategy::Chamfer2d { .. }
            | Strategy::Drill { .. }
            | Strategy::ThreadMill { .. }
            | Strategy::Engrave(_)
            | Strategy::Probe(_)
            | Strategy::Locked(_)
            | Strategy::ManualNc(_) => None,
        }
    };
}

fn strategy_passes(s: &Strategy) -> Option<&Passes> {
    passes_arms!(s)
}

fn strategy_passes_mut(s: &mut Strategy) -> Option<&mut Passes> {
    passes_arms!(s)
}

fn height_ref<'a>(p: &'a Passes, field: &str) -> Option<&'a HeightRef> {
    let h = p.height_refs.as_deref()?;
    match field {
        "passes.height_refs.top.offset" => Some(&h.top),
        "passes.height_refs.bottom.offset" => Some(&h.bottom),
        "passes.height_refs.clearance.offset" => Some(&h.clearance),
        "passes.height_refs.retract.offset" => Some(&h.retract),
        _ => None,
    }
}

/// The boxes of this operation that may hold a formula now: the passes' lengths when its
/// strategy has passes, and each height's offset when that height is measured from a reference
/// (not [`HeightFrom::Absolute`]).
#[must_use]
pub fn formula_fields(kind: &OperationKind) -> Vec<&'static str> {
    let Some(p) = passes_of(kind) else {
        return Vec::new();
    };
    let mut out = PASSES_FIELDS.to_vec();
    for f in FORMULA_FIELDS.iter().skip(PASSES_FIELDS.len()) {
        if height_ref(p, f).is_some_and(|r| r.from != HeightFrom::Absolute) {
            out.push(f);
        }
    }
    out
}

impl Formula {
    /// Checks the text and that `field` is a box of `kind` that may hold a formula now.
    ///
    /// # Errors
    /// A name not in [`FORMULA_FIELDS`] (named), a box this operation doesn't have or that is an
    /// absolute height, empty or too-long text, or a control character.
    pub fn check(&self, kind: &OperationKind) -> Result<(), String> {
        let Some(known) = FORMULA_FIELDS.iter().find(|f| **f == self.field) else {
            return Err(format!("a formula can't be kept for {:?}: no box has that name", short(&self.field)));
        };
        if !formula_fields(kind).contains(known) {
            return Err(if known.starts_with("passes.height_refs") {
                format!("`{known}` holds a formula only when that height is measured from a reference, not typed as an absolute height")
            } else {
                format!("this operation has no `{known}` box for a formula")
            });
        }
        if self.text.trim().is_empty() {
            return Err(format!("the formula for `{known}` is empty"));
        }
        if self.text.chars().count() > FORMULA_TEXT_MAX {
            return Err(format!("the formula for `{known}` must be at most {FORMULA_TEXT_MAX} characters"));
        }
        if self.text.chars().any(char::is_control) {
            return Err(format!("the formula for `{known}` can't hold control characters"));
        }
        Ok(())
    }
}

/// A hostile name, cut short for a refusal.
fn short(s: &str) -> String {
    s.chars().take(40).collect()
}

/// Checks an operation's formulas: at most [`MAX_FORMULAS`], each [`Formula::check`]ed, one per
/// box.
///
/// # Errors
/// The first thing wrong, in words.
pub fn check_formulas(op: &Operation) -> Result<(), String> {
    if op.formulas.len() > MAX_FORMULAS {
        return Err(format!("an operation holds at most {MAX_FORMULAS} formulas"));
    }
    for (i, f) in op.formulas.iter().enumerate() {
        f.check(&op.kind)?;
        if op.formulas[..i].iter().any(|g| g.field == f.field) {
            return Err(format!("`{}` has two formulas", f.field));
        }
    }
    Ok(())
}

/// Drops the formulas whose box this operation no longer has (its strategy was switched, a
/// height was made absolute, a name an older or newer build wrote), keeping the numbers. Returns
/// the names dropped, for a finding; empty when nothing was dropped. Text faults are left for
/// [`check_formulas`] to refuse.
pub fn drop_stale_formulas(op: &mut Operation) -> Vec<String> {
    let fields = formula_fields(&op.kind);
    let mut dropped = Vec::new();
    op.formulas.retain(|f| {
        let keep = fields.iter().any(|k| *k == f.field);
        if !keep {
            dropped.push(short(&f.field));
        }
        keep
    });
    dropped
}

/// Cleans an operation's formulas as read from a design file, which may be hand-edited, hostile
/// or from a newer build: drops each formula that [`Formula::check`] refuses (an unknown or
/// stale box, bad text), a second one for the same box, and any past [`MAX_FORMULAS`]. The
/// numbers stay. Returns each dropped box's name (cut short) and why, for the caller to name.
pub fn tidy_loaded_formulas(op: &mut Operation) -> Vec<(String, String)> {
    let mut kept: Vec<Formula> = Vec::new();
    let mut dropped = Vec::new();
    for f in std::mem::take(&mut op.formulas) {
        let why = if kept.len() >= MAX_FORMULAS {
            Some(format!("more than {MAX_FORMULAS} formulas"))
        } else if kept.iter().any(|k| k.field == f.field) {
            Some("a second formula for the same box".to_string())
        } else {
            f.check(&op.kind).err()
        };
        match why {
            Some(why) => dropped.push((short(&f.field), why)),
            None => kept.push(f),
        }
    }
    op.formulas = kept;
    dropped
}

/// The number now in a box, mm (`None` for an unset optional box or one this operation doesn't
/// have).
#[must_use]
pub fn formula_value(kind: &OperationKind, field: &str) -> Option<f64> {
    let p = passes_of(kind)?;
    match field {
        "passes.stepdown" => Some(p.stepdown),
        "passes.stepover" => Some(p.stepover),
        "passes.radial_stock_to_leave" => Some(p.radial_stock_to_leave),
        "passes.axial_stock_to_leave" => Some(p.axial_stock_to_leave),
        "passes.feed_height" => p.feed_height,
        "passes.lead_radius" => Some(p.lead_radius),
        "passes.helix_diameter" => p.helix_diameter,
        _ => height_ref(p, field).filter(|r| r.from != HeightFrom::Absolute).map(|r| r.offset),
    }
}

/// Puts a worked-out number (mm) into a box. The caller then runs the operation's own checks,
/// and keeps the old operation when they refuse.
///
/// # Errors
/// A box this operation doesn't have, or a number that isn't finite.
pub fn set_formula_value(kind: &mut OperationKind, field: &str, mm: f64) -> Result<(), String> {
    if !mm.is_finite() {
        return Err(format!("the formula for `{}` doesn't give a number", short(field)));
    }
    let no_box = || format!("this operation has no `{}` box for a formula", short(field));
    let p = passes_mut(kind).ok_or_else(no_box)?;
    let slot = match field {
        "passes.stepdown" => &mut p.stepdown,
        "passes.stepover" => &mut p.stepover,
        "passes.radial_stock_to_leave" => &mut p.radial_stock_to_leave,
        "passes.axial_stock_to_leave" => &mut p.axial_stock_to_leave,
        "passes.feed_height" => p.feed_height.insert(mm),
        "passes.lead_radius" => &mut p.lead_radius,
        "passes.helix_diameter" => p.helix_diameter.insert(mm),
        _ => {
            let h = p.height_refs.as_deref_mut().ok_or_else(no_box)?;
            let r = match field {
                "passes.height_refs.top.offset" => &mut h.top,
                "passes.height_refs.bottom.offset" => &mut h.bottom,
                "passes.height_refs.clearance.offset" => &mut h.clearance,
                "passes.height_refs.retract.offset" => &mut h.retract,
                _ => return Err(no_box()),
            };
            if r.from == HeightFrom::Absolute {
                return Err(no_box());
            }
            &mut r.offset
        }
    };
    *slot = mm;
    Ok(())
}
