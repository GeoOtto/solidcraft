//! Stock given as an amount added to the part ([`Setup::stock_rule`]) stays that amount when the
//! part changes (Bill's find of 2026-12-23: a part went from 12 to 15 in long and its saved stock
//! stayed 12; George wants values driven by the part and stock as much as possible). Stock with
//! typed sizes stays as typed, and is said when the part sticks out of it.

use std::sync::Arc;

use solidcraft_doc::manufacture as mfg;
use solidcraft_doc::manufacture::model::{Setup, SetupFinding, Stock, Vec3};
use solidcraft_doc::{Document, ModelState};

use super::manufacture::{manufacture, part_bounds, part_bounds_in};
use super::manufacture_same_part::same_part;
use super::manufacture_zero::{ZeroCheck, check_setup_in_window};
use crate::params::bad;
use crate::{Result, Session};

/// Sizes and places nearer than this are the same stock (mm): a part edited away from its ends
/// measures the same to the last digits only, and a stock changed by those would put every
/// toolpath out of date.
const SAME: f64 = 1e-6;

/// How far the part may reach past the stock before it is said (mm): less is a typed size's own
/// rounding, half a thousandth of an inch, as the setup form has it.
const PAST: f64 = 0.0127;

/// The stock `setup`'s rule makes around its part as `st` has it. A tube keeps its bore and a
/// dovetail blank its tenon.
fn wanted(cmd: &str, st: &ModelState, setup: &Setup) -> Result<Stock> {
    let rule = setup.stock_rule.ok_or_else(|| bad(cmd, "this setup's stock has fixed sizes: there is nothing to size again"))?;
    let (inner, tenon) = match *setup.typed_stock() {
        Stock::Tube { inner_radius, .. } => (Some(inner_radius), None),
        Stock::Box { tenon, .. } => (None, tenon),
        _ => (None, None),
    };
    let made = |e: String| bad(cmd, format!("the part bodies make no stock: {e}"));
    let stock = rule.stock_around(part_bounds_in(cmd, st, &setup.wcs, &setup.part_bodies)?, inner, tenon).map_err(made)?;
    mfg::check_stock(&stock).map_err(made)?;
    Ok(stock)
}

/// `setup` with the stock its rule makes around its part as `st` has it, its fixtures and heights
/// gone along; `None` when it has that stock already. `before` is the design before the change that
/// made the stock wrong, where that is known.
pub(super) fn refitted(cmd: &str, s: &Session, st: &ModelState, before: Option<&ModelState>, setup: &Setup) -> Result<Option<Setup>> {
    let stock = wanted(cmd, st, setup)?;
    if same(&stock, setup.typed_stock()) {
        return Ok(None);
    }
    // Under a stock changed in Design only the typed size goes along: nothing holds that.
    let mut fitted = setup.clone();
    *fitted.typed_stock_mut() = stock;
    // The setup's fixtures must still hold the new stock.
    mfg::check_workholding(&fitted.workholding, &fitted.stock).map_err(|e| bad(cmd, e))?;
    // The fixtures hold it elsewhere, so zero is elsewhere on the machine.
    super::manufacture_on_machine::settle(s, &mut fitted, None);
    let left = super::manufacture_heights::follow_stock(st, before, setup, &mut fitted);
    fitted.note_not_followed(left, "the stock was sized again and is now over a height they were given".into());
    Ok(Some(fitted))
}

/// Whether any setup's stock follows the part, or a component of the design a person may change.
pub(crate) fn any_follows(doc: &Document) -> bool {
    doc.manufacture.setups.iter().any(|x| x.stock_rule.is_some() || x.stock_piece.is_some())
}

/// Whether the part is now what the whole design makes: not while the history is rolled back, as it
/// is under an open sketch, and not while a drag or a sketch still waits to be evaluated.
fn whole(s: &Session) -> bool {
    s.doc.marker.is_none() && s.active_sketch.is_none() && !s.live_drag && !s.sketch_finish_pending && !s.model.is_stale()
}

