//! What holds a setup's stock, for an operation: the jaw tops, the sides the jaws press on and
//! the open ones (`cam-fixture`'s [`StockHolding`]), with the jaws' real tops from their models.
//!
//! For choosing values only. What a toolpath keeps off, and any clearance height, comes from
//! [`super::manufacture_fixture_keepout::fixture_keepout`]. A toolpath that reads this must have
//! `fixture_keepout_key` in its key: everything read here is in it.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cad_geom::det::DetMath;
use solidcraft_cam_fixture::holding::{BAR_TO_HOLD, HoldNote, StockHolding, stock_holding as holding_of};
pub use solidcraft_cam_fixture::left_on::CUT_TO_SIZE;
use solidcraft_cam_fixture::left_on::{Spot, left, take_off};
use solidcraft_cam_fixture::{StockBox, place, stock_bounds};
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{FixtureUse, Opening, PartRole, Setup, SetupFinding, Stock, StockAxis, Tool, Toolpath, Wcs, holding_use};
use solidcraft_math::{Rigid3, Vec3, Vec3Geom};

use super::manufacture::{from_wcs, held_box, part_bounds, stock_box, to_wcs};
use super::manufacture_fixture_keepout::{SAME_FRAME, box_of};
use super::manufacture_fixture_solids::{FixtureSolids, solids_where};
use super::manufacture_probe_picks::nearest;
use super::manufacture_toolpath::{current_toolpath_in, held_for_view};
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
    let solids = solids_where(&setup.workholding, &setup.stock, folder, stock_box, cancel, false, &wanted, &[]);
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
    setup.findings.extend(tenon_cut(s, &setup));
    let opening = holding_use(&setup.workholding).map(|u| (u.use_id().to_string(), u.config.opening));
    if let Some((fixture, opening)) = opening.filter(|(_, o)| !matches!(o, Opening::Value { .. }))
        && let Some(left) = begin_on_part(s, &setup, current_toolpath_in).and_then(|job| job.run(&AtomicBool::new(false)))
    {
        let on_bed = |f: &SetupFinding| matches!(f, SetupFinding::StockLeftWhereHeld { on_bed: true, .. });
        match opening {
            Opening::ToPart | Opening::ValueOnPart { .. } => setup.findings.extend(left.findings),
            Opening::ToLeft { .. } => {
                // A toolpath that is out of date may have cut what is missing: only less than was
                // saved is sure then.
                let moved = |(now, was): (f64, f64)| was - now > CUT_TO_SIZE || left.whole && now - was > CUT_TO_SIZE;
                let moved = left.past.into_iter().zip(opening.past_part()).any(moved);
                setup.findings.extend(moved.then_some(SetupFinding::JawsNotOnStockLeft { fixture }));
                setup.findings.extend(left.findings.into_iter().filter(on_bed));
            }
            // Closed on the bar's own box.
            _ => setup.findings.extend(left.narrower.then_some(SetupFinding::JawsNotOnStockLeft { fixture })),
        }
    }
    setup
}

/// Places looked at along a held side and up it, and across the bottom.
const ALONG: usize = 8;
const UP: usize = 3;

/// What [`LeftWhereHeld::run`] reads, taken off the design so it can be worked out away from the
/// window's thread.
pub struct LeftWhereHeld {
    st: Arc<ModelState>,
    /// The vise, by its use's id.
    fixture: String,
    wcs: Wcs,
    part_bodies: Vec<String>,
    sides: Vec<HeldSide>,
    /// How far the bar stood past the part's four sides, as [`Opening::ToLeft`] holds it.
    bar: [f64; 4],
    /// The toolpaths that are up to date of the setups the stock comes from, with their setup's
    /// zero and their tool.
    cuts: Vec<(Wcs, Arc<Toolpath>, Tool)>,
    /// Every toolpath of those setups is up to date.
    whole: bool,
}

/// A side of the part the vise touches that the bar stood past.
struct HeldSide {
    /// Which of [`Opening::past_part`]'s sides it is; `None` for the bottom.
    at: Option<usize>,
    /// Which way it faces, and places on it, in the setup.
    out: [f64; 3],
    places: Vec<[f64; 3]>,
}

