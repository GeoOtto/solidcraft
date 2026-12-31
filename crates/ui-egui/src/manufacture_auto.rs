//! The boxes of a toolpath's form that work their number out themselves: which follow now, what is
//! saved of that ([`Operation::auto`]). A typed one follows again when its default is put back.

use solidcraft_engine::doc::manufacture::model::{Operation, auto};

use crate::manufacture_my_defaults::Field;
use crate::manufacture_operation_form::{OperationForm, StrategyChoice as S};
use crate::manufacture_shop_feeds::ShopField;

/// Whether a box works its number out itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Auto {
    /// It does now.
    Follows,
    /// Its number was typed, or is a person's own default; it can be worked out again.
    CanFollow,
    /// Nothing sets it but a person.
    Plain,
}

/// The fields that can follow, each with the name its number is saved under; a height says so
/// beside itself.
const FOLLOW: [(Field, Option<&str>); 11] = [
    (Field::WallStock, Some("radial_stock")),
    (Field::FloorStock, Some("axial_stock")),
    (Field::Stepdown, Some("stepdown")),
    (Field::Stepover, Some("stepover")),
    (Field::OptimalLoad, Some("optimal_load")),
    (Field::RoughPasses, Some(auto::ROUGH_PASSES)),
    (Field::BelowLine, Some("axial_offset")),
    (Field::BorePitch, Some("pitch")),
    (Field::LeadRadius, Some("lead_radius")),
    (Field::Clearance, None),
    (Field::Retract, None),
];

/// A drill's and a bore's Break through are two boxes; the form's rows name the drill's alone.
const BREAK_THROUGH: &str = "break_through";

/// The box of `field` with what the form last put in it; `None` where nothing works it out.
fn slot(form: &mut OperationForm, field: Field) -> Option<(&String, &mut Option<String>)> {
    if !field.applies(form.strategy) || form.kept_kind.is_some() {
        return None;
    }
    let table = |of: ShopField| ShopField::ALL.iter().position(|f| *f == of);
    let filled = &mut form.filled;
    Some(match field {
        Field::WallStock => (&form.radial_stock, &mut filled.radial_stock),
        Field::FloorStock => (&form.axial_stock, &mut filled.axial_stock),
        Field::Stepdown if form.strategy == S::Contour => (&form.stepdown, &mut filled.stepdown),
        Field::Stepdown => (&form.stepdown, form.shop_filled.get_mut(table(ShopField::Stepdown)?)?),
        Field::Stepover => (&form.stepover, form.shop_filled.get_mut(table(ShopField::Stepover)?)?),
        Field::OptimalLoad => (&form.optimal_load, form.shop_filled.get_mut(table(ShopField::Stepover)?)?),
        Field::RoughPasses => (&form.rough_passes, &mut filled.rough_passes),
        Field::BelowLine if form.strategy == S::Trace => (&form.axial_offset, &mut filled.axial_offset),
        Field::BorePitch => (&form.bore_pitch, &mut filled.bore_pitch),
        Field::BreakThrough if form.by_hole => (&form.break_through, &mut filled.break_through),
        Field::LeadRadius => (&form.lead_radius, &mut filled.lead_radius),
        Field::Clearance => (&form.clearance, &mut filled.clearance),
        Field::Retract => (&form.retract, &mut filled.retract),
        _ => return None,
    })
}

/// How the box of `field` stands.
pub(crate) fn state(form: &mut OperationForm, field: Field) -> Auto {
    match slot(form, field) {
        Some((text, last)) if last.as_ref() == Some(text) => Auto::Follows,
        Some(_) => Auto::CanFollow,
        None => Auto::Plain,
    }
}

/// What the box of `field` goes by, for its hover; `None` where it holds a typed number.
pub(crate) fn goes_by(form: &mut OperationForm, field: Field) -> Option<&'static str> {
    if state(form, field) != Auto::Follows {
        return None;
    }
    Some(match field {
        Field::Clearance | Field::Retract | Field::RoughPasses => tr!("ui.cam_op_auto_stock"),
        Field::BreakThrough | Field::BelowLine => tr!("ui.cam_op_auto_picks"),
        Field::Stepdown if form.strategy == S::Contour => tr!("ui.cam_op_auto_depth"),
        _ => tr!("ui.cam_op_auto_tool"),
    })
}

/// The names of the numbers nobody typed, as a Save sends them.
pub(crate) fn names(form: &OperationForm) -> Vec<&'static str> {
    let mut form = form.clone();
    let all = FOLLOW.iter().filter_map(|(field, name)| Some((*field, (*name)?)));
    let mut names: Vec<&str> = all.filter(|(field, _)| state(&mut form, *field) == Auto::Follows).map(|(_, name)| name).collect();
    let past = match form.strategy {
        S::Drill => state(&mut form, Field::BreakThrough) == Auto::Follows,
        S::Bore => form.filled.bore_through.as_ref() == Some(&form.bore_through),
        _ => false,
    };
    if past && form.kept_kind.is_none() {
        names.push(BREAK_THROUGH);
    }
    names
}

/// The boxes of an opened toolpath whose numbers nobody typed follow again. A box that holds math
/// shows the math: it goes by that.
pub(crate) fn show(form: &mut OperationForm, op: &Operation) {
    let all = op.auto.iter().map(String::as_str);
    let ours: Vec<&str> = all.filter(|name| !op.formulas.iter().any(|f| f.field == *name)).collect();
    still_follow(form, &ours);
}

/// The boxes of the numbers `ours` hold what the form put there, whatever that is now.
pub(crate) fn still_follow(form: &mut OperationForm, ours: &[&str]) {
    let follows = |name: &str| ours.contains(&name);
    for (field, name) in FOLLOW {
        if name.is_some_and(follows)
            && let Some((text, last)) = slot(form, field)
        {
            *last = Some(text.clone());
        }
    }
    if follows(BREAK_THROUGH) {
        match form.strategy {
            S::Bore => form.filled.bore_through = Some(form.bore_through.clone()),
            S::Drill if form.by_hole => form.filled.break_through = Some(form.break_through.clone()),
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "manufacture_auto_tests.rs"]
mod tests;
