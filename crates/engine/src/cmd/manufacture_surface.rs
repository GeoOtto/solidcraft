//! The 3D strategies made from an operation (`solidcraft-cam-surface` and `cam-toolpath`'s
//! [`rough3d`]): 3D adaptive roughing, parallel and steep-and-shallow finishing, on the exact faces of the setup's
//! part bodies, never on a mesh.
//!
//! [`generate_3d`] is the one entry point: `cam.operation.generate` calls it before the 2.5D
//! strategies, and it answers `None` for an operation that is not 3D. It reads the part's
//! bodies in the toolpath's frame (the setup's WCS, or the 3+2 work plane), sets the operation's
//! surface groups apart (faces cut with their own stock, kept clear of, or ridden on), builds the
//! tool with its stock to leave, and keeps the tool's centre inside the operation's boundary.
//!
//! Rest roughing reads the material the operations before left through [`StockLeft`], the
//! simulation's conservative in-process stock seen as `cam-toolpath`'s [`Remaining`]: a superset
//! of the true material, so it only ever narrows what is cleared (Verify Vera, 2026-12-05).
//!
//! Agreed with the integrator (2026-12-06): this file is the 3D thread's; the toolpath command
//! only dispatches here.

use cad_geom::det::DetMath;
use std::sync::atomic::AtomicBool;

use solidcraft_cam_sim::process::{ConservativeSkin, conservative_skin, plane_frame};
use solidcraft_cam_sim::{InProcessStock, StockView};
use solidcraft_cam_surface::band::EdgeBand;
use solidcraft_cam_surface::blend::{self, Blend};
use solidcraft_cam_surface::facets::{Facets, Mixed};
use solidcraft_cam_surface::flow::{self, Cutters, Flow, FlowAlong, FlowFace};
use solidcraft_cam_surface::parallel::{self, Parallel};
use solidcraft_cam_surface::search::Surface;
use solidcraft_cam_surface::steep::{self, SteepShallow};
use solidcraft_cam_surface::{Frame as SurfaceFrame, Offset, Part3d, Stack, Stop, cusp};
use solidcraft_cam_toolpath::finish_feed::{self, FeedTool, RawTop, StockTops, Unknown};
use solidcraft_cam_toolpath::fixtures::{Fixtures, KeepOut};
use solidcraft_cam_toolpath::floor_left::{floor_left, floors_with_no_room};
use solidcraft_cam_toolpath::keep_clear::{keep_moves_clear, raise_low_hops};
use solidcraft_cam_toolpath::outline::fit_band;
use solidcraft_cam_toolpath::remaining::Remaining;
use solidcraft_cam_toolpath::rough3d::{self, Rough3d};
use solidcraft_cam_toolpath::{Cutter, Feeds, Loop2, Region2, Seg2, Vec2, face};
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{
    BlendOrder, Boundary3d, BoundaryBy, Finding, FindingKind, FlowLines, Move, MoveKind, Operation, OperationKind, Passes, Setup, Stock, Strategy,
    SurfaceGroup, SurfaceRole, Tool, ToolKind, Toolpath,
};
use solidcraft_kernel::Solidcore;
use solidcraft_math::Vec3;

use super::manufacture_ceiling::setup_ceiling;
use super::manufacture_toolpath::{Frame, RefKind, locate, stopped};

/// The largest square a section of the stock left is sampled in when the stock is too big for
/// the tolerance asked (mm): 4 million squares of it cover 100 m x 100 m.
const MAX_SAMPLE: f64 = 50.0;

/// Above a parallel pass's start, how high the plunge feed starts (mm): 0.1 in.
pub(crate) const PLUNGE_FROM: f64 = 2.54;

/// 3D adaptive roughing's levels worked out at the same time (George, 2026-12-07: a 10 x 8 in
/// plate sat for minutes, one level after another on one core): one level per core on the
/// kernel's own threads, since a level's clearing calls the kernel. The cores the levels
/// do not take are shared out to the work inside each level, more to the last ones as the others end:
/// the first step over a vise's jaws took 343 s of 350 on a job in a vise.
fn levels_at_once(n: usize, job: &(dyn Fn(usize) -> rough3d::LevelDone + Sync)) -> Vec<Option<rough3d::LevelDone>> {
    let cores = solidcraft_cam_par::threads().max(1);
    let lanes = cores.min(n).max(1);
    let crew = solidcraft_cam_par::Crew::new(n, lanes);
    let items: Vec<usize> = (0..n).collect();
    solidcraft_kernel::map_on_threads(&items, lanes, |&i| crew.run(|| job(i)))
}

/// The 3D toolpath of `op` (with `tool`, in `setup`), and the bodies it read (for keeping it until
/// one of them changes); `None` when `op` is not a 3D strategy. `stock`: the material the
/// operations before left, for rest roughing (see [`StockLeft`]); `None` clears everything inside
/// the boundary. `setups`: the document's setups (for stock left by an earlier one, which links
/// stay above). `stop` ends it at the next level or pass and hears its progress (0 to 1). An error says why, in the person's
/// words. Without fixtures: the tests' way in; Generate calls [`generate_3d_with`].
#[cfg(test)]
pub(crate) fn generate_3d(
    st: &ModelState,
    setups: &[Setup],
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    stock: Option<&dyn Remaining>,
    stop: Stop<'_>,
) -> Result<Option<(Toolpath, Vec<String>)>, String> {
    generate_3d_with(st, setups, setup, op, tool, stock, None, None, None, None, stop)
}

/// The stock a finishing toolpath's rapids are kept out of ([`finish_feed`]).
pub(crate) enum FinishFrom<'a> {
    /// The conservative in-process stock before the operation, and the most stock the operations
    /// before it leave on the part (mm, radial or axial): a wall or floor that thick is the
    /// pass's own to finish, not stock to keep a retract out of.
    Left { stock: &'a StockLeft<'a>, leftover: f64 },
    /// It could not be read: why.
    Unread(String),
}

/// How much (mm) a roughed wall may stand proud of where its roughing meant it, past the
/// conservative copy's skin: 3 × the 0.1 mm roughing tolerance (the fitted outline's most), and
/// a hundredth for rounding.
pub(crate) const WALL_LEFT: f64 = 0.31;

/// Whether the stock before an operation still stands above a height at a point, both in the
/// operation's frame.
pub(crate) type Filled<'a> = &'a dyn Fn([f64; 2], f64) -> bool;

/// Which openings of the part are capped among its facets, all in surface group `group`.
#[derive(Clone, Copy)]
pub(super) struct Caps<'a> {
    /// Every opening no wider than this.
    ride: Option<f64>,
    /// The holes the stock still fills.
    undrilled: Option<Filled<'a>>,
    group: usize,
}

/// What reading a part's facets found besides them.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Found {
    /// The widest gap where faces meet.
    gap: f64,
    /// Openings capped to ride over.
    ridden: usize,
    /// Holes covered until they are drilled, and the widest of them.
    covered: (usize, f64),
}

/// Whether every fixture of the setup is known and minded by `op`. None given counts only where the
/// setup has none: they are left out too where the operation's view can't be worked out.
fn fixtures_known(setup: &Setup, op: &Operation, fixtures: Option<&(dyn Fixtures + Sync)>) -> bool {
    op.fixtures_ignored.is_empty()
        && match fixtures {
            Some(f) => f.unchecked().is_empty(),
            None => setup.workholding.is_empty() && setup.fixture_bodies.is_empty(),
        }
}