/// What [`LeftWhereHeld::run`] read.
#[derive(Clone, Debug, PartialEq)]
pub struct LeftRead {
    /// What the toolpaths leave where a vise closed on the finished part is placed.
    pub findings: Vec<SetupFinding>,
    /// How far what they leave stands past the part, as [`Opening::ToLeft`] holds it: the bar's own
    /// where none cuts it, and at the ends of the jaws, where nobody looks (the vise stays where it
    /// is along them).
    pub past: [f64; 4],
    /// They cut the bar narrower between the jaws.
    pub narrower: bool,
    /// Every toolpath of the setups the stock comes from is up to date, so none is missing here.
    pub whole: bool,
}

/// [`LeftWhereHeld`] for `setup` as the setup form draws it, asked on the window's thread: by the
/// toolpaths as held, never waiting for the drive fixtures are on or for a Generate.
pub fn begin_left_in_view(s: &Session, setup: &Setup) -> Option<LeftWhereHeld> {
    begin_on_part(s, setup, held_for_view)
}

/// [`begin_left`] with the vise as if it closed on the part, wherever it closes: what is left is
/// measured from there. One typed round the part stays as it is.
fn begin_on_part(s: &Session, setup: &Setup, kept: impl Fn(&Session, &ModelState, &str) -> Option<Arc<Toolpath>>) -> Option<LeftWhereHeld> {
    if !matches!(setup.stock, Stock::FromSetup { .. }) {
        return None;
    }
    let mut setup = setup.clone();
    let holder = holding_use(&setup.workholding)?.use_id().to_string();
    let config = &mut setup.workholding.iter_mut().find(|u| u.use_id() == holder)?.config;
    if !matches!(config.opening, Opening::ValueOnPart { .. }) {
        config.opening = Opening::ToPart;
    }
    let setup = &setup;
    let boxed = Some(held_box("cam.setup.placement", s, setup).ok()?);
    let placed = place(&setup.workholding, &setup.stock, boxed).ok()?;
    begin_left(s, setup, &holding_of(&setup.workholding, &setup.stock, boxed, &placed), kept)
}

/// `kept` finds a toolpath that is up to date. `None` when the vise is not placed on the finished
/// part, or that can't be told; no sides when the bar itself ended where the part does.
fn begin_left(
    s: &Session,
    setup: &Setup,
    held: &StockHolding,
    kept: impl Fn(&Session, &ModelState, &str) -> Option<Arc<Toolpath>>,
) -> Option<LeftWhereHeld> {
    const CMD: &str = "cam.setup.placement";
    let Stock::FromSetup { .. } = setup.stock else { return None };
    let u = holding_use(&setup.workholding).filter(|u| u.config.opening.on_part())?;
    let hold = held.holds.iter().find(|h| h.fixture == u.use_id())?;
    let st = s.world_state().ok()?;
    let bar = stock_box(CMD, s, &setup.wcs, &setup.stock, 0).ok()?;
    let part = part_bounds(CMD, s, &setup.wcs, &setup.part_bodies).ok()?;
    let bar_at = [bar.0, bar.1];
    let part_at = [part.0, part.1];
    // The jaws close along X or Y.
    let across = Vec3::from(hold.frame.z_axis).cross(Vec3::from(hold.frame.x_axis));
    let k = usize::from(across.y.abs() > across.x.abs());
    let a = 1 - k;
    let grip = hold.grip.min(part.1[2] - part.0[2]);
    let mut sides = Vec::new();
    for high in [false, true] {
        let at = part_at[usize::from(high)][k];
        if (bar_at[usize::from(high)][k] - at).abs() > CUT_TO_SIZE {
            let mut out = [0.0; 3];
            out[k] = if high { 1.0 } else { -1.0 };
            let spots = cells(ALONG, part.0[a], part.1[a])
                .flat_map(|x| cells(UP, part.0[2], part.0[2] + grip).map(move |z| if k == 1 { [x, at, z] } else { [at, x, z] }));
            sides.push(HeldSide { at: Some(k + 2 * usize::from(high)), out, places: spots.collect() });
        }
    }
    if (bar.0[2] - part.0[2]).abs() > CUT_TO_SIZE {
        let spots = cells(ALONG, part.0[0], part.1[0]).flat_map(|x| cells(ALONG, part.0[1], part.1[1]).map(move |y| [x, y, part.0[2]]));
        sides.push(HeldSide { at: None, out: [0.0, 0.0, -1.0], places: spots.collect() });
    }
    let bar = [part.0[0] - bar.0[0], part.0[1] - bar.0[1], bar.1[0] - part.1[0], bar.1[1] - part.1[1]].map(|by| by.max(0.0));
    let (cuts, whole) = if sides.is_empty() { (Vec::new(), true) } else { earlier_cuts(s, &st, setup, kept) };
    Some(LeftWhereHeld { st, fixture: u.use_id().to_string(), wcs: setup.wcs.clone(), part_bodies: setup.part_bodies.clone(), sides, bar, cuts, whole })
}

