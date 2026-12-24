//! What holds a setup's stock, for an operation: the jaw tops, the sides the jaws press on and
//! the open ones (`cam-fixture`'s [`StockHolding`]), with the jaws' real tops from their models.
//!
//! For choosing values only. What a toolpath keeps off, and any clearance height, comes from
//! [`super::manufacture_fixture_keepout::fixture_keepout`]. A toolpath that reads this must have
//! `fixture_keepout_key` in its key: everything read here is in it.

use std::path::Path;

use solidcraft_cam_fixture::holding::{HoldNote, StockHolding, stock_holding as holding_of};
use solidcraft_cam_fixture::{StockBox, place, stock_bounds};
use solidcraft_doc::manufacture::model::{FixtureUse, PartRole, Setup, Stock};
use solidcraft_math::{Rigid3, Vec3};

use super::manufacture::{part_bounds, stock_box};
use super::manufacture_fixture_keepout::{SAME_FRAME, box_of};
use super::manufacture_fixture_solids::{FixtureSolids, solids_where};
use crate::Session;

/// What holds the stock of `setup`, in the frame `wcs_to_frame` leads to. The arguments are
/// [`super::manufacture_fixture_keepout::fixture_keepout`]'s. Only the models of the fixtures
/// that hold the stock are read.
pub fn stock_holding(
    setup: &Setup,
    folder: Option<&Path>,
    stock_box: Option<StockBox>,
    wcs_to_frame: &[[f64; 4]; 4],
    cancel: &dyn Fn() -> bool,
) -> StockHolding {
    let placement = match place(&setup.workholding, &setup.stock, stock_box) {
        Ok(p) => p,
        Err(e) => return StockHolding { none: Some(HoldNote::NotPlaced(e.to_string())), ..StockHolding::default() },
    };
    let mut out = holding_of(&setup.workholding, &setup.stock, stock_box, &placement);
    // The design's own fixture bodies hold something: not "nothing modelled".
    if out.none == Some(HoldNote::NothingModelled) && !setup.fixture_bodies.is_empty() {
        out.none = Some(HoldNote::NoJaws);
    }
    if out.holds.is_empty() {
        return out;
    }
    let held: Vec<String> = out.holds.iter().map(|h| h.fixture.clone()).collect();
    let wanted = |u: &FixtureUse| held.iter().any(|h| h == u.use_id());
    let solids = solids_where(&setup.workholding, &setup.stock, folder, stock_box, cancel, false, &wanted);
    for id in &held {
        let top = match (&solids, setup.workholding.iter().find(|u| u.use_id() == id)) {
            (Ok(solids), Some(u)) => jaw_top(solids, u),
            (Err(why), _) => Err(why.clone()),
            (Ok(_), None) => Err("it is not in the workholding".into()),
        };
        out.measured(id, top);
    }
    out.compare_tops();
    let v = |c: [f64; 4]| Vec3::new(c[0], c[1], c[2]);
    let [x, y, z, shift] = *wcs_to_frame;
    out.in_frame(&Rigid3 { x: v(x), y: v(y), z: v(z), shift: v(shift) })
}

/// `setup` with how high its jaws and stock stand said in its findings, for Post and the sheet: by
/// the library's jaw heights, as the setup form warns while it is made.
pub(crate) fn with_heights(s: &Session, mut setup: Setup) -> Setup {
    if setup.workholding.is_empty() {
        return setup;
    }
    let boxed = match &setup.stock {
        Stock::Body { .. } | Stock::FromSetup { .. } => stock_box("cam.setup.placement", s, &setup.wcs, &setup.stock, 0).ok(),
        _ => None,
    };
    let (Ok(placed), Ok((_, top))) = (place(&setup.workholding, &setup.stock, boxed), stock_bounds(&setup.stock, boxed)) else { return setup };
    let part = part_bounds("cam.setup.placement", s, &setup.wcs, &setup.part_bodies).ok().map(|(_, max)| max[2]);
    let held = holding_of(&setup.workholding, &setup.stock, boxed, &placed);
    setup.findings.extend(held.height_findings(&setup.workholding, top[2], part));
    setup
}

/// The highest point of `u`'s jaws in the setup's WCS, from their models: the bodies the library
/// names as its jaws and the fitted jaw set's.
fn jaw_top(solids: &FixtureSolids, u: &FixtureUse) -> Result<f64, String> {
    let id = u.use_id();
    if let Some(missed) = solids.unchecked.iter().find(|m| m.fixture == id) {
        return Err(missed.reason.clone());
    }
    let set = solids.fitted.iter().find(|(f, _)| f == id).and_then(|(_, name)| u.def.jaw_sets.iter().find(|s| &s.name == name));
    let jaws = |body: &String| {
        let own = u.def.parts.iter().any(|p| matches!(p.role, PartRole::FixedJaw | PartRole::MovingJaw) && p.bodies.contains(body));
        own || set.is_some_and(|s| s.fixed_bodies.contains(body) || s.moving_bodies.contains(body))
    };
    let mut top: Option<f64> = None;
    for s in solids.solids.iter().filter(|s| s.fixture == id && jaws(&s.body)) {
        let (_, max) = box_of(&s.solid, &SAME_FRAME).map_err(|e| format!("its body {:?} can't be measured: {e}", s.body))?;
        top = Some(top.map_or(max[2], |t| t.max(max[2])));
    }
    top.ok_or_else(|| "the library doesn't say which of its bodies are the jaws".into())
}

#[cfg(test)]
#[path = "manufacture_stock_holding_tests.rs"]
mod tests;
