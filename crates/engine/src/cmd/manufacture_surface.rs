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

use solidcraft_cam_sim::process::{ConservativeSkin, conservative_skin, plane_frame};
use solidcraft_cam_sim::{InProcessStock, StockView};
use solidcraft_cam_surface::band::EdgeBand;
use solidcraft_cam_surface::parallel::{self, Parallel};
use solidcraft_cam_surface::steep::{self, SteepShallow};
use solidcraft_cam_surface::{Frame as SurfaceFrame, Offset, Part3d, Stack, Stop, cusp};
use solidcraft_cam_toolpath::finish_feed::{self, FeedTool, RawTop, StockTops, Unknown};
use solidcraft_cam_toolpath::fixtures::{Fixtures, KeepOut};
use solidcraft_cam_toolpath::keep_clear::keep_moves_clear;
use solidcraft_cam_toolpath::outline::fit_band;
use solidcraft_cam_toolpath::remaining::Remaining;
use solidcraft_cam_toolpath::rough3d::{self, Rough3d};
use solidcraft_cam_toolpath::{Cutter, Feeds, Loop2, Region2, Seg2, Vec2, face};
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{
    Boundary3d, Finding, FindingKind, MoveKind, Operation, OperationKind, Passes, Setup, Strategy, SurfaceGroup, SurfaceRole, Tool, Toolpath,
};
use solidcraft_kernel::Solidcore;

use super::manufacture_ceiling::setup_ceiling;
use super::manufacture_toolpath::{Frame, RefKind, locate};

/// The largest square a section of the stock left is sampled in when the stock is too big for
/// the tolerance asked (mm): 4 million squares of it cover 100 m x 100 m.
const MAX_SAMPLE: f64 = 50.0;

/// Above a parallel pass's start, how high the plunge feed starts (mm): 0.1 in.
const PLUNGE_FROM: f64 = 2.54;