/// [`generate_3d`] among the setup's `fixtures` (George, 2026-12-16: "i want the fixture
/// components to be avoided by default using avoid distances set in the setup"): links rise over
/// them by the axial avoid distance; 3D Adaptive keeps every level, and the column it comes down
/// through, clear of them by the avoid distances; the finishing strategies drop every stretch that
/// comes within those distances (one `FixtureBlocked` per fixture, with the cutting length taken)
/// and link the gaps over them. `body_stock`: a stock body as it came, where `stock` doesn't read
/// it (rest off); no path follows it, going straight down into it is judged on it. `filled`: what still
/// fills a hole of the part, for passing over the ones not drilled yet; `None` can't tell.
#[allow(clippy::too_many_arguments)]
pub(crate) fn generate_3d_with(
    st: &ModelState,
    setups: &[Setup],
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    stock: Option<&dyn Remaining>,
    body_stock: Option<&dyn Remaining>,
    fixtures: Option<&(dyn Fixtures + Sync)>,
    finish: Option<FinishFrom<'_>>,
    filled: Option<Filled<'_>>,
    stop: Stop<'_>,
) -> Result<Option<(Toolpath, Vec<String>)>, String> {
    let (strategy, work_plane) = match &op.kind {
        OperationKind::ThreeAxis(s) => (s, None),
        OperationKind::Positional { origin, x_axis, z_axis, strategy } => (strategy, Some((*origin, *x_axis, *z_axis))),
        OperationKind::MultiAxis(_) => return Ok(None),
    };
    let (faces, passes, tolerance, boundary, surfaces) = match strategy {
        Strategy::Adaptive3d { faces, passes, tolerance, boundary, surfaces, .. }
        | Strategy::Parallel3d { faces, passes, tolerance, boundary, surfaces, .. }
        | Strategy::SteepShallow3d { faces, passes, tolerance, boundary, surfaces, .. } => (faces, passes, *tolerance, boundary, surfaces),
        Strategy::Flow3d { faces, passes, tolerance, surfaces, .. } | Strategy::Blend3d { faces, passes, tolerance, surfaces, .. } => {
            (faces, passes, *tolerance, &Boundary3d::Part, surfaces)
        }
        Strategy::Scallop3d { .. } => return Err("scallop finishing is not built yet".into()),
        Strategy::Pencil3d { .. } => return Err("pencil finishing is not built yet".into()),
        Strategy::Contour3d { .. } => return Err("3D contour finishing is not built yet".into()),
        _ => return Ok(None),
    };
    // What it is made from. A pick on a body that isn't in that is left out, and said.
    let model = super::manufacture_own_model::model_of(st, setup, op);
    let mut left_out: Vec<Finding> = Vec::new();
    let (faces, surfaces) = &if model.is_part {
        (faces.clone(), surfaces.clone())
    } else {
        let mut keep = |references: &[String]| super::manufacture_own_model::picks_in(&model, references, &mut left_out);
        let kept = keep(faces);
        if kept.is_empty() && !faces.is_empty() {
            return Err("none of the picked faces is on a body in this toolpath's model".into());
        }
        // A face only ridden on may be on any body.
        let groups = surfaces.iter().map(|g| match g.role {
            SurfaceRole::Ride { .. } => g.clone(),
            _ => SurfaceGroup { faces: keep(&g.faces), ..g.clone() },
        });
        (kept, groups.collect())
    };
    // Flow and Blend run on the picked faces and nowhere else.
    let is_flow = matches!(strategy, Strategy::Flow3d { .. } | Strategy::Blend3d { .. });
    if is_flow && faces.is_empty() {
        return Err(match strategy {
            Strategy::Blend3d { .. } => "pick the faces for Blend to follow",
            _ => "pick the faces for Flow to follow",
        }
        .into());
    }
    if !(tolerance.is_finite() && tolerance > 0.0) {
        return Err(format!("the tolerance {tolerance} is not usable"));
    }
    let wcs = Frame::of_wcs(&setup.wcs)?;
    let frame = match work_plane {
        Some((o, x, z)) => Frame::new(wcs.point_out(o), wcs.dir_out(x), wcs.dir_out(z))?,
        None => wcs,
    };
    // Said on the toolpath: what was asked for and done another way.
    let mut asked: Vec<String> = Vec::new();
    // Faces picked to machine: a group of their own at the toolpath's stock, so they can be told from
    // the rest, which is still read, so the tool never cuts into it. A face already in a surface group
    // keeps that group's role, and is not machined on its own.
    let own: Vec<String> =
        if is_flow { Vec::new() } else { faces.iter().filter(|f| !surfaces.iter().any(|g| g.faces.contains(f))).cloned().collect() };
    if own.is_empty() && !faces.is_empty() && !is_flow {
        asked.push("The faces picked to machine are all in surface groups: the whole part was machined".to_string());
    }
    let mut with_own = surfaces.clone();
    let own_group = (!own.is_empty()).then(|| {
        let role = SurfaceRole::Cut { radial_stock_to_leave: passes.radial_stock_to_leave, axial_stock_to_leave: passes.axial_stock_to_leave };
        with_own.push(SurfaceGroup { faces: own, role });
        with_own.len()
    });
    // Openings to ride over, and holes the stock still fills: capped among the facets, in a group of
    // their own.
    let (cap, undrilled) = match strategy {
        Strategy::Adaptive3d { cap_openings, cover_undrilled, .. }
        | Strategy::Parallel3d { cap_openings, cover_undrilled, .. }
        | Strategy::SteepShallow3d { cap_openings, cover_undrilled, .. } => (*cap_openings, filled.filter(|_| *cover_undrilled)),
        _ => (None, None),
    };
    let caps = (cap.is_some() || undrilled.is_some()).then(|| {
        // A finish rides on them. Roughing leaves over them the stock it leaves on the part, so no
        // level cuts deeper over a hole than beside it.
        let role = match strategy {
            Strategy::Adaptive3d { .. } => {
                SurfaceRole::Cut { radial_stock_to_leave: passes.radial_stock_to_leave, axial_stock_to_leave: passes.axial_stock_to_leave }
            }
            _ => SurfaceRole::Ride { offset: 0.0 },
        };
        with_own.push(SurfaceGroup { faces: Vec::new(), role });
        Caps { ride: cap, undrilled, group: with_own.len() }
    });
    let surfaces = &with_own;
    let (part, facets, bodies) = read_part(st, &model.bodies, surfaces, &frame, FACET_SHARE * tolerance, caps)?;
    // Stopped while meshing there are no facets: the exact faces are not the way on.
    if stop.flag().is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed)) {
        return Err(solidcraft_cam_surface::SurfaceError::Cancelled.to_string());
    }
    // The real part, where other bodies stand in for it: what isn't cutting keeps off it too.
    let real = if model.bodies_hold(&setup.part_bodies) {
        None
    } else {
        let (exact, facets, _) = read_part(st, &setup.part_bodies, &[], &frame, FACET_SHARE * tolerance, None)?;
        Some((exact, facets.ok().map(|f| f.0)))
    };
    let real: Option<&dyn Surface> = real.as_ref().map(|(exact, facets)| facets.as_ref().map_or(exact as &dyn Surface, |f| f));
    // The fast part where it could be made (George, 2026-12-08), else the exact faces.
    let exact = part;
    // The faces Flow or Blend follows, whichever surface groups they are in, and how low the tip
    // need go for them.
    let (follow, unread) = if is_flow { flow_faces(st, &model.bodies, &bodies, faces, &exact)? } else { (Vec::new(), 0) };
    // The faces picked to machine alone: their outline is the boundary, their heights the passes' band.
    let chosen: Option<Part3d> = own_group.map(|g| {
        let mut p = exact.clone();
        p.patches.retain(|q| q.group == g);
        p.unread.retain(|u| u.group == g);
        p
    });
    let chosen = match chosen {
        Some(p) if p.patches.is_empty() && p.unread.is_empty() => {
            asked.push("The faces picked to machine could not be read: the whole part was machined".to_string());
            None
        }
        p => p,
    };
    // The top as asked, and the picked faces' heights, for saying why nothing was cut.
    let asked_top = passes.top;
    let asked_bottom = passes.bottom;
    let chosen_heights = chosen.as_ref().and_then(Part3d::bounds).map(|b| (b.min[2], b.max[2]));
    let narrowed = match chosen_heights {
        _ if is_flow => narrowed_floor(&exact, &follow, passes, surfaces, tool, tolerance),
        Some((low, high)) => Some(narrowed_to(passes, low, high, matches!(strategy, Strategy::Adaptive3d { .. }), tool, tolerance)),
        None => None,
    };
    let passes = narrowed.as_ref().unwrap_or(passes);
    let part: &dyn Surface = match &facets {
        Ok((mixed, bare, named, Found { gap, ridden, covered: (covered, widest) })) => {
            let wide = |w: f64| format!("{w:.2} mm ({:.3} in)", w / 25.4);
            if let Some(w) = cap {
                asked.push(match ridden {
                    0 => format!("No closed openings up to {} wide were found to ride over", wide(w)),
                    n => format!("Rode over {n} opening(s) up to {} wide instead of dropping in", wide(w)),
                });
            }
            if *covered > 0 {
                let (n, widest) = (*covered, wide(*widest));
                asked.push(match strategy {
                    // Roughing the whole block again: nothing before it is read.
                    Strategy::Adaptive3d { rest: false, .. } => {
                        format!("Holes passed over: {n} (the widest {widest}). With Rest off they are taken as not drilled yet")
                    }
                    Strategy::Adaptive3d { .. } => format!("Holes not drilled yet passed over: {n} (the widest {widest})"),
                    _ => format!("Holes not drilled yet passed over: {n} (the widest {widest}). Drill them first to finish the part with them open"),
                });
            }
            // Faces that meet apart (a loose import): said, as the facets keep that much further off.
            if *gap > FACET_SHARE * tolerance {
                asked.push(format!(
                    "Faces of the part meet up to {:.4} mm ({:.5} in) apart; the toolpath keeps that much further off them",
                    gap,
                    gap / 25.4
                ));
            }
            if *bare > 0 {
                asked.push(format!(
                    "{bare} face(s) of the part got no facets and were read the slower exact way ({named}); the rest ({} facets) ran fast",
                    mixed.facets.len()
                ));
            }
            mixed
        }
        Err(why) => {
            asked.push(format!("The part could not be turned into facets ({why}): the slower exact method was used for this operation"));
            if caps.is_some() {
                asked.push("Holes and openings were not passed over: that needs the facets".to_string());
            }
            &exact
        }
    };
    let held = real.map(|real| solidcraft_cam_surface::in_place::InPlace { model: part, part: real });
    let part: &dyn Surface = held.as_ref().map_or(part, |h| h);
    // Finishing picked faces cuts only where the tool touches one of them.
    let alone = chosen
        .as_ref()
        .filter(|_| !matches!(strategy, Strategy::Adaptive3d { .. }))
        .map(|picked| solidcraft_cam_surface::picked::Picked { whole: part, picked });
    let part: &dyn Surface = alone.as_ref().map_or(part, |a| a);
    // How far past an outline the center goes for the tool to reach what stands on it.
    let past_line = if matches!(strategy, Strategy::Adaptive3d { .. }) { tool.diameter } else { 0.5 * tool.diameter + 2.0 * tolerance };
    let past_line = past_line + passes.radial_stock_to_leave.max(0.0);
    let stack = tool_stack(tool, passes, surfaces)?;
    let by_contact = matches!(
        strategy,
        Strategy::Parallel3d { boundary_by: BoundaryBy::Contact, .. } | Strategy::SteepShallow3d { boundary_by: BoundaryBy::Contact, .. }
    );
    // Made from what is picked in the design, a boundary holds the tool as one drawn there would.
    let picked = match boundary {
        Boundary3d::Faces { faces } => {
            let grow = if by_contact { 0.0 } else { past_line };
            Some(super::manufacture_boundary::outline_of(st, &model.bodies, faces, &frame, FACET_SHARE * tolerance, grow, stop)?)
        }
        _ => match super::manufacture_boundary::from_picks(st, &model.bodies, boundary, &frame, stop) {
            Some(read) => Some(Boundary3d::Region { loops: read.map_err(|e| e.why)?.loops }),
            None => None,
        },
    };
    let boundary = picked.as_ref().unwrap_or(boundary);
    // A drawn boundary by the contact point: cut only where the tool touches inside its loops.
    let within = match boundary {
        Boundary3d::Region { loops } if by_contact && !loops.is_empty() => Some(loops.as_slice()),
        _ => None,
    };
    // Only some slopes: cut only where the tool touches a face that steep.
    let slopes = match strategy {
        Strategy::Parallel3d { slope_from, slope_to, .. } | Strategy::SteepShallow3d { slope_from, slope_to, .. } => [*slope_from, *slope_to],
        _ => [0.0, std::f64::consts::FRAC_PI_2],
    };
    let slopes = (slopes[0] > 0.0 || slopes[1] < std::f64::consts::FRAC_PI_2).then_some(slopes);
    let touched =
        (within.is_some() || slopes.is_some()).then_some(solidcraft_cam_surface::picked::TouchedWithin { whole: part, region: within, slopes });
    let part: &dyn Surface = touched.as_ref().map_or(part, |t| t);
    let region = match boundary {
        // Flow's passes run on the picked faces and nowhere else: no outline is needed.
        _ if is_flow => Vec::new(),
        // Picked faces are machined alone: their outline bounds the tool, sooner than the stock's or
        // the part's. A boundary drawn, or worked out from picks, was set on purpose and holds.
        Boundary3d::Stock | Boundary3d::Part if let Some(chosen) = &chosen => {
            // Finishing, what a ring of them goes round is another surface: left out.
            let holes = !matches!(strategy, Strategy::Adaptive3d { .. });
            let loops = solidcraft_cam_surface::silhouette::outline_of_picked(chosen, past_line, holes, stop).map_err(|e| e.to_string())?;
            if loops.is_empty() {
                asked.push("The outline of the picked faces could not be read: the stock was used as the boundary".to_string());
                boundary_loops(setup, &Boundary3d::Stock, work_plane.as_ref())?
            } else {
                loops
            }
        }
        Boundary3d::Part => {
            // The tool's centre may go a tool width (and the radial stock) outside the part's
            // outline: the outside walls are finished, and roughing has room to clear round
            // them (with only a radius there would be no room beside a wall).
            let grow = tool.diameter + passes.radial_stock_to_leave.max(0.0);
            let loops = solidcraft_cam_surface::silhouette::outline(part, grow, stop).map_err(|e| e.to_string())?;
            if loops.is_empty() {
                asked.push("The part's outline could not be read: the stock was used as the boundary".to_string());
                boundary_loops(setup, &Boundary3d::Stock, work_plane.as_ref())?
            } else {
                loops
            }
        }
        _ => {
            let loops = boundary_loops(setup, boundary, work_plane.as_ref())?;
            match within {
                // The center goes as far past the line as the tool reaches to touch inside it.
                Some(_) => {
                    solidcraft_cam_surface::region::check_region(&loops).map_err(|e| e.to_string())?;
                    let reach = 0.5 * tool.diameter + passes.radial_stock_to_leave.max(0.0) + 2.0 * tolerance;
                    solidcraft_cam_surface::silhouette::grown(&loops, reach, stop).map_err(|e| e.to_string())?
                }
                None => loops,
            }
        }
    };
    let feeds = Feeds::of(op, tool).map_err(|e| e.to_string())?;
    // Finishing passes link over the stock and the fixtures as well as the part (Verify Vera,
    // 2026-12-06): the tip crosses at the operation's retract height or above all of them, the
    // tool's reach below its tip and the tolerance added.
    // The bodies the ceiling read (fixture bodies, a body stock) are what the toolpath was made
    // from too: a raised fixture makes it again (Verify Vera on #365).
    let ceiling = setup_ceiling(st, setups, setup, &frame)?;
    // `bodies` stays as it was read: the faces are numbered by its order (Verify Vera on #755).
    let mut used = bodies.clone();
    used.extend(ceiling.read.iter().cloned());
    if real.is_some() {
        used.extend(setup.part_bodies.iter().cloned());
    }
    used.sort();
    used.dedup();
    let link_z = match ceiling.top {
        Some(top) => passes.retract_height.max(top + stack.below_tip() + tolerance),
        None => passes.retract_height,
    };
    // And over the library fixtures by their axial avoid distance (the ceiling reads only the
    // design's fixture bodies).
    let link_z = match fixtures {
        Some(f) => KeepOut::clearance_over(f, link_z),
        None => link_z,
    };
    // And over the bodies machined where they aren't the setup's part.
    let link_z = match part.bounds().filter(|_| !model.is_part) {
        Some(b) => link_z.max(b.max[2] + stack.below_tip() + tolerance),
        None => link_z,
    };

    // Passes are joined just over the part only where everything a low hop could meet is known: the
    // stock left before it, and every fixture of the setup. One that couldn't be read, or that this
    // operation ignores, sends every link over the lot.
    let low_links = matches!(finish, Some(FinishFrom::Left { .. })) && fixtures_known(setup, op, fixtures);

    let (moves, mut findings) = match strategy {
        Strategy::Adaptive3d { optimal_load, fine_stepdown, flats, rest, .. } => {
            let cutter = Cutter::of(tool).map_err(|e| e.to_string())?;
            // A level just above each flat face, its stock to leave on top (George, 2026-12-10).
            // Picked faces and those of a surface group too, each with its own group's stock.
            let floors: Vec<[f64; 2]> = exact
                .flat_heights()
                .into_iter()
                .filter_map(|(g, h)| {
                    let left = match g.checked_sub(1).map(|g| surfaces.get(g).map(|g| &g.role)) {
                        None => passes.axial_stock_to_leave,
                        Some(Some(SurfaceRole::Cut { axial_stock_to_leave, .. })) => *axial_stock_to_leave,
                        // Kept off or ridden on, never cut down to.
                        Some(_) => return None,
                    };
                    Some([h, h + left.max(0.0)])
                })
                .collect();
            let every_flat = *flats && surfaces.iter().all(|g| matches!(g.role, SurfaceRole::Cut { .. }));
            let flats = if *flats { floors.iter().map(|f| f[1]).collect() } else { Vec::new() };
            // The setup's own stock seen from above, up to its top.
            let prism = StockPrism::of(&setup.stock, work_plane.as_ref());
            // Within the stock, the tool's edge reaches the stock's edge from outside: its
            // center goes a radius past it. Held inside, it could not come round a part nearly
            // as wide as its bar (George's 1.0 round bar, 2026-12-22: nothing cut, or only the
            // level over the part). What it reaches past the stock is air, and not cut.
            let past = match (boundary, &prism) {
                (Boundary3d::Stock, Some(p)) if chosen.is_none() => p.grown(cutter.radius + tolerance),
                _ => None,
            };
            let regions: Vec<Region2> = past.unwrap_or_else(|| match boundary {
                // A loop drawn inside another is kept out of.
                Boundary3d::Region { .. } => solidcraft_cam_toolpath::remaining::nested_loops(&region),
                _ => region.iter().map(|lp| Region2 { outer: lines(lp), holes: Vec::new() }).collect(),
            });
            // The most side load the passes take without leaving stock standing: a larger optimal load
            // is cut at that and said, never refused (George, 2026-12-08: Generate never refuses).
            let style = solidcraft_cam_toolpath::adaptive::FrontStyle::Sharp;
            let most = solidcraft_cam_toolpath::adaptive::most_load(style) * cutter.radius;
            let over = optimal_load.is_finite() && *optimal_load > most && cutter.radius > 0.0;
            // (A load typed as exactly the most can come out a rounding past it.)
            let load_note = (over && *optimal_load > most + 1e-6)
                .then(|| FindingKind::note(solidcraft_cam_toolpath::LOAD_OVER_MOST_NOTE, &[*optimal_load, most]));
            let s = Rough3d {
                top: passes.top,
                bottom: passes.bottom,
                stepdown: passes.stepdown,
                ae: if over { most } else { *optimal_load },
                tolerance,
                ramp_angle: passes.ramp_angle,
                helix_diameter: passes.helix_diameter,
                // Links between pieces and levels cross at the retract height, raised over a
                // fixture or stock that stands above it (Verify Vera on #365), as finishing does.
                retract_height: link_z,
                clearance_height: passes.clearance_height.max(link_z),
                style,
                fine_stepdown: *fine_stepdown,
                flats,
                floors,
                body_over: tool.stepdown_over_foot(),
                foot_cut: tool.stepdown_cutting_foot(),
                flutes: Some(tool.flute_length).filter(|f| f.is_finite() && *f > 0.0).unwrap_or(f64::INFINITY),
                lane: chosen.is_none(),
            };
            // George (2026-12-09): come in from outside the stock where a level is open to the
            // side. The stock is the conservative in-process stock when there is one, else the
            // setup's stock as a prism (its extent seen from above, up to its top).
            let known = stock.or(prism.as_ref().map(|p| p as &dyn Remaining));
            // A region the person drew holds the tool's center: no coming in past it.
            let past_boundary = !matches!(boundary, Boundary3d::Region { .. });
            let outside = known.map(|stock| rough3d::Outside { stock, standing: body_stock, past_boundary });
            // Rest on with nothing cut before reads box stock too: round a blank close to the part
            // the passes went all the way round it where only its corners held stock (George,
            // 2026-12-24).
            let left = if *rest { known } else { stock };
            let at_once: rough3d::Spread<'_> = &levels_at_once;
            let got = rough3d::rough_outside(&Solidcore, part, &stack, cutter, &regions, &s, &feeds, left, fixtures, stop, Some(at_once), outside)
                .map_err(|e| e.to_string())?;
            let mut found = got.findings;
            // A floor left high is red whatever the reason, read from the moves and the part itself.
            // Where a fixture keeps the tool out is named already, and left out of it.
            if let Some(standing) = known
                && let Some(floor) = floor_left(
                    &Solidcore,
                    part,
                    &stack,
                    cutter.radius,
                    &regions,
                    standing,
                    fixtures.map(|f| f as &dyn Fixtures),
                    &s,
                    every_flat,
                    &got.moves,
                    stop,
                )
                .map_err(|e| e.to_string())?
            {
                let why = "stock is left standing on a flat floor here: no roughing pass goes over it at the depth asked".to_string();
                found.insert(0, Finding { at: floor.at, kind: FindingKind::PickLeftOut { pick: String::new(), why } });
                let much = FindingKind::note(rough3d::FLOOR_HIGH_NOTE, &[floor.left, floor.at[2]]);
                found.insert(1, Finding { at: floor.at, kind: much });
            }
            // One the tool fits on nowhere has no level that could be missed: told, or a finish later
            // runs into the stock over it with nothing said here.
            if let Some(standing) = known
                && let Some((n, at)) = floors_with_no_room(&Solidcore, part, &stack, cutter.radius, &regions, standing, &s, &got.moves, stop)
                    .map_err(|e| e.to_string())?
            {
                found.push(Finding { at, kind: FindingKind::note(rough3d::no_room_note(n), &[at[2]]) });
            }
            if let Some(kind) = load_note {
                found.insert(0, Finding { at: got.moves.first().map_or([0.0; 3], |m| m.to), kind });
            }
            if let (Some(first), Ok(zs)) = (got.moves.first(), rough3d::levels_cut(&s)) {
                let said = rough3d::deeper_than_flutes(tool, &s).or_else(|| rough3d::shank_on_foot(tool, &zs));
                found.extend(said.map(|kind| Finding { at: first.to, kind }));
            }
            found.extend(rough3d::floor_ridges(&got.moves, &s, cutter.radius, tool.round_end()));
            (got.moves, found)
        }
        Strategy::Parallel3d { angle, direction, .. } => {
            // Smoothed by default at half the tolerance (George, 2026-12-06), the passes made at
            // the other half, so the smoothed path keeps the operation's tolerance.
            let smoothing = 0.5 * tolerance;
            let s = Parallel {
                stepover: passes.stepover,
                angle: *angle,
                floor: passes.bottom,
                tolerance: tolerance - smoothing,
                link_z,
                plunge_from: PLUNGE_FROM,
                direction: *direction,
                feed: feeds.cutting,
                plunge_feed: feeds.plunge,
                smoothing: Some(smoothing),
                low_links,
            };
            let got = parallel::parallel(part, &stack, &region, &s, stop).map_err(|e| e.to_string())?;
            (got.moves, got.findings)
        }
        Strategy::Blend3d { extension, curves, order, cusp, direction, .. } => {
            if follow.is_empty() {
                return Err("none of the faces picked for Blend could be read".into());
            }
            let cutters = cutters_for(&stack, &follow, &exact)?;
            let frame_in = SurfaceFrame::new(frame.origin, frame.x, frame.z).map_err(|e| e.to_string())?;
            let guide = guide_facets(st, &bodies, &follow, &frame_in, FACET_SHARE * tolerance)?;
            let between = match curves {
                Some(c) => Some([
                    guide_curve(st, &model, &c.start, "start", &frame_in, FACET_SHARE * tolerance)?,
                    guide_curve(st, &model, &c.end, "end", &frame_in, FACET_SHARE * tolerance)?,
                ]),
                None => None,
            };
            let smoothing = 0.5 * tolerance;
            let s = Blend {
                stepover: passes.stepover,
                cusp: *cusp,
                between,
                extension: *extension,
                order: match order {
                    BlendOrder::OutsideIn => blend::BlendOrder::OutsideIn,
                    BlendOrder::InsideOut => blend::BlendOrder::InsideOut,
                },
                floor: passes.bottom,
                tolerance: tolerance - smoothing,
                link_z,
                plunge_from: PLUNGE_FROM,
                direction: *direction,
                feed: feeds.cutting,
                plunge_feed: feeds.plunge,
                smoothing: Some(smoothing),
            };
            let got = blend::blend(part, &guide, &stack, &cutters, &s, stop).map_err(|e| e.to_string())?;
            if unread > 0 {
                asked.push(format!("{unread} of the faces picked for Blend could not be read and were left out"));
            }
            if cusp.is_some() && !cutters.round() {
                asked.push("The scallop height could not set the spacing for this tool: the typed stepover was used".to_string());
            }
            (got.moves, got.findings)
        }
        Strategy::Flow3d { along, cusp, direction, .. } => {
            if follow.is_empty() {
                return Err("none of the faces picked for Flow could be read".into());
            }
            let cutters = cutters_for(&stack, &follow, &exact)?;
            // Smoothed at half the tolerance as Parallel is.
            let smoothing = 0.5 * tolerance;
            let s = Flow {
                along: match along {
                    FlowLines::Longer => FlowAlong::Longer,
                    FlowLines::U => FlowAlong::U,
                    FlowLines::V => FlowAlong::V,
                },
                stepover: passes.stepover,
                cusp: *cusp,
                floor: passes.bottom,
                tolerance: tolerance - smoothing,
                link_z,
                plunge_from: PLUNGE_FROM,
                direction: *direction,
                feed: feeds.cutting,
                plunge_feed: feeds.plunge,
                smoothing: Some(smoothing),
            };
            let got = flow::flow(part, &exact, &follow, &stack, &cutters, &s, stop).map_err(|e| e.to_string())?;
            if unread > 0 {
                asked.push(format!("{unread} of the faces picked for Flow could not be read and were left out"));
            }
            if cusp.is_some() && !cutters.round() {
                asked.push("The scallop height could not set the spacing for this tool: the typed stepover was used".to_string());
            }
            (got.moves, got.findings)
        }
        Strategy::SteepShallow3d { slope, direction, cusp, overlap, shallow_angle, edge_band, shallow_passes, spiral, .. } => {
            // Smoothed at half the tolerance as parallel is. A scallop height spaces the passes
            // for a round-ended tool; a flat end mill keeps the typed spacing and says so.
            let smoothing = 0.5 * tolerance;
            // `warn`: no round end to space by (the typed spacing is used), or a ridge at least
            // as tall as the round end (the spacing is capped at its width).
            let (stepdown, stepover, warn) = match cusp {
                Some(h) => match cusp::steep_shallow_steps(tool, passes.radial_stock_to_leave, *h, *slope) {
                    Some(st) => (st.stepdown, st.stepover, st.capped),
                    None => (passes.stepdown, passes.stepover, true),
                },
                None => (passes.stepdown, passes.stepover, false),
            };
            let s = SteepShallow {
                slope: *slope,
                stepdown,
                stepover,
                overlap: overlap.unwrap_or(0.5 * stepover),
                shallow_angle: shallow_angle.unwrap_or(0.0),
                top: passes.top,
                floor: passes.bottom,
                tolerance: tolerance - smoothing,
                link_z,
                plunge_from: PLUNGE_FROM,
                direction: *direction,
                feed: feeds.cutting,
                plunge_feed: feeds.plunge,
                smoothing: Some(smoothing),
                // George's "Blend": a band this share of the tool's diameter wide along the
                // fillets, chamfers and walls, finished first by passes that follow them.
                // Passes that follow the edge are a band that goes all the way in.
                edge_band: (*edge_band > 0.0 || !shallow_passes.is_straight()).then_some(EdgeBand {
                    width: if shallow_passes.is_straight() { edge_band * tool.diameter } else { f64::INFINITY },
                    tool_diameter: tool.diameter,
                }),
                spiral: *spiral,
                wall_left: setup
                    .operations
                    .iter()
                    .take_while(|o| o.id != op.id)
                    .filter(|o| !o.suppressed)
                    .filter_map(|o| super::manufacture_heights::passes_of(&o.kind))
                    .map(|p| p.radial_stock_to_leave)
                    .filter(|l| l.is_finite())
                    .fold(0.0, f64::max),
                low_links,
            };
            let got = steep::steep_shallow(part, &stack, &region, &s, stop).map_err(|e| e.to_string())?;
            let mut findings = got.findings;
            // By how far apart the contours came out, never more than the stepdown.
            findings.extend(got.stepped.and_then(|(apart, at)| rough3d::past_flutes(tool, apart).map(|kind| Finding { at, kind })));
            // A scallop height the tool can't space by exactly (a flat end mill, or a ridge as
            // tall as the round end) is named at the first cut.
            if warn && let Some(m) = got.moves.iter().find(|m| !matches!(m.kind, MoveKind::Rapid)) {
                findings.insert(0, Finding { at: m.to, kind: FindingKind::Other });
            }
            (got.moves, findings)
        }
        _ => return Ok(None),
    };
    // Finishing passes are made over the part alone: every stretch that comes within the avoid
    // distances of a fixture is then dropped and the gaps linked over the fixtures. 3D Adaptive
    // keeps its levels clear as it goes; its moves go through the same guard (Verify Vera on
    // #549: entries, leads and links too), coming down to a stepdown over a gap's far end so
    // the feed down is never deeper than a level.
    let moves = match fixtures {
        Some(f) => {
            let plunge_from = match strategy {
                Strategy::Adaptive3d { .. } => passes.stepdown + tolerance,
                _ => PLUNGE_FROM,
            };
            let moves = if low_links {
                let quit = stop.flag().map_or(solidcraft_cam_toolpath::Stop::NEVER, solidcraft_cam_toolpath::Stop::on);
                raise_low_hops(&Solidcore, f, tool, moves, link_z, plunge_from, quit).map_err(|e| e.to_string())?
            } else {
                moves
            };
            let (kept, taken) = keep_moves_clear(&Solidcore, f, tool, moves, link_z, plunge_from, feeds.plunge).map_err(|e| e.to_string())?;
            // One FixtureBlocked per fixture: the first, with every length taken added in.
            for t in taken {
                let FindingKind::FixtureBlocked { fixture, length } = &t.kind else {
                    findings.push(t);
                    continue;
                };
                let same = findings.iter_mut().find_map(|g| match &mut g.kind {
                    FindingKind::FixtureBlocked { fixture: n, length: l } if n == fixture => Some(l),
                    _ => None,
                });
                match same {
                    Some(l) => *l += *length,
                    None => findings.push(t),
                }
            }
            kept
        }
        None => moves,
    };
    // The cutter may have gone into the real part where other bodies stand in for it: no way from cut
    // to cut goes through that.
    let mut moves = match real {
        Some(real) => {
            let over =
                solidcraft_cam_surface::in_place::Over { link_z, from: PLUNGE_FROM, feed: feeds.cutting, plunge_feed: feeds.plunge, tolerance };
            let bare = Stack::of(tool, 0.0).map_err(|e| e.to_string())?;
            solidcraft_cam_surface::in_place::ways_off(real, &bare, moves, &over, stop).map_err(|e| e.to_string())?
        }
        None => moves,
    };
    findings.extend(left_out);
    // Finishing's rapids kept out of the stock left before it (Verify Vera, 2026-12-10).
    if let Some(finish) = finish
        && matches!(strategy, Strategy::Parallel3d { .. } | Strategy::Flow3d { .. } | Strategy::Blend3d { .. } | Strategy::SteepShallow3d { .. })
    {
        feed_finishing(&mut moves, &mut findings, &finish, setup, work_plane.as_ref(), tool, [Some(part), real], &stack, tolerance, &feeds, stop)?;
    }
    // Nothing cut always says why, in red.
    let cuts = moves.iter().any(|m| !matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. }));
    if !cuts && !findings.iter().any(|f| matches!(f.kind, FindingKind::NotMade { .. })) {
        let whole = part.bounds().map(|b| (b.min[2], b.max[2]));
        let corner = match tool.kind {
            _ if matches!(strategy, Strategy::Adaptive3d { .. }) => 0.0,
            ToolKind::BallEndMill => 0.5 * tool.diameter,
            ToolKind::BullNoseEndMill => tool.corner_radius,
            _ => 0.0,
        };
        let kind = nothing_cut([asked_top, asked_bottom], chosen_heights, passes, whole, corner, slopes);
        findings.insert(0, Finding { at: [0.0, 0.0, passes.top], kind });
    }
    let at = moves.first().map_or([0.0; 3], |m| m.to);
    findings.extend(asked.into_iter().map(|text| Finding { at, kind: FindingKind::note(text, &[]) }));
    let toolpath = Toolpath {
        operation: op.id.clone(),
        tool: op.tool.clone(),
        spindle_rpm: feeds.spindle_rpm,
        coolant: feeds.coolant,
        work_plane,
        moves,
        findings,
        control_profile: None,
    };
    Ok(Some((toolpath, used)))
}

