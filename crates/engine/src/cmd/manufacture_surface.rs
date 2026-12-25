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
use solidcraft_cam_surface::blend::{self, Blend};
use solidcraft_cam_surface::facets::{Facets, Mixed};
use solidcraft_cam_surface::flow::{self, Cutters, Flow, FlowAlong, FlowFace};
use solidcraft_cam_surface::parallel::{self, Parallel};
use solidcraft_cam_surface::search::Surface;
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
    BlendOrder, Boundary3d, Finding, FindingKind, FlowLines, MoveKind, Operation, OperationKind, Passes, Setup, Strategy, SurfaceGroup, SurfaceRole,
    Tool, Toolpath,
};
use solidcraft_kernel::Solidcore;

use super::manufacture_ceiling::setup_ceiling;
use super::manufacture_toolpath::{Frame, RefKind, locate};

/// The largest square a section of the stock left is sampled in when the stock is too big for
/// the tolerance asked (mm): 4 million squares of it cover 100 m x 100 m.
const MAX_SAMPLE: f64 = 50.0;

/// Above a parallel pass's start, how high the plunge feed starts (mm): 0.1 in.
pub(crate) const PLUNGE_FROM: f64 = 2.54;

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
pub(crate) const WALL_LEFT: f64 = 0.31;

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
        Strategy::Flow3d { faces, passes, tolerance, surfaces, .. } | Strategy::Blend3d { faces, passes, tolerance, surfaces, .. } => {
            (faces, passes, *tolerance, &Boundary3d::Part, surfaces)
        }
        Strategy::Scallop3d { .. } => return Err("scallop finishing is not built yet".into()),
        Strategy::Pencil3d { .. } => return Err("pencil finishing is not built yet".into()),
        Strategy::Contour3d { .. } => return Err("3D contour finishing is not built yet".into()),
        _ => return Ok(None),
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
    if !is_flow && !faces.is_empty() {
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
    // Said on the toolpath: what was asked for and done another way.
    let mut asked: Vec<String> = Vec::new();
    let (part, facets, bodies) = read_part(st, setup, surfaces, &frame, FACET_SHARE * tolerance)?;
    // Stopped while meshing there are no facets: the exact faces are not the way on.
    if stop.flag().is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed)) {
        return Err(solidcraft_cam_surface::SurfaceError::Cancelled.to_string());
    }
    // The fast part where it could be made (George, 2026-12-08), else the exact faces.
    let exact = part;
    // The faces Flow or Blend follows, whichever surface groups they are in, and how low the tip
    // need go for them.
    let (follow, unread) = if is_flow { flow_faces(st, setup, &bodies, faces, &exact)? } else { (Vec::new(), 0) };
    let narrowed = if is_flow { narrowed_floor(&exact, &follow, passes, surfaces, tool, tolerance) } else { None };
    let passes = narrowed.as_ref().unwrap_or(passes);
    let part: &dyn Surface = match &facets {
        Ok((mixed, bare, named, gap)) => {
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
            &exact
        }
    };
    let stack = tool_stack(tool, passes, surfaces)?;
    let region = match boundary {
        // Flow's passes run on the picked faces and nowhere else: no outline is needed.
        _ if is_flow => Vec::new(),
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
        _ => boundary_loops(setup, boundary, work_plane.as_ref())?,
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
            let s = Rough3d {
                top: passes.top,
                bottom: passes.bottom,
                stepdown: passes.stepdown,
                ae: *optimal_load,
                tolerance,
                ramp_angle: passes.ramp_angle,
                helix_diameter: passes.helix_diameter,
                // Links between pieces and levels cross at the retract height, raised over a
                // fixture or stock that stands above it (Verify Vera on #365), as finishing does.
                retract_height: link_z,
                clearance_height: passes.clearance_height.max(link_z),
                style: solidcraft_cam_toolpath::adaptive::FrontStyle::Sharp,
            };
            let got = rough3d::rough_among(&Solidcore, part, &stack, cutter, &regions, &s, &feeds, stock, fixtures, stop, Some(&levels_at_once))
                .map_err(|e| e.to_string())?;
            (got.moves, got.findings)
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
                    guide_curve(st, setup, &c.start, "start", &frame_in, FACET_SHARE * tolerance)?,
                    guide_curve(st, setup, &c.end, "end", &frame_in, FACET_SHARE * tolerance)?,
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
            let got = steep::steep_shallow(part, &stack, &region, &s, stop).map_err(|e| e.to_string())?;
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
        && matches!(strategy, Strategy::Parallel3d { .. } | Strategy::Flow3d { .. } | Strategy::Blend3d { .. } | Strategy::SteepShallow3d { .. })
    {
        feed_finishing(&mut moves, &mut findings, &finish, setup, work_plane.as_ref(), tool, part, &stack, tolerance, feeds.plunge, stop)?;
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

/// The faces named by `faces` as Flow follows them: numbered as [`read_part`] numbers them (the
/// `bodies` in order, each one's faces in order), with the side the material is not on.
/// With them, how many of `faces` were left out because `part` could not read them; a face named
/// twice is followed once and is not one of those.
fn flow_faces(st: &ModelState, setup: &Setup, bodies: &[String], faces: &[String], part: &Part3d) -> Result<(Vec<FlowFace>, usize), String> {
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
        let (b, own) = locate(st, &setup.part_bodies, reference, RefKind::Face)?;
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
fn guide_curve(st: &ModelState, setup: &Setup, edges: &[String], which: &str, frame: &SurfaceFrame, sag: f64) -> Result<Vec<Vec<[f64; 3]>>, String> {
    if edges.is_empty() {
        return Err(format!("pick the {which} curve for Blend: edges of the picked faces"));
    }
    edges
        .iter()
        .map(|reference| {
            let (b, i) = locate(st, &setup.part_bodies, reference, RefKind::Edge)?;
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
    part: &dyn Surface,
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
        FinishFrom::Left { .. } if left.is_none() => Some("the stock can't be read in this toolpath's view".to_string()),
        FinishFrom::Left { .. } => None,
    };
    let stop = stop.flag().map_or(solidcraft_cam_toolpath::Stop::NEVER, solidcraft_cam_toolpath::Stop::on);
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

/// The part's faces in the toolpath's frame, each in its surface group (0 for the part's own, `g`
/// for `surfaces[g - 1]`), and the names of the bodies read. A helper body named only by a `Ride`
/// group is read whole, every face of it ridden on.
///
/// With them, the same faces as facets no further than `bound` from the true ones
/// ([`Facets`]), from the kernel's own mesher; `None` when any face could not be meshed (the
/// exact faces are then used: a face left out of the facets would be cut through).
fn read_part(
    st: &ModelState,
    setup: &Setup,
    surfaces: &[SurfaceGroup],
    frame: &Frame,
    bound: f64,
) -> Result<(Part3d, Result<(Mixed, usize, String, f64), String>, Vec<String>), String> {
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
    // The faces with no facets stay exact beside the facets: only they cost the slow search.
    let fast = facets_of(&records, &surface_frame, bound).map(|(facets, bare, gap)| {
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
        (Mixed { facets, rest }, bare.len(), named.join("; "), gap)
    });
    Ok((part, fast, bodies.into_iter().map(|(n, _)| n).collect()))
}

/// The share of an operation's tolerance its facets may stand off the true faces: the tool is
/// grown by as much again, so the two together take a quarter of the tolerance.
const FACET_SHARE: f64 = 0.125;

/// `bodies`' faces as facets in `frame`, each in its face's group, and the faces the mesher gave
/// no triangles (numbered as [`Part3d::read_grouped`] numbers them: body after body); `None`
/// when a body could not be meshed at all.
fn facets_of(bodies: &[(&solidcraft_kernel::Body, Vec<usize>)], frame: &SurfaceFrame, bound: f64) -> Result<(Facets, Vec<usize>, f64), String> {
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
    Ok((Facets::new(triangles, stands_within).map_err(|e| e.to_string())?, bare, edge_gap))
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
