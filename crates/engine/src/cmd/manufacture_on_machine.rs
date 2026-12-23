//! Where a setup's fixtures stand on the machine (George, 2026-12-22: "i would like to be able to
//! select where it a fixture is on the machine"): the bottom fixture's place on the table gives the
//! work offset's place ([`model::OffsetFrom::Fixture`]), worked out again whenever the setup changes.

use solidcraft_doc::manufacture::model;

use super::manufacture::stock_box;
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

#[cfg(test)]
#[path = "manufacture_on_machine_tests.rs"]
mod tests;