impl LeftWhereHeld {
    /// What the earlier setups' toolpaths leave on the sides of the part the vise that holds it is
    /// placed on, and on its bottom: the jaws, and a zero taken off the vise, stand where the
    /// finished part is, so stock left there puts them off by that much. `None` once stopped.
    pub fn run(&self, stop: &AtomicBool) -> Option<LeftRead> {
        let bodies: Vec<_> = self.part_bodies.iter().filter_map(|n| self.st.body(n)).filter(|b| !b.body.is_mesh()).collect();
        let design = |p: [f64; 3]| Vec3::from(from_wcs(&self.wcs, p));
        let mut worst: [Option<Option<f64>>; 2] = [None, None];
        let (mut past, mut narrower) = (self.bar, false);
        for HeldSide { at, out, places } in &self.sides {
            let out = design(*out) - design([0.0; 3]);
            // Only where the part really has that side: a round one touches its box along a line.
            let places: Vec<Vec3> = places.iter().map(|p| design(*p)).collect();
            let there =
                |p: &Vec3| bodies.iter().any(|b| nearest(&b.body, *p + out, out * -1.0).is_some_and(|(far, ..)| (far - 1.0).abs() <= CUT_TO_SIZE));
            let on: Vec<Vec3> = places.iter().copied().filter(there).collect();
            let round = on.is_empty();
            let mut spots: Vec<Spot> = if round { places } else { on }.into_iter().map(Spot::uncut).collect();
            for (wcs, path, tool) in &self.cuts {
                if stop.load(Ordering::Relaxed) {
                    return None;
                }
                cut_in(&mut spots, out, wcs, path, tool);
            }
            let by = if round { spots.iter().map(|s| s.left).min_by(f64::total_cmp).filter(|l| l.is_finite()) } else { left(&spots) };
            let cut = by.is_some_and(|by| by <= CUT_TO_SIZE);
            if let Some(at) = at.and_then(|at| past.get_mut(at)) {
                let bar = *at;
                *at = if cut { 0.0 } else { by.map_or(bar, |by| by.min(bar)) };
                narrower |= bar - *at > CUT_TO_SIZE;
            }
            if cut {
                continue;
            }
            // Of the two sides, the one that says more is wrong.
            let was = &mut worst[usize::from(at.is_none())];
            *was = Some(match *was {
                Some(other) => by.zip(other).map(|(a, b)| a.max(b)),
                None => by,
            });
        }
        let said =
            |(on_bed, by): (bool, Option<Option<f64>>)| Some(SetupFinding::StockLeftWhereHeld { fixture: self.fixture.clone(), on_bed, by: by? });
        // With bar still under the part the jaws hold that, not the sides looked at.
        if worst[1].is_some_and(|under| under.is_none_or(|by| by >= BAR_TO_HOLD)) {
            (past, narrower) = (self.bar, false);
        }
        let findings = [(false, worst[0]), (true, worst[1])].into_iter().filter_map(said).collect();
        Some(LeftRead { findings, past, narrower, whole: self.whole })
    }
}

