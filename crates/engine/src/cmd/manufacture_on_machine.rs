//! Where a setup's fixtures stand on the machine (George, 2026-12-22: "i would like to be able to
//! select where it a fixture is on the machine"): the bottom fixture's place on the table gives the
//! work offset's place ([`model::OffsetFrom::Fixture`]), worked out again whenever the setup changes.

use solidcraft_doc::manufacture::model;

use super::manufacture::{from_wcs, stock_box};
use crate::params::bad;
use crate::{Result, Session};

/// Works `setup.offset_place` out again when it comes from a fixture. `was` is the place before the
/// call: turning the setup drops a typed place, but the fixture still stands where it did. A
/// fixture taken out of the setup takes the place with it.
///
/// # Errors
/// The fixtures can't be placed, or the place is past [`model::OFFSET_PLACE_MAX`].
pub(super) fn settle(cmd: &str, s: &Session, setup: &mut model::Setup, was: Option<&model::OffsetPlace>) -> Result<()> {
    let from = |p: Option<&model::OffsetPlace>| match p.map(|p| &p.from) {
        Some(model::OffsetFrom::Fixture { use_id, mount }) => Some((use_id.clone(), *mount)),
        _ => None,
    };
    let kept = if setup.offset_place.is_none() { from(was) } else { from(setup.offset_place.as_ref()) };
    let Some((use_id, mount)) = kept else { return Ok(()) };
    setup.offset_place = None;
    if !setup.workholding.iter().any(|u| u.use_id() == use_id) {
        return Ok(());
    }
    let around = match &setup.stock {
        model::Stock::Body { .. } | model::Stock::FromSetup { .. } => Some(stock_box(cmd, s, &setup.wcs, &setup.stock, 0)?),
        _ => None,
    };
    let placed = solidcraft_cam_fixture::place(&setup.workholding, &setup.stock, around).map_err(|e| bad(cmd, format!("`workholding`: {}", e.0)))?;
    let Some(at) = solidcraft_cam_fixture::offset_on_machine(&setup.workholding, &placed, &use_id, mount) else { return Ok(()) };
    let place = model::OffsetPlace { at, from: model::OffsetFrom::Fixture { use_id, mount } };
    if let Some(why) = place.problem() {
        return Err(bad(cmd, format!("`offset_place`: {why}")));
    }
    setup.offset_place = Some(place);
    Ok(())
}

/// The table of machine `id`: the program's machine, or the shop's of that id where a program made
/// before machines had tables says nothing. A table with bad numbers in it is not known.
#[must_use]
pub fn table(m: &solidcraft_doc::manufacture::Manufacture, id: &str) -> Option<model::TableTop> {
    let of = |all: &[model::Machine]| all.iter().find(|m| m.id == id).and_then(|m| m.table.clone()).filter(|t| t.problem().is_none());
    of(&m.machines).or_else(|| of(&super::manufacture_machines::shop_machines()))
}

/// The fixture that stands on the table under the stock: the one at the bottom of what holds it,
/// else the first that stands on nothing.
#[must_use]
pub fn on_the_table(workholding: &[model::FixtureUse]) -> Option<&model::FixtureUse> {
    let held = model::holding_use(workholding).and_then(|u| solidcraft_cam_fixture::bottom_of(workholding, u.use_id()));
    held.or_else(|| workholding.iter().find(|u| u.config.on.is_none()))
}

/// The table's edge in the design, to draw round the fixtures: a closed line, `None` while the
/// setup does not say where it is on the machine.
#[must_use]
pub fn table_edge(setup: &model::Setup, table: &model::TableTop) -> Option<Vec<[f64; 3]>> {
    let zero = setup.offset_place.as_ref()?.at;
    let middle: [f64; 3] = std::array::from_fn(|k| table.middle[k] - zero[k]);
    let half = [table.size[0] / 2.0, table.size[1] / 2.0];
    let corners: Vec<[f64; 2]> = if table.round {
        use solidcraft_math::prelude::*;
        (0..TABLE_SIDES)
            .map(|k| std::f64::consts::TAU * f64::from(k) / f64::from(TABLE_SIDES))
            .map(|a| [half[0] * a.det_cos(), half[1] * a.det_sin()])
            .collect()
    } else {
        vec![[-half[0], -half[1]], [half[0], -half[1]], half, [-half[0], half[1]]]
    };
    let mut edge: Vec<[f64; 3]> = corners.iter().map(|c| from_wcs(&setup.wcs, [middle[0] + c[0], middle[1] + c[1], middle[2]])).collect();
    edge.extend(edge.first().copied());
    Some(edge)
}

/// How many straight pieces a round table's edge is drawn in.
const TABLE_SIDES: u32 = 72;

#[cfg(test)]
#[path = "manufacture_on_machine_tests.rs"]
mod tests;
