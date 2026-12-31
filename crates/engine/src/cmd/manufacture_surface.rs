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
use solidcraft_cam_surface::blend::{self, Blend};
use solidcraft_cam_surface::facets::{Facets, Mixed};
use solidcraft_cam_surface::flow::{self, Cutters, Flow, FlowAlong, FlowFace};
use solidcraft_cam_surface::hop;
use solidcraft_cam_surface::parallel::{self, Parallel};
use solidcraft_cam_surface::search::Surface;
use solidcraft_cam_surface::steep::{self, SteepShallow};
use solidcraft_cam_surface::{Frame as SurfaceFrame, Offset, Part3d, Stack, Stop};
use solidcraft_cam_toolpath::floor_left::{floor_left, floors_with_no_room};
use solidcraft_cam_toolpath::outline::fit_band;
use solidcraft_cam_toolpath::remaining::Remaining;
use solidcraft_cam_toolpath::rough3d::{self, Rough3d};
use solidcraft_cam_toolpath::{Cutter, Feeds, Loop2, Region2, Seg2, Vec2, face};
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{
    BlendOrder, Boundary3d, BoundaryBy, Finding, FindingKind, FlowLines, Machine, Move, MoveKind, MoveRole, Operation, OperationKind, Passes, Setup,
    Stock, Strategy, SurfaceGroup, SurfaceRole, Tool, ToolKind, Toolpath,
};
use solidcraft_kernel::Solidcore;
use solidcraft_math::{Rigid3, Vec3};

use super::manufacture_ceiling::setup_ceiling;
use super::manufacture_stock_check::{no_holder, spindle_of};
use super::manufacture_toolpath::{Frame, RefKind, locate};

/// The largest square a section of the stock left is sampled in when the stock is too big for
/// the tolerance asked (mm): 4 million squares of it cover 100 m x 100 m.
const MAX_SAMPLE: f64 = 50.0;

/// Above a parallel pass's start, how high the plunge feed starts (mm): 0.1 in.
pub(crate) const PLUNGE_FROM: f64 = 2.54;

/// Above a 3D finishing pass's start, or above the stock read over it, how high the plunge feed
/// starts (mm): 0.02 in. A finish comes down thousands of times (2026-12-23: over 12,000 on one part),
/// so the last tenth of an inch at the plunge feed was most of its time.
pub(crate) const FINISH_FROM: f64 = 0.508;

/// 3D adaptive roughing's levels worked out at the same time (George, 2026-12-07: a 10 x 8 in
/// plate sat for minutes, one level after another on one core): one level per core on the
/// kernel's own threads, since a level's clearing calls the kernel. The cores the levels
/// do not take are shared out to the work inside each level, more to the last ones as the others end:
/// the first step over a vise's jaws took 343 s of 350 on a job in a vise (2026-12-26).
/// The calling thread runs no level: it waits, telling the progress bar how far the levels have got.
fn levels_at_once(n: usize, job: &(dyn Fn(usize) -> rough3d::LevelDone + Sync), wait: &mut dyn FnMut()) -> Vec<Option<rough3d::LevelDone>> {
    let cores = solidcraft_cam_par::threads().max(1);
    let lanes = cores.min(n).max(1);
    let crew = solidcraft_cam_par::Crew::new(n, lanes);
    let items: Vec<usize> = (0..n).collect();
    solidcraft_kernel::map_on_threads_watched(&items, lanes, |&i| crew.run(|| job(i)), wait)
}

/// A level's separate pieces planned at the same time, on the kernel's threads (their clearing
/// calls the kernel), with the cores [`levels_at_once`] left to each level (George, 2026-12-08:
/// his plate's 3D Adaptive used a third of his PC).
fn pieces_at_once(n: usize, job: &(dyn Fn(usize) + Sync)) {
    let items: Vec<usize> = (0..n).collect();
    solidcraft_kernel::map_on_threads(&items, solidcraft_cam_par::threads().max(1), |&i| job(i));
}

/// The 3D toolpath of `op` (with `tool`, in `setup`), and the bodies it read (for keeping it until
/// one of them changes); `None` when `op` is not a 3D strategy. `stock`: the material the
/// operations before left, for rest roughing (see [`StockLeft`]); `None` clears everything inside
/// the boundary. `setups`: the document's setups (for stock left by an earlier one, which links
/// stay above). `stop` ends it at the next level or pass and hears its progress (0 to 1).
///
/// It never refuses (George, 2026-12-08: "I want things to go through by default, the programmer
/// takes all responsibility for what gets sent out ... Same goes for generating toolpaths"): what
/// stops a 3D operation being made (a value it can't use, a strategy not built yet, a body it
/// can't read) gives an empty toolpath with a finding that says why, in the person's words. The
/// one error left is a stop: the person pressed Stop.
#[cfg_attr(not(test), allow(dead_code))]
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
    /// The radius to leave at the foot of walls drawn sharp.
    foot: Option<f64>,
}

/// How high the ridges may stand on a radius left by 3D Adaptive (mm): .004 in.
const FOOT_RIDGE: f64 = 0.1016;

/// What was added to a part's facets.
#[derive(Clone, Debug, Default)]
pub(super) struct Added {
    /// Openings capped to ride over.
    ridden: usize,
    /// Holes covered until they are drilled, and the widest of them.
    covered: (usize, f64),
    /// The floors with a radius at the foot of their walls, lowest first.
    feet: Vec<f64>,
}

/// [`generate_3d`] among the setup's fixtures: 3D Adaptive keeps every level clear of them by the
/// operation's avoid distances, and its retract and clearance heights over them; the finishing
/// strategies drop every stretch that comes within those distances and link over the fixtures.
/// `body_stock`: a stock body as it came, where `stock` doesn't read it (rest off); no path
/// depends on it, only whether 3D Adaptive goes straight down into it is judged on it. `machine`:
/// the one the setup runs on, whose spindle is kept off the part and the stock with the holder.
#[allow(clippy::too_many_arguments)]
pub(crate) fn generate_3d_with(
    st: &ModelState,
    setups: &[Setup],
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    stock: Option<&dyn Remaining>,
    body_stock: Option<&dyn Remaining>,
    fixtures: Option<&(dyn solidcraft_cam_toolpath::fixtures::Fixtures + Sync)>,
    filled: Option<Filled<'_>>,
    machine: Option<&Machine>,
    stop: Stop<'_>,
) -> Result<Option<(Toolpath, Vec<String>)>, String> {
    let flag = stop.flag();
    let made = make_3d(st, setups, setup, op, tool, stock, body_stock, fixtures, filled, machine, stop);
    // Asked for after the strategy answers too: a kernel call stopped halfway answers as if it had
    // found nothing or could not, and either would read as a finished toolpath with nothing in it.
    let stopped = flag.is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed));
    match made {
        Ok(None) => Ok(None),
        _ if stopped => Err(solidcraft_cam_surface::SurfaceError::Cancelled.to_string()),
        Err(why) => Ok(Some((nothing_made(op, tool, &why), Vec::new()))),
        made => made,
    }
}

/// The toolpath of an operation that could not be made: no moves, and one finding saying why, red.
fn nothing_made(op: &Operation, tool: &Tool, why: &str) -> Toolpath {
    let (spindle_rpm, coolant) = Feeds::of(op, tool).map_or((op.spindle_rpm, op.coolant), |f| (f.spindle_rpm, f.coolant));
    let work_plane = match &op.kind {
        OperationKind::Positional { origin, x_axis, z_axis, .. } => Some((*origin, *x_axis, *z_axis)),
        _ => None,
    };
    let text = format!("Nothing was cut: {why}");
    Toolpath {
        operation: op.id.clone(),
        tool: op.tool.clone(),
        spindle_rpm,
        coolant,
        work_plane,
        moves: Vec::new(),
        findings: vec![Finding { at: [0.0; 3], kind: FindingKind::NotMade { why: text, lengths: Vec::new() } }],
        control_profile: None,
    }
}

/// Why a 3D operation cut nothing, in shop words (its lengths `{}`, written in the reader's
/// units): the picked faces (`picked`, their lowest and highest point) or the part (`part`) lie
/// outside the heights asked (`top` and `bottom`, the stock's top and the operation's bottom as
/// set), or the heights left once narrowed to the picked faces (`passes`) leave no room; else no
/// pass met the part inside the boundary. A 3D Contour on faces all flatter than its slope
/// (`flat`: their steepest place and the slope, radians) says that, and a finish whose tool
/// touches above its tip (`corner`: its corner or ball radius) says how low the bottom height has
/// to go for it to reach the bottom of the faces (George's shop, 2026-12-23: a ball on a chamfer
/// with the chamfer's own heights gave nothing and said nothing).
fn nothing_cut(
    top: f64,
    bottom: f64,
    picked: Option<(f64, f64)>,
    passes: &Passes,
    part: Option<(f64, f64)>,
    flat: Option<(f64, f64)>,
    corner: f64,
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
        (Some(_), _) if let Some((steepest, slope)) = flat => FindingKind::NotMade {
            why: format!(
                "Nothing cut: the picked faces are at most {:.1} degrees from flat, and this toolpath cuts only what is steeper than its slope, {:.1} degrees; lower the slope, or use Parallel or Steep and Shallow",
                steepest.to_degrees(),
                slope.to_degrees()
            ),
            lengths: Vec::new(),
        },
        (Some((lo, _)), _) if corner > 0.0 && passes.bottom > lo - corner + 1e-6 => not_made(
            "Nothing cut: a ball or corner radius touches a sloped face above its tip, so the tip has to go lower than the face to cut it. The bottom height ({}) stops it; try a bottom height of {} ({} below the lowest of the picked faces)",
            &[passes.bottom, lo - corner, corner],
        ),
        _ => not_made(
            "Nothing cut: no pass met the part inside the boundary between the top ({}) and bottom ({}) heights; check the boundary, where the stock is placed and the heights",
            &[passes.top, passes.bottom],
        ),
    }
}