/// Why a 3D operation cut nothing, in shop words (its lengths `{}`, written in the reader's
/// units): the picked faces (`picked`, their lowest and highest point) or the part (`part`) lie
/// outside the heights asked (`top` and `bottom`, the stock's top and the operation's bottom as
/// set), or the heights left once narrowed to the picked faces (`passes`) leave no room; else no
/// pass met the part inside the boundary. A finish whose tool touches above its tip (`corner`: its
/// corner or ball radius) says how low the bottom height has to go for it to reach the bottom of the
/// faces. Held to some slopes (radians from flat), it names them.
fn nothing_cut(
    [top, bottom]: [f64; 2],
    picked: Option<(f64, f64)>,
    passes: &Passes,
    part: Option<(f64, f64)>,
    corner: f64,
    slopes: Option<[f64; 2]>,
) -> FindingKind {
    let not_made = |why: &str, lengths: &[f64]| FindingKind::NotMade { why: why.to_string(), lengths: lengths.to_vec() };
    match (picked, part) {
        (Some((lo, hi)), _) if lo > top || hi < bottom => not_made(
            "Nothing cut: the picked faces (from {} to {} high) are outside the toolpath's heights (top {}, bottom {}); check where the stock is placed and the top and bottom heights",
            &[lo, hi, top, bottom],
        ),
        (None, Some((lo, hi))) if lo > top || hi < bottom => not_made(
            "Nothing cut: the part (from {} to {} high) is outside the toolpath's heights (top {}, bottom {}); check where the stock is placed and the top and bottom heights",
            &[lo, hi, top, bottom],
        ),
        _ if passes.top <= passes.bottom => not_made(
            "Nothing cut: the top height ({}) is not above the bottom height ({}) once kept to the picked faces; check where the stock is placed and the top and bottom heights",
            &[passes.top, passes.bottom],
        ),
        (Some((lo, _)), _) if corner > 0.0 && passes.bottom > lo - corner + 1e-6 => not_made(
            "Nothing cut: a ball or corner radius touches a sloped face above its tip, so the tip has to go lower than the face to cut it. The bottom height ({}) stops it; try a bottom height of {} ({} below the lowest of the picked faces)",
            &[passes.bottom, lo - corner, corner],
        ),
        _ if let Some([from, to]) = slopes.map(|s| s.map(f64::to_degrees)) => not_made(
            &format!(
                "Nothing cut: no pass met a face from {from:.0} to {to:.0} degrees steep inside the boundary between the top ({{}}) and bottom ({{}}) heights; check the slopes, the boundary and the heights"
            ),
            &[passes.top, passes.bottom],
        ),
        _ => not_made(
            "Nothing cut: no pass met the part inside the boundary between the top ({}) and bottom ({}) heights; check the boundary, where the stock is placed and the heights",
            &[passes.top, passes.bottom],
        ),
    }
}

