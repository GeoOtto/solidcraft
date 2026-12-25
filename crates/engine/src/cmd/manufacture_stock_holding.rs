//! What holds a setup's stock, for an operation: the jaw tops, the sides the jaws press on and
//! the open ones (`cam-fixture`'s [`StockHolding`]), with the jaws' real tops from their models.
//!
//! For choosing values only. What a toolpath keeps off, and any clearance height, comes from
//! [`super::manufacture_fixture_keepout::fixture_keepout`]. A toolpath that reads this must have
//! `fixture_keepout_key` in its key: everything read here is in it.

use std::path::Path;

use solidcraft_cam_fixture::holding::{HoldNote, StockHolding, stock_holding as holding_of};
use solidcraft_cam_fixture::left_on::{CUT_TO_SIZE, Spot, left, take_off};
use solidcraft_cam_fixture::{StockBox, place, stock_bounds};
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{FixtureUse, PartRole, Setup, SetupFinding, Stock, Wcs, holding_use};
use solidcraft_math::{Rigid3, Vec3, Vec3Geom};

use super::manufacture::{from_wcs, held_box, part_bounds, stock_box, to_wcs};
use super::manufacture_fixture_keepout::{SAME_FRAME, box_of};
use super::manufacture_fixture_solids::{FixtureSolids, solids_where};
use super::manufacture_probe_picks::nearest;
use super::manufacture_toolpath::current_toolpath_in;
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
        Stock::Body { .. } | Stock::FromSetup { .. } => held_box("cam.setup.placement", s, &setup).ok(),
        _ => None,
    };
    let (Ok(placed), Ok(stock)) = (place(&setup.workholding, &setup.stock, boxed), stock_bounds(&setup.stock, boxed)) else { return setup };
    let part = part_bounds("cam.setup.placement", s, &setup.wcs, &setup.part_bodies).ok();
    let held = holding_of(&setup.workholding, &setup.stock, boxed, &placed);
    setup.findings.extend(held.height_findings(&setup.workholding, &stock, part.as_ref()));
    let left = left_where_held(s, &setup, &held);
    setup.findings.extend(left);
    setup
}

/// Places looked at along a held side and up it, and across the bottom.
const ALONG: usize = 8;
const UP: usize = 3;