/// The part as it is, where stock follows it and the design is wholly built: what a change is held
/// against once it is made.
pub(crate) fn part_to_follow(s: &Session) -> Option<Arc<ModelState>> {
    (any_follows(&s.doc) && whole(s)).then(|| s.world_state().ok()).flatten()
}

/// A feature of the design that failed: the part may lack what it made.
fn failed(s: &Session) -> Option<&str> {
    s.model.results.iter().find(|r| r.error.is_some()).map(|r| r.name.as_str())
}

/// After a change to the design, sizes every setup's stock that follows the part again, in the
/// change's own undo step, where the change altered the size of a body of the setup (against
/// `before`, the design as it was; every setup where that is not known). Never refuses the change:
/// a stock that can't be made or that the fixtures can't hold stays as it was, as does every stock
/// while the history is rolled back or a feature has failed, and that is said ([`stock_finding`]).
/// Then each setup whose own stock, or its op's version's for another machine, was changed in Design
/// takes it as it is there
/// ([`super::manufacture_stock_piece::follow`]). Whether the design changed.
pub(crate) fn follow_part(s: &mut Session, before: Option<&ModelState>) -> bool {
    const CMD: &str = "cam.setup.refit_stock";
    if !any_follows(&s.doc) || !whole(s) {
        return false;
    }
    let Ok(now) = s.world_state() else { return false };
    let untouched = |x: &Setup| {
        before.is_some_and(|was| {
            x.part_bodies.iter().all(|name| match (was.body(name), now.body(name)) {
                (Some(a), Some(b)) => same_part(&a.body, &b.body),
                _ => false,
            })
        })
    };
    let mut fitted = Vec::new();
    // A feature that failed leaves the part as it isn't, but says nothing of a stock's own shape.
    let sized = failed(s).is_none();
    for (i, x) in s.doc.manufacture.setups.iter().enumerate().filter(|(_, x)| sized && x.stock_rule.is_some()) {
        if untouched(x) {
            continue;
        }
        let Ok(Some(mut next)) = refitted(CMD, s, &now, before, x) else { continue };
        let had = before.and_then(|was| wanted(CMD, was, x).ok());
        // Built again, but the part is the size it was: a change of units builds everything again.
        if had.as_ref().is_some_and(|had| same(had, next.typed_stock())) {
            continue;
        }
        // Behind before this change: an older design, whose stock nobody saw move. Where the part
        // was not known before it, nobody can tell, so it is said too.
        if x.stock_typed.is_none() && had.is_none_or(|had| !same(&had, &x.stock)) {
            next.findings.retain(|f| !matches!(f, SetupFinding::StockCaughtUp { .. }));
            next.findings.push(SetupFinding::StockCaughtUp { from: sizes(&x.stock), to: sizes(&next.stock) });
        }
        fitted.push((i, next));
    }
    let mut followed = Vec::new();
    for (i, x) in s.doc.manufacture.setups.iter().enumerate().filter(|(_, x)| x.stock_piece.is_some() || x.stock_typed.is_some()) {
        let k = fitted.iter().position(|(j, _)| *j == i);
        let as_fitted = k.and_then(|k| fitted.get(k)).map_or(x, |(_, f)| f);
        followed.extend(super::manufacture_stock_piece::follow(s, (&now, before), as_fitted).map(|done| (i, done)));
    }
    if fitted.is_empty() && followed.is_empty() {
        return false;
    }
    put(s, &now, fitted, followed);
    true
}