/// `passes` kept to faces picked to machine, from `low` to `high`. Finishing, the tip goes no higher
/// than their top and the stock on it, and no more than a tool width under their lowest point: a round
/// or pointed end touches above its tip. Roughing cuts all the stock standing over them, from the top
/// down, and stops at their lowest point: a pocket's floor picked is its whole pocket.
fn narrowed_to(passes: &Passes, low: f64, high: f64, roughing: bool, tool: &Tool, tolerance: f64) -> Passes {
    let left = passes.axial_stock_to_leave.max(0.0);
    let (top, bottom) = if roughing {
        (passes.top, Some(low + left).filter(|z| *z < passes.top - tolerance).unwrap_or(passes.bottom))
    } else {
        (passes.top.min(high + left + tolerance), low - tool.diameter - left - tolerance)
    };
    Passes { top, bottom: passes.bottom.max(bottom), ..passes.clone() }
}

/// The faces named by `faces` as Flow follows them: numbered as [`read_part`] numbers them (the
/// `bodies` in order, each one's faces in order), with the side the material is not on.
/// With them, how many of `faces` were left out because `part` could not read them; a face named
/// twice is followed once and is not one of those.
fn flow_faces(st: &ModelState, machined: &[String], bodies: &[String], faces: &[String], part: &Part3d) -> Result<(Vec<FlowFace>, usize), String> {
    let mut starts = Vec::with_capacity(bodies.len());
    let mut records = Vec::with_capacity(bodies.len());
    let mut count = 0;
    for name in bodies {
        let b = st.body(name).ok_or_else(|| format!("the part body {name:?} is not in the design"))?;
        starts.push((name.as_str(), count));
        count += b.body.record().faces.len();
        records.push(b.body.record());
    }
    let outward = flow::outward_faces(&records);
    let mut out: Vec<FlowFace> = Vec::with_capacity(faces.len());
    let mut unread = 0;
    for reference in faces {
        let (b, own) = locate(st, machined, reference, RefKind::Face)?;
        let face = starts.iter().find(|(n, _)| *n == b.name).map(|(_, start)| start + own);
        let Some(face) = face.filter(|face| part.patches.iter().any(|p| p.face == *face)) else {
            unread += 1;
            continue;
        };
        if !out.iter().any(|f| f.face == face) {
            out.push(FlowFace { face, outward: outward.get(face).copied().unwrap_or(true) });
        }
    }
    Ok((out, unread))
}