/// What the earlier setups' toolpaths leave on the sides of the part the vise that holds it is
/// placed on, and on its bottom: the jaws, and a zero taken off the vise, stand where the
/// finished part is, so stock left there puts them off by that much. Nothing where the bar itself
/// ended there.
pub(crate) fn left_where_held(s: &Session, setup: &Setup, held: &StockHolding) -> Vec<SetupFinding> {
    const CMD: &str = "cam.setup.placement";
    let (Stock::FromSetup { .. }, Some(u)) = (&setup.stock, holding_use(&setup.workholding)) else { return Vec::new() };
    let Some(hold) = held.holds.iter().find(|h| h.fixture == u.use_id()).filter(|_| u.config.opening.on_part()) else { return Vec::new() };
    let (Ok(bar), Ok(part), Ok(st)) =
        (stock_box(CMD, s, &setup.wcs, &setup.stock, 0), part_bounds(CMD, s, &setup.wcs, &setup.part_bodies), s.world_state())
    else {
        return Vec::new();
    };
    let bar_at = [bar.0, bar.1];
    let part_at = [part.0, part.1];
    // The jaws close along X or Y.
    let across = Vec3::from(hold.frame.z_axis).cross(Vec3::from(hold.frame.x_axis));
    let k = usize::from(across.y.abs() > across.x.abs());
    let a = 1 - k;
    let grip = hold.grip.min(part.1[2] - part.0[2]);
    let cells = |n: usize, lo: f64, hi: f64| (0..n).map(move |i| lo + (hi - lo) * (i as f64 + 0.5) / n as f64);
    // Each side the vise touches that the bar stood past: whether it is the bottom, which way it
    // faces, and the places on it.
    let mut sides = Vec::new();
    for high in [false, true] {
        let at = part_at[usize::from(high)][k];
        if (bar_at[usize::from(high)][k] - at).abs() > CUT_TO_SIZE {
            let mut out = [0.0; 3];
            out[k] = if high { 1.0 } else { -1.0 };
            let spots = cells(ALONG, part.0[a], part.1[a])
                .flat_map(|x| cells(UP, part.0[2], part.0[2] + grip).map(move |z| if k == 1 { [x, at, z] } else { [at, x, z] }));
            sides.push((false, out, spots.collect::<Vec<_>>()));
        }
    }
    if (bar.0[2] - part.0[2]).abs() > CUT_TO_SIZE {
        let spots = cells(ALONG, part.0[0], part.1[0]).flat_map(|x| cells(ALONG, part.0[1], part.1[1]).map(move |y| [x, y, part.0[2]]));
        sides.push((true, [0.0, 0.0, -1.0], spots.collect()));
    }
    let bodies: Vec<_> = setup.part_bodies.iter().filter_map(|n| st.body(n)).filter(|b| !b.body.is_mesh()).collect();
    let design = |p: [f64; 3]| Vec3::from(from_wcs(&setup.wcs, p));
    let mut worst: [Option<Option<f64>>; 2] = [None, None];
    for (bottom, out, places) in sides {
        let out = design(out) - design([0.0; 3]);
        // Only where the part really has that side: a round one touches its box along a line.
        let places: Vec<Vec3> = places.into_iter().map(design).collect();
        let there =
            |p: &Vec3| bodies.iter().any(|b| nearest(&b.body, *p + out, out * -1.0).is_some_and(|(far, ..)| (far - 1.0).abs() <= CUT_TO_SIZE));
        let on: Vec<Vec3> = places.iter().copied().filter(there).collect();
        let round = on.is_empty();
        let mut spots: Vec<Spot> = if round { places } else { on }.into_iter().map(Spot::uncut).collect();
        earlier_cuts(s, &st, setup, &mut spots, out);
        let by = if round { spots.iter().map(|s| s.left).min_by(f64::total_cmp).filter(|l| l.is_finite()) } else { left(&spots) };
        if by.is_some_and(|by| by <= CUT_TO_SIZE) {
            continue;
        }
        // Of the two sides, the one that says more is wrong.
        let was = &mut worst[usize::from(bottom)];
        *was = Some(match *was {
            Some(other) => by.zip(other).map(|(a, b)| a.max(b)),
            None => by,
        });
    }
    let said =
        |(on_bed, by): (bool, Option<Option<f64>>)| Some(SetupFinding::StockLeftWhereHeld { fixture: u.use_id().to_string(), on_bed, by: by? });
    [(false, worst[0]), (true, worst[1])].into_iter().filter_map(said).collect()
}

/// Lowers what is left on `spots`, places in the design on a side facing `out`, by the toolpaths
/// that are up to date of the setups `setup`'s stock comes from.
fn earlier_cuts(s: &Session, st: &ModelState, setup: &Setup, spots: &mut [Spot], out: Vec3) {
    let m = &s.doc.manufacture;
    let mut stock = &setup.stock;
    // No further back than there are setups, should they go round.
    for _ in 0..m.setups.len() {
        let Stock::FromSetup { setup: earlier, .. } = stock else { return };
        let Some(earlier) = m.setup(earlier) else { return };
        for op in earlier.operations.iter().filter(|o| !o.suppressed) {
            let (Some(path), Some(tool)) = (current_toolpath_in(s, st, &op.id), m.tool(&op.tool)) else { continue };
            // Into the frame the moves are in: the setup's, or the tilted plane's in it.
            let plane = path.work_plane.map(|(origin, x_axis, z_axis)| Wcs {
                origin: origin.into(),
                x_axis: x_axis.into(),
                z_axis: z_axis.into(),
                offset: earlier.wcs.offset,
            });
            let into = |p: Vec3| {
                let p = to_wcs(&earlier.wcs, p.into());
                Vec3::from(plane.as_ref().map_or(p, |plane| to_wcs(plane, p)))
            };
            let zero = into(Vec3::ZERO);
            let mut here: Vec<Spot> = spots.iter().map(|x| Spot { at: into(x.at), left: x.left }).collect();
            take_off(&mut here, into(out) - zero, &path, tool);
            spots.iter_mut().zip(here).for_each(|(x, h)| x.left = h.left);
        }
        stock = &earlier.stock;
    }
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