/// [`generate_3d`]'s work; an error says why nothing could be made.
#[allow(clippy::too_many_arguments)]
fn make_3d(
    st: &ModelState,
    setups: &[Setup],
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    stock: Option<&dyn Remaining>,
    body_stock: Option<&dyn Remaining>,
    fixtures: Option<&(dyn solidcraft_cam_toolpath::fixtures::Fixtures + Sync)>,
    filled: Option<Filled<'_>>,
    machine: Option<&Machine>,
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
        | Strategy::SteepShallow3d { faces, passes, tolerance, boundary, surfaces, .. }
        | Strategy::Contour3d { faces, passes, tolerance, boundary, surfaces, .. } => (faces, passes, *tolerance, boundary, surfaces),
        Strategy::Flow3d { faces, passes, tolerance, surfaces, .. } | Strategy::Blend3d { faces, passes, tolerance, surfaces, .. } => {
            (faces, passes, *tolerance, &Boundary3d::Part, surfaces)
        }
        Strategy::Scallop3d { .. } => return Err("scallop finishing is not built yet".into()),
        Strategy::Pencil3d { .. } => return Err("pencil finishing is not built yet".into()),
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
    // Warnings about what was asked for and done another way.
    let mut asked = Vec::new();
    // Said in red where the machine's spindle could not be kept off anything.
    let mut unchecked: Option<Finding> = None;
    // The same, with lengths written in the reader's units (`{}` in the text).
    let mut measured: Vec<(String, Vec<f64>)> = Vec::new();
    if !(tolerance.is_finite() && tolerance > 0.0) {
        return Err(format!("the tolerance {tolerance} is not usable"));
    }
    let wcs = Frame::of_wcs(&setup.wcs)?;
    let frame = match work_plane {
        Some((o, x, z)) => Frame::new(wcs.point_out(o), wcs.dir_out(x), wcs.dir_out(z))?,
        None => wcs,
    };
    // Openings to ride over (George, 2026-12-09: "avoid holes if i want"): capped among the
    // facets, in a group of their own that is ridden on.
    let cap = match strategy {
        Strategy::Parallel3d { cap_openings, .. } | Strategy::SteepShallow3d { cap_openings, .. } | Strategy::Adaptive3d { cap_openings, .. } => {
            *cap_openings
        }
        _ => None,
    };
    // Holes the stock still fills (2026-12-23): covered until they are drilled.
    let undrilled = match strategy {
        Strategy::Parallel3d { cover_undrilled: true, .. }
        | Strategy::SteepShallow3d { cover_undrilled: true, .. }
        | Strategy::Adaptive3d { cover_undrilled: true, .. } => filled,
        _ => None,
    };
    let mut with_caps = surfaces.clone();
    // Faces picked to machine (Fusion's machining surfaces; a countersink's cone, Paul's trial part
    // look-alike, 2026-12-19): a group of their own at the operation's stock, so they can be told
    // from the rest. The rest of the part is still read, so the tool never cuts into it.
    // A face already in a surface group keeps that group's role, and is not machined on its own.
    let grouped: Vec<&String> = surfaces.iter().flat_map(|g| g.faces.iter()).collect();
    let own: Vec<String> = faces.iter().filter(|f| !grouped.contains(f)).cloned().collect();
    let picked_group = if own.is_empty() {
        if !faces.is_empty() && !is_flow {
            asked.push("The faces picked to machine are all in surface groups: the whole part was machined".to_string());
        }
        None
    } else {
        with_caps.push(SurfaceGroup {
            faces: own,
            role: SurfaceRole::Cut { radial_stock_to_leave: passes.radial_stock_to_leave, axial_stock_to_leave: passes.axial_stock_to_leave },
        });
        Some(with_caps.len())
    };
    if cap.is_some() || undrilled.is_some() {
        // A finish rides on them. Roughing leaves over them the stock it leaves on the part, so no
        // level cuts deeper over a hole than beside it.
        let role = match strategy {
            Strategy::Adaptive3d { .. } => {
                SurfaceRole::Cut { radial_stock_to_leave: passes.radial_stock_to_leave, axial_stock_to_leave: passes.axial_stock_to_leave }
            }
            _ => SurfaceRole::Ride { offset: 0.0 },
        };
        with_caps.push(SurfaceGroup { faces: Vec::new(), role });
    }
    let surfaces = &with_caps;
    let mut clock = solidcraft_cam_surface::stage_times::Clock::new("3D toolpath");
    // The radius to leave where the part is drawn sharp: only one bigger than the tool leaves by itself.
    let foot = match strategy {
        Strategy::Adaptive3d { corner_to_leave: Some(r), .. } if *r > tool.round_end() + tolerance => Some(*r),
        _ => None,
    };
    // The stock to leave over a radius makes it smaller by as much: the radius is what stands in the
    // stock, as the tool's own corner leaves it.
    let kept = passes.radial_stock_to_leave.min(passes.axial_stock_to_leave).max(0.0);
    let caps = (cap.is_some() || undrilled.is_some() || foot.is_some()).then_some(Caps {
        ride: cap,
        undrilled,
        group: surfaces.len(),
        foot: foot.map(|r| r + kept),
    });
    let (part, facets, used) = read_part(st, &model.bodies, surfaces, &frame, FACET_SHARE * tolerance, caps)?;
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
    clock.lap("read the part (faces and facets)");
    // The fast part where it could be made (George, 2026-12-08), else the exact faces.
    let exact = part;
    // The faces Flow or Blend follows, whichever surface groups they are in.
    let follow = if is_flow { flow_faces(st, &model.bodies, &used, faces, &exact)? } else { Vec::new() };
    let followed = |face: usize| follow.iter().any(|f| f.face == face);
    // The picked faces alone: their outline is the boundary, their heights the passes' band.
    let picked: Option<Part3d> = if is_flow {
        let mut p = exact.clone();
        p.patches.retain(|q| followed(q.face));
        p.unread.clear();
        Some(p)
    } else {
        picked_group.map(|g| {
            let mut p = exact.clone();
            p.patches.retain(|q| q.group == g);
            p.unread.retain(|u| u.group == g);
            p
        })
    };
    // The most stock left on top of any picked face: a face in a surface group keeps that group's.
    let on_top = picked.iter().flat_map(|p| &p.patches).filter_map(|q| surfaces.get(q.group.checked_sub(1)?)).fold(
        passes.axial_stock_to_leave.max(0.0),
        |most, g| match g.role {
            SurfaceRole::Cut { axial_stock_to_leave, .. } => most.max(axial_stock_to_leave),
            SurfaceRole::Avoid { clearance: up } | SurfaceRole::Ride { offset: up } => most.max(up),
        },
    );
    let narrowed;
    // The heights as asked, and the picked faces' heights, for saying why nothing was cut.
    let (asked_top, asked_bottom) = (passes.top, passes.bottom);
    let picked_heights = picked.as_ref().and_then(Part3d::bounds).map(|b| (b.min[2], b.max[2]));
    let passes = match picked.as_ref().and_then(Part3d::bounds) {
        Some(b) => {
            // The tool's tip stands no higher than the faces' top (and the stock on it), and no
            // more than a tool width under their lowest point (a round or pointed end touches
            // above its tip).
            let reach = tool.diameter + on_top + tolerance;
            narrowed = if matches!(strategy, Strategy::Adaptive3d { .. }) {
                // Roughing cuts all the stock standing over the faces, from the top down, and
                // stops at their lowest point (Finn, 2026-12-22: a pocket's floor picked cut
                // nothing, the levels starting at the floor itself).
                let lowest = Some(b.min[2] + passes.axial_stock_to_leave.max(0.0)).filter(|z| *z < passes.top - tolerance);
                Passes { bottom: passes.bottom.max(lowest.unwrap_or(passes.bottom)), ..passes.clone() }
            } else {
                Passes { top: passes.top.min(b.max[2] + on_top + tolerance), bottom: passes.bottom.max(b.min[2] - reach), ..passes.clone() }
            };
            &narrowed
        }
        None => {
            if picked.is_some() && !is_flow {
                asked.push("The faces picked to machine could not be read: the whole part was machined".to_string());
            }
            passes
        }
    };
    let part: &dyn Surface = match &facets {
        Ok((mixed, bare, named, Added { ridden, covered: (covered, widest), feet })) => {
            if let Strategy::Adaptive3d { corner_to_leave: Some(r), .. } = strategy
                && *r < tool.round_end() - tolerance
            {
                measured
                    .push(("A {} corner radius is smaller than the tool's own, so the tool's {} is left".to_string(), vec![*r, tool.round_end()]));
            }
            if let Some(r) = foot
                && feet.is_empty()
            {
                measured.push(("No sharp corner between a wall and a flat floor was found to leave a {} radius in".to_string(), vec![r]));
            }
            if let Some(w) = cap {
                measured.push((
                    match ridden {
                        0 => "No closed openings up to {} wide were found to ride over".to_string(),
                        n => format!("Rode over {n} opening(s) up to {{}} wide instead of dropping in"),
                    },
                    vec![w],
                ));
            }
            if *covered > 0 {
                let said = match covered {
                    // Roughing the whole block again: nothing before it is read.
                    1 if matches!(strategy, Strategy::Adaptive3d { rest: false, .. }) => {
                        "1 hole was passed over ({} wide): with Rest off it is taken as not drilled yet".to_string()
                    }
                    n if matches!(strategy, Strategy::Adaptive3d { rest: false, .. }) => {
                        format!("{n} holes were passed over (the widest {{}}): with Rest off they are taken as not drilled yet")
                    }
                    1 if matches!(strategy, Strategy::Adaptive3d { .. }) => "1 hole not drilled yet was passed over ({} wide)".to_string(),
                    n if matches!(strategy, Strategy::Adaptive3d { .. }) => {
                        format!("{n} holes not drilled yet were passed over (the widest {{}})")
                    }
                    1 => "1 hole not drilled yet was passed over ({} wide). Drill it first to finish the part with it open.".to_string(),
                    n => format!("{n} holes not drilled yet were passed over (the widest {{}}). Drill them first to finish the part with them open."),
                };
                measured.push((said, vec![*widest]));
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
            asked.push(format!("The part could not be turned into facets ({why}): the slower exact method was used for this toolpath"));
            if cap.is_some() {
                asked.push("Openings could not be capped without facets: the tool drops into them".to_string());
            }
            if let Some(r) = foot {
                measured.push(("The {} corner radius could not be left on this part: the tool's own radius is left".to_string(), vec![r]));
            }
            &exact
        }
    };
    let held = real.map(|real| solidcraft_cam_surface::in_place::InPlace { model: part, part: real });
    let part: &dyn Surface = held.as_ref().map_or(part, |h| h);
    // Finishing picked faces cuts only where the tool touches one of them.
    let alone = picked
        .as_ref()
        .filter(|p| outlined_is_picked(Some(p)) && !matches!(strategy, Strategy::Adaptive3d { .. }))
        .map(|p| solidcraft_cam_surface::picked::Picked { whole: part, picked: p });
    let part: &dyn Surface = match &alone {
        Some(p) => p,
        None => part,
    };
    // How far past a line the center goes for the tool to reach what stands on it, as past the part's
    // own outline below.
    let past_line = if matches!(strategy, Strategy::Adaptive3d { .. }) {
        tool.diameter + passes.radial_stock_to_leave.max(0.0)
    } else {
        0.5 * tool.diameter + passes.radial_stock_to_leave.max(0.0) + 2.0 * tolerance
    };
    let by_contact = matches!(
        strategy,
        Strategy::Parallel3d { boundary_by: BoundaryBy::Contact, .. }
            | Strategy::SteepShallow3d { boundary_by: BoundaryBy::Contact, .. }
            | Strategy::Contour3d { boundary_by: BoundaryBy::Contact, .. }
    );
    // A box, circle, chain or outline is worked out from the design, then held to as one drawn there would be.
    let worked_out = match boundary {
        Boundary3d::Faces { faces } => {
            let grow = if by_contact { 0.0 } else { past_line };
            Some(super::manufacture_boundary::outline_of(st, &model.bodies, faces, &frame, FACET_SHARE * tolerance, grow, stop)?)
        }
        _ => match super::manufacture_boundary::from_picks(st, &model.bodies, boundary, &frame, stop) {
            Some(read) => Some(Boundary3d::Region { loops: read.map_err(|e| e.why)?.loops }),
            None => None,
        },
    };
    let boundary = worked_out.as_ref().unwrap_or(boundary);
    let drawn = shared_edges(boundary);
    let boundary = drawn.as_ref().unwrap_or(boundary);
    // A drawn boundary by the contact point: cut only where the tool touches inside its loops.
    let within = match boundary {
        Boundary3d::Region { loops } if by_contact && !loops.is_empty() => Some(loops.as_slice()),
        _ => None,
    };
    // Only some slopes: cut only where the tool touches a face that steep.
    let slopes = match strategy {
        Strategy::Parallel3d { slope_from, slope_to, .. } | Strategy::SteepShallow3d { slope_from, slope_to, .. } => [*slope_from, *slope_to],
        Strategy::Contour3d { slope_to, .. } => [0.0, *slope_to],
        _ => [0.0, std::f64::consts::FRAC_PI_2],
    };
    let slopes = (slopes[0] > 0.0 || slopes[1] < std::f64::consts::FRAC_PI_2).then_some(slopes);
    // No lower than the part's own lower edge at each place, or the distance typed past it.
    let past = match strategy {
        Strategy::SteepShallow3d { past_part, .. } | Strategy::Contour3d { past_part, .. } | Strategy::Adaptive3d { past_part, .. } => *past_part,
        _ => None,
    };
    let off = surfaces.iter().map(|g| offset_of(g).radial).fold(passes.radial_stock_to_leave, f64::max).max(0.0);
    let past = match (past, &facets) {
        (Some(past), Ok((mixed, ..))) => Some(solidcraft_cam_surface::past::PastPart { part: &mixed.facets, past, off }),
        (Some(_), Err(_)) => {
            asked.push("The part's own lower edge could not be read: the passes go down to the bottom height everywhere".to_string());
            None
        }
        (None, _) => None,
    };
    let touched = (within.is_some() || slopes.is_some() || past.is_some()).then_some(solidcraft_cam_surface::picked::TouchedWithin {
        whole: part,
        region: within,
        slopes,
        past,
    });
    let part: &dyn Surface = match &touched {
        Some(t) => t,
        None => part,
    };
    let mut stack = tool_stack(tool, passes, surfaces)?;
    if let Some(machine) = machine {
        // The highest thing there, for whether the spindle comes down to it at all.
        let tops = [
            part.bounds().map(|b| b.max[2]),
            real.and_then(|p| p.bounds()).map(|b| b.max[2]),
            StockPrism::of(&setup.stock, work_plane.as_ref()).map(|p| p.top),
            stock.and_then(Remaining::top),
            body_stock.and_then(Remaining::top),
            fixtures.and_then(solidcraft_cam_toolpath::fixtures::Fixtures::top),
        ];
        let highest = tops.into_iter().flatten().filter(|t| t.is_finite()).fold(passes.top, f64::max);
        match spindle_rings(machine, tool, highest - (passes.bottom - stack.below_tip())) {
            Spindle::Clear => {}
            Spindle::Rings(rings, guess) => {
                let clear: Vec<f64> = surfaces.iter().map(|g| offset_of(g).holder).collect();
                stack = stack.under_spindle(&rings, &clear);
                if guess {
                    asked.push(format!(
                        "The size of the {}'s spindle is a guess, not measured, and it is taken as round, as wide as its corners",
                        machine.name
                    ));
                }
            }
            Spindle::NoShape(why) => asked.push(why),
            Spindle::Unknown(why) => {
                unchecked = Some(Finding { at: [0.0, 0.0, passes.bottom], kind: FindingKind::LeftUncut { why, lengths: Vec::new() } })
            }
        }
    }
    // Whose outline bounds the tool: the picked faces', else the whole part's.
    let outlined: &dyn Surface = match picked.as_ref() {
        Some(p) if outlined_is_picked(Some(p)) => p,
        _ => part,
    };
    // Picked faces are machined alone: their outline bounds the tool whatever boundary the
    // operation was saved with (a saved operation reads the stock; a new one the part), except a
    // region drawn or worked out from picks, or a box round the stock, set on purpose.
    let boundary = match (boundary, outlined_is_picked(picked.as_ref())) {
        (Boundary3d::Stock | Boundary3d::Part, true) => &Boundary3d::Part,
        _ => boundary,
    };
    let region = match boundary {
        // Flow's passes run on the picked faces and nowhere else: no outline is needed.
        _ if is_flow => Vec::new(),
        Boundary3d::Part => {
            // The tool's centre may go a tool width (and the radial stock) outside the part's
            // outline: the outside walls are finished, and roughing has room to clear round
            // them (with only a radius there would be no room beside a wall).
            // Finishing stops at the part's top edge (George, 2026-12-09: "this should just go
            // around"): its centre goes a radius (and the stock and tolerance) outside the
            // outline, where the tool still rests on the edge, and the outside walls are finished
            // by passes round them; past that its passes would drop down beside the part.
            let grow = past_line;
            // Finishing picked faces, what a ring of them goes round is another surface: left out.
            let around = outlined_is_picked(picked.as_ref()) && !matches!(strategy, Strategy::Adaptive3d { .. });
            let read = if around { solidcraft_cam_surface::silhouette::outline_with_holes } else { solidcraft_cam_surface::silhouette::outline };
            let loops = read(outlined, grow, stop).map_err(|e| e.to_string())?;
            if loops.is_empty() {
                asked.push("The part's outline could not be read: the stock was used as the boundary".to_string());
                boundary_loops(setup, &Boundary3d::Stock, work_plane.as_ref())?
            } else {
                loops
            }
        }
        Boundary3d::Around => {
            // The tool's edge passes outside the stock and a tool width outside the part's
            // outline, on every side: one box round both.
            let reach = 0.5 * tool.diameter + passes.radial_stock_to_leave.max(0.0) + tolerance;
            let mut lo = [f64::INFINITY; 2];
            let mut hi = [f64::NEG_INFINITY; 2];
            let mut take = |p: [f64; 2], d: f64| {
                for k in 0..2 {
                    lo[k] = lo[k].min(p[k] - d);
                    hi[k] = hi[k].max(p[k] + d);
                }
            };
            if let Ok(stock) = boundary_loops(setup, &Boundary3d::Stock, work_plane.as_ref()) {
                stock.iter().flatten().for_each(|p| take(*p, reach));
            }
            let grow = tool.diameter + passes.radial_stock_to_leave.max(0.0);
            solidcraft_cam_surface::silhouette::outline(part, grow, stop).map_err(|e| e.to_string())?.iter().flatten().for_each(|p| take(*p, 0.0));
            if !(lo[0] < hi[0] && lo[1] < hi[1]) {
                return Err("neither the stock nor the part's outline could be read to go round them".into());
            }
            vec![vec![[lo[0], lo[1]], [hi[0], lo[1]], [hi[0], hi[1]], [lo[0], hi[1]]]]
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
    clock.lap("boundary (part outline)");
    let feeds = Feeds::of(op, tool).map_err(|e| e.to_string())?;
    // Finishing passes link over the stock and the fixtures as well as the part (Verify Vera,
    // 2026-12-06): the tip crosses at the operation's retract height or above all of them, the
    // tool's reach below its tip and the tolerance added.
    let link_z = match setup_ceiling(st, setups, setup, &frame)?.top {
        Some(top) => passes.retract_height.max(top + stack.below_tip() + tolerance),
        None => passes.retract_height,
    };
    // And over the fixtures by the axial avoid distance (George, 2026-12-16: fixtures avoided
    // by default by the setup's avoid distances).
    let link_z = match fixtures {
        // Those the operation ignores too: its cuts are not kept off them, its links go over them.
        Some(f) => solidcraft_cam_toolpath::fixtures::KeepOut::clearance_over(f, link_z),
        None => link_z,
    };
    // And over the bodies machined where they aren't the setup's part.
    let link_z = match part.bounds().filter(|_| !model.is_part) {
        Some(b) => link_z.max(b.max[2] + stack.below_tip() + tolerance),
        None => link_z,
    };
    clock.lap("link height (over stock and fixtures)");

    let (moves, mut findings) = match strategy {
        Strategy::Adaptive3d { optimal_load, fine_stepdown, flats, rest, new_passes, between_passes, .. } => {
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
            // Up a radius left at the foot of the walls, in steps that leave next to nothing on it.
            let left = passes.axial_stock_to_leave.max(0.0);
            let up = foot.map(|r| solidcraft_cam_surface::foot_radius::steps(r, tool.round_end(), FOOT_RIDGE)).unwrap_or_default();
            let ends = past.as_ref().map(|p| p.stops(stop)).transpose().map_err(|e| e.to_string())?.unwrap_or_default();
            let feet: Vec<f64> =
                facets.iter().flat_map(|(.., added)| &added.feet).flat_map(|z| up.iter().map(move |h| z + left + h)).chain(ends).collect();
            // The setup's own stock seen from above, up to its top.
            let prism = StockPrism::of(&setup.stock, work_plane.as_ref());
            // Within the stock, the tool's edge reaches the stock's edge from outside: its
            // center goes a radius past it. Held inside, it could not come round a part nearly
            // as wide as its bar (George's 1.0 round bar, 2026-12-22: nothing cut, or only the
            // level over the part). What it reaches past the stock is air, and not cut.
            let past = match (boundary, &prism) {
                (Boundary3d::Stock, Some(p)) => p.grown(cutter.radius + tolerance),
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
            let load_note = (optimal_load.is_finite() && *optimal_load > most + 1e-6 && cutter.radius > 0.0)
                .then(|| FindingKind::note(solidcraft_cam_toolpath::LOAD_OVER_MOST_NOTE, &[*optimal_load, most]));
            // (A load typed as exactly the most can come out a rounding past it.)
            let ae = if optimal_load.is_finite() && *optimal_load > most && cutter.radius > 0.0 { most } else { *optimal_load };
            // Over the fixtures by the axial avoid distance (as 2.5D's `KeepOut::lift`), those the
            // operation ignores included.
            let retract_height =
                fixtures.map_or(passes.retract_height, |f| solidcraft_cam_toolpath::fixtures::KeepOut::clearance_over(f, passes.retract_height));
            let retract_height = if model.is_part { retract_height } else { retract_height.max(link_z) };
            let clearance_height = passes.clearance_height.max(retract_height);
            let s = Rough3d {
                top: passes.top,
                bottom: passes.bottom,
                stepdown: passes.stepdown,
                ae,
                tolerance,
                ramp_angle: passes.ramp_angle,
                helix_diameter: passes.helix_diameter,
                retract_height,
                clearance_height,
                // The 2D Adaptive engine as it cuts (George 2026-12-16: "I want 3d adaptive to
                // use the 2d adaptive engine"; then "cut like Fusion": passes grown from the
                // entry, narrow slots in circles).
                style,
                fine_stepdown: *fine_stepdown,
                flats,
                foot: feet,
                floors,
                body_over: tool.stepdown_over_foot(),
                foot_cut: tool.stepdown_cutting_foot(),
                flutes: Some(tool.flute_length).filter(|f| f.is_finite() && *f > 0.0).unwrap_or(f64::INFINITY),
                steered: *new_passes,
                between: *between_passes,
                lane: picked.is_none(),
            };
            // George (2026-12-09): come in from outside the stock where a level is open to the
            // side. The stock is the conservative in-process stock when there is one, else the
            // setup's stock as a prism (its extent seen from above, up to its top).
            // A region the person drew holds the tool's center: no coming in past it.
            let past_boundary = !matches!(boundary, Boundary3d::Region { .. });
            let outside = match (stock, prism.as_ref()) {
                (Some(r), _) => Some(rough3d::Outside { stock: r, standing: body_stock, fixtures, past_boundary }),
                (None, Some(p)) => Some(rough3d::Outside { stock: p, standing: body_stock, fixtures, past_boundary }),
                (None, None) => None,
            };
            // Rest on with nothing cut before reads box stock too: round a blank close to the part
            // the passes went all the way round it where only its corners held stock (George,
            // 2026-12-24).
            let left = stock.or(prism.as_ref().filter(|_| *rest).map(|p| p as &dyn Remaining));
            let got = rough3d::rough_outside(
                &Solidcore,
                part,
                &stack,
                cutter,
                &regions,
                &s,
                &feeds,
                left,
                stop,
                Some(&levels_at_once),
                Some(&pieces_at_once),
                outside,
            )
            .map_err(|e| e.to_string())?;
            let mut found = got.findings;
            // A floor left high is red whatever the reason, read from the moves and the part itself.
            // A fixture in the way is named already.
            let standing = stock.or(prism.as_ref().map(|p| p as &dyn Remaining));
            if let Some(standing) = standing
                && !found.iter().any(|f| matches!(f.kind, FindingKind::FixtureBlocked { .. }))
                && let Some(floor) = floor_left(&Solidcore, part, &stack, cutter.radius, &regions, standing, &s, every_flat, &got.moves, stop)
                    .map_err(|e| e.to_string())?
            {
                let why = "stock is left standing on a flat floor here: no roughing pass goes over it at the depth asked".to_string();
                found.insert(0, Finding { at: floor.at, kind: FindingKind::PickLeftOut { pick: String::new(), why } });
                let much = FindingKind::note(rough3d::FLOOR_HIGH_NOTE, &[floor.left, floor.at[2]]);
                found.insert(1, Finding { at: floor.at, kind: much });
            }
            // One the tool fits on nowhere has no level that could be missed: told, or a finish later
            // runs into the stock over it with nothing said here.
            if let Some(standing) = standing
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
            let corner = tool.round_end();
            found.extend(rough3d::floor_ridges(&got.moves, &s, cutter.radius, corner));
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
                plunge_from: FINISH_FROM,
                direction: *direction,
                feed: feeds.cutting,
                plunge_feed: feeds.plunge,
                smoothing: Some(smoothing),
            };
            let got = parallel::parallel(part, &stack, &region, &s, stop).map_err(|e| e.to_string())?;
            (got.moves, got.findings)
        }
        Strategy::Blend3d { extension, curves, order, turned, cusp, direction, .. } => {
            if follow.is_empty() {
                return Err("none of the faces picked for Blend could be read".into());
            }
            let cutters = cutters_for(&stack, &follow, &exact)?;
            let frame_in = SurfaceFrame::new(frame.origin, frame.x, frame.z).map_err(|e| e.to_string())?;
            let guide = guide_facets(st, &used, &follow, &frame_in, FACET_SHARE * tolerance)?;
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
                    BlendOrder::OutsideIn => blend::BlendOrder::StartToEnd,
                    BlendOrder::InsideOut => blend::BlendOrder::EndToStart,
                },
                turned: *turned,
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
            if follow.len() < faces.len() {
                asked.push(format!("{} of the faces picked for Blend could not be read and were left out", faces.len() - follow.len()));
            }
            if cusp.is_some() && !cutters.round() {
                asked.push("The scallop height could not set the spacing for this tool: the typed stepover was used".to_string());
            }
            (got.moves, got.findings)
        }
        Strategy::Flow3d { along, cusp, extension, direction, .. } => {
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
                extension: *extension,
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
            if follow.len() < faces.len() {
                asked.push(format!("{} of the faces picked for Flow could not be read and were left out", faces.len() - follow.len()));
            }
            if cusp.is_some() && !cutters.round() {
                asked.push("The scallop height could not set the spacing for this tool: the typed stepover was used".to_string());
            }
            (got.moves, got.findings)
        }
        Strategy::SteepShallow3d { .. } | Strategy::Contour3d { .. } => {
            // 3D Contour is Steep and shallow's steep side alone: no shallow passes, no Blend.
            let (slope, direction, cusp, overlap, shallow_angle, edge_band, spiral, shallow) = match strategy {
                Strategy::SteepShallow3d { slope, direction, cusp, overlap, shallow_angle, edge_band, spiral, shallow_passes, .. } => {
                    // Passes that follow the edge are a band that goes all the way in.
                    let band = if shallow_passes.is_straight() { *edge_band * tool.diameter } else { f64::INFINITY };
                    (slope, direction, cusp, *overlap, *shallow_angle, band, spiral, true)
                }
                Strategy::Contour3d { slope, direction, cusp, spiral, .. } => (slope, direction, cusp, None, None, 0.0, spiral, false),
                _ => return Ok(None),
            };
            // Smoothed at half the tolerance as parallel is. A scallop height spaces the passes
            // for a round-ended tool; a flat end mill keeps the typed spacing and says so.
            let smoothing = 0.5 * tolerance;
            // `warn`: no round end to space by (the typed spacing is used), or a ridge at least
            // as tall as the round end (the spacing is capped at its width).
            let (stepdown, stepover, warn) = match cusp {
                Some(h) => match solidcraft_cam_surface::cusp::steep_shallow_steps(tool, passes.radial_stock_to_leave, *h, *slope) {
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
                plunge_from: FINISH_FROM,
                direction: *direction,
                feed: feeds.cutting,
                plunge_feed: feeds.plunge,
                smoothing: Some(smoothing),
                // George's "Blend": a band this share of the tool's diameter wide along the
                // fillets, chamfers and walls, finished first by passes that follow them.
                edge_band: (edge_band > 0.0).then_some(solidcraft_cam_surface::band::EdgeBand { width: edge_band, tool_diameter: tool.diameter }),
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
            };
            let got = if shallow { steep::steep_shallow(part, &stack, &region, &s, stop) } else { steep::contours(part, &stack, &region, &s, stop) }
                .map_err(|e| e.to_string())?;
            let mut findings = got.findings;
            // By how far apart the contours came out, never more than the stepdown.
            findings.extend(got.stepped.and_then(|(apart, at)| rough3d::past_flutes(tool, apart).map(|kind| Finding { at, kind })));
            // A scallop height the tool can't space by exactly (a flat end mill, or a ridge as
            // tall as the round end) is named at the first cut.
            if warn && let Some(m) = got.moves.iter().find(|m| !matches!(m.kind, MoveKind::Rapid)) {
                findings.insert(
                    0,
                    Finding {
                        at: m.to,
                        kind: FindingKind::note(
                            "The scallop height could not set the spacing for this tool: the typed stepdown and stepover were used",
                            &[],
                        ),
                    },
                );
            }
            (got.moves, findings)
        }
        _ => return Ok(None),
    };
    clock.lap("strategy");
    // Finishing passes are made over the part alone; then every stretch that comes within the
    // avoid distances of a fixture is dropped and the gaps linked over the fixtures (3D Adaptive
    // keeps its levels clear as it goes).
    let moves = match fixtures {
        Some(f) if !matches!(strategy, Strategy::Adaptive3d { .. }) => {
            let quit = stop.flag().map_or(solidcraft_cam_toolpath::Stop::NEVER, solidcraft_cam_toolpath::Stop::on);
            let (kept, taken) =
                solidcraft_cam_toolpath::keep_clear::keep_moves_clear(&Solidcore, f, tool, moves, link_z, PLUNGE_FROM, feeds.plunge, quit)
                    .map_err(|e| e.to_string())?;
            findings.extend(taken);
            solidcraft_cam_toolpath::keep_clear::raise_low_hops(&Solidcore, f, tool, kept, link_z, quit).map_err(|e| e.to_string())?
        }
        _ => moves,
    };
    let moves = match real {
        Some(real) => {
            let over =
                solidcraft_cam_surface::in_place::Over { link_z, from: PLUNGE_FROM, feed: feeds.cutting, plunge_feed: feeds.plunge, tolerance };
            let bare = Stack::of(tool, 0.0).map_err(|e| e.to_string())?;
            solidcraft_cam_surface::in_place::ways_off(real, &bare, moves, &over, stop).map_err(|e| e.to_string())?
        }
        None => moves,
    };
    findings.extend(left_out);
    if let Some(f) = fixtures {
        solidcraft_cam_toolpath::fixtures::call_by_piece(&mut findings, f, tool);
    }
    clock.lap("fixture keep-out");
    clock.report();
    // Nothing cut and nothing said why (George's go-through rule: an empty operation always says
    // why, Paul's stand-in part, 2026-12-21: a 3D Contour on countersinks under a stock placed
    // wrong gave no moves and no finding): a red NotMade naming what stands in the way.
    let cuts = moves.iter().any(|m| !matches!(m.kind, MoveKind::Rapid));
    let said = findings.iter().any(|f| matches!(f.kind, FindingKind::NotMade { .. }));
    if !cuts && !said {
        let at = [0.0, 0.0, passes.top];
        let whole = part.bounds().map(|b| (b.min[2], b.max[2]));
        let flat = match strategy {
            Strategy::Contour3d { slope, .. } => picked.as_ref().and_then(Part3d::steepest).filter(|a| a < slope).map(|a| (a, *slope)),
            _ => None,
        };
        let corner = match tool.kind {
            _ if matches!(strategy, Strategy::Adaptive3d { .. }) => 0.0,
            ToolKind::BallEndMill => 0.5 * tool.diameter,
            ToolKind::BullNoseEndMill => tool.corner_radius,
            _ => 0.0,
        };
        findings.insert(0, Finding { at, kind: nothing_cut(asked_top, asked_bottom, picked_heights, passes, whole, flat, corner) });
    }
    let at = moves.first().map_or([0.0; 3], |m| m.to);
    findings.extend(unchecked);
    findings.extend(asked.into_iter().map(|text| Finding { at, kind: FindingKind::note(text, &[]) }));
    findings.extend(measured.into_iter().map(|(text, lengths)| Finding { at, kind: FindingKind::note(text, &lengths) }));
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

/// The faces of the bodies `named` (what is machined, or the real part) in the toolpath's frame, each in its surface group (0 for the part's own, `g`
/// for `surfaces[g - 1]`), and the names of the bodies read. A helper body named only by a `Ride`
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
) -> Result<(Part3d, Result<(Mixed, usize, String, Added), String>, Vec<String>), String> {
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
    // A round face that came in as several pieces is cut whole: the pieces no group names go with
    // the one that is named (a cone picked by one half was cut on that half only, 2026-12-22).
    for (name, groups) in &mut bodies {
        let Some(b) = st.body(name) else { continue };
        for g in 1..=surfaces.len() {
            let named: Vec<usize> = (0..groups.len()).filter(|f| groups[*f] == g).collect();
            for face in super::manufacture_plane::whole_round_faces(b, &named) {
                if groups.len() <= face {
                    groups.resize(face + 1, 0);
                }
                if groups[face] == 0 {
                    groups[face] = g;
                }
            }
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
    let fast = facets_of(&records, &surface_frame, bound, caps).map(|(facets, bare, capped)| {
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
        (Mixed { facets, rest }, bare.len(), named.join("; "), capped)
    });
    Ok((part, fast, bodies.into_iter().map(|(n, _)| n).collect()))
}

/// The faces named by `faces` as Flow follows them: numbered as [`read_part`] numbers them (the
/// bodies `used` in order, each one's faces in order), with the side the material is not on.
/// A face `part` could not read is left out.
fn flow_faces(st: &ModelState, bodies: &[String], used: &[String], faces: &[String], part: &Part3d) -> Result<Vec<FlowFace>, String> {
    let mut starts = Vec::with_capacity(used.len());
    let mut records = Vec::with_capacity(used.len());
    let mut count = 0;
    for name in used {
        let b = st.body(name).ok_or_else(|| format!("the part body {name:?} is not in the design"))?;
        starts.push((name.as_str(), count));
        count += b.body.record().faces.len();
        records.push(b.body.record());
    }
    let outward = flow::outward_faces(&records);
    let mut out: Vec<FlowFace> = Vec::with_capacity(faces.len());
    for reference in faces {
        let (b, own) = locate(st, bodies, reference, RefKind::Face)?;
        let Some(face) = starts.iter().find(|(n, _)| *n == b.name).map(|(_, start)| start + own) else { continue };
        if part.patches.iter().any(|p| p.face == face) && !out.iter().any(|f| f.face == face) {
            out.push(FlowFace { face, outward: outward.get(face).copied().unwrap_or(true) });
        }
    }
    Ok(out)
}

/// Which of `faces`' own lines the feed moves of `moves` (in `frame`) follow, for a tool of
/// `radius`; `None` when they run along neither, or along one on some faces and the other on others.
pub(super) fn flow_lines(st: &ModelState, setup: &Setup, frame: &Frame, faces: &[String], radius: f64, moves: &[Move]) -> Option<FlowLines> {
    let frame = SurfaceFrame::new(frame.origin, frame.x, frame.z).ok()?;
    let cuts = some_cuts(moves);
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

/// How far apart passes stand on `faces` for each mm between the tips of `tool`, over the feed moves
/// of `moves` (in `frame`): the mean of it. `None` when they ran over none of the faces.
pub(super) fn face_for_tip(st: &ModelState, setup: &Setup, frame: &Frame, faces: &[String], tool: &Tool, moves: &[Move]) -> Option<f64> {
    let frame = SurfaceFrame::new(frame.origin, frame.x, frame.z).ok()?;
    let radius = tool.diameter / 2.0;
    let corner = match tool.kind {
        ToolKind::BallEndMill => radius,
        ToolKind::BullNoseEndMill => tool.corner_radius.clamp(0.0, radius),
        _ => 0.0,
    };
    let cuts = some_cuts(moves);
    let runs = solidcraft_cam_par::map(faces.len(), |i| {
        let (b, face) = locate(st, &setup.part_bodies, faces.get(i)?, RefKind::Face).ok()?;
        let record = b.body.record();
        let outward = flow::outward_faces(&[record]).get(face).copied().unwrap_or(true);
        let part = Part3d::read_face(record.faces.get(face)?, &frame)?;
        Some(flow::face_for_tip(&part, FlowFace { face: 0, outward }, &cuts, (corner, radius - corner), radius))
    });
    let [sum, run] = runs.into_iter().flatten().fold([0.0; 2], |all, one| [all[0] + one[0], all[1] + one[1]]);
    (run > 0.0).then(|| sum / run)
}

/// The feed moves of `moves`, each its two ends: a long finish is read at some of them, spread
/// evenly over it.
fn some_cuts(moves: &[Move]) -> Vec<[[f64; 3]; 2]> {
    const READ: usize = 4000;
    let cuts: Vec<[[f64; 3]; 2]> = moves.windows(2).filter(|w| !matches!(w[1].kind, MoveKind::Rapid)).map(|w| [w[0].to, w[1].to]).collect();
    cuts.iter().step_by(cuts.len().div_ceil(READ).max(1)).copied().collect()
}

/// How low the tip of a tool with a ball or corner radius `radius` goes to touch the whole of each
/// face of `references`, in `frame`; `None` for an edge, or a face that can't be read or reached.
/// The faces are worked out at the same time, each on its own.
pub(super) fn tips_low(st: &ModelState, setup: &Setup, frame: &Frame, references: &[String], radius: f64) -> Vec<Option<f64>> {
    let Ok(frame) = SurfaceFrame::new(frame.origin, frame.x, frame.z) else { return vec![None; references.len()] };
    // Which way a body's faces look is asked of the whole body: once a body, not once a face.
    let mut outward: std::collections::HashMap<&str, Vec<bool>> = std::collections::HashMap::new();
    let faces: Vec<_> = references
        .iter()
        .map(|reference| {
            let (b, face) = locate(st, &setup.part_bodies, reference, RefKind::Face).ok()?;
            let record = b.body.record();
            let sides = outward.entry(b.name.as_str()).or_insert_with(|| flow::outward_faces(&[record]));
            Some((record.faces.get(face)?, sides.get(face).copied().unwrap_or(true)))
        })
        .collect();
    solidcraft_cam_par::map(faces.len(), |i| {
        let (face, outward) = (*faces.get(i)?)?;
        flow::lowest_tip(&Part3d::read_face(face, &frame)?, FlowFace { face: 0, outward }, radius)
    })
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
fn guide_facets(st: &ModelState, used: &[String], follow: &[FlowFace], frame: &SurfaceFrame, bound: f64) -> Result<Vec<blend::GuideFacet>, String> {
    let mut out = Vec::new();
    let mut base = 0;
    for name in used {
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

/// Whether `picked` holds any face to outline.
fn outlined_is_picked(picked: Option<&Part3d>) -> bool {
    picked.is_some_and(|p| !p.patches.is_empty() || !p.unread.is_empty())
}

/// The share of an operation's tolerance its facets may stand off the true faces: the tool is
/// grown by as much again, so the two together take a quarter of the tolerance.
const FACET_SHARE: f64 = 0.125;

/// `bodies`' faces as facets in `frame`, each in its face's group, and the faces the mesher gave
/// no triangles (numbered as [`Part3d::read_grouped`] numbers them: body after body); `None`
/// when a body could not be meshed at all.
/// With `caps`, caps over the part's openings join the facets in their group (see
/// [`solidcraft_cam_surface::caps`]), and how many openings were capped to ride over, and how many
/// because no drill has been in them.
pub(super) fn facets_of(
    bodies: &[(&solidcraft_kernel::Body, Vec<usize>)],
    frame: &SurfaceFrame,
    bound: f64,
    caps: Option<Caps<'_>>,
) -> Result<(Facets, Vec<usize>, Added), String> {
    if !(bound.is_finite() && bound > 0.0) {
        return Err(format!("the facet size {bound} is not usable"));
    }
    let mut triangles = Vec::new();
    let mut bare = Vec::new();
    let mut base = 0;
    let stop = solidcraft_kernel::stop_token();
    let stopped = |n: usize| n.is_multiple_of(4096) && stop.as_ref().is_some_and(|s| s.is_cancelled());
    for (body, groups) in bodies {
        let mesh = body.mesh_stopping(&solidcraft_kernel::MeshTolerance::chord(bound)).map_err(|e| e.to_string())?;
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
    let mut added = Added::default();
    if let Some(Caps { ride, undrilled, group, foot }) = caps {
        let part: Vec<[[f64; 3]; 3]> = triangles.iter().map(|(t, _)| *t).collect();
        let weld = 0.05 * bound;
        if let Some(width) = ride {
            let (over, n) = solidcraft_cam_surface::caps::openings_counted(&part, width, weld);
            added.ridden = n;
            triangles.extend(over.into_iter().map(|t| (t, group)));
        }
        if let Some(filled) = undrilled {
            // A hole picked to be cut, by itself or in a surface group.
            let named: Vec<[[f64; 3]; 3]> = triangles.iter().filter(|(_, g)| *g != 0 && *g != group).map(|(t, _)| *t).collect();
            // A hole that is ridden over anyway is not covered twice.
            let ridden = ride.unwrap_or(0.0);
            let (over, n, widest) = solidcraft_cam_surface::caps::undrilled(&part, &named, weld, ridden, filled);
            added.covered = (n, widest);
            triangles.extend(over.into_iter().map(|t| (t, group)));
        }
        if let Some(radius) = foot {
            let filled = solidcraft_cam_surface::foot_radius::fill(&part, radius, weld, bound).map_err(|e| e.to_string())?;
            triangles.extend(filled.facets.into_iter().map(|t| (t, 0)));
            added.feet = filled.floors;
        }
    }
    Ok((Facets::new(triangles, bound).map_err(|e| e.to_string())?, bare, added))
}

/// The machine a setup runs on, if one is picked.
pub(crate) fn machine_of<'a>(mfg: &'a Manufacture, setup: &Setup) -> Option<&'a Machine> {
    let id = setup.machine.as_deref()?;
    mfg.machines.iter().find(|m| m.id == id)
}

/// Whether an operation is made here, and so keeps the machine's spindle off what is there.
pub(crate) fn minds_spindle(op: &Operation) -> bool {
    let (OperationKind::ThreeAxis(strategy) | OperationKind::Positional { strategy, .. }) = &op.kind else { return false };
    matches!(
        strategy,
        Strategy::Adaptive3d { .. }
            | Strategy::Parallel3d { .. }
            | Strategy::SteepShallow3d { .. }
            | Strategy::Contour3d { .. }
            | Strategy::Flow3d { .. }
            | Strategy::Blend3d { .. }
    )
}

/// What a toolpath knows of the machine's spindle over its tool.
enum Spindle {
    /// It stays over everything there.
    Clear,
    /// The heights over the tip and the radii of what comes down to something, and whether its size
    /// is a stand-in nobody measured.
    Rings(Vec<(f64, f64)>, bool),
    /// The machine has no spindle shape at all (the Mazak): said, and nothing to mend in the job.
    NoShape(String),
    /// Why it could not be kept off, in the person's words.
    Unknown(String),
}

/// The `machine`'s spindle over `tool` where it goes `deep` below the highest thing there: only
/// what comes down that far is looked at (George, 2026-12-24, on the holder: "it should only check
/// ... if the tool goes below the stick out of the holder from the stock top").
fn spindle_rings(machine: &Machine, tool: &Tool, deep: f64) -> Spindle {
    let deep = deep + solidcraft_cam_toolpath::rough3d::HOLDER_CLEARANCE;
    let holder: f64 = tool.holder.iter().flat_map(|h| &h.segments).map(|seg| seg.height).sum();
    let face = tool.body_length + holder;
    if face.is_finite() && face >= deep {
        return Spindle::Clear;
    }
    if no_holder(tool) || !face.is_finite() {
        return Spindle::Unknown(
            "The spindle was not checked: the tool has no holder to say how far up the spindle is. Add its holder, or watch for it in Simulate"
                .into(),
        );
    }
    match spindle_of(machine) {
        // Round, out to the corners of what is square: which way the head stands is not asked.
        Ok((shape, guess)) => {
            let rings: Vec<_> = shape.around().iter().map(|r| (face + r.from, r.radius)).filter(|(lift, _)| *lift < deep).collect();
            if rings.is_empty() { Spindle::Clear } else { Spindle::Rings(rings, guess) }
        }
        Err(why) => {
            let why = format!("The spindle was not checked: {why}. Watch for it in Simulate");
            if solidcraft_cam_kinematics::spindle_bodies(machine).is_empty() { Spindle::NoShape(why) } else { Spindle::Unknown(why) }
        }
    }
}

/// How far the tool keeps off a surface group's faces.
fn offset_of(g: &SurfaceGroup) -> Offset {
    match g.role {
        SurfaceRole::Cut { radial_stock_to_leave, axial_stock_to_leave } => {
            Offset { radial: radial_stock_to_leave, axial: axial_stock_to_leave, holder: 0.0 }
        }
        SurfaceRole::Avoid { clearance } => Offset { radial: clearance, axial: clearance, holder: clearance },
        SurfaceRole::Ride { offset } => Offset { radial: offset, axial: offset, holder: offset },
    }
}

/// The tool with the operation's stock to leave on the part, and each surface group's own.
fn tool_stack(tool: &Tool, passes: &Passes, surfaces: &[SurfaceGroup]) -> Result<Stack, String> {
    let base = Offset { radial: passes.radial_stock_to_leave, axial: passes.axial_stock_to_leave, holder: 0.0 };
    let groups: Vec<Offset> = surfaces.iter().map(offset_of).collect();
    Stack::grouped(tool, base, &groups).map_err(|e| e.to_string())
}

/// A drawn boundary whose loops share an edge, as the loops round the space between them (a pocket's
/// outline and an island's that stands against its wall). `None` where they stand apart, and where
/// what is between them can't be told: the loops are then read as they are.
fn shared_edges(boundary: &Boundary3d) -> Option<Boundary3d> {
    use solidcraft_cam_surface::region::check_region;
    use solidcraft_cam_toolpath::remaining::{between_loops, loops_share_an_edge};
    /// Two loops nearer than this run along the same edge (mm).
    const SAME_EDGE: f64 = 1e-4;
    let Boundary3d::Region { loops } = boundary else { return None };
    let lines: usize = loops.iter().map(Vec::len).sum();
    if loops.len() < 2
        || lines > solidcraft_cam_surface::region::MAX_REGION_LINES
        || loops.iter().any(|l| check_region(std::slice::from_ref(l)).is_err() && signed_area(l) >= 0.0)
    {
        return None;
    }
    // (Two that only cross are still refused: which side of the crossing is meant isn't known.)
    if !loops_share_an_edge(loops, SAME_EDGE) {
        return None;
    }
    let between = between_loops(&Solidcore, loops).ok()?;
    let mut out: Vec<Vec<[f64; 2]>> = Vec::new();
    for piece in &between {
        for (k, l) in piece.loops().enumerate() {
            let mut p: Vec<[f64; 2]> = l.segs.iter().map(solidcraft_math::Seg2Geom::start).map(|p| [p.x, p.y]).collect();
            if (signed_area(&p) > 0.0) != (k == 0) {
                p.reverse();
            }
            out.push(p);
        }
    }
    check_region(&out).ok()?;
    Some(Boundary3d::Region { loops: out })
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
            let r = radius / half.cos();
            let at = |k: usize| {
                let (s, c) = (2.0 * half * k as f64).sin_cos();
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
    pts.dedup_by(|p, q| (p[0] - q[0]).hypot(p[1] - q[1]) <= 1e-6);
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

/// The most columns a finer stock for rest roughing may have ([`StockLeft::finer_cell`]): about 750
/// square inches of stock square on. A little under what the simulation takes, for the columns its
/// grid adds at the edges.
const MOST_COLUMNS: f64 = 0.98 * solidcraft_cam_sim::stock::MAX_COLUMNS as f64;

/// The material an earlier operation left, from the simulation's in-process stock read in the
/// toolpath's frame, as `cam-toolpath`'s [`Remaining`]. Give it the stock of a run with
/// `StockModel::Conservative` (the copy for decisions: each tool shrunk before it removes
/// anything), never the centre copy: a strategy trusts it to say where material may be.
pub(crate) struct StockLeft<'a> {
    view: StockView<'a>,
    stock: &'a InProcessStock,
    /// The stock's grid, mm.
    cell: f64,
    /// How far the conservative copy's material can reach past the real material in this view.
    skin: ConservativeSkin,
    /// Whether the view's X and Y lie along the stock's (either way round).
    square: bool,
    /// Whether its sections are its own columns' squares ([`StockView::section_of_columns`]), with
    /// no sample squares on top.
    by_columns: bool,
    /// The same stock read closer, for what rest roughing cuts ([`Remaining::closer`]).
    closer: Option<Box<StockLeft<'a>>>,
    /// The stock's top in this view, once asked.
    top: std::sync::OnceLock<Option<f64>>,
    /// What it was asked and answered ([`StockLeft::asked`]); `None` past [`MOST_ASKED`].
    asked: std::sync::Mutex<Option<std::collections::HashMap<Question, Digest>>>,
    /// The sections [`StockLeft::answers_the_same`] worked out, for the strategy that asks next.
    sections: std::sync::Mutex<std::collections::HashMap<Question, Result<Vec<Region2>, String>>>,
    /// Where the blank's own faces are in this view: [`StockLeft::with_blank`].
    blank: Blank,
}

/// The blank's upward faces in a toolpath's view, to tell a face nothing has cut from one a tool
/// has: a saw-cut or cast face can stand well over its size, a cut one can't.
#[derive(Debug)]
enum Blank {
    /// Not told (a body, a saw cut by hand between setups, a bar on its side): any may be raw.
    Unknown,
    /// Flat faces, each its height at the view's origin and how it climbs along X and Y; the
    /// blank's top is the lowest of them.
    Faces(Vec<[f64; 3]>),
}

impl Blank {
    /// The blank of `root`, the setup whose own stock this is.
    fn of(root: &Setup, view: &Rigid3) -> Option<Blank> {
        let own = plane_frame(&root.wcs, None).ok()?;
        let back = view.inverse();
        // The face through `at`, looking along `out`, both in the stock's own frame.
        let face = |at: Vec3, out: Vec3| -> Option<[f64; 3]> {
            let (p, n) = (back.point(own.point(at)), back.vector(own.vector(out)));
            (n.z > 1e-6).then(|| [p.z + (p.x * n.x + p.y * n.y) / n.z, -n.x / n.z, -n.y / n.z])
        };
        let v = |x: f64, y: f64, z: f64| Vec3::new(x, y, z);
        let corner = |p: &[f64; 3]| v(p[0], p[1], p[2]);
        Some(Blank::Faces(match &root.stock {
            Stock::Box { min, max, .. } => [
                (corner(max), v(1.0, 0.0, 0.0)),
                (corner(max), v(0.0, 1.0, 0.0)),
                (corner(max), v(0.0, 0.0, 1.0)),
                (corner(min), v(-1.0, 0.0, 0.0)),
                (corner(min), v(0.0, -1.0, 0.0)),
                (corner(min), v(0.0, 0.0, -1.0)),
            ]
            .into_iter()
            .filter_map(|(at, out)| face(at, out))
            .collect(),
            // A bar looked at along its own axis: its end.
            Stock::Cylinder { center, z_min, z_max, .. } | Stock::Tube { center, z_min, z_max, .. } => {
                if back.vector(own.vector(v(0.0, 0.0, 1.0))).z.abs() < 1.0 - 1e-9 {
                    return None;
                }
                let ends = [(*z_max, 1.0), (*z_min, -1.0)];
                ends.into_iter().filter_map(|(z, out)| face(v(center[0], center[1], z), v(0.0, 0.0, out))).collect()
            }
            Stock::Body { .. } | Stock::FromSetup { .. } => return None,
        }))
    }

    /// Whether stock read as high as `top` within `r` of `(x, y)` may be a face of the blank: it is
    /// no lower than the blank's top is anywhere there.
    fn may_be(&self, top: f64, x: f64, y: f64, r: f64) -> bool {
        match self {
            Blank::Unknown => true,
            Blank::Faces(faces) => {
                let lowest = faces.iter().map(|f| f[0] + f[1] * x + f[2] * y - r * f[1].hypot(f[2])).fold(f64::INFINITY, f64::min);
                top >= lowest - 1e-6
            }
        }
    }
}

/// One question a strategy asks of a [`StockLeft`], its numbers bit for bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Question {
    /// [`Remaining::top`].
    Top,
    /// [`StockLeft::top_near`]: x, y, r.
    Near([u64; 3]),
    /// [`Remaining::section`]: low, high, tol.
    Section([u64; 3]),
}

/// 128 bits of an answer: a clash would keep a wrong toolpath, so 64 are too few (Verify Vera).
pub(crate) type Digest = [u64; 2];

/// The [`Digest`] of `x` written out (every number to its last bit).
pub(crate) fn digest(x: &impl std::fmt::Debug) -> Digest {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let text = format!("{x:?}");
    [0_u8, 1].map(|salt| {
        let mut h = DefaultHasher::new();
        salt.hash(&mut h);
        text.hash(&mut h);
        h.finish()
    })
}

/// The most questions written down for one operation: past it they are forgotten, and the
/// toolpath is kept only while the whole stock is the same.
const MOST_ASKED: usize = 20_000;

/// Everything a toolpath read of the stock before it: each question asked and the answer it got.
/// A strategy given the same answers to the same questions asks the same next ones and makes the
/// same moves (they do not depend on the number of cores either), so while a changed stock
/// answers all of them the same ([`StockLeft::answers_the_same`]) the toolpath stands, wherever
/// else that stock changed.
#[derive(Clone, Debug)]
pub(crate) struct Asked {
    /// The view's grid, skins and blank, which the strategies read without asking about a place.
    view: Digest,
    questions: Vec<(Question, Digest)>,
    /// What the closer reading was asked, where there was one.
    closer: Option<Box<Asked>>,
}

impl Asked {
    /// How many questions it holds.
    pub(crate) fn count(&self) -> usize {
        self.questions.len() + self.closer.as_ref().map_or(0, |c| c.count())
    }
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
        Ok(StockLeft {
            view: stock.view(&frame),
            stock,
            cell,
            skin: conservative_skin(cell, straight_down),
            square,
            by_columns: false,
            closer: None,
            top: std::sync::OnceLock::new(),
            asked: std::sync::Mutex::new(Some(Default::default())),
            sections: Default::default(),
            blank: Blank::Unknown,
        })
    }

    /// The grid, the skins and the blank's faces, as one number.
    fn view_digest(&self) -> Digest {
        digest(&(self.cell, self.skin.across, self.skin.along, self.square, self.by_columns, &self.blank))
    }

    /// Its grid, mm.
    pub(crate) fn cell(&self) -> f64 {
        self.cell
    }

    /// Reads its sections by its own columns where the view is square on them.
    pub(crate) fn by_columns(mut self) -> StockLeft<'a> {
        self.by_columns = self.view.square_on();
        self
    }

    /// With `closer`, the same stock, to say what rest roughing cuts.
    pub(crate) fn with_closer(mut self, closer: Option<StockLeft<'a>>) -> StockLeft<'a> {
        self.closer = closer.map(Box::new);
        self
    }

    /// Whether rest roughing at `tol` can tell a wall an earlier tool finished by it, or by the
    /// closer reading it has.
    pub(crate) fn tells_walls(&self, tol: f64) -> bool {
        let by = self.closer.as_deref().unwrap_or(self);
        rough3d::wall_skin_allowed(by.wall_skin(), by.section_spread(tol)) > 0.0
    }

    /// The grid (mm) rest roughing at `tol` needs this stock on to tell a wall an earlier tool
    /// finished from stock left on it, its sections read [`StockLeft::by_columns`]: past the skin
    /// that may be left on a wall ([`rough3d::wall_skin_allowed`]) every finished wall is gone round
    /// again in the air, and the usual grid is coarser the bigger the stock. `None` where this one
    /// will do, or none within [`MOST_COLUMNS`] would; its own where reading it by its columns is
    /// enough.
    pub(crate) fn finer_cell(&self, tol: f64) -> Option<f64> {
        if self.tells_walls(tol) {
            return None;
        }
        let (nx, ny) = self.stock.dexels.dims();
        let area = nx as f64 * ny as f64 * self.cell * self.cell;
        let by_columns = self.view.square_on();
        let spread = if by_columns { 0.0 } else { self.section_spread(tol) };
        // A section sampled in squares wider than asked shows more than its spread says.
        if !by_columns && area / (tol * tol) > MOST_COLUMNS {
            return None;
        }
        let own = rough3d::MAX_WALL_SKIN.min(rough3d::MAX_WALL_SKIN_WITH_SECTION - spread);
        let cell = (0.995 * own * self.cell / self.wall_skin()).min(self.cell);
        (cell > 0.0 && area / (cell * cell) <= MOST_COLUMNS).then_some(cell)
    }

    /// Writes down that `question` was answered `answer`.
    fn note(&self, question: Question, answer: &impl std::fmt::Debug) {
        let mut asked = self.asked.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(all) = asked.as_mut() {
            all.entry(question).or_insert_with(|| digest(answer));
            if all.len() > MOST_ASKED {
                *asked = None;
            }
        }
    }

    /// Everything asked of it so far, or `None` when that was too much to write down.
    pub(crate) fn asked(&self) -> Option<Asked> {
        let asked = self.asked.lock().unwrap_or_else(|p| p.into_inner());
        let questions = asked.as_ref()?.iter().map(|(q, a)| (*q, *a)).collect();
        let closer = match &self.closer {
            Some(c) => Some(Box::new(c.asked()?)),
            None => None,
        };
        Some(Asked { view: self.view_digest(), questions, closer })
    }

    /// Whether this stock answers every question of `was` as the stock it was asked of did, bit
    /// for bit. `false` too when `stopped` says to stop. The places are asked before the
    /// sections, which take longer; a section worked out here is not worked out again for the
    /// strategy when the answer is no.
    pub(crate) fn answers_the_same(&self, was: &Asked, stopped: &dyn Fn() -> bool) -> bool {
        if was.view != self.view_digest() {
            return false;
        }
        let closer = match (&self.closer, &was.closer) {
            (Some(c), Some(was)) => c.answers_the_same(was, stopped),
            (None, None) => true,
            _ => false,
        };
        if !closer {
            return false;
        }
        let slow = |q: &Question| matches!(q, Question::Section(_));
        was.questions.iter().filter(|(q, _)| !slow(q)).chain(was.questions.iter().filter(|(q, _)| slow(q))).all(|(q, a)| {
            !stopped()
                && *a
                    == match q {
                        Question::Top => digest(&self.read_top()),
                        Question::Near([x, y, r]) => digest(&self.read_near(f64::from_bits(*x), f64::from_bits(*y), f64::from_bits(*r))),
                        Question::Section([low, high, tol]) => {
                            let section = self.read_section(f64::from_bits(*low), f64::from_bits(*high), f64::from_bits(*tol));
                            let d = digest(&section);
                            self.sections.lock().unwrap_or_else(|p| p.into_inner()).insert(*q, section);
                            d
                        }
                    }
        })
    }

    fn read_near(&self, x: f64, y: f64, r: f64) -> Result<Option<f64>, String> {
        self.view.top_near(x, y, r).map_err(|e| e.to_string())
    }

    fn read_top(&self) -> Option<f64> {
        *self.top.get_or_init(|| self.view.top())
    }

    /// With the blank it was cut from, the stock of `root`, read in the frame of an operation of
    /// `setup` with `work_plane`; `None` (a saw cut by hand on the way) or one that can't be told
    /// leaves every face one that may be raw.
    pub(crate) fn with_blank(mut self, root: Option<&Setup>, setup: &Setup, work_plane: Option<([f64; 3], [f64; 3], [f64; 3])>) -> StockLeft<'a> {
        if let (Some(root), Ok(view)) = (root, plane_frame(&setup.wcs, work_plane)) {
            self.blank = Blank::of(root, &view).unwrap_or(Blank::Unknown);
        }
        self
    }

    /// [`StockLeft::top_near`], a face that may be the blank's own counted `over_raw` higher.
    fn top_over(&self, x: f64, y: f64, r: f64, over_raw: f64) -> Option<Option<f64>> {
        let top = self.top_near(x, y, r).ok()?;
        // The reading takes in the stock up to a cell or two farther out.
        Some(top.map(|t| if over_raw > 0.0 && self.blank.may_be(t, x, y, r + 2.0 * self.cell) { t + over_raw } else { t }))
    }

    /// The deepest stock `moves`' cutting meets that no roughing took
    /// ([`solidcraft_cam_surface::unroughed`]): deeper than the tool's radius, for longer than its
    /// diameter. The stock is read under the middle of the tool: a square whose corners stay
    /// [`DEEP_IN_FROM_EDGE`] and the reading's own error inside the edge.
    ///
    /// # Errors
    /// The stock could not be read, or `stopped` answered yes, in words.
    pub(crate) fn unroughed(
        &self,
        moves: &[Move],
        radius: f64,
        stopped: impl Fn() -> bool + Sync,
    ) -> Result<Option<solidcraft_cam_surface::unroughed::Unroughed>, String> {
        let from_edge = (2.0 * radius * DEEP_IN_FROM_EDGE.0).max(DEEP_IN_FROM_EDGE.1) + self.wall_skin() + self.cell;
        // A small tool's middle is read alone; one no wider than the reading's error can't be told.
        if radius <= self.wall_skin() + self.cell {
            return Err("it is read too coarsely for a tool this small".into());
        }
        let half = std::f64::consts::FRAC_1_SQRT_2 * (radius - from_edge).max(0.0);
        let skin = self.floor_skin();
        solidcraft_cam_surface::unroughed::unroughed(moves, radius, radius, |x, y| {
            if stopped() {
                return Err("stopped".to_string());
            }
            Ok(self.top_near(x, y, half)?.map(|t| t - skin))
        })
    }

    /// No material within `r` of `(x, y)` is higher than this (the conservative stock grown by a
    /// cell), or `None` when there is none; an error when it can't be read.
    pub(crate) fn top_near(&self, x: f64, y: f64, r: f64) -> Result<Option<f64>, String> {
        let answer = self.read_near(x, y, r);
        self.note(Question::Near([x, y, r].map(f64::to_bits)), &answer);
        answer
    }

    /// Whether the view's X and Y lie along the stock's own.
    pub(crate) fn is_square(&self) -> bool {
        self.square
    }

    /// The heights the stock stands at over `(x, y)`, low to high: exact where nothing cut it, and
    /// up to [`Remaining::floor_skin`] more than is there where something did. Not one of the
    /// questions written down ([`StockLeft::asked`]): for a toolpath whose key holds every
    /// operation the stock comes from.
    pub(crate) fn upright(&self, x: f64, y: f64) -> Vec<(f64, f64)> {
        self.view.line(Vec3::new(x, y, 0.0), Vec3::Z)
    }

    /// Whether all that stands within `r` of `(x, y)` from `low` to `high` is foil, too thin to be
    /// there: a face cut to the very height a hole from the other side ended at can leave a layer
    /// as thick as the last digit of a number (Bill on small-45, 2026-12-25). `false` for a view
    /// turned from the stock's own axes, where the columns can't be read one by one.
    pub(crate) fn only_foil(&self, (x, y): (f64, f64), r: f64, (low, high): (f64, f64)) -> bool {
        /// The thinnest layer (mm; .0004 in) that counts.
        const FOIL: f64 = 0.01;
        /// The most places asked for across.
        const MOST: f64 = 2000.0;
        let across = (4.0 * r / self.cell).ceil().max(2.0);
        if !self.square || across.is_nan() || across > MOST {
            return false;
        }
        let steps = across as usize;
        let at = |i: usize| r * (2.0 * i as f64 / across - 1.0);
        let foil = |(dx, dy): (f64, f64)| self.upright(x + dx, y + dy).iter().all(|&(a, b)| b.min(high) - a.max(low) <= FOIL);
        (0..=steps)
            .flat_map(|i| (0..=steps).map(move |j| (i, j)))
            .map(|(i, j)| (at(i), at(j)))
            .filter(|(dx, dy)| dx * dx + dy * dy <= r * r)
            .all(foil)
    }

    /// [`Remaining::section`], worked out.
    fn read_section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<Region2>, String> {
        // Never refused for size (George, 2026-12-07: a 10 x 8 in plate at 0.004 in was): a
        // section too big to sample at `tol` is sampled in larger squares. Every square touching
        // material is still taken whole, so the answer stays a superset of the material, only
        // up to a square wider; the heights are read exactly as before.
        let mut sample = tol;
        let columns = if self.by_columns { self.view.section_of_columns(low, high).map_err(|e| e.to_string())? } else { None };
        let regions = loop {
            if let Some(columns) = columns {
                break columns;
            }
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
}

/// Where a finishing toolpath's plunges must start feeding from, over the tool's disc at a point.
pub(crate) enum StockTops<'a> {
    /// The conservative in-process stock before the operation (Verify Vera: the only stock to
    /// decide from).
    Left(&'a StockLeft<'a>),
    /// The same for a tool with a round end (a `corner` radius: a ball's is its whole radius),
    /// read where its end really is: [`round_top`].
    Round { left: &'a StockLeft<'a>, corner: f64 },
    /// It could not be read: the setup's raw stock top, everywhere.
    Raw(f64),
    /// Nothing could be read: every plunge feeds from where it starts.
    Unknown,
    /// The first of these for the cutter, and the same stock for what is wider over it: how high
    /// over the tip each part of the shank and holder starts, and how much farther out it reaches
    /// ([`wider_parts`]). `highest`: no stock is higher, where that is known.
    WholeTool { cutter: &'a StockTops<'a>, wider: Vec<(f64, f64)>, highest: Option<f64> },
    /// Heights given by hand, for tests: the answer of [`StockTops::near`] for `(x, y, r)`.
    #[cfg(test)]
    Given(Box<dyn Fn(f64, f64, f64) -> Option<Option<f64>>>),
    /// For tests: [`StockTops::near`] by the first, [`StockTops::near_whole`] by the second.
    #[cfg(test)]
    GivenWhole(Box<dyn Fn(f64, f64, f64) -> Option<Option<f64>>>, Box<dyn Fn(f64, f64, f64) -> Option<Option<f64>>>),
    /// For tests: heights given by hand, every one a face of the blank no tool has cut.
    #[cfg(test)]
    GivenRaw(Box<dyn Fn(f64, f64, f64) -> Option<Option<f64>>>),
    /// For tests: heights given by hand, for a tool with this corner radius.
    #[cfg(test)]
    GivenRound(Box<dyn Fn(f64, f64, f64) -> Option<Option<f64>>>, f64),
}

/// The place a tool's stock is asked for: its disc, and how far its axis may be from the point
/// read. A number alone is a disc standing still.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reach {
    radius: f64,
    /// Its axis anywhere within this of the point.
    beside: f64,
    /// Its axis anywhere up to this far along a line through the point.
    along: f64,
    /// How much higher a face of the blank counts than one a tool has cut.
    over_raw: f64,
    /// Stock no higher than this needs no closer look: read higher than it is, up to this, does no
    /// harm.
    enough: f64,
}

impl From<f64> for Reach {
    fn from(radius: f64) -> Reach {
        Reach { radius, beside: 0.0, along: 0.0, over_raw: 0.0, enough: f64::NEG_INFINITY }
    }
}

impl Reach {
    /// How far from the point stock under the tool `out` from its axis can lie.
    fn of(&self, out: f64) -> f64 {
        (out + self.beside).hypot(self.along)
    }
    fn whole(&self) -> f64 {
        self.of(self.radius)
    }
    fn beside(self, beside: f64) -> Reach {
        Reach { beside, ..self }
    }
    fn along(self, along: f64) -> Reach {
        Reach { along, ..self }
    }
    fn over_raw(self, over_raw: f64) -> Reach {
        Reach { over_raw, ..self }
    }
    fn enough(self, enough: f64) -> Reach {
        Reach { enough, ..self }
    }
}

/// The parts of `tool` (its shank and holder) that reach farther out than all under them: how high
/// over the tip each starts, and how much farther out than the cutter it reaches. None for a tool
/// that can't be drawn.
pub(crate) fn wider_parts(tool: &Tool) -> Vec<(f64, f64)> {
    let Ok(bare) = Stack::of(tool, 0.0) else { return Vec::new() };
    let radius = 0.5 * tool.diameter;
    let mut parts: Vec<(f64, f64)> = Vec::new();
    for p in &bare.pieces {
        let more = p.radius - radius;
        if more > 0.0 && !parts.iter().any(|q| q.0 <= p.lift && q.1 >= more) {
            parts.push((p.lift, more));
        }
    }
    parts
}

impl StockTops<'_> {
    /// How high the tip has to stand for the whole tool to be over the stock: the `cutter`'s own
    /// answer, and under each wider part the stock's top (by `read`) less how high that part starts.
    fn whole_tool(
        cutter: Option<Option<f64>>,
        wider: &[(f64, f64)],
        highest: Option<f64>,
        reach: Reach,
        read: impl Fn(Reach) -> Option<Option<f64>>,
    ) -> Option<Option<f64>> {
        let highest = highest.map_or(f64::INFINITY, |h| h + reach.over_raw);
        let mut need = cutter?;
        for &(lift, more) in wider {
            // A part that starts over all the stock, or can't ask for more, needs no look.
            if highest - lift <= need.unwrap_or(f64::NEG_INFINITY).max(reach.enough) {
                continue;
            }
            if let Some(top) = read(Reach { radius: reach.radius + more, enough: reach.enough + lift, ..reach })? {
                need = Some(need.map_or(top - lift, |n| n.max(top - lift)));
            }
        }
        Some(need)
    }

    /// The stock's top as the cutter's [`StockTops::near`] (`whole`: [`StockTops::near_whole`])
    /// reads it, under a part with no round end.
    fn under_flat(&self, x: f64, y: f64, reach: Reach, whole: bool) -> Option<Option<f64>> {
        match self {
            StockTops::Round { left, .. } => {
                let flat = StockTops::Left(left);
                if whole { flat.near_whole(x, y, reach) } else { flat.near(x, y, reach) }
            }
            #[cfg(test)]
            StockTops::GivenRound(f, _) => f(x, y, reach.whole()),
            _ if whole => self.near_whole(x, y, reach),
            _ => self.near(x, y, reach),
        }
    }

    /// `Some(top)` of the material within `reach` of `(x, y)` (`Some(None)`: none there), `None`
    /// when it can't be told.
    pub(crate) fn near(&self, x: f64, y: f64, reach: impl Into<Reach>) -> Option<Option<f64>> {
        let reach: Reach = reach.into();
        match self {
            // The conservative copy shows a wall the finishing tool touches (the part's own, or
            // one roughed to it) closer than it is: by its wall skin, and by what the roughing's
            // fitted outline leaves (up to ~3 roughing tolerances). Read inside both, or every
            // pass that starts on a wall feeds down from the wall's top (Bill, 2026-12-10: a plate's
            // Steep and shallow, all 1,524 plunges fed from the stock's top, 25 min).
            StockTops::Left(s) => s.top_over(x, y, (reach.whole() - s.wall_skin() - WALL_LEFT).max(0.0), reach.over_raw),
            StockTops::Round { left, corner } => {
                round_top(|r| left.top_over(x, y, (r - left.wall_skin() - WALL_LEFT).max(0.0), reach.over_raw), reach, *corner)
            }
            StockTops::Raw(top) => Some(Some(*top)),
            StockTops::Unknown => None,
            StockTops::WholeTool { cutter, wider, highest } => {
                StockTops::whole_tool(cutter.near(x, y, reach), wider, *highest, reach, |r| cutter.under_flat(x, y, r, false))
            }
            #[cfg(test)]
            StockTops::Given(f) => f(x, y, reach.whole()),
            #[cfg(test)]
            StockTops::GivenWhole(f, _) => f(x, y, reach.whole()),
            #[cfg(test)]
            StockTops::GivenRaw(f) => f(x, y, reach.whole()).map(|t| t.map(|t| t + reach.over_raw)),
            #[cfg(test)]
            StockTops::GivenRound(f, corner) => round_top(|r| f(x, y, r), reach, *corner),
        }
    }

    /// Whether stock as high as `top` within `r` of `(x, y)` is known to be a face of the blank no
    /// tool has cut (not where the blank can't be told).
    fn is_raw(&self, top: f64, x: f64, y: f64, r: f64) -> bool {
        match self {
            StockTops::Left(left) | StockTops::Round { left, .. } => matches!(left.blank, Blank::Faces(_)) && left.blank.may_be(top, x, y, r),
            StockTops::WholeTool { cutter, .. } => cutter.is_raw(top, x, y, r),
            #[cfg(test)]
            StockTops::GivenRaw(_) => true,
            _ => false,
        }
    }

    /// As [`StockTops::near`] but over the tool's whole disc, a wall's leftover included.
    pub(crate) fn near_whole(&self, x: f64, y: f64, reach: impl Into<Reach>) -> Option<Option<f64>> {
        let reach: Reach = reach.into();
        match self {
            StockTops::Left(s) => s.top_over(x, y, reach.whole(), reach.over_raw),
            StockTops::Round { left, corner } => round_top(|r| left.top_over(x, y, r, reach.over_raw), reach, *corner),
            StockTops::WholeTool { cutter, wider, highest } => {
                StockTops::whole_tool(cutter.near_whole(x, y, reach), wider, *highest, reach, |r| cutter.under_flat(x, y, r, true))
            }
            #[cfg(test)]
            StockTops::GivenWhole(_, f) => f(x, y, reach.whole()),
            _ => self.near(x, y, reach),
        }
    }
}

/// How many rings a round end is read in ([`round_top`]).
const END_RINGS: usize = 8;

/// The lowest a round-ended tool's tip may stand over the stock, or `None` for nothing there:
/// `top(r)` is the stock's top within `r` of the point read, the tool has a `corner` radius, and
/// its axis is anywhere `reach` allows. The stock under the end's rise counts lower by that rise:
/// on a slope, the flat disc's highest point stands well over where the ball touches, and the tool
/// fed down from there. In rings, each with the stock's top over all of it and the end's least rise
/// over it: stock farther from the point than a ring reaches ([`Reach::of`]) is farther than that
/// ring from the axis, wherever `beside` lets the axis be, so never too low. Along a line
/// ([`Reach::along`]) that holds for the places read half a step either way of each other taken
/// together, not for one alone: what the tool meets near the end of one's half step can show only
/// at the next (Verify Vera, 2026-12-23).
fn round_top(top: impl Fn(f64) -> Option<Option<f64>>, reach: Reach, corner: f64) -> Option<Option<f64>> {
    let corner = corner.min(reach.radius);
    let whole = top(reach.whole())?;
    // Nothing within the whole disc or too low to matter, or a tool with no round end to speak of.
    if whole.is_none_or(|t| t <= reach.enough) || corner <= 0.0 {
        return Some(whole);
    }
    let flat = reach.radius - corner;
    let mut tip = top(reach.of(flat))?;
    for k in 1..=END_RINGS {
        let out = |k: usize| corner * k as f64 / END_RINGS as f64;
        let rise = corner - (corner * corner - out(k - 1) * out(k - 1)).max(0.0).sqrt();
        let over = if k == END_RINGS { whole } else { top(reach.of(flat + out(k)))? };
        tip = match (tip, over.map(|t| t - rise)) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
    }
    Some(tip)
}

/// How far in from the tool's edge (of its diameter, and at least in mm: .030 in) stock must reach
/// to count as deep stock ([`StockLeft::unroughed`]): what a roughed wall still has on it reaches
/// the edge at any depth, and is not that (Verify Vera, 2026-12-23).
const DEEP_IN_FROM_EDGE: (f64, f64) = (0.1, 0.762);

/// How far along a pass (in tool radii) [`feed_into_stock`] starts looking for a column clear
/// of a wall's leftover to come down in.
const COLUMN_FROM: f64 = 0.25;

/// How far along a pass (in tool radii) [`feed_into_stock`] looks for that column at most.
const COLUMN_TO: f64 = 3.0;

/// How far apart (in tool radii) [`feed_into_stock`] tries columns along a straight move.
const COLUMN_STEP: f64 = 0.25;

/// How much (mm) a roughed wall may stand proud of the part, past the conservative skin, and
/// still not count as stock for a finishing tool touching it: 3 × the 0.1 mm roughing
/// tolerance (the fitted outline's most), and a hundredth for rounding. Thicker leftovers, and
/// any stock to leave, are read.
pub(crate) const WALL_LEFT: f64 = 0.31;

/// The most points a sideways rapid is read at for stock under it.
const MAX_RAPID_SAMPLES: usize = 2000;

/// How far (mm) a sideways rapid's tip must stay over the stock it crosses (its top already
/// grown by the stock's cell) to stay a rapid.
const SIDEWAYS_CLEAR: f64 = 0.25;

/// What [`feed_into_stock`] changed.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Fed {
    /// Rapids changed: lifted over the stock, or made (partly or wholly) feed moves.
    pub changed: usize,
    /// Where the first sideways or slanted rapid planned through stock starts: the finishing
    /// tool cuts stock no roughing took there.
    pub through: Option<[f64; 3]>,
}

/// Every rapid straight down (the first move counts as one) stops [`PLUNGE_FROM`] above the stock
/// within `radius` of it, and the rest of the way is fed at `plunge_feed`; one that ends above it
/// is left as it is, and so is every other move. For a thread mill or a bore, which comes down in
/// a hole that may not be open yet. Answers where it feeds through stock: the point it comes down
/// to, at the stock's top, and how much stands there (mm).
pub(crate) fn feed_down_into_stock(moves: &mut Vec<Move>, tops: &StockTops<'_>, radius: f64, plunge_feed: f64) -> Vec<([f64; 3], f64)> {
    let mut out = Vec::with_capacity(moves.len());
    let mut through = Vec::new();
    let mut at: Option<[f64; 3]> = None;
    for m in std::mem::take(moves) {
        if m.kind.is_marker() {
            out.push(m);
            continue;
        }
        let to = m.to;
        let p = at.replace(to).unwrap_or([to[0], to[1], f64::INFINITY]);
        let down = matches!(m.kind, MoveKind::Rapid) && (to[0] - p[0]).hypot(to[1] - p[1]) <= 1e-9 && to[2] < p[2];
        // Read to the tool's edge less the skin a cut wall shows: beside a finished wall is open.
        let floor = match tops.near(to[0], to[1], radius).filter(|_| down) {
            Some(Some(top)) if to[2] < top => {
                through.push(([to[0], to[1], top], top - to[2]));
                top + PLUNGE_FROM
            }
            _ => f64::NEG_INFINITY,
        };
        if to[2] >= floor {
            out.push(m);
            continue;
        }
        if floor < p[2] {
            out.push(Move { to: [to[0], to[1], floor], ..m.clone() });
        }
        out.push(Move { kind: MoveKind::Linear, feed: plunge_feed, ..m });
    }
    *moves = out;
    through
}

/// Where `moves` come straight down, rapid or fed, from above the stock within `radius` into it:
/// the point at the stock's top and how deep under it they go (mm), once for each move that ends
/// lower. A descent that starts under the stock's top is inside what is already cut. Read over
/// the tool's whole disc, so the ring a pilot leaves counts, and so does an open hole's own wall
/// where it stands within the stock's skin and [`WALL_LEFT`] of the tool.
pub(crate) fn comes_down_through(moves: &[Move], tops: &StockTops<'_>, radius: f64) -> Vec<([f64; 3], f64)> {
    let mut through = Vec::new();
    let mut at: Option<[f64; 3]> = None;
    // Where the descent it is on began.
    let mut from = f64::INFINITY;
    for m in moves.iter().filter(|m| !m.kind.is_marker()) {
        let to = m.to;
        let straight = matches!(m.kind, MoveKind::Rapid | MoveKind::Linear);
        if !(straight && at.replace(to).is_none_or(|p| (to[0] - p[0]).hypot(to[1] - p[1]) <= 1e-9 && to[2] < p[2])) {
            at = Some(to);
            from = to[2];
        } else if let Some(Some(top)) = tops.near_whole(to[0], to[1], radius)
            && to[2] < top
            && from >= top
        {
            through.push(([to[0], to[1], top], top - to[2]));
        }
    }
    through
}

/// Finishing passes (Parallel, Steep and shallow, 3D Contour) are planned against the part
/// alone: each comes down at a rapid to [`PLUNGE_FROM`] over its first point, which can be deep
/// inside stock no roughing has taken yet (Sid, 2026-12-10: 195 rapids into the stock on
/// a plate, up to 16 mm deep, the finishing running before the 3D Adaptive). A rapid into stock
/// is a crash on the machine, so here each rapid down stops `clearance` above the stock within
/// `radius` of it and the rest is fed at `plunge_feed` (the first move counts as coming straight
/// down from above); a rapid sideways or slanted whose tip comes within [`SIDEWAYS_CLEAR`] of the
/// stock anywhere along it goes up and over the stock instead ([`over_low_stock`]), or, where
/// that takes longer and the tip only skims it, is fed whole at `feed` (the cutting feed; fed at
/// the plunge feed, one part's Steep and shallow spent 1,937 of 2,847 in on them, 2026-12-23).
/// Once the kernel's stop over this thread is stopped the moves left are dropped: the caller asks
/// for the stop too, and keeps no toolpath.
pub(crate) fn feed_into_stock(moves: &mut Vec<Move>, tops: &StockTops<'_>, radius: f64, clearance: f64, feed: f64, plunge_feed: f64) -> Fed {
    let mut fed = Fed::default();
    let src = over_low_stock(std::mem::take(moves), tops, radius, clearance, feed, plunge_feed, &mut fed);
    let mut out = Vec::with_capacity(src.len());
    let mut at: Option<[f64; 3]> = None;
    // Whether the last way sideways was a low hop.
    let mut low = false;
    let still = coming_down(radius, clearance);
    let stop = solidcraft_kernel::stop_token();
    for (i, m) in src.iter().cloned().enumerate() {
        if stop.as_ref().is_some_and(|s| s.is_cancelled()) {
            break;
        }
        // A marker is not a move: its point means nothing.
        if m.kind.is_marker() {
            out.push(m);
            continue;
        }
        let from = at;
        at = Some(m.to);
        if from.is_none_or(|p| (m.to[0] - p[0]).hypot(m.to[1] - p[1]) > 1e-9) {
            low = m.role == MoveRole::Link;
        }
        if !matches!(m.kind, MoveKind::Rapid) {
            out.push(m);
            continue;
        }
        let to = m.to;
        // The first move comes from wherever the tool is (a tool change, the operation before):
        // taken as straight down from above.
        let p = from.unwrap_or([to[0], to[1], f64::INFINITY]);
        let flat = (to[0] - p[0]).hypot(to[1] - p[1]);
        if flat <= 1e-9 {
            // Straight up never meets stock the tool, its shank and holder did not just come through.
            if to[2] >= p[2] {
                out.push(m);
                continue;
            }
            // Down: a rapid to `clearance` over the stock there, then the feed.
            let down = still.enough(to[2] - clearance);
            let floor = floor_over(tops.near(to[0], to[1], down), clearance);
            // Clear of the stock read inside the wall's leftover, but the whole disc meets it
            // (a pass starting on a sloped wall, 0.25 mm of roughing left on it: Bill,
            // 2026-12-18, a thousand rapids skimming it on a plate): come down instead in a
            // column clear over the whole disc, and feed across onto the start (Verify Vera's
            // offset column). The column stands on the pass's own path a little way on, and the
            // feed goes back along that path at this height: the pass goes there lower down, so
            // none of it can touch the part (the stock read alone can't say that: an operation
            // before may have cut below the part).
            let whole = floor_over(tops.near_whole(to[0], to[1], down), clearance);
            // Where stock stands under the start as well (a floor the roughing left), the column
            // goes down to over that floor and the rest is fed at the start itself: beside a boss
            // the feed never starts over the boss's top (Bill's run, 2026-12-23).
            let over = start_over(to, floor);
            let ahead = src.get(i + 1..).unwrap_or(&[]);
            // After a low hop the pass must run straight to it: a straight way there cuts the
            // corner a bend goes round, low enough to meet a clamp inside it.
            let column = |p: [f64; 3]| {
                clear_column(tops, p, over, ahead, radius, clearance)
                    .filter(|(q, back)| !low || runs_straight(*q, back))
                    .or_else(|| column_beside(tops, p, over, radius, clearance))
                    .map(|c| (p, c))
            };
            // A low hop can end too low over a face beside the step to go across to the column:
            // it goes up over that face first, where that is quicker than feeding all the way
            // down through air (the engine's test of a finish from the side, 2026-12-23: .52 in
            // at the plunge feed at every pass).
            let from_higher = || {
                let round = coming_down(radius, clearance).beside(BESIDE[BESIDE.len() - 1].min(0.5 * radius));
                let high = floor_over(tops.near_whole(to[0], to[1], round), clearance) + OVER_FLOOR;
                let quicker = 2.0 * hop::move_time(high - p[2], hop::LIFT_RAPID) < (p[2] - over[2]) / plunge_feed;
                if high.is_finite() && high > p[2] && quicker { column([p[0], p[1], high]) } else { None }
            };
            if over[2] < whole.min(p[2])
                && from.is_some()
                && let Some((cross, (q, back))) = column(p).or_else(from_higher)
            {
                fed.changed += 1;
                if cross[2] > p[2] {
                    out.push(Move { to: cross, ..m.clone() });
                }
                out.push(Move { to: [q[0], q[1], cross[2]], ..m.clone() });
                out.push(Move { to: [q[0], q[1], over[2]], ..m.clone() });
                out.extend(back.into_iter().map(|(kind, end)| Move { kind, to: end, feed, role: MoveRole::LeadIn, ..m.clone() }));
                if over[2] > to[2] {
                    out.push(Move { kind: MoveKind::Linear, feed: plunge_feed, ..m });
                }
                continue;
            }
            // No such column: what stands within the disc may be a wall's leftover or stock no
            // operation has taken (SurfCAM rows 188, 236 and 260, 2026-12-23: a lead-in beside a
            // plate's corner rapided .395 in down along it), so the feed starts over it.
            let floor = floor.max(whole);
            if to[2] >= floor {
                out.push(m);
                continue;
            }
            fed.changed += 1;
            if floor < p[2] {
                out.push(Move { to: [to[0], to[1], floor], ..m.clone() });
            }
            out.push(Move { kind: MoveKind::Linear, feed: plunge_feed, ..m });
            continue;
        }
        // Sideways or slanted, and still near the stock ([`over_low_stock`] did not lift it): fed
        // whole, going down no faster than a plunge.
        match under(tops, p, to, radius) {
            Under::Clear => out.push(m),
            Under::Stock { .. } => {
                let drop = p[2] - to[2];
                let feed = if drop > 0.0 { feed.min(plunge_feed * flat.hypot(drop) / drop) } else { feed };
                fed.changed += 1;
                // Still the link it was, never drawn as cutting (George, 2026-12-23).
                out.push(Move { kind: MoveKind::Linear, feed, role: MoveRole::Link, ..m });
            }
            Under::Unknown => {
                fed.changed += 1;
                fed.through.get_or_insert(p);
                out.push(Move { kind: MoveKind::Linear, feed: plunge_feed, role: MoveRole::Link, ..m });
            }
        }
    }
    let mut out = one_climb(out);
    // A low hop is proved clear along its straight line only, and a rapid does not follow it: every
    // sideways move of one is a feed ([`hop`]), up and down stay rapids.
    let mut at: Option<[f64; 3]> = None;
    for m in out.iter_mut().filter(|m| !m.kind.is_marker()) {
        let sideways = at.is_some_and(|p| (m.to[0] - p[0]).hypot(m.to[1] - p[1]) > 1e-9);
        at = Some(m.to);
        if sideways && m.role == MoveRole::Link && matches!(m.kind, MoveKind::Rapid) {
            m.kind = MoveKind::Linear;
            m.feed = hop::link_feed(feed);
        }
    }
    *moves = out;
    fed
}

/// `moves` with rapids straight up one after the other made one: a low hop taken up over the stock
/// went up in two. The stock check knows a way out of the tool's own cut by the feed just before it,
/// so the second read as a rapid through stock .45 in deep where a strip stands higher than the
/// flutes (part 10's pocket floors, 87 of them, 2026-12-26). So did a hop cut short at a jaw.
fn one_climb(moves: Vec<Move>) -> Vec<Move> {
    let mut out: Vec<Move> = Vec::with_capacity(moves.len());
    for m in moves {
        if let [.., from, first] = out.as_mut_slice()
            && !from.kind.is_marker()
            && [&*first, &m].iter().all(|r| matches!(r.kind, MoveKind::Rapid) && r.axis == from.axis)
            && [first.to, m.to].iter().all(|to| to[0] == from.to[0] && to[1] == from.to[1])
            && from.to[2] < first.to[2]
            && first.to[2] < m.to[2]
        {
            first.to = m.to;
        } else {
            out.push(m);
        }
    }
    out
}

/// The reach of a tool of `radius` coming down at a rapid to `clearance` over the stock: over a
/// face of the blank no tool has cut yet, [`PLUNGE_FROM`] is kept (Verify Vera, 2026-12-23: a
/// saw-cut or cast blank is easily .03 to .06 in over its size).
fn coming_down(radius: f64, clearance: f64) -> Reach {
    Reach::from(radius).over_raw((PLUNGE_FROM - clearance).max(0.0))
}

/// The reach of a tool of `radius` crossing the stock at a rapid, [`SIDEWAYS_CLEAR`] over it: over
/// a face of the blank no tool has cut yet, [`PLUNGE_FROM`] is kept, as [`coming_down`] does.
fn crossing(radius: f64) -> Reach {
    Reach::from(radius).over_raw(PLUNGE_FROM - SIDEWAYS_CLEAR)
}

/// How far (mm) over the height a rapid down may reach over a floor's stock a column beside is
/// asked for, so the same floor under the column does not count as standing in it.
const OVER_FLOOR: f64 = 0.05;

/// Where a column beside comes down to for a start at `to`: its own height, or just over the
/// stock on a `floor` ([`floor_over`]) that stands under it.
fn start_over(to: [f64; 3], floor: f64) -> [f64; 3] {
    if floor > to[2] { [to[0], to[1], floor + OVER_FLOOR] } else { to }
}

/// `clearance` over the stock's top `near` a place: no floor with no stock there, and no way
/// down at a rapid where it can't be told.
fn floor_over(near: Option<Option<f64>>, clearance: f64) -> f64 {
    match near {
        Some(Some(top)) => top + clearance,
        Some(None) => f64::NEG_INFINITY,
        None => f64::INFINITY,
    }
}

/// The stock under a sideways or slanted rapid.
enum Under {
    /// The tip stays [`SIDEWAYS_CLEAR`] over it all along ([`crossing`]: more over a raw face).
    Clear,
    /// It does not: the tip goes this far (mm) under the stock's top at most (negative: over it),
    /// and the stock within the tool's whole disc along the way reaches this height. `raw`: the tip
    /// would go into it through a face of the blank no tool has cut.
    Stock { deep: f64, top: f64, raw: bool },
    /// The stock can't be told somewhere along it.
    Unknown,
}

/// What stands under a rapid from `p` to `to`. Samples `step` apart each read a disc reaching
/// half a step along both ways past the tool, so nothing between two is missed, and the tip's
/// lowest over a whole step: what the tool meets between two places may show at only one of them,
/// the farther one too ([`round_top`]). Over the whole disc: a crossing has no reason to skim a
/// standing wall at a rapid, and the wall's skin is only the most it may show too close (Verify
/// Vera, 2026-12-23); how `deep` leaves a wall's leftover out.
fn under(tops: &StockTops<'_>, p: [f64; 3], to: [f64; 3], radius: f64) -> Under {
    let flat = (to[0] - p[0]).hypot(to[1] - p[1]);
    let n = ((flat / radius.max(0.1)).ceil() as usize).clamp(1, MAX_RAPID_SAMPLES);
    let reach = crossing(radius).along(0.5 * flat / n as f64);
    let sink = (to[2] - p[2]).abs() / n as f64;
    let at = |k: usize| {
        let t = k as f64 / n as f64;
        [p[0] + t * (to[0] - p[0]), p[1] + t * (to[1] - p[1]), p[2] + t * (to[2] - p[2])]
    };
    let mut clear = true;
    for q in (0..=n).map(at) {
        let low = q[2] - sink - SIDEWAYS_CLEAR;
        match tops.near_whole(q[0], q[1], reach.enough(low)) {
            Some(top) => clear &= top.is_none_or(|t| t <= low),
            None => return Under::Unknown,
        }
        if !clear {
            break;
        }
    }
    if clear {
        return Under::Clear;
    }
    let (mut deep, mut top, mut raw) = (f64::NEG_INFINITY, f64::NEG_INFINITY, false);
    for q in (0..=n).map(at) {
        match (tops.near(q[0], q[1], reach.over_raw(0.0)), tops.near_whole(q[0], q[1], reach)) {
            (Some(t), Some(whole)) => {
                if let Some(t) = t {
                    let into = t - (q[2] - sink);
                    deep = deep.max(into);
                    raw |= into > SIDEWAYS_CLEAR && tops.is_raw(t, q[0], q[1], reach.whole());
                }
                top = top.max(whole.unwrap_or(f64::NEG_INFINITY));
            }
            _ => return Under::Unknown,
        }
    }
    Under::Stock { deep, top, raw }
}

/// Whether the way `back` from `q` along a pass is one straight line to its start.
fn runs_straight(q: [f64; 2], back: &[(MoveKind, [f64; 3])]) -> bool {
    let Some((_, start)) = back.last() else { return false };
    let (ux, uy) = (start[0] - q[0], start[1] - q[1]);
    let long = ux.hypot(uy);
    let on = |p: &[f64; 3]| {
        let (x, y) = (p[0] - q[0], p[1] - q[1]);
        (x * uy - y * ux).abs() <= 1e-3 * long && (-1e-3..=long + 1e-3).contains(&((x * ux + y * uy) / long))
    };
    long > 1e-9 && back.iter().all(|(kind, end)| *kind == MoveKind::Linear && on(end))
}

/// `src` with each sideways or slanted rapid that would meet the stock taken up, across over the
/// stock and down (three rapids: [`feed_into_stock`] then stops the last over the stock at its
/// end). Always where the tip would go more than [`SIDEWAYS_CLEAR`] deep, a finishing tool
/// ploughing a slot through stock no roughing took; where it only skims, when that is quicker than
/// feeding across it. Straight up is out of the tool's own cut, and higher over the same line and
/// straight down onto its end are clear of the part wherever the rapid itself was.
///
/// A low hop is never fed through what it meets: it goes over it, or up to the link height where
/// that is quicker or the stock can't be told.
fn over_low_stock(src: Vec<Move>, tops: &StockTops<'_>, radius: f64, clearance: f64, feed: f64, plunge_feed: f64, fed: &mut Fed) -> Vec<Move> {
    let mut out = Vec::with_capacity(src.len());
    let mut at: Option<[f64; 3]> = None;
    let link_z = src.iter().filter(|m| !m.kind.is_marker()).map(|m| m.to[2]).fold(f64::NEG_INFINITY, f64::max);
    let stop = solidcraft_kernel::stop_token();
    for (i, m) in src.iter().enumerate() {
        if stop.as_ref().is_some_and(|s| s.is_cancelled()) {
            break;
        }
        if m.kind.is_marker() {
            out.push(m.clone());
            continue;
        }
        let (from, to) = (at, m.to);
        at = Some(to);
        let Some(p) = from.filter(|p| matches!(m.kind, MoveKind::Rapid) && (to[0] - p[0]).hypot(to[1] - p[1]) > 1e-9) else {
            out.push(m.clone());
            continue;
        };
        let hop = m.role == MoveRole::Link;
        let (deep, top, raw) = match under(tops, p, to, radius) {
            Under::Stock { deep, top, raw } => (deep, top, raw),
            Under::Unknown if hop && link_z > p[2].max(to[2]) => (f64::NEG_INFINITY, f64::INFINITY, false),
            _ => {
                out.push(m.clone());
                continue;
            }
        };
        let mut high = (top + SIDEWAYS_CLEAR + 1e-6).max(p[2]).max(to[2]);
        let mut role = m.role;
        if hop && !(high < link_z && hop::low_is_quicker(p, to, high, link_z, feed)) {
            // Up where every link went before there were low hops: plain rapids.
            (high, role) = (if high.is_finite() { high.max(link_z) } else { link_z }, MoveRole::Auto);
        }
        let over = [to[0], to[1], high];
        if deep > SIDEWAYS_CLEAR {
            // A link just over the part goes low on purpose: the stock beside it is no sign that
            // the roughing is missing, unless it stands as high as the blank itself.
            if !hop || raw {
                fed.through.get_or_insert(p);
            }
        } else if !hop {
            let down = coming_down(radius, clearance);
            let floor = floor_over(tops.near(to[0], to[1], down), clearance);
            let whole = floor_over(tops.near_whole(to[0], to[1], down), clearance);
            let start = start_over(to, floor);
            let column = start[2] >= whole
                || (start[2] < over[2]
                    && (clear_column(tops, over, start, src.get(i + 1..).unwrap_or(&[]), radius, clearance).is_some()
                        || column_beside(tops, over, start, radius, clearance).is_some()));
            let plunge = (if column { start[2] } else { floor.max(whole).min(high) } - to[2]).max(0.0);
            let flat = (to[0] - p[0]).hypot(to[1] - p[1]);
            let lift = hop::move_time(high - p[2], hop::LIFT_RAPID)
                + hop::move_time(flat, hop::LIFT_RAPID)
                + hop::move_time(high - to[2], hop::LIFT_RAPID)
                + plunge / plunge_feed;
            if hop::move_time(flat.hypot(to[2] - p[2]), feed) <= lift {
                out.push(m.clone());
                continue;
            }
        }
        fed.changed += 1;
        for to in [[p[0], p[1], high], over, to] {
            if out.last().is_none_or(|l: &Move| l.kind.is_marker() || l.to != to) {
                out.push(Move { to, role, ..m.clone() });
            }
        }
    }
    out
}

/// How far to the side (mm) [`column_beside`] looks, nearest first: past a wall's leftover (its
/// skin and [`WALL_LEFT`]).
const BESIDE: [f64; 5] = [0.25, 0.5, 0.75, 1.0, 1.5];

/// How many ways round the start [`column_beside`] looks.
const BESIDE_WAYS: usize = 16;

/// The nearest place just beside `to` where the tool, coming from `p`, is clear of the stock over
/// its whole disc down to `clearance` under `to`, and the straight feed back to `to`: where
/// [`clear_column`] finds none on the pass itself (it runs along the wall, or along the uncut
/// stock's edge, all the way).
fn column_beside(tops: &StockTops<'_>, p: [f64; 3], to: [f64; 3], radius: f64, clearance: f64) -> Option<([f64; 2], Vec<(MoveKind, [f64; 3])>)> {
    let below = |x: f64, y: f64, r: Reach, z: f64| match tops.near_whole(x, y, r.enough(z - 1e-9)) {
        Some(None) => true,
        Some(Some(top)) => top < z,
        None => false,
    };
    for d in BESIDE.into_iter().filter(|d| *d <= 0.5 * radius) {
        for k in 0..BESIDE_WAYS {
            let (s, c) = (std::f64::consts::TAU * k as f64 / BESIDE_WAYS as f64).sin_cos();
            let q = [to[0] + d * c, to[1] + d * s];
            // Feeding back over `d`, the tool also covers a sliver neither of its two places does:
            // all of it within `d²/8r` past the radius of either (Verify Vera, 2026-12-23).
            if below(q[0], q[1], coming_down(radius, clearance).beside(d * d / (8.0 * radius)), to[2] - clearance)
                && below(q[0], q[1], crossing(radius).beside(d), p[2] - SIDEWAYS_CLEAR)
            {
                return Some((q, vec![(MoveKind::Linear, to)]));
            }
        }
    }
    None
}

/// A point on the pass after `to` (`ahead`: the moves after the rapid down to it), between
/// [`COLUMN_FROM`] and [`COLUMN_TO`] tool radii along it (every [`COLUMN_STEP`] along a
/// straight move, at an arc's end), whose whole disc is `clearance` under
/// `to`'s height and which a rapid from `p` at `p`'s height reaches with its tip
/// [`SIDEWAYS_CLEAR`] over the stock; with the moves (kind, end) that feed from it back along
/// the pass to `to`, at `to`'s height. Only moves at or under `to`'s height count, straight or
/// arcs about the tool axis, up to the first rapid: the pass goes over each of them lower down,
/// so the same moves at `to`'s height stay off the part. `None` when there is no such point.
fn clear_column(
    tops: &StockTops<'_>,
    p: [f64; 3],
    to: [f64; 3],
    ahead: &[Move],
    radius: f64,
    clearance: f64,
) -> Option<([f64; 2], Vec<(MoveKind, [f64; 3])>)> {
    let below = |x: f64, y: f64, r: Reach, z: f64| match tops.near_whole(x, y, r.enough(z - 1e-9)) {
        Some(None) => true,
        Some(Some(top)) => top < z,
        None => false,
    };
    let z = to[2];
    let mut prev = [to[0], to[1]];
    let mut along = 0.0;
    let mut back: Vec<(MoveKind, [f64; 3])> = Vec::new();
    for m in ahead {
        if m.kind.is_marker() {
            continue;
        }
        if m.to[2] > z + 1e-9 {
            return None;
        }
        let end = [m.to[0], m.to[1]];
        let step = match &m.kind {
            MoveKind::Linear => (end[0] - prev[0]).hypot(end[1] - prev[1]),
            MoveKind::Arc { center, normal, ccw } if normal[0].abs() < 1e-9 && normal[1].abs() < 1e-9 => {
                // About the tool axis: its swept angle (a full turn when it ends where it began).
                let a0 = (prev[1] - center[1]).atan2(prev[0] - center[0]);
                let a1 = (end[1] - center[1]).atan2(end[0] - center[0]);
                let turns_ccw = *ccw == (normal[2] > 0.0);
                let mut sweep = if turns_ccw { a1 - a0 } else { a0 - a1 }.rem_euclid(std::f64::consts::TAU);
                if sweep < 1e-12 {
                    sweep = std::f64::consts::TAU;
                }
                (prev[0] - center[0]).hypot(prev[1] - center[1]) * sweep
            }
            _ => return None,
        };
        if step <= 1e-9 {
            prev = end;
            continue;
        }
        let kind = match &m.kind {
            MoveKind::Arc { center, normal, ccw } => MoveKind::Arc { center: [center[0], center[1], z], normal: *normal, ccw: !ccw },
            _ => MoveKind::Linear,
        };
        back.push((kind, [prev[0], prev[1], z]));
        // The points tried on this move: every quarter radius along a straight one, the end of
        // an arc.
        let first = (along / (COLUMN_STEP * radius)).floor() as usize + 1;
        let tries: Vec<[f64; 2]> = if matches!(m.kind, MoveKind::Linear) {
            (first..)
                .map(|k| k as f64 * COLUMN_STEP * radius)
                .take_while(|d| *d <= (along + step).min(COLUMN_TO * radius))
                .filter(|d| *d >= COLUMN_FROM * radius)
                .map(|d| {
                    let t = (d - along) / step;
                    [prev[0] + t * (end[0] - prev[0]), prev[1] + t * (end[1] - prev[1])]
                })
                .collect()
        } else if along + step >= COLUMN_FROM * radius && along + step <= COLUMN_TO * radius {
            vec![end]
        } else {
            Vec::new()
        };
        for q in tries {
            if !below(q[0], q[1], coming_down(radius, clearance), z - clearance) {
                continue;
            }
            // Across at `p`'s height to it, sampled like a sideways rapid.
            let flat = (q[0] - p[0]).hypot(q[1] - p[1]);
            let n = ((flat / radius.max(0.1)).ceil() as usize).clamp(1, MAX_RAPID_SAMPLES);
            let reach = crossing(radius).along(0.5 * flat / n as f64);
            let across = (0..=n).all(|j| {
                let t = j as f64 / n as f64;
                below(p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1]), reach, p[2] - SIDEWAYS_CLEAR)
            });
            if across {
                back.reverse();
                return Some((q, back));
            }
        }
        along += step;
        prev = end;
        if along >= COLUMN_TO * radius {
            return None;
        }
    }
    None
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
        if self.by_columns {
            0.0
        } else if self.square {
            std::f64::consts::SQRT_2 * tol.max(0.0)
        } else {
            2.0 * tol.max(0.0)
        }
    }

    fn section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<Region2>, String> {
        let question = Question::Section([low, high, tol].map(f64::to_bits));
        let known = self.sections.lock().unwrap_or_else(|p| p.into_inner()).get(&question).cloned();
        let answer = known.unwrap_or_else(|| self.read_section(low, high, tol));
        self.note(question, &answer);
        answer
    }

    /// Asked at every level and the same every time (the stock does not change while it is
    /// read), so it is worked out once.
    fn top(&self) -> Option<f64> {
        let top = self.read_top();
        self.note(Question::Top, &top);
        top
    }

    fn closer(&self) -> Option<&dyn Remaining> {
        self.closer.as_deref().map(|c| c as &dyn Remaining)
    }
}

#[cfg(test)]
#[path = "manufacture_surface_tests.rs"]
mod tests;