/// Which of `faces`' own lines the feed moves of `moves` (in `frame`) follow, for a tool of
/// `radius`; `None` when they run along neither, or along one on some faces and the other on others.
pub(super) fn flow_lines(st: &ModelState, setup: &Setup, frame: &Frame, faces: &[String], radius: f64, moves: &[Move]) -> Option<FlowLines> {
    /// A long finish is read at this many moves, spread evenly over it.
    const READ: usize = 4000;
    let frame = SurfaceFrame::new(frame.origin, frame.x, frame.z).ok()?;
    let cuts: Vec<[[f64; 3]; 2]> = moves.windows(2).filter(|w| !matches!(w[1].kind, MoveKind::Rapid)).map(|w| [w[0].to, w[1].to]).collect();
    let cuts: Vec<_> = cuts.iter().step_by(cuts.len().div_ceil(READ).max(1)).copied().collect();
    let runs = solidcraft_cam_par::map(faces.len(), |i| {
        let (b, face) = locate(st, &setup.part_bodies, faces.get(i)?, RefKind::Face).ok()?;
        let part = Part3d::read_face(b.body.record().faces.get(face)?, &frame)?;
        Some(flow::runs_along(&part, FlowFace { face: 0, outward: true }, &cuts, radius * 2.0))
    });
    let mut found = None;
    for [u, v] in runs.into_iter().flatten() {
        let along = match (u > 3.0 * v, v > 3.0 * u) {
            (true, false) => FlowLines::U,
            (false, true) => FlowLines::V,
            _ if u + v == 0.0 => continue,
            _ => return None,
        };
        if found.is_some_and(|f| f != along) {
            return None;
        }
        found = Some(along);
    }
    found
}

/// The tool's round end as it meets each face of `follow`: a face in a surface group of its own
/// keeps that group's stock.
fn cutters_for(stack: &Stack, follow: &[FlowFace], part: &Part3d) -> Result<Cutters, String> {
    let group = |face: usize| part.patches.iter().find(|p| p.face == face).map_or(0, |p| p.group);
    Cutters::of_groups(stack, follow.iter().map(|f| (f.face, group(f.face))))
        .ok_or_else(|| "the tool has no cutting edges to follow the faces with".to_string())
}

/// The facets of the faces `follow` names (numbered as [`flow_faces`] does), for Blend: each corner
/// with its face's outward normal, no further than `bound` off the true faces.
fn guide_facets(st: &ModelState, bodies: &[String], follow: &[FlowFace], frame: &SurfaceFrame, bound: f64) -> Result<Vec<blend::GuideFacet>, String> {
    let mut out = Vec::new();
    let mut base = 0;
    for name in bodies {
        let b = st.body(name).ok_or_else(|| format!("the part body {name:?} is not in the design"))?;
        let faces = b.body.record().faces.len();
        if follow.iter().any(|f| f.face >= base && f.face < base + faces) {
            // The same facets the tool is dropped on, so where faces meet they share their points.
            let mesh = b.body.mesh_stopping(&solidcraft_kernel::MeshTolerance::chord(bound)).map_err(|e| e.to_string())?;
            let at = |i: u32| {
                let (p, n) = (mesh.positions.get(i as usize)?, mesh.normals.get(i as usize)?);
                let (p, n) = (frame.map([p.x, p.y, p.z, 1.0]), frame.map([n.x, n.y, n.z, 0.0]));
                Some(([p[0], p[1], p[2]], [n[0], n[1], n[2]]))
            };
            for (t, face) in mesh.triangles.iter().zip(&mesh.tri_face) {
                let face = base + *face as usize;
                if !follow.iter().any(|f| f.face == face) {
                    continue;
                }
                let (Some(a), Some(b), Some(c)) = (at(t[0]), at(t[1]), at(t[2])) else {
                    return Err("the mesher gave a triangle that names no corner".into());
                };
                out.push(blend::GuideFacet { face, p: [a.0, b.0, c.0], n: [a.1, b.1, c.1] });
            }
        }
        base += faces;
    }
    Ok(out)
}

/// The edges `edges` names, as places along each in the toolpath's frame, no further than `sag`
/// off it: Blend's `which` curve.
fn guide_curve(
    st: &ModelState,
    model: &super::manufacture_own_model::ModelOf,
    edges: &[String],
    which: &str,
    frame: &SurfaceFrame,
    sag: f64,
) -> Result<Vec<Vec<[f64; 3]>>, String> {
    if edges.is_empty() {
        return Err(format!("pick the {which} curve for Blend: edges of the picked faces"));
    }
    if !model.is_part && super::manufacture_own_model::picks_in(model, edges, &mut Vec::new()).len() < edges.len() {
        return Err(format!("an edge of Blend's {which} curve is on a body that isn't in this toolpath's model"));
    }
    edges
        .iter()
        .map(|reference| {
            let (b, i) = locate(st, &model.bodies, reference, RefKind::Edge)?;
            let points = solidcraft_kernel::query::Query::of(&b.body).edge_points(i, sag).filter(|p| p.len() >= 2);
            let points = points.ok_or_else(|| format!("an edge of Blend's {which} curve could not be read"))?;
            Ok(points
                .iter()
                .map(|(_, p)| {
                    let p = frame.map([p.x, p.y, p.z, 1.0]);
                    [p[0], p[1], p[2]]
                })
                .collect())
        })
        .collect()
}

/// `passes` with the bottom raised to where the faces `follow` names need it: the tool's tip goes no
/// more than a tool width, and the stock left on them, under their lowest point (a round or pointed
/// end touches above its tip). A typed bottom above that is kept. Flow and Blend read no top: the
/// passes ride on the faces. `None` when none of the faces has a height to read.
fn narrowed_floor(part: &Part3d, follow: &[FlowFace], passes: &Passes, surfaces: &[SurfaceGroup], tool: &Tool, tolerance: f64) -> Option<Passes> {
    let picked = || part.patches.iter().filter(|q| follow.iter().any(|f| f.face == q.face));
    let b = picked().map(|q| q.bounds).reduce(|a, b| a.union(&b))?;
    // A face in a surface group keeps that group's stock.
    let on_top = picked().filter_map(|q| surfaces.get(q.group.checked_sub(1)?)).fold(passes.axial_stock_to_leave.max(0.0), |most, g| match g.role {
        SurfaceRole::Cut { axial_stock_to_leave, .. } => most.max(axial_stock_to_leave),
        SurfaceRole::Avoid { clearance: up } | SurfaceRole::Ride { offset: up } => most.max(up),
    });
    let reach = tool.diameter + on_top + tolerance;
    Some(Passes { bottom: passes.bottom.max(b.min[2] - reach), ..passes.clone() })
}

/// `moves` (a finishing toolpath) with its rapids kept out of the stock `finish` says
/// ([`finish_feed::feed_into_stock`]), read over the tool's widest radius at every height; an
/// offset column's feed across onto a pass's start is proved off the part first. Where the stock
/// left can't be read the raw stock's top stands in (said in a note); with neither, every rapid
/// down is fed. A rapid fed through the stock left is the tool cutting stock no roughing took:
/// a red [`FindingKind::UnroughedStock`] at the top.
#[allow(clippy::too_many_arguments)]
fn feed_finishing(
    moves: &mut Vec<solidcraft_doc::manufacture::model::Move>,
    findings: &mut Vec<Finding>,
    finish: &FinishFrom<'_>,
    setup: &Setup,
    work_plane: Option<&([f64; 3], [f64; 3], [f64; 3])>,
    tool: &Tool,
    parts_kept_off: [Option<&dyn Surface>; 2],
    stack: &Stack,
    tolerance: f64,
    feeds: &Feeds,
    stop: Stop<'_>,
) -> Result<(), String> {
    let Some(first) = moves.first().map(|m| m.to) else { return Ok(()) };
    let plunge_feed = feeds.plunge;
    // Every finish ends over the part, at the height its links cross at.
    let link_z = moves.iter().map(|m| m.to[2]).fold(first[2], f64::max);
    // The bare tool, its cutter, shank and holder.
    let bare = Stack::of(tool, 0.0).map_err(|e| e.to_string())?;
    let parts: Vec<(f64, f64)> = bare.pieces.iter().map(|p| (p.lift, p.radius)).collect();
    let part_clear = |from: [f64; 3], to: [f64; 3]| {
        let across = solidcraft_doc::manufacture::model::Move::linear(to, plunge_feed, solidcraft_doc::manufacture::model::MoveRole::LeadIn);
        let clear =
            |part| solidcraft_cam_surface::verify::verify(part, stack, None, std::slice::from_ref(&across), Some(from), tolerance, stop).is_ok();
        parts_kept_off.into_iter().flatten().all(clear)
    };
    let feed_tool = FeedTool { parts: &parts, part_clear: &part_clear };
    let raw_top = || solidcraft_cam_toolpath::face::stock_extent(&setup.stock, work_plane).ok().map(|(_, hi)| hi[2]);
    // The stock left, where it can be read in this view (tried at the first point).
    let left = match finish {
        FinishFrom::Left { stock, leftover } if stock.top_near(first[0], first[1], 0.5 * tool.diameter).is_some() => Some((*stock, *leftover)),
        _ => None,
    };
    let unread = match finish {
        FinishFrom::Unread(why) => Some(why.clone()),
        FinishFrom::Left { .. } if left.is_none() => Some("the stock can't be read in this toolpath's view".to_string()),
        FinishFrom::Left { .. } => None,
    };
    let stop = stop.flag().map_or(solidcraft_cam_toolpath::Stop::NEVER, solidcraft_cam_toolpath::Stop::on);
    // The low hops first: over the stock left, or up over the lot where it can't be read.
    let tops: &dyn finish_feed::StockTops = left.map_or(&Unknown, |(stock, _)| stock);
    *moves =
        finish_feed::hops_over_stock(std::mem::take(moves), tops, &feed_tool, link_z, PLUNGE_FROM, feeds.cutting, stop).map_err(|e| e.to_string())?;
    let fed = match (left, raw_top()) {
        (Some((stock, leftover)), _) => {
            let offset = stock.wall_skin() + WALL_LEFT + leftover.max(0.0);
            finish_feed::feed_into_stock(moves, stock, &feed_tool, PLUNGE_FROM, offset, plunge_feed, stop)
        }
        (None, Some(top)) => {
            findings.push(Finding {
                at: first,
                kind: FindingKind::note(
                    format!(
                        "The stock left by the toolpaths before could not be read ({}): plunges feed from above the raw stock's top. Check that the roughing has run",
                        unread.unwrap_or_default()
                    ),
                    &[],
                ),
            });
            finish_feed::feed_into_stock(moves, &RawTop(top), &feed_tool, PLUNGE_FROM, 0.0, plunge_feed, stop)
        }
        (None, None) => {
            findings.push(Finding { at: first, kind: FindingKind::note("No stock could be read: every plunge feeds from the link height", &[]) });
            finish_feed::feed_into_stock(moves, &Unknown, &feed_tool, PLUNGE_FROM, 0.0, plunge_feed, stop)
        }
    }
    .map_err(|e| e.to_string())?;
    if let Some(at) = fed.through {
        findings.insert(0, Finding { at, kind: FindingKind::UnroughedStock { length: fed.through_length } });
    }
    Ok(())
}