/// Writes the setups whose stock was sized again (`fitted`) or changed in Design (`followed`), each
/// by its place in the list, and takes along what goes by them: the setups that start from what they
/// leave, a held blank's tenon, a zero picked from theirs.
pub(super) fn put(
    s: &mut Session,
    now: &ModelState,
    mut fitted: Vec<(usize, Setup)>,
    followed: Vec<(usize, super::manufacture_stock_piece::Followed)>,
) {
    const CMD: &str = "cam.setup.refit_stock";
    // What the setups after these are held against: the stock as it was and as it is, by its box.
    let mut were = s.doc.manufacture.setups.clone();
    let mut are = fitted.clone();
    let mut zeros = Vec::new();
    for (i, done) in followed {
        let Some(was) = were.get_mut(i) else { continue };
        if done.next.wcs.origin != was.wcs.origin {
            zeros.push(i);
        }
        *was = done.was;
        are.retain(|(j, _)| *j != i);
        are.push((i, done.now));
        fitted.retain(|(j, _)| *j != i);
        fitted.push((i, done.next));
    }
    let later = later_setups(now, &were, &are);
    fitted.extend(later.into_iter().filter(|(i, _)| !are.iter().any(|(j, _)| j == i)).collect::<Vec<_>>());
    let changed: Vec<usize> = fitted.iter().map(|(i, _)| *i).collect();
    let m = manufacture(s);
    for (i, setup) in fitted {
        if let Some(x) = m.setups.get_mut(i) {
            *x = setup;
        }
    }
    for i in changed {
        super::manufacture_next_part::tenons_follow(s, i);
    }
    for i in zeros {
        // One that can't go along stays, and its zero says it is behind the one it was taken from.
        drop(super::manufacture::follow_zero(CMD, s, i));
    }
}

/// The setups whose stock is what one of `fitted` leaves, straight or through others, that its
/// grown stock is over a height of: their rapids nobody typed go up with it, and the toolpaths it
/// still is over are named.
pub(super) fn later_setups(st: &ModelState, setups: &[Setup], fitted: &[(usize, Setup)]) -> Vec<(usize, Setup)> {
    // The setup whose stock was given, that `x`'s stock is left of.
    let first = |mut x: usize| {
        for _ in 0..setups.len() {
            match setups.get(x).map(|x| &x.stock) {
                Some(Stock::FromSetup { setup, .. }) => x = setups.iter().position(|y| y.id == *setup)?,
                _ => return Some(x),
            }
        }
        None
    };
    let mut later = Vec::new();
    for (i, x) in setups.iter().enumerate().filter(|(_, x)| matches!(x.stock, Stock::FromSetup { .. })) {
        let Some((was, (_, now))) = first(i).and_then(|k| Some((setups.get(k)?, fitted.iter().find(|(j, _)| *j == k)?))) else { continue };
        let mut next = x.clone();
        let left = super::manufacture_heights::follow_first_stock(st, was, now, &mut next);
        next.note_not_followed(left, "the stock of the setup before was sized again and is now over a height they were given".into());
        if next != *x {
            later.push((i, next));
        }
    }
    later
}

/// A stock's sizes (mm): length, width and height, or a round one's diameter and length.
fn sizes(stock: &Stock) -> Vec<f64> {
    match stock {
        Stock::Box { min, max, .. } => max.iter().zip(min).map(|(a, b)| a - b).collect(),
        Stock::Cylinder { radius: r, z_min, z_max, .. } | Stock::Tube { outer_radius: r, z_min, z_max, .. } => vec![2.0 * r, z_max - z_min],
        _ => Vec::new(),
    }
}

