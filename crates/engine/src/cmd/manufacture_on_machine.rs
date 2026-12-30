//! Where a setup's fixtures stand on the machine (George, 2026-12-22: "i would like to be able to
//! select where it a fixture is on the machine"): the bottom fixture's place on the table gives the
//! work offset's place ([`model::OffsetFrom::Fixture`]), worked out again whenever the setup changes.

use solidcraft_doc::manufacture::model;

use super::manufacture::{from_wcs, held_box};
use crate::{EngineError, Session};

/// Works `setup.offset_place` out again when it comes from a fixture. `before` is the setup before
/// the call, where the call says nothing about the place: turning the setup drops a typed place,
/// but the fixture still stands where it did. A fixture taken out of the setup takes the place
/// with it. A place that can't be worked out is dropped and said
/// ([`model::SetupFinding::OffsetPlaceDropped`]), and the rest of the change stands (Verify Vera);
/// saving the setup again takes that line off.
pub(super) fn settle(s: &Session, setup: &mut model::Setup, before: Option<&model::Setup>) {
    setup.findings.retain(|f| !matches!(f, model::SetupFinding::OffsetPlaceDropped { .. }));
    // A vise joined to the part stands where that is now. What can't be read is said by whoever
    // reads the setup, never stored.
    super::manufacture_stock_joint::refresh(s, setup);
    if setup.offset_place.is_none() {
        let was = before.and_then(|b| b.offset_place.as_ref());
        setup.offset_place = was.filter(|p| matches!(p.from, model::OffsetFrom::Fixture { .. })).cloned();
    }
    let machine = before.map_or_else(|| setup.machine.clone(), |b| b.machine.clone());
    if let Some(why) = work_out(s, setup, machine.as_deref()) {
        setup.findings.push(model::SetupFinding::OffsetPlaceDropped { why });
    }
}

/// `setup` with its work offset's place as the design is now, to check or draw it on the machine,
/// and why the place was dropped, if it was. The stored place is from when the setup was last
/// saved: a body used as stock, or the setup the stock comes from, can have changed since, and the
/// fixture then holds the stock elsewhere.
pub(crate) fn as_it_stands(s: &Session, setup: &model::Setup) -> (model::Setup, Option<String>) {
    let mut now = super::manufacture_stock_joint::follow(s, setup).into_owned();
    // Posting can name another machine than the setup's own.
    let saved = s.doc.manufacture.setup(&setup.id).map_or_else(|| setup.machine.clone(), |x| x.machine.clone());
    let dropped = work_out(s, &mut now, saved.as_deref());
    (now, dropped)
}

/// Works the place out from the fixture's own, which was given on machine `was`. Gives why it was
/// dropped when it can't be; a fixture that is gone takes it without a word. A typed place was
/// read on `was`, and says nothing of another machine (Verify Vera).
fn work_out(s: &Session, setup: &mut model::Setup, was: Option<&str>) -> Option<String> {
    // Worked out again below, with the holding vise's.
    let from_table = |p: &model::OffsetPlace| matches!(p.from, model::OffsetFrom::Fixture { .. });
    for run in &mut setup.run_on {
        run.offset_place = run.offset_place.take().filter(|p| !from_table(p));
    }
    let place = setup.offset_place.take()?;
    let model::OffsetFrom::Fixture { use_id, mount } = place.from.clone() else {
        if was.is_some() && was != setup.machine.as_deref() {
            return Some("it was typed for another machine".into());
        }
        setup.offset_place = Some(place);
        return None;
    };
    if !setup.workholding.iter().any(|u| u.use_id() == use_id) {
        return None;
    }
    let mount = match mount_on(&s.doc.manufacture, was, setup.machine.as_deref(), mount) {
        Ok(m) => m,
        Err(why) => return Some(why),
    };
    let around = match box_around(s, setup) {
        Ok(b) => b,
        Err(EngineError::BadParams { msg, .. }) => return Some(format!("the stock can't be measured: {msg}")),
        Err(e) => return Some(format!("the stock can't be measured: {e}")),
    };
    let placed = match solidcraft_cam_fixture::place_setup(setup, around) {
        Ok(p) => p,
        Err(e) => return Some(e.0),
    };
    if solidcraft_cam_fixture::joint::tilts_table(&setup.workholding, &placed).as_ref() == Some(&use_id) {
        return Some("a joint under the vise leaves the fixture tilted or turned an odd angle".into());
    }
    let Some(at) = solidcraft_cam_fixture::offset_on_machine(&setup.workholding, &placed, &use_id, mount) else {
        return Some("the fixture has no place of its own".into());
    };
    let place = model::OffsetPlace { at, from: model::OffsetFrom::Fixture { use_id, mount } };
    let problem = place.problem();
    if problem.is_none() {
        // Every other vise the setup runs in stands on the same table: its offset is as far off
        // as its copy of the part.
        for run in setup.run_on.iter_mut().filter(|r| r.offset_place.is_none()) {
            let motion = placed.runs.iter().find(|r| r.fixture == run.use_id).map(|r| r.motion.origin);
            run.offset_place = motion.and_then(|d| place.moved(d).ok());
        }
        setup.offset_place = Some(place);
    }
    problem
}

/// The box of a stock that has no size of its own: a body, or what an earlier setup left.
fn box_around(s: &Session, setup: &model::Setup) -> crate::Result<Option<solidcraft_cam_fixture::StockBox>> {
    match &setup.stock {
        model::Stock::Body { .. } | model::Stock::FromSetup { .. } => held_box("cam.setup.update", s, setup).map(Some),
        _ => Ok(None),
    }
}

/// Where the work offset is with what stands on the table (the bottom fixture, else the stock) in
/// the middle of it: to draw a setup that doesn't say where it stands. `None` when that can't be
/// placed.
pub(super) fn in_the_middle(s: &Session, setup: &model::Setup, table: &model::TableTop) -> Option<[f64; 3]> {
    let around = box_around(s, setup).ok()?;
    if let Some(bottom) = on_the_table(&setup.workholding) {
        let placed = solidcraft_cam_fixture::place(&setup.workholding, &setup.stock, around).ok()?;
        return solidcraft_cam_fixture::offset_on_machine(&setup.workholding, &placed, bottom.use_id(), table.middle);
    }
    let (min, max) = solidcraft_cam_fixture::stock_bounds(&setup.stock, around).ok()?;
    let under = [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0, min[2]];
    Some(std::array::from_fn(|k| table.middle[k] - under[k]))
}

/// A fixture's place `mount` on machine `was`, on machine `now`: machine coordinates mean another
/// place there, so it stays as far from the middle of the table.
fn mount_on(
    m: &solidcraft_doc::manufacture::Manufacture,
    was: Option<&str>,
    now: Option<&str>,
    mount: [f64; 3],
) -> std::result::Result<[f64; 3], String> {
    if was == now {
        return Ok(mount);
    }
    let middle = |id: Option<&str>| id.and_then(|id| table(m, id)).map(|t| t.middle);
    match (middle(was), middle(now)) {
        (Some(old), Some(new)) => Ok(std::array::from_fn(|k| mount[k] - old[k] + new[k])),
        _ => Err("the machine was changed, and where the table is on one of the two is not known".into()),
    }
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
    held.or_else(|| workholding.iter().find(|u| u.config.on.is_none() && !u.is_on_part()))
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