/// 3D adaptive roughing's levels worked out at the same time (George, 2026-12-07: a 10 x 8 in
/// plate sat for minutes, one level after another on one core): one level per core on the
/// kernel's own threads, since a level's clearing calls the kernel. The cores a level does not
/// take are shared out to the searches inside each level.
fn levels_at_once(n: usize, job: &(dyn Fn(usize) -> rough3d::LevelDone + Sync)) -> Vec<Option<rough3d::LevelDone>> {
    let cores = solidcraft_cam_par::threads().max(1);
    let lanes = cores.min(n).max(1);
    let inside = (cores / lanes).max(1);
    let items: Vec<usize> = (0..n).collect();
    solidcraft_kernel::map_on_threads(&items, lanes, |&i| solidcraft_cam_par::with_threads(inside, || job(i)))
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
    generate_3d_with(st, setups, setup, op, tool, stock, None, None, stop)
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
const WALL_LEFT: f64 = 0.31;

/// [`generate_3d`] among the setup's `fixtures` (George, 2026-12-16: "i want the fixture
/// components to be avoided by default using avoid distances set in the setup"): links rise over
/// them by the axial avoid distance; 3D Adaptive keeps every level, and the column it comes down
/// through, clear of them by the avoid distances; the finishing strategies drop every stretch that
/// comes within those distances (one `FixtureBlocked` per fixture, with the cutting length taken)
/// and link the gaps over them.
#[allow(clippy::too_many_arguments)]
pub(crate) fn generate_3d_with(
    st: &ModelState,
    setups: &[Setup],
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    stock: Option<&dyn Remaining>,
    fixtures: Option<&(dyn Fixtures + Sync)>,
    finish: Option<FinishFrom<'_>>,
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
        Strategy::Scallop3d { .. } => return Err("scallop finishing is not built yet".into()),
        Strategy::Pencil3d { .. } => return Err("pencil finishing is not built yet".into()),
        Strategy::Contour3d { .. } => return Err("3D contour finishing is not built yet".into()),
        _ => return Ok(None),
    };
    if !faces.is_empty() {
        return Err("choosing faces to machine is not built yet: leave the face list empty to machine the whole part, and use surface groups to keep the tool off faces".into());
    }
    if !(tolerance.is_finite() && tolerance > 0.0) {
        return Err(format!("the tolerance {tolerance} is not usable"));
    }
    let wcs = Frame::of_wcs(&setup.wcs)?;
    let frame = match work_plane {
        Some((o, x, z)) => Frame::new(wcs.point_out(o), wcs.dir_out(x), wcs.dir_out(z))?,
        None => wcs,
    };
    let (part, mut used) = read_part(st, setup, surfaces, &frame)?;
    let stack = tool_stack(tool, passes, surfaces)?;
    // Said on the toolpath: what was asked for and done another way.
    let mut asked: Vec<String> = Vec::new();
    let region = match boundary {
        Boundary3d::Part => {
            // The tool's centre may go a tool width (and the radial stock) outside the part's
            // outline: the outside walls are finished, and roughing has room to clear round
            // them (with only a radius there would be no room beside a wall).
            let grow = tool.diameter + passes.radial_stock_to_leave.max(0.0);
            let loops = solidcraft_cam_surface::silhouette::outline(&part, grow, stop).map_err(|e| e.to_string())?;
            if loops.is_empty() {
                asked.push("The part's outline could not be read: the stock was used as the boundary".to_string());
                boundary_loops(setup, &Boundary3d::Stock, work_plane.as_ref())?
            } else {
                loops
            }
        }
        _ => boundary_loops(setup, boundary, work_plane.as_ref())?,
    };
    let feeds = Feeds::of(op, tool).map_err(|e| e.to_string())?;
    // Finishing passes link over the stock and the fixtures as well as the part (Verify Vera,
    // 2026-12-06): the tip crosses at the operation's retract height or above all of them, the
    // tool's reach below its tip and the tolerance added.
    // The bodies the ceiling read (fixture bodies, a body stock) are what the toolpath was made
    // from too: a raised fixture makes it again (Verify Vera on #365).
    let ceiling = setup_ceiling(st, setups, setup, &frame)?;
    used.extend(ceiling.read.iter().cloned());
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

    let (moves, mut findings) = match strategy {
        Strategy::Adaptive3d { optimal_load, .. } => {
            let cutter = Cutter::of(tool).map_err(|e| e.to_string())?;
            let regions: Vec<Region2> = region.iter().map(|lp| Region2 { outer: lines(lp), holes: Vec::new() }).collect();
            // The Adaptive passes reach at most the tool's radius sideways: a larger optimal load
            // (Fusion's 0.6 in on a 3/4 bull) is cut at the radius and said, never refused
            // (George, 2026-12-08: Generate never refuses).
            let load_note = (optimal_load.is_finite() && *optimal_load > cutter.radius && cutter.radius > 0.0).then(|| {
                FindingKind::note("Optimal load {} is more than the tool's radius: cut at {}, the most this strategy takes", &[*optimal_load, cutter.radius])
            });
            let ae = if load_note.is_some() { cutter.radius } else { *optimal_load };
            let s = Rough3d {
                top: passes.top,
                bottom: passes.bottom,
                stepdown: passes.stepdown,
                ae,
                tolerance,
                ramp_angle: passes.ramp_angle,
                helix_diameter: passes.helix_diameter,
                // Links between pieces and levels cross at the retract height, raised over a
                // fixture or stock that stands above it (Verify Vera on #365), as finishing does.
                retract_height: link_z,
                clearance_height: passes.clearance_height.max(link_z),
                style: solidcraft_cam_toolpath::adaptive::FrontStyle::Sharp,
            };
            let got = rough3d::rough_among(&Solidcore, &part, &stack, cutter, &regions, &s, &feeds, stock, fixtures, stop, Some(&levels_at_once))
                .map_err(|e| e.to_string())?;
            let mut found = got.findings;
            if let Some(kind) = load_note {
                found.insert(0, Finding { at: got.moves.first().map_or([0.0; 3], |m| m.to), kind });
            }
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
            };
            let got = parallel::parallel(&part, &stack, &region, &s, stop).map_err(|e| e.to_string())?;
            (got.moves, got.findings)
        }
        Strategy::SteepShallow3d { slope, direction, cusp, overlap, shallow_angle, edge_band, .. } => {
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
                edge_band: (*edge_band > 0.0).then_some(EdgeBand { width: edge_band * tool.diameter, tool_diameter: tool.diameter }),
            };
            let got = steep::steep_shallow(&part, &stack, &region, &s, stop).map_err(|e| e.to_string())?;
            let mut findings = got.findings;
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
    // Finishing's rapids kept out of the stock left before it (Verify Vera, 2026-12-10).
    let mut moves = moves;
    if let Some(finish) = finish
        && matches!(strategy, Strategy::Parallel3d { .. } | Strategy::SteepShallow3d { .. })
    {
        feed_finishing(&mut moves, &mut findings, &finish, setup, work_plane.as_ref(), tool, &part, &stack, tolerance, feeds.plunge, stop)?;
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
    };
    Ok(Some((toolpath, used)))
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
    part: &Part3d,
    stack: &Stack,
    tolerance: f64,
    plunge_feed: f64,
    stop: Stop<'_>,
) -> Result<(), String> {
    let Some(first) = moves.first().map(|m| m.to) else { return Ok(()) };
    // The bare tool, its pieces from the tip up: the widest at or under each height.
    let bare = Stack::of(tool, 0.0).map_err(|e| e.to_string())?;
    let widest = |h: f64| bare.pieces.iter().filter(|p| p.lift <= h).map(|p| p.radius).fold(0.0_f64, f64::max);
    let part_clear = |from: [f64; 3], to: [f64; 3]| {
        let across = solidcraft_doc::manufacture::model::Move::linear(to, plunge_feed, solidcraft_doc::manufacture::model::MoveRole::LeadIn);
        solidcraft_cam_surface::verify::verify(part, stack, None, std::slice::from_ref(&across), Some(from), tolerance, stop).is_ok()
    };
    let feed_tool = FeedTool { widest: &widest, part_clear: &part_clear };
    let raw_top = || solidcraft_cam_toolpath::face::stock_extent(&setup.stock, work_plane).ok().map(|(_, hi)| hi[2]);
    // The stock left, where it can be read in this view (tried at the first point).
    let left = match finish {
        FinishFrom::Left { stock, leftover } if stock.top_near(first[0], first[1], widest(0.0)).is_some() => Some((*stock, *leftover)),
        _ => None,
    };
    let unread = match finish {
        FinishFrom::Unread(why) => Some(why.clone()),
        FinishFrom::Left { .. } if left.is_none() => Some("the stock can't be read in this operation's view".to_string()),
        FinishFrom::Left { .. } => None,
    };
    let fed = match (left, raw_top()) {
        (Some((stock, leftover)), _) => {
            let offset = stock.wall_skin() + WALL_LEFT + leftover.max(0.0);
            finish_feed::feed_into_stock(moves, stock, &feed_tool, PLUNGE_FROM, offset, plunge_feed)
        }
        (None, Some(top)) => {
            findings.push(Finding {
                at: first,
                kind: FindingKind::note(
                    format!(
                        "The stock left by the operations before could not be read ({}): plunges feed from above the raw stock's top. Check that the roughing has run",
                        unread.unwrap_or_default()
                    ),
                    &[],
                ),
            });
            finish_feed::feed_into_stock(moves, &RawTop(top), &feed_tool, PLUNGE_FROM, 0.0, plunge_feed)
        }
        (None, None) => {
            findings.push(Finding { at: first, kind: FindingKind::note("No stock could be read: every plunge feeds from the link height", &[]) });
            finish_feed::feed_into_stock(moves, &Unknown, &feed_tool, PLUNGE_FROM, 0.0, plunge_feed)
        }
    };
    if let Some(at) = fed.through {
        findings.insert(0, Finding { at, kind: FindingKind::UnroughedStock { length: fed.through_length } });
    }
    Ok(())
}