/// The faces of the bodies `named` (what is machined, or the real part) in the toolpath's frame, each
/// in its surface group (0 for the part's own, `g` for `surfaces[g - 1]`), and the names of the bodies read. A helper body named only by a `Ride`
/// group is read whole, every face of it ridden on.
///
/// With them, the same faces as facets no further than `bound` from the true ones
/// ([`Facets`]), from the kernel's own mesher; `None` when any face could not be meshed (the
/// exact faces are then used: a face left out of the facets would be cut through).
fn read_part(
    st: &ModelState,
    named: &[String],
    surfaces: &[SurfaceGroup],
    frame: &Frame,
    bound: f64,
    caps: Option<Caps<'_>>,
) -> Result<(Part3d, Result<(Mixed, usize, String, Found), String>, Vec<String>), String> {
    let mut bodies: Vec<(String, Vec<usize>)> = Vec::new();
    for name in named {
        let b = st.body(name).ok_or_else(|| format!("the setup's part body {name:?} is not in the design"))?;
        if b.body.is_mesh() {
            return Err(format!("the part body {name:?} is a mesh, which has no exact faces to machine"));
        }
        bodies.push((name.clone(), Vec::new()));
    }
    if bodies.is_empty() {
        return Err("the setup has no part body to machine".into());
    }
    let mut helper_group: Vec<(String, usize)> = Vec::new();
    for (g, group) in surfaces.iter().enumerate() {
        for reference in &group.faces {
            let (b, face) = locate(st, named, reference, RefKind::Face)?;
            let at = match bodies.iter().position(|(n, _)| *n == b.name) {
                Some(i) => i,
                None => {
                    if !matches!(group.role, SurfaceRole::Ride { .. }) {
                        return Err(format!("`{reference}` is not a face of a part body: only faces to ride on may be on other bodies"));
                    }
                    helper_group.push((b.name.clone(), g + 1));
                    bodies.push((b.name.clone(), Vec::new()));
                    bodies.len() - 1
                }
            };
            let groups = &mut bodies[at].1;
            if groups.len() <= face {
                groups.resize(face + 1, 0);
            }
            if groups[face] != 0 && groups[face] != g + 1 {
                return Err(format!("`{reference}` is in two surface groups; a face may be in one only"));
            }
            groups[face] = g + 1;
        }
    }
    let records: Vec<(&solidcraft_kernel::Body, Vec<usize>)> = bodies
        .iter()
        .filter_map(|(name, groups)| {
            let b = st.body(name)?;
            // A helper body is ridden on whole.
            let groups = match helper_group.iter().find(|(n, _)| n == name) {
                Some((_, g)) => vec![*g; b.body.record().faces.len()],
                None => groups.clone(),
            };
            Some((&b.body, groups))
        })
        .collect();
    let tagged: Vec<(&solidcraft_kernel_api::record::brep::Brep, &[usize])> = records.iter().map(|(b, g)| (b.record(), &g[..])).collect();
    let surface_frame = SurfaceFrame::new(frame.origin, frame.x, frame.z).map_err(|e| e.to_string())?;
    let part = Part3d::read_grouped(&tagged, &surface_frame).map_err(|e| e.to_string())?;
    // The faces with no facets stay exact beside the facets: only they cost the slow search.
    let fast = facets_of(&records, &surface_frame, bound, caps).map(|(facets, bare, found)| {
        let mut rest = part.clone();
        rest.patches.retain(|p| bare.contains(&p.face));
        rest.unread.retain(|u| bare.contains(&u.face));
        // Which faces, for the note: the kind of surface and its size, the first few.
        let all: Vec<&solidcraft_kernel_api::record::brep::Face> = records.iter().flat_map(|(b, _)| b.record().faces.iter()).collect();
        let named: Vec<String> = bare
            .iter()
            .take(4)
            .map(|&f| {
                let kind =
                    all.get(f).map_or_else(String::new, |face| format!("{:?}", face.surface).chars().take_while(|c| c.is_alphanumeric()).collect());
                let size = rest
                    .patches
                    .iter()
                    .filter(|p| p.face == f)
                    .map(|p| p.bounds)
                    .chain(rest.unread.iter().filter(|u| u.face == f).map(|u| u.bounds))
                    .reduce(|a, b| a.union(&b))
                    .map_or_else(String::new, |b| {
                        format!(", {:.3} x {:.3} x {:.3} mm", b.max[0] - b.min[0], b.max[1] - b.min[1], b.max[2] - b.min[2])
                    });
                format!("face {f} ({kind}{size})")
            })
            .collect();
        (Mixed { facets, rest }, bare.len(), named.join("; "), found)
    });
    Ok((part, fast, bodies.into_iter().map(|(n, _)| n).collect()))
}

/// The share of an operation's tolerance its facets may stand off the true faces: the tool is
/// grown by as much again, so the two together take a quarter of the tolerance.
const FACET_SHARE: f64 = 0.125;

/// `bodies`' faces as facets in `frame`, each in its face's group, and the faces the mesher gave
/// no triangles (numbered as [`Part3d::read_grouped`] numbers them: body after body); `None`
/// when a body could not be meshed at all. With `caps`, the openings it names are capped among them.
pub(super) fn facets_of(
    bodies: &[(&solidcraft_kernel::Body, Vec<usize>)],
    frame: &SurfaceFrame,
    bound: f64,
    caps: Option<Caps<'_>>,
) -> Result<(Facets, Vec<usize>, Found), String> {
    if !(bound.is_finite() && bound > 0.0) {
        return Err(format!("the facet size {bound} is not usable"));
    }
    let mut triangles = Vec::new();
    let mut bare = Vec::new();
    let mut base = 0;
    // What the facets really stand within: the chord asked, or the mesher's floor on a long body.
    let mut stands_within = bound;
    let mut edge_gap: f64 = 0.0;
    let stop = solidcraft_kernel::stop_token();
    let stopped = |n: usize| n.is_multiple_of(4096) && stop.as_ref().is_some_and(|s| s.is_cancelled());
    for (body, groups) in bodies {
        let mesh = body.mesh_stopping(&solidcraft_kernel::MeshTolerance::chord(bound)).map_err(|e| e.to_string())?;
        // The mesher puts a face's edge nodes on the edge's own curve, which on an imported body
        // may stand off the face's own edge by up to the edge's tolerance: measured, never
        // assumed (Verify Vera on #582), and added on top of the facets' own bound.
        let gap = edges_off_faces(body);
        edge_gap = edge_gap.max(gap);
        stands_within = stands_within.max(solidcraft_cam_surface::facets::meshed_bound(bound, body.size()) + gap);
        if mesh.triangles.len() != mesh.tri_face.len() {
            return Err("the mesher did not say which face each triangle is on".into());
        }
        let faces = body.record().faces.len();
        let mut seen = vec![false; faces];
        let at = |i: u32| {
            let p = mesh.positions.get(i as usize)?;
            let q = frame.map([p.x, p.y, p.z, 1.0]);
            Some([q[0], q[1], q[2]])
        };
        for (n, (t, face)) in mesh.triangles.iter().zip(&mesh.tri_face).enumerate() {
            if stopped(n) {
                return Err("stopped".into());
            }
            let face = *face as usize;
            let (Some(mark), Some(a), Some(b), Some(c)) = (seen.get_mut(face), at(t[0]), at(t[1]), at(t[2])) else {
                return Err("the mesher gave a triangle that names no face or corner".into());
            };
            *mark = true;
            triangles.push(([a, b, c], groups.get(face).copied().unwrap_or(0)));
        }
        bare.extend(seen.iter().enumerate().filter(|(_, s)| !**s).map(|(i, _)| base + i));
        base += faces;
    }
    let mut found = Found { gap: edge_gap, ..Found::default() };
    if let Some(Caps { ride, undrilled, group }) = caps {
        let part: Vec<[[f64; 3]; 3]> = triangles.iter().map(|(t, _)| *t).collect();
        // The mesher gives faces that share an edge the same corners along it.
        let weld = 0.05 * bound;
        if let Some(width) = ride {
            let (over, n) = solidcraft_cam_surface::caps::openings_counted(&part, width, weld);
            found.ridden = n;
            triangles.extend(over.into_iter().map(|t| (t, group)));
        }
        if let Some(filled) = undrilled {
            // A hole picked to be cut, by itself or in a surface group.
            let named: Vec<[[f64; 3]; 3]> = triangles.iter().filter(|(_, g)| *g != 0 && *g != group).map(|(t, _)| *t).collect();
            // A hole that is ridden over anyway is not covered twice.
            let (over, n, widest) = solidcraft_cam_surface::caps::undrilled(&part, &named, weld, ride.unwrap_or(0.0), filled);
            found.covered = (n, widest);
            triangles.extend(over.into_iter().map(|t| (t, group)));
        }
    }
    Ok((Facets::new(triangles, stands_within).map_err(|e| e.to_string())?, bare, found))
}

/// A tolerance stated so small that the B-rep's own promise (an edge and its vertices lie within
/// their tolerance of the faces they bound) is taken as it stands instead of measured: a body
/// made here. Anything larger (an imported body) is measured.
const STATED_NEGLIGIBLE: f64 = 1e-6;