/// Whether the toolpaths that are up to date of the setups `setup`'s stock comes from mill into a
/// flank of the dovetail tenon it is held by. A hole drilled down through it is not said.
fn tenon_cut(s: &Session, setup: &Setup) -> Option<SetupFinding> {
    let Stock::FromSetup { tenon: Some(t), .. } = &setup.stock else { return None };
    let fixture = holding_use(&setup.workholding)?.use_id().to_string();
    let st = s.world_state().ok()?;
    let (min, max) = stock_box("cam.setup.placement", s, &setup.wcs, &setup.stock, 0).ok()?;
    let (cuts, _) = earlier_cuts(s, &st, setup, current_toolpath_in);
    let (a, k) = match t.along {
        StockAxis::X => (0, 1),
        StockAxis::Y => (1, 0),
    };
    let design = |p: [f64; 3]| Vec3::from(from_wcs(&setup.wcs, p));
    let middle = f64::midpoint(min[k], max[k]);
    let into = [-1.0, 1.0].iter().any(|way| {
        let mut out = [0.0; 3];
        out[k] = *way;
        let out = design(out) - design([0.0; 3]);
        // The flank leans out below the root: a row of places at a time, each on its own flat.
        cells(UP, min[2], min[2] + t.height).any(|z| {
            let half = t.width / 2.0 + (min[2] + t.height - z) * t.angle.det_tan();
            let at = |x: f64| {
                let mut p = [0.0, 0.0, z];
                (p[a], p[k]) = (x, middle + way * (half - CUT_TO_SIZE));
                Spot::uncut(design(p))
            };
            let mut spots: Vec<Spot> = cells(ALONG, min[a], max[a]).map(at).collect();
            for (wcs, path, tool) in &cuts {
                cut_in(&mut spots, out, wcs, path, tool);
            }
            spots.iter().any(|x| x.left <= 0.0)
        })
    });
    into.then_some(SetupFinding::TenonCut { fixture })
}

/// The middles of `n` even steps from `lo` to `hi`.
fn cells(n: usize, lo: f64, hi: f64) -> impl Iterator<Item = f64> + Clone {
    (0..n).map(move |i| lo + (hi - lo) * (i as f64 + 0.5) / n as f64)
}

/// The toolpaths `kept` has of the setups `setup`'s stock comes from, and whether that is all of
/// them.
fn earlier_cuts(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    kept: impl Fn(&Session, &ModelState, &str) -> Option<Arc<Toolpath>>,
) -> (Vec<(Wcs, Arc<Toolpath>, Tool)>, bool) {
    let m = &s.doc.manufacture;
    let (mut out, mut whole) = (Vec::new(), true);
    let mut stock = &setup.stock;
    // No further back than there are setups, should they go round.
    for _ in 0..m.setups.len() {
        let Stock::FromSetup { setup: earlier, .. } = stock else { break };
        let Some(earlier) = m.setup(earlier) else { break };
        for op in earlier.operations.iter().filter(|o| !o.suppressed) {
            match (kept(s, st, &op.id), m.tool(&op.tool)) {
                (Some(path), Some(tool)) => out.push((earlier.wcs.clone(), path, tool.clone())),
                // One with no tool cuts nothing.
                (None, Some(_)) => whole = false,
                _ => {}
            }
        }
        stock = &earlier.stock;
    }
    (out, whole)
}

/// Lowers what is left on `spots`, places in the design on a side facing `out`, by `path`, made in
/// the setup zeroed at `wcs`.
fn cut_in(spots: &mut [Spot], out: Vec3, wcs: &Wcs, path: &Toolpath, tool: &Tool) {
    // Into the frame the moves are in: the setup's, or the tilted plane's in it.
    let plane = path.work_plane.map(|(origin, x_axis, z_axis)| Wcs { origin, x_axis, z_axis, offset: wcs.offset });
    let into = |p: Vec3| {
        let p = to_wcs(wcs, p.into());
        Vec3::from(plane.as_ref().map_or(p, |plane| to_wcs(plane, p)))
    };
    let zero = into(Vec3::ZERO);
    let mut here: Vec<Spot> = spots.iter().map(|x| Spot { at: into(x.at), left: x.left }).collect();
    take_off(&mut here, into(out) - zero, path, tool);
    spots.iter_mut().zip(here).for_each(|(x, h)| x.left = h.left);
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