/// The part's faces in the toolpath's frame, each in its surface group (0 for the part's own, `g`
/// for `surfaces[g - 1]`), and the names of the bodies read. A helper body named only by a `Ride`
/// group is read whole, every face of it ridden on.
fn read_part(st: &ModelState, setup: &Setup, surfaces: &[SurfaceGroup], frame: &Frame) -> Result<(Part3d, Vec<String>), String> {
    let mut bodies: Vec<(String, Vec<usize>)> = Vec::new();
    for name in &setup.part_bodies {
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
            let (b, face) = locate(st, &setup.part_bodies, reference, RefKind::Face)?;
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
    Ok((part, bodies.into_iter().map(|(n, _)| n).collect()))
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
        Boundary3d::Part => Err("the part's outline is read with the part".into()),
        Boundary3d::Faces { .. } => Err("a boundary from the silhouette of faces is not built yet: use the stock or draw the boundary".into()),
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
        let along = |p: solidcraft_math::Vec3, q: solidcraft_math::Vec3| (p.x * q.x + p.y * q.y + p.z * q.z).abs() > 1.0 - 1e-9;
        let square = straight_down && (along(frame.x, stock.frame.x) || along(frame.x, stock.frame.y));
        Ok(StockLeft { view: stock.view(&frame), cell, skin: conservative_skin(cell, straight_down), square, top: std::sync::OnceLock::new() })
    }

    /// How far a wall an earlier tool cut can show past where it is, across (the conservative
    /// copy's skin), a hundredth of a cell more for rounding.
    pub(crate) fn wall_skin(&self) -> f64 {
        self.skin.across + 0.01 * self.cell
    }
}

impl StockTops for StockLeft<'_> {
    /// Over the disc (`cam_sim` `StockView::top_near`); a view the stock's top can't be read in
    /// (a tilted one) can't tell.
    fn top_near(&self, x: f64, y: f64, r: f64) -> Option<Option<f64>> {
        self.view.top_near(x, y, r).ok()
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