/// How far the body's edges stand off the faces they bound: the largest distance, over every use
/// of an edge by a face, from the edge's own curve (where the mesher puts the edge's nodes) to the
/// face's boundary there (the face's surface at the edge's pcurve, at the same parameter), and
/// from each of the edge's vertices to the face's boundary at that end (the mesher may take the
/// vertex as the end node): the gap between the facets' edge and the true face's edge, its corner
/// with the next face included. Measured where the edge or one of its vertices states more than
/// [`STATED_NEGLIGIBLE`] (an imported body: up to its edges' tolerance); elsewhere that stated
/// tolerance (a body made here). A use that cannot be evaluated counts as its stated tolerance,
/// doubled. Measured on every Generate (a few milliseconds on a plate), so nothing of the body is
/// kept after its design closes.
fn edges_off_faces(body: &solidcraft_kernel::Body) -> f64 {
    let rec = body.record();
    let stated: Vec<f64> = rec
        .edges
        .iter()
        .map(|e| e.vertices.iter().filter_map(|&v| rec.vertices.get(v as usize)).map(|v| v.tolerance).fold(e.tolerance, f64::max))
        .map(|t| if t.is_finite() { t } else { f64::INFINITY })
        .collect();
    let mut worst: f64 = 0.0;
    for face in &rec.faces {
        let mut surface = None;
        for lp in &face.loops {
            let solidcraft_kernel_api::record::brep::Loop::Edges { edges } = lp else { continue };
            for oe in edges {
                let Some(edge) = rec.edges.get(oe.edge as usize) else { continue };
                let said = stated.get(oe.edge as usize).copied().unwrap_or(f64::INFINITY);
                if said <= STATED_NEGLIGIBLE {
                    worst = worst.max(said);
                    continue;
                }
                // The edge's start and end vertices (one for a closed edge), where it has them.
                let ends = [edge.vertices.first(), edge.vertices.last()].map(|v| v.and_then(|&v| rec.vertices.get(v as usize)).map(|v| v.point));
                let s = surface.get_or_insert_with(|| solidcraft_kernel::probe::surface_eval(face.parameters()));
                let off = s.as_ref().and_then(|s| use_off_face(s, edge, &oe.pcurve, ends)).filter(|d| d.is_finite());
                worst = worst.max(off.unwrap_or(2.0 * said));
            }
        }
    }
    worst
}

/// Points first tried along an edge use, ends included; the use is then sampled every
/// [`USE_STEP`] along its length, from these at least and at most [`USE_MOST`].
const USE_FIRST: usize = 32;
/// Spacing (mm) of the points measured along an edge use: the gap between an edge and a face
/// changes slowly along it (two forms of one boundary), so a peak between points this close is
/// far below the tolerances it is measured against.
const USE_STEP: f64 = 0.5;
/// Most points measured along one edge use.
const USE_MOST: usize = 4096;

/// The farthest the edge's curve stands from the face's surface at the use's pcurve, at the same
/// parameter, and each of the edge's vertices (`ends`, in either order) from that surface point at
/// the end it is nearer; `None` where either does not evaluate.
fn use_off_face(
    surface: &solidcraft_kernel::probe::SurfaceEval,
    edge: &solidcraft_kernel_api::record::brep::Edge,
    pcurve: &solidcraft_kernel_api::record::brep::Curve2,
    ends: [Option<[f64; 3]>; 2],
) -> Option<f64> {
    let [t0, t1] = edge.interval;
    let dist = |a: [f64; 3], b: [f64; 3]| {
        let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
    };
    // The curve point and the face's boundary point at t.
    let at = |t: f64| -> Option<([f64; 3], [f64; 3])> {
        let c = solidcraft_kernel::curves::curve_point(edge.parameters(), t)?;
        let [u, v] = solidcraft_kernel::curves::pcurve_eval(pcurve, t)?;
        let (q, _, _) = solidcraft_kernel::probe::surface_derivs(surface, u, v)?;
        Some(([c.x, c.y, c.z], q))
    };
    let param = |k: usize, n: usize| if k == n { t1 } else { t0 + (t1 - t0) * k as f64 / n as f64 };
    let mut worst: f64 = 0.0;
    let mut length = 0.0;
    let mut last: Option<[f64; 3]> = None;
    let mut boundary_ends = [[0.0; 3]; 2];
    for k in 0..=USE_FIRST {
        let (c, q) = at(param(k, USE_FIRST))?;
        worst = worst.max(dist(c, q));
        if let Some(l) = last {
            length += dist(l, c);
        }
        last = Some(c);
        if k == 0 {
            boundary_ends[0] = q;
        } else if k == USE_FIRST {
            boundary_ends[1] = q;
        }
    }
    // Each vertex against the face's boundary point at the nearer end of the use: the edge's
    // vertices need not run the way its interval does.
    for v in ends.into_iter().flatten() {
        worst = worst.max(dist(v, boundary_ends[0]).min(dist(v, boundary_ends[1])));
    }
    let n = ((length / USE_STEP).ceil() as usize).clamp(USE_FIRST, USE_MOST);
    if n > USE_FIRST {
        for k in 1..n {
            let (c, q) = at(param(k, n))?;
            worst = worst.max(dist(c, q));
        }
    }
    Some(worst)
}

/// The tool with the operation's stock to leave on the part, and each surface group's own.
fn tool_stack(tool: &Tool, passes: &Passes, surfaces: &[SurfaceGroup]) -> Result<Stack, String> {
    let base = Offset { radial: passes.radial_stock_to_leave, axial: passes.axial_stock_to_leave, holder: 0.0 };
    let groups: Vec<Offset> = surfaces
        .iter()
        .map(|g| match g.role {
            SurfaceRole::Cut { radial_stock_to_leave, axial_stock_to_leave } => {
                Offset { radial: radial_stock_to_leave, axial: axial_stock_to_leave, holder: 0.0 }
            }
            SurfaceRole::Avoid { clearance } => Offset { radial: clearance, axial: clearance, holder: clearance },
            SurfaceRole::Ride { offset } => Offset { radial: offset, axial: offset, holder: offset },
        })
        .collect();
    Stack::grouped(tool, base, &groups).map_err(|e| e.to_string())
}

/// The boundary the tool's centre stays in, as closed loops of straight lines in the toolpath
/// frame's XY (outer loops counter-clockwise, holes clockwise).
fn boundary_loops(setup: &Setup, boundary: &Boundary3d, work_plane: Option<&([f64; 3], [f64; 3], [f64; 3])>) -> Result<Vec<Vec<[f64; 2]>>, String> {
    match boundary {
        Boundary3d::Stock => {
            let (lo, hi) = face::stock_extent(&setup.stock, work_plane).map_err(|e| e.to_string())?;
            Ok(vec![vec![[lo[0], lo[1]], [hi[0], lo[1]], [hi[0], hi[1]], [lo[0], hi[1]]]])
        }
        Boundary3d::Region { loops } => {
            if loops.is_empty() {
                return Err("the boundary has no loops".into());
            }
            Ok(loops.clone())
        }
        _ => Err("this boundary is read with the part".into()),
    }
}

/// The setup's stock as a prism: its outline seen from above, up to its top (a superset of the
/// stock), for entering from outside it.
struct StockPrism {
    regions: Vec<Region2>,
    top: f64,
    /// On a tilted plane, the stock's own edges in the toolpath's frame (empty when not tilted, or
    /// for a stock with no simple shape): what stands in a band of heights is read from them. The
    /// box round a tilted stock is mostly air, and roughing cut all of it (Finn's block,
    /// 2026-12-22).
    tilted: Vec<[[f64; 3]; 2]>,
}

impl StockPrism {
    /// The setup's `stock` seen along the tool axis: a bar standing along it is round, any other
    /// stock (or a tilted view) the box round it.
    fn of(stock: &Stock, work_plane: Option<&([f64; 3], [f64; 3], [f64; 3])>) -> Option<StockPrism> {
        let (lo, hi) = face::stock_extent(stock, work_plane).ok()?;
        let round = match stock {
            Stock::Cylinder { center, radius, .. } | Stock::Tube { center, outer_radius: radius, .. } if work_plane.is_none() => {
                Some((Vec2::new(center[0], center[1]), *radius))
            }
            _ => None,
        };
        let outer = match round {
            Some((center, radius)) if radius.is_finite() && radius > 0.0 => {
                Loop2 { segs: vec![Seg2::Arc { center, radius, start: 0.0, sweep: std::f64::consts::TAU }] }
            }
            _ => lines(&[[lo[0], lo[1]], [hi[0], lo[1]], [hi[0], hi[1]], [lo[0], hi[1]]]),
        };
        Some(StockPrism {
            regions: vec![Region2 { outer, holes: Vec::new() }],
            top: hi[2],
            tilted: work_plane.and_then(|w| stock_edges(stock, w)).unwrap_or_default(),
        })
    }

    /// Its outline grown by `by`: a bar's circle, or a box with its corners kept square.
    fn grown(&self, by: f64) -> Option<Vec<Region2>> {
        let outer = &self.regions.first()?.outer;
        if let [Seg2::Arc { center, radius, start, sweep }] = outer.segs.as_slice() {
            let arc = Seg2::Arc { center: *center, radius: radius + by, start: *start, sweep: *sweep };
            return Some(vec![Region2 { outer: Loop2 { segs: vec![arc] }, holes: Vec::new() }]);
        }
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for q in outer.segs.iter().map(solidcraft_math::Seg2Geom::start) {
            lo = [lo[0].min(q.x), lo[1].min(q.y)];
            hi = [hi[0].max(q.x), hi[1].max(q.y)];
        }
        let (lo, hi) = ([lo[0] - by, lo[1] - by], [hi[0] + by, hi[1] + by]);
        (lo[0] < hi[0] && lo[1] < hi[1])
            .then(|| vec![Region2 { outer: lines(&[[lo[0], lo[1]], [hi[0], lo[1]], [hi[0], hi[1]], [lo[0], hi[1]]]), holes: Vec::new() }])
    }
}

/// Sides of the prism that stands in for a round bar on a tilted plane, each touching it from
/// outside.
const BAR_SIDES: usize = 32;

/// The edges of a box, or of a prism round a bar, in the frame of the tilted `plane`.
fn stock_edges(stock: &Stock, plane: &([f64; 3], [f64; 3], [f64; 3])) -> Option<Vec<[[f64; 3]; 2]>> {
    let (ring, low, high): (Vec<[f64; 2]>, f64, f64) = match stock {
        Stock::Box { min, max, .. } => (vec![[min[0], min[1]], [max[0], min[1]], [max[0], max[1]], [min[0], max[1]]], min[2], max[2]),
        Stock::Cylinder { center, radius, z_min, z_max } | Stock::Tube { center, outer_radius: radius, z_min, z_max, .. } => {
            let half = std::f64::consts::PI / BAR_SIDES as f64;
            let r = radius / half.det_cos();
            let at = |k: usize| {
                let (s, c) = (2.0 * half * k as f64).det_sin_cos();
                [center[0] + r * c, center[1] + r * s]
            };
            ((0..BAR_SIDES).map(at).collect(), *z_min, *z_max)
        }
        _ => return None,
    };
    let axes = face::plane_axes(plane.1, plane.2).ok()?;
    let seen = |p: [f64; 2], z: f64| {
        let d = [p[0] - plane.0[0], p[1] - plane.0[1], z - plane.0[2]];
        axes.map(|u| d[0] * u[0] + d[1] * u[1] + d[2] * u[2])
    };
    let mut out = Vec::with_capacity(3 * ring.len());
    for (p, q) in ring.iter().zip(ring.iter().cycle().skip(1)) {
        out.push([seen(*p, low), seen(*q, low)]);
        out.push([seen(*p, high), seen(*q, high)]);
        out.push([seen(*p, low), seen(*p, high)]);
    }
    out.iter().flatten().flatten().all(|v| v.is_finite()).then_some(out)
}