/// What is wrong between `setup`'s stock and its part in the design as it is now: stock that
/// follows the part and is not the size it asks for, with why, or typed stock the part sticks out
/// of. `None` when they agree, and while the design is not wholly built.
pub(crate) fn stock_finding(s: &Session, setup: &Setup) -> Option<SetupFinding> {
    const CMD: &str = "cam.setup.refit_stock";
    if !whole(s) {
        return None;
    }
    if setup.stock_rule.is_none() {
        return part_past_stock(s, setup);
    }
    // One changed in Design no longer grows with the part, so the part can outgrow it.
    if setup.stock_typed.is_some()
        && let past @ Some(_) = part_past_stock(s, setup)
    {
        return past;
    }
    let st = s.world_state().ok()?;
    let stock = wanted(CMD, &st, setup).ok()?;
    if same(&stock, setup.typed_stock()) {
        return None;
    }
    let why = match (failed(s), mfg::check_workholding(&setup.workholding, &stock)) {
        (Some(feature), _) => format!("{feature} failed"),
        (None, Err(why)) => why,
        (None, Ok(())) => String::new(),
    };
    Some(SetupFinding::StockBehind { has: sizes(setup.typed_stock()), wants: sizes(&stock), why })
}

/// What the Manufacture tree says under `setup`: its stock against its part ([`stock_finding`]) and
/// its zero against what it was picked from. `None` while the design is not wholly built, when
/// neither can be told; the zero alone is `None` while the model of a fixture it is on is read
/// beside the window.
pub fn standing(s: &Session, setup: &Setup) -> Option<(Option<SetupFinding>, Option<ZeroCheck>)> {
    whole(s).then(|| (stock_finding(s, setup), check_setup_in_window(s, setup)))
}

/// Whether two stocks of the same kind have the same sizes in the same place, to [`SAME`].
fn same(a: &Stock, b: &Stock) -> bool {
    let near = |a: f64, b: f64| (a - b).abs() <= SAME;
    let at = |a: &Vec3, b: &Vec3| a.iter().zip(b).all(|(a, b)| near(*a, *b));
    match (a, b) {
        (Stock::Box { min, max, tenon }, Stock::Box { min: min_b, max: max_b, tenon: tenon_b }) => {
            at(min, min_b) && at(max, max_b) && tenon == tenon_b
        }
        (Stock::Cylinder { center, radius, z_min, z_max }, Stock::Cylinder { center: c, radius: r, z_min: lo, z_max: hi }) => {
            at(center, c) && near(*radius, *r) && near(*z_min, *lo) && near(*z_max, *hi)
        }
        (
            Stock::Tube { center, outer_radius, inner_radius, z_min, z_max },
            Stock::Tube { center: c, outer_radius: o, inner_radius: i, z_min: lo, z_max: hi },
        ) => at(center, c) && near(*outer_radius, *o) && near(*inner_radius, *i) && near(*z_min, *lo) && near(*z_max, *hi),
        _ => a == b,
    }
}

/// How far the part reaches past `setup`'s box or round stock, or the shape round one changed in
/// Design, worked out from the design as it is
/// now; `None` when it is inside, and where it can't be measured (the setup's bodies say that
/// themselves). Round stock is held against the part's reach from the stock's middle along X and
/// Y, which a round part never passes by mistake.
fn part_past_stock(s: &Session, setup: &Setup) -> Option<SetupFinding> {
    let changed = setup.stock_typed.as_ref().and_then(|_| {
        let held = super::manufacture::stock_box("cam.setup.update", s, &setup.wcs, &setup.stock, 0).ok()?;
        setup.shape_round_changed(held)
    });
    let (lo, hi) = match changed.as_ref().unwrap_or(&setup.stock) {
        Stock::Box { min, max, .. } => (*min, *max),
        Stock::Cylinder { center: c, radius: r, z_min, z_max } | Stock::Tube { center: c, outer_radius: r, z_min, z_max, .. } => {
            ([c[0] - r, c[1] - r, *z_min], [c[0] + r, c[1] + r, *z_max])
        }
        _ => return None,
    };
    let (min, max) = part_bounds("cam.setup.update", s, &setup.wcs, &setup.part_bodies).ok()?;
    let by = (0..3).flat_map(|k| [lo[k] - min[k], max[k] - hi[k]]).fold(0.0, f64::max);
    (by > PAST).then_some(SetupFinding::PartPastStock { by })
}

#[cfg(test)]
#[path = "manufacture_stock_follow_tests.rs"]
mod tests;
