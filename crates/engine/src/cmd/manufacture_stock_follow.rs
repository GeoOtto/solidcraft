//! Stock given as an amount added to the part ([`Setup::stock_rule`]) stays that amount when the
//! part changes (Bill's find of 2026-12-23: a part went from 12 to 15 in long and its saved stock
//! stayed 12; George wants values driven by the part and stock as much as possible). Stock with
//! typed sizes stays as typed, and is said when the part sticks out of it.

use solidcraft_doc::manufacture as mfg;
use solidcraft_doc::manufacture::model::{Setup, SetupFinding, Stock, Vec3};

use super::manufacture::{manufacture, part_bounds};
use crate::params::bad;
use crate::{Result, Session};

/// Sizes and places nearer than this are the same stock (mm): a part edited away from its ends
/// measures the same to the last digits only, and a stock changed by those would put every
/// toolpath out of date.
const SAME: f64 = 1e-6;

/// How far the part may reach past the stock before it is said (mm): less is a typed size's own
/// rounding, half a thousandth of an inch, as the setup form has it.
const PAST: f64 = 0.0127;

/// The stock `setup`'s rule makes around its part as it is now; `None` when that is the stock it
/// has. A tube keeps its bore and a dovetail blank its tenon.
pub(super) fn refitted(cmd: &str, s: &Session, setup: &Setup) -> Result<Option<Stock>> {
    let rule = setup.stock_rule.ok_or_else(|| bad(cmd, "this setup's stock has fixed sizes: there is nothing to size again"))?;
    let (inner, tenon) = match setup.stock {
        Stock::Tube { inner_radius, .. } => (Some(inner_radius), None),
        Stock::Box { tenon, .. } => (None, tenon),
        _ => (None, None),
    };
    let made = |e: String| bad(cmd, format!("the part bodies make no stock: {e}"));
    let stock = rule.stock_around(part_bounds(cmd, s, &setup.wcs, &setup.part_bodies)?, inner, tenon).map_err(made)?;
    mfg::check_stock(&stock).map_err(made)?;
    if same(&stock, &setup.stock) {
        return Ok(None);
    }
    // The setup's fixtures must still hold the new stock.
    mfg::check_workholding(&setup.workholding, &stock).map_err(|e| bad(cmd, e))?;
    Ok(Some(stock))
}

/// `setup` holding `stock`: the fixtures hold it elsewhere, so zero is elsewhere on the machine.
pub(super) fn holding(s: &Session, setup: &Setup, stock: Stock) -> Setup {
    let mut fitted = Setup { stock, ..setup.clone() };
    super::manufacture_on_machine::settle(s, &mut fitted, None);
    fitted
}

/// After a change to the design, sizes every setup's stock that follows the part again, in the
/// change's own undo step. Never refuses the change: a stock that can't be made, or that the
/// setup's fixtures can't hold, stays as it was, and what the part does past it is said
/// ([`part_past_stock`]). Nothing follows while the history is rolled back, as it is under an open
/// sketch: the part is then only what the features before the marker make. Whether the design
/// changed.
pub(crate) fn follow_part(s: &mut Session) -> bool {
    if s.doc.marker.is_some() || s.active_sketch.is_some() {
        return false;
    }
    let setups = &s.doc.manufacture.setups;
    let fitted: Vec<(usize, Setup)> = (setups.iter().enumerate().filter(|(_, x)| x.stock_rule.is_some()))
        .filter_map(|(i, x)| refitted("cam.setup.refit_stock", s, x).ok().flatten().map(|stock| (i, holding(s, x, stock))))
        .collect();
    if fitted.is_empty() {
        return false;
    }
    let m = manufacture(s);
    for (i, setup) in fitted {
        if let Some(x) = m.setups.get_mut(i) {
            *x = setup;
        }
    }
    true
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

/// How far the part reaches past `setup`'s box or round stock, worked out from the design as it is
/// now; `None` when it is inside, and where it can't be measured (the setup's bodies say that
/// themselves). Round stock is held against the part's reach from the stock's middle along X and
/// Y, which a round part never passes by mistake.
pub(crate) fn part_past_stock(s: &Session, setup: &Setup) -> Option<SetupFinding> {
    let (lo, hi) = match &setup.stock {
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