/// The outline, counter-clockwise, of what stands between the heights `low` and `high` of the
/// convex body with these `edges`, seen along Z: round its corners in the band and the points
/// where its edges cross the band's two ends.
fn band_hull(edges: &[[[f64; 3]; 2]], low: f64, high: f64) -> Vec<[f64; 2]> {
    let mut pts: Vec<[f64; 2]> = Vec::new();
    for [a, b] in edges {
        for p in [a, b] {
            if p[2] >= low && p[2] <= high {
                pts.push([p[0], p[1]]);
            }
        }
        for z in [low, high] {
            if (a[2] - z) * (b[2] - z) < 0.0 {
                let t = (z - a[2]) / (b[2] - a[2]);
                pts.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]);
            }
        }
    }
    pts.sort_by(|p, q| p[0].total_cmp(&q[0]).then(p[1].total_cmp(&q[1])));
    pts.dedup_by(|p, q| (p[0] - q[0]).det_hypot(p[1] - q[1]) <= 1e-6);
    // The lower chain, then the upper one back (Andrew's monotone chain).
    let chain = |it: &mut dyn Iterator<Item = &[f64; 2]>| {
        let mut out: Vec<[f64; 2]> = Vec::new();
        for &p in it {
            while let [.., a, b] = out.as_slice()
                && (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]) <= 1e-9
            {
                out.pop();
            }
            out.push(p);
        }
        out.pop();
        out
    };
    let mut hull = chain(&mut pts.iter());
    hull.extend(chain(&mut pts.iter().rev()));
    hull
}

impl Remaining for StockPrism {
    fn section(&self, low: f64, high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        if low > self.top {
            return Ok(Vec::new());
        }
        if self.tilted.is_empty() {
            return Ok(self.regions.clone());
        }
        let hull = band_hull(&self.tilted, low, high.max(low));
        Ok(if hull.len() < 3 { Vec::new() } else { vec![Region2 { outer: lines(&hull), holes: Vec::new() }] })
    }
    fn top(&self) -> Option<f64> {
        Some(self.top)
    }
}

fn lines(lp: &[[f64; 2]]) -> Loop2 {
    let v = |p: [f64; 2]| Vec2::new(p[0], p[1]);
    Loop2 { segs: (0..lp.len()).map(|k| Seg2::Line { a: v(lp[k]), b: v(lp[(k + 1) % lp.len()]) }).collect() }
}

fn signed_area(lp: &[[f64; 2]]) -> f64 {
    (0..lp.len())
        .map(|k| {
            let (a, b) = (lp[k], lp[(k + 1) % lp.len()]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        * 0.5
}

/// The material an earlier operation left, from the simulation's in-process stock read in the
/// toolpath's frame, as `cam-toolpath`'s [`Remaining`]. Give it the stock of a run with
/// `StockModel::Conservative` (the copy for decisions: each tool shrunk before it removes
/// anything), never the centre copy: a strategy trusts it to say where material may be.
pub(crate) struct StockLeft<'a> {
    view: StockView<'a>,
    /// The stock's grid, mm.
    cell: f64,
    /// How far the conservative copy's material can reach past the real material in this view.
    skin: ConservativeSkin,
    /// Whether the view's X and Y lie along the stock's (either way round).
    square: bool,
    /// The stock's top in this view, once asked.
    top: std::sync::OnceLock<Option<f64>>,
}

impl<'a> StockLeft<'a> {
    /// `stock` (a conservative run's stock before the operation) read in the frame of an
    /// operation of `setup` with `work_plane` (3+2), or the WCS.
    pub(crate) fn new(stock: &'a InProcessStock, setup: &Setup, work_plane: Option<([f64; 3], [f64; 3], [f64; 3])>) -> Result<StockLeft<'a>, String> {
        let frame = plane_frame(&setup.wcs, work_plane).map_err(|e| e.to_string())?;
        // Straight down the stock's own Z, or straight up it in a flipped setup (turned about it
        // at most), the columns are read as they stand; any other view reads them tilted, which
        // shows more.
        let (a, b) = (frame.z, stock.frame.z);
        let straight_down = (a.x * b.x + a.y * b.y + a.z * b.z).abs() > 1.0 - 1e-9;
        let cell = stock.dexels.cell();
        let along = |p: Vec3, q: Vec3| (p.x * q.x + p.y * q.y + p.z * q.z).abs() > 1.0 - 1e-9;
        let square = straight_down && (along(frame.x, stock.frame.x) || along(frame.x, stock.frame.y));
        Ok(StockLeft { view: stock.view(&frame), cell, skin: conservative_skin(cell, straight_down), square, top: std::sync::OnceLock::new() })
    }

    /// How far a wall an earlier tool cut can show past where it is, across (the conservative
    /// copy's skin), a hundredth of a cell more for rounding.
    pub(crate) fn wall_skin(&self) -> f64 {
        self.skin.across + 0.01 * self.cell
    }

    /// Whether the view's X and Y lie along the stock's own.
    pub(crate) fn is_square(&self) -> bool {
        self.square
    }

    /// The heights the stock stands at over `(x, y)`, low to high: exact where nothing cut it, and
    /// up to [`Remaining::floor_skin`] more than is there where something did.
    pub(crate) fn upright(&self, x: f64, y: f64) -> Vec<(f64, f64)> {
        self.view.line(Vec3::new(x, y, 0.0), Vec3::Z)
    }

    /// Whether all that stands within `r` of `(x, y)` from `low` to `high` is foil, too thin to be
    /// there: a face cut to the very height a hole from the other side ended at can leave a layer
    /// as thick as the last digit of a number (Bill on small-45, 2026-12-25). `false` for a view
    /// turned from the stock's own axes, where the columns can't be read one by one.
    pub(crate) fn only_foil(&self, at: (f64, f64), r: f64, heights: (f64, f64), stop: Option<&AtomicBool>) -> bool {
        self.square && self.stands_in(at, r, heights, None, stop) == Some(false)
    }

    /// Whether more than foil stands within `r` of `(x, y)` from `low` to `high`, column by column;
    /// with `and`, only what stands in that stock too. `None` when it can't be told: heights no
    /// further apart than foil is thick, too many columns, or `stop`.
    pub(crate) fn stands_in(
        &self,
        (x, y): (f64, f64),
        r: f64,
        (low, high): (f64, f64),
        and: Option<&StockLeft<'_>>,
        stop: Option<&AtomicBool>,
    ) -> Option<bool> {
        /// The thinnest layer (mm; .0004 in) that counts.
        const FOIL: f64 = 0.01;
        /// The most places asked for across.
        const MOST: f64 = 2000.0;
        let across = (4.0 * r / self.cell).ceil().max(2.0);
        if across.is_nan() || across > MOST || (high - low).is_nan() || high - low <= 2.0 * FOIL {
            return None;
        }
        let steps = across as usize;
        let at = |i: usize| r * (2.0 * i as f64 / across - 1.0);
        for dx in (0..=steps).map(at) {
            if stopped(stop) {
                return None;
            }
            for dy in (0..=steps).map(at).filter(|dy| dx * dx + dy * dy <= r * r) {
                let here = self.upright(x + dx, y + dy);
                let also = and.map_or_else(|| vec![(low, high)], |other| other.upright(x + dx, y + dy));
                let thick = |a: &(f64, f64), b: &(f64, f64)| a.1.min(b.1).min(high) - a.0.max(b.0).max(low) > FOIL;
                if here.iter().any(|a| also.iter().any(|b| thick(a, b))) {
                    return Some(true);
                }
            }
        }
        Some(false)
    }
}

impl StockLeft<'_> {
    /// The height the stock stands at over one point, `Some(None)` for none there; `None` where it
    /// can't be read (a tilted view).
    pub(crate) fn top_over_point(&self, at: [f64; 2]) -> Option<Option<f64>> {
        StockTops::top_near(self, at[0], at[1], 0.0)
    }
}

impl StockTops for StockLeft<'_> {
    /// Over the disc (`cam_sim` `StockView::top_near`); a view the stock's top can't be read in
    /// (a tilted one) can't tell.
    fn top_near(&self, x: f64, y: f64, r: f64) -> Option<Option<f64>> {
        self.view.top_near(x, y, r).ok()
    }

    fn highest(&self) -> Option<f64> {
        Remaining::top(self)
    }
}

impl Remaining for StockLeft<'_> {
    /// A floor an earlier tool cut can still show this much of the conservative copy above it
    /// (`cam_sim::conservative_skin`, along the stock's Z in this view); a hundredth of a cell
    /// more for rounding.
    fn floor_skin(&self) -> f64 {
        self.skin.along + 0.01 * self.cell
    }

    /// A wall an earlier tool cut can still show this much sideways (the same skin, across).
    fn wall_skin(&self) -> f64 {
        self.skin.across + 0.01 * self.cell
    }

    /// The section's own sample squares of `tol`, each taken whole where it touches material:
    /// their diagonal when they lie square to the stock's columns, twice their side when the
    /// view is turned about Z.
    fn section_spread(&self, tol: f64) -> f64 {
        if self.square { std::f64::consts::SQRT_2 * tol.max(0.0) } else { 2.0 * tol.max(0.0) }
    }

    fn section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<Region2>, String> {
        // Never refused for size (George, 2026-12-07: a 10 x 8 in plate at 0.004 in was): a
        // section too big to sample at `tol` is sampled in larger squares. Every square touching
        // material is still taken whole, so the answer stays a superset of the material, only
        // up to a square wider; the heights are read exactly as before.
        let mut sample = tol;
        let regions = loop {
            match self.view.section_between(low, high, sample) {
                Err(solidcraft_cam_sim::SimError::TooMuchWork(_)) if sample < MAX_SAMPLE => sample = (sample * 1.5).min(MAX_SAMPLE),
                other => break other.map_err(|e| e.to_string())?,
            }
        };
        // The section comes as lines along the cells; fitted with lines and arcs that leave
        // nothing of it out (a superset stays a superset), so the clearing's region operations
        // take it.
        let fit = |lp: &Loop2, outer: bool| -> Loop2 {
            let mut corners: Vec<[f64; 2]> = lp
                .segs
                .iter()
                .filter_map(|s| match s {
                    Seg2::Line { a, .. } => Some([a.x, a.y]),
                    _ => None,
                })
                .collect();
            if corners.len() != lp.segs.len() || corners.len() < 3 {
                return lp.clone();
            }
            // The material on the loop's left: outer loops counter-clockwise, holes clockwise.
            if (signed_area(&corners) > 0.0) != outer {
                corners.reverse();
            }
            fit_band(&corners, tol, 0.0)
        };
        Ok(regions.iter().map(|r| Region2 { outer: fit(&r.outer, true), holes: r.holes.iter().map(|h| fit(h, false)).collect() }).collect())
    }

    /// Asked at every level and the same every time (the stock does not change while it is
    /// read), so it is worked out once.
    fn top(&self) -> Option<f64> {
        *self.top.get_or_init(|| self.view.top())
    }
}

#[cfg(test)]
#[path = "manufacture_surface_tests.rs"]
mod tests;
