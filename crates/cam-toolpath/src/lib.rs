//! SolidCraft CAM: 2.5D milling toolpath strategies.
//!
//! A strategy turns one [`Operation`] and its [`Tool`] into a
//! [`Toolpath`] (`crates/cam-model`), in the setup's WCS (or the operation's work plane for 3+2).
//! The geometry it cuts is given as exact planar regions ([`Region2`]: lines and circular arcs)
//! in that frame's XY plane; [`resolve`] reads them from a body through the kernel interface.
//!
//! Every decision about where the tool may go is made on exact geometry, through `kernel-api`'s
//! [`Regions`]: the tool-centre region of a cutter of
//! radius `r` in a region `R` is `R` minus the union of the radius-`r` bands round every boundary
//! line and arc ([`offset`]), a boolean of regions whose boundaries are lines and arcs, never a
//! polygon or a mesh. Toolpaths are therefore gouge-free by construction; the tests check that
//! analytically, and the simulation crate checks it again independently in 3D.
//!
//! Strategies here: [`face`], [`contour`] (outside, inside, on; lead arcs; ramps), [`pocket`]
//! (offset clearing with islands, stay-down links where the link stays inside the cleared
//! region), [`adaptive`] (2D adaptive clearing: fronts one radial width of cut apart), [`slot`] (along a centreline, back and forth), [`thread`] (thread milling: helical orbits, radial passes, axial steps, multi-start), [`chamfer`] (a pointed tool round
//! top edges) and [`drill`] (canned cycles, nearest-hole order). [`generate`] dispatches an
//! operation to its strategy.
//!
//! Conventions (`crates/cam-model`): millimetres, radians, mm/min, Z up, tool axis +Z. Heights in
//! [`Passes`] are absolute Z in the toolpath's frame. Cutting is climb milling for a
//! right-hand (M03) cutter.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod adaptive;
pub mod bore;
mod build;
pub mod chamfer;
pub mod contour;
pub mod dovetail;
pub mod drill;
pub mod engagement;
mod error;
pub mod face;
pub mod figures;
mod geom2;
mod grow;
pub mod offset;
pub mod pocket;
pub mod probe;
pub mod remaining;
pub mod resolve;
pub mod slot;
pub mod thread;
pub mod trace;
mod trim;

pub use cad_values::{Loop2, Region2, Seg2, Vec2};
pub use drill::Hole;
pub use error::ToolpathError;
pub use thread::ThreadHole;

use std::sync::atomic::{AtomicBool, Ordering};

use solidcraft_cam_model::{
    Coolant, CutDirection, Finding, FindingKind, HeavyBite, Operation, OperationKind, Passes, Setup, Strategy, Tool, Toolpath,
};
use solidcraft_kernel_api::regions::Regions;

/// The geometry an operation cuts, already resolved into its frame (see [`resolve`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Geometry {
    /// Planar regions in the frame's XY plane: the pocket floor for a pocket, the area enclosed
    /// by the chosen edges for a contour, the area to face for a face (empty = the stock's
    /// outline).
    pub regions: Vec<Region2>,
    /// Holes for a drill operation.
    pub holes: Vec<Hole>,
    /// Open chains of lines and arcs, each end to end: a slot's centreline.
    pub paths: Vec<Vec<Seg2>>,
    /// The Z of the face the chosen edges are on, for a 2D chamfer (`None`: the stock's top).
    pub top: Option<f64>,
    /// Holes (or bosses, for an external thread) to thread mill, with their diameters.
    pub threads: Vec<ThreadHole>,
    /// The features a probing operation measures.
    pub probe_targets: Vec<probe::ProbeTarget>,
    /// The solids round them (the part, as prisms, and the fixtures), which a probe's moves are
    /// checked against.
    pub obstacles: Vec<probe::Obstacle>,
    /// For a 2D chamfer: areas enclosed by picked hole edges, the material OUTSIDE each (a
    /// picked hole's loop as a filled region). The chamfer runs inside them. `regions` are the
    /// other way round: material inside, chamfered from outside.
    pub openings: Vec<Region2>,
    /// Round holes or bosses to bore, from the picked round wall faces: centre, finished
    /// diameter, what is there now and whether the face is a whole cylinder (the engine fills
    /// them).
    pub bores: Vec<bore::BoreHole>,
}

/// Feeds, speeds and coolant for one operation: the operation's own, or its tool preset's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Feeds {
    pub spindle_rpm: f64,
    pub cutting: f64,
    pub plunge: f64,
    /// Feed for ramps (helical or along the profile).
    pub ramp: f64,
    pub coolant: Coolant,
}

impl Feeds {
    /// The operation's feeds, or the tool preset it names.
    pub fn of(op: &Operation, tool: &Tool) -> Result<Feeds, ToolpathError> {
        let feeds = match op.preset {
            None => {
                Feeds { spindle_rpm: op.spindle_rpm, cutting: op.cutting_feed, plunge: op.plunge_feed, ramp: op.plunge_feed, coolant: op.coolant }
            }
            Some(i) => {
                let p = tool.presets.get(i).ok_or_else(|| ToolpathError::NoPreset { tool: tool.id.clone(), preset: i })?;
                Feeds { spindle_rpm: p.spindle_rpm, cutting: p.cutting_feed, plunge: p.plunge_feed, ramp: p.ramp_feed, coolant: p.coolant }
            }
        };
        for (name, v) in
            [("spindle speed", feeds.spindle_rpm), ("cutting feed", feeds.cutting), ("plunge feed", feeds.plunge), ("ramp feed", feeds.ramp)]
        {
            if !(v.is_finite() && v > 0.0) {
                return Err(ToolpathError::Parameter { name, value: v });
            }
        }
        Ok(feeds)
    }
}

/// The cutter as the 2.5D strategies see it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cutter {
    /// Cutting radius, mm.
    pub radius: f64,
    /// Whether the tool cuts at its centre (the tool record's `centre_cutting`; `None` = not
    /// known). A tool known not to (an inserted cutter, a core-type end mill) keeps the entry
    /// helix it was given: a smaller orbit could leave a post its dead centre rides down onto.
    pub centre_cutting: Option<bool>,
}

impl Cutter {
    /// A straight tool's cutter. A tapered tool (`taper_angle` not 0) is refused, naming it:
    /// these strategies offset by one radius, which under-reports a taper's reach
    /// (`cam-plan/INTERFACES.md`, 2026-12-05).
    pub fn of(tool: &Tool) -> Result<Cutter, ToolpathError> {
        if let Some(a) = tool.taper_angle
            && a != 0.0
        {
            return Err(ToolpathError::TaperedTool { tool: tool.id.clone(), number: tool.number });
        }
        let r = tool.diameter / 2.0;
        if !(r.is_finite() && r > 0.0) {
            return Err(ToolpathError::Parameter { name: "tool diameter", value: tool.diameter });
        }
        Ok(Cutter { radius: r, centre_cutting: tool.centre_cutting })
    }
}

/// A request to stop a long generation, set from another thread (the workspace's Cancel). The
/// strategies look at it between region operations and return [`ToolpathError::Cancelled`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Stop<'a>(Option<&'a AtomicBool>);

impl<'a> Stop<'a> {
    /// Never stops.
    pub const NEVER: Stop<'static> = Stop(None);

    /// Stops once `flag` is set.
    pub fn on(flag: &'a AtomicBool) -> Stop<'a> {
        Stop(Some(flag))
    }

    pub(crate) fn check(&self) -> Result<(), ToolpathError> {
        match self.0 {
            Some(f) if f.load(Ordering::Relaxed) => Err(ToolpathError::Cancelled),
            _ => Ok(()),
        }
    }
}

/// [`generate_until`] that never stops early.
pub fn generate<K: Regions>(kernel: &K, setup: &Setup, op: &Operation, tool: &Tool, geometry: &Geometry) -> Result<Toolpath, ToolpathError> {
    generate_until(kernel, setup, op, tool, geometry, Stop::NEVER)
}

/// Generates the toolpath of `op` (which must be one of `setup`'s operations or use its frame)
/// with `tool`, on `geometry`. `kernel` is any kernel's planar-region operations.
/// Stops with [`ToolpathError::Cancelled`] once `stop` is set.
pub fn generate_until<K: Regions>(
    kernel: &K,
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    geometry: &Geometry,
    stop: Stop,
) -> Result<Toolpath, ToolpathError> {
    let (strategy, work_plane) = match &op.kind {
        OperationKind::ThreeAxis(s) => (s, None),
        OperationKind::Positional { origin, x_axis, z_axis, strategy } => (strategy, Some((*origin, *x_axis, *z_axis))),
        OperationKind::MultiAxis(_) => return Err(ToolpathError::Unsupported("simultaneous multi-axis strategies")),
    };
    // A probe turns no spindle and runs no coolant: its feed is its own (`Probe::feed`).
    if let Strategy::Probe(settings) = strategy {
        if tool.kind != solidcraft_cam_model::ToolKind::Probe {
            return Err(ToolpathError::Probe(format!("tool {} ({}) is not a probe", tool.number, tool.id)));
        }
        let (targets, obstacles) = if settings.from_stock {
            if work_plane.is_some() {
                return Err(ToolpathError::Unsupported("probing from the stock on a tilted work plane"));
            }
            probe::onto_stock(&geometry.probe_targets, &geometry.obstacles, &setup.stock)?
        } else {
            (geometry.probe_targets.clone(), geometry.obstacles.clone())
        };
        let highest = targets.iter().map(|t| probe::top_of(&t.feature)).fold(f64::NEG_INFINITY, f64::max);
        let clearance = face::stock_top(&setup.stock, work_plane.as_ref()).map_or(highest, |t| t.max(highest)) + drill::DEFAULT_CLEARANCE_ABOVE;
        let bands = probe::tool_bands(tool)?;
        let (moves, mut findings) = probe::probe(kernel, settings, &targets, &obstacles, &bands, clearance)?;
        // Library workholding is not among the obstacles yet (its models are read only where a
        // fixture library folder is given): each fixture is named as unchecked, which holds Post,
        // never passed over in silence.
        if !setup.workholding.is_empty() {
            let at = moves.iter().find(|m| m.kind != solidcraft_cam_model::MoveKind::Rapid).map_or([0.0, 0.0, clearance], |m| m.to);
            findings.extend(probe::workholding_unchecked(&setup.workholding).into_iter().map(|kind| solidcraft_cam_model::Finding { at, kind }));
        }
        return Ok(Toolpath {
            operation: op.id.clone(),
            tool: tool.id.clone(),
            spindle_rpm: 0.0,
            coolant: Coolant::Off,
            work_plane,
            moves,
            findings,
        });
    }
    // INTERFACES: a setting this crate does not honour yet is refused, never ignored.
    if let Strategy::Face { passes }
    | Strategy::Contour2d { passes, .. }
    | Strategy::Slot { passes, .. }
    | Strategy::Pocket2d { passes, .. }
    | Strategy::Adaptive2d { passes, .. } = strategy
        && passes.feed_height.is_some()
    {
        return Err(ToolpathError::Unsupported("a set feed height (until the strategies are built for it)"));
    }
    let feeds = Feeds::of(op, tool)?;
    // A dovetail cutter is tapered, so the flanks are made before the straight cutter is read;
    // they never refuse (findings say what stopped them).
    if let Strategy::DovetailFlanks { tenon, at, radial_stock, axial_stock, radial_passes, stepover, direction, passes } = strategy {
        let (moves, findings) = match (work_plane.is_some(), direction) {
            (true, _) => (
                Vec::new(),
                vec![Finding {
                    at: [0.0; 3],
                    kind: FindingKind::NotGenerated { why: "dovetail flanks on a tilted work plane are not made yet".into() },
                }],
            ),
            (false, CutDirection::Both) => (
                Vec::new(),
                vec![Finding {
                    at: *at,
                    kind: FindingKind::NotGenerated { why: "a dovetail flank is cut one way: choose climb or conventional".into() },
                }],
            ),
            (false, d) => {
                let spec = dovetail::Flanks {
                    tenon: *tenon,
                    at: *at,
                    radial_stock: *radial_stock,
                    axial_stock: *axial_stock,
                    radial_passes: *radial_passes,
                    stepover: *stepover,
                    climb: *d == CutDirection::Climb,
                    clearance: passes.clearance_height,
                    retract: passes.retract_height,
                    compensation: op.compensation,
                };
                dovetail::flanks(&spec, &setup.stock, tool, &feeds)
            }
        };
        return Ok(Toolpath {
            operation: op.id.clone(),
            tool: tool.id.clone(),
            spindle_rpm: feeds.spindle_rpm,
            coolant: feeds.coolant,
            work_plane,
            moves,
            findings,
        });
    }
    let cutter = Cutter::of(tool)?;
    let mut findings = Vec::new();
    let moves = match strategy {
        Strategy::Face { passes } => {
            let area = if geometry.regions.is_empty() {
                face::stock_outline(&setup.stock, work_plane.as_ref())?
            } else {
                face::regions_bounds(&geometry.regions)?
            };
            face::face(area, cutter, passes, &feeds)?
        }
        Strategy::Contour2d { passes, side, .. } => contour::contour(kernel, &geometry.regions, cutter, *side, passes, &feeds, stop)?,
        Strategy::Pocket2d { passes, .. } => pocket::pocket(kernel, &geometry.regions, cutter, passes, &feeds, stop)?,
        Strategy::Drill { cycle, .. } => {
            // The model carries no drill heights yet: rapids between holes run above the stock.
            let top = face::stock_top(&setup.stock, work_plane.as_ref())?;
            drill::drill(&geometry.holes, *cycle, top + drill::DEFAULT_CLEARANCE_ABOVE, drill::DEFAULT_RETRACT_ABOVE, feeds.plunge)?
        }
        Strategy::Slot { passes, .. } => slot::slot(&geometry.paths, passes, &feeds, stop)?,
        Strategy::Chamfer2d { width, tip_offset, .. } => {
            let stock_top = face::stock_top(&setup.stock, work_plane.as_ref())?;
            let heights = chamfer::ChamferHeights {
                top: geometry.top.unwrap_or(stock_top),
                retract: stock_top + drill::DEFAULT_RETRACT_ABOVE,
                clearance: stock_top + drill::DEFAULT_CLEARANCE_ABOVE,
            };
            let (moves, found) =
                chamfer::chamfer_with_openings(kernel, &geometry.regions, &geometry.openings, tool, *width, *tip_offset, heights, &feeds, stop)?;
            findings = found;
            moves
        }
        Strategy::Adaptive2d { passes, optimal_load, from_outside, heavy_bite, .. } => {
            // INTERFACES: the helix diameter is read only with a ramp angle (without one the
            // entry plunges), so only then is it checked.
            if let Some(d) = passes.helix_diameter
                && passes.ramp_angle.is_some()
                && !(d.is_finite() && d > tool.diameter)
            {
                return Err(ToolpathError::Parameter { name: "helix diameter (not above the tool diameter)", value: d });
            }
            // Either way the feed is slowed over any span still over the limit (George, 2026-12-06:
            // "choose either").
            let style = match heavy_bite {
                HeavyBite::SlowFeed => adaptive::FrontStyle::Sharp,
                HeavyBite::EvenBite => adaptive::FrontStyle::Rounded,
            };
            let (moves, found) = adaptive::adaptive_with(kernel, &geometry.regions, cutter, passes, *optimal_load, &feeds, style, stop)?;
            findings = found;
            // From outside needs the setup's fixture sections to prove the side clear (plan "2D
            // adaptive from outside the stock"; Vera: never beside the stock unchecked). Until the
            // engine passes them, it cuts as the helix entry does and says so (George's rule:
            // a toolpath, never a refusal).
            if *from_outside {
                let at =
                    moves.iter().find(|m| !matches!(m.kind, solidcraft_cam_model::MoveKind::Section { .. })).map_or([0.0, 0.0, passes.top], |m| m.to);
                findings.push(Finding {
                    at,
                    kind: FindingKind::note(
                        "Entered by helix, not from outside the stock: entering from outside needs the setup's fixtures checked first",
                        &[],
                    ),
                });
            }
            moves
        }
        Strategy::ThreadMill {
            internal,
            pitch,
            hand,
            starts,
            major_diameter,
            thread_depth,
            top,
            bottom,
            teeth_per_step,
            radial_passes,
            spring_pass,
            direction,
            ..
        } => {
            // The named thread (`thread`) is read by the app through its thread service, which
            // fills the numbers here; this crate reads only the numbers.
            let spec = thread::ThreadSpec {
                internal: *internal,
                pitch: *pitch,
                hand: *hand,
                starts: *starts,
                major_diameter: *major_diameter,
                thread_depth: *thread_depth,
                top: *top,
                bottom: *bottom,
                teeth_per_step: *teeth_per_step,
                radial_passes: *radial_passes,
                spring_pass: *spring_pass,
                direction: *direction,
            };
            let stock_top = face::stock_top(&setup.stock, work_plane.as_ref())?;
            let heights =
                thread::ThreadHeights { retract_above: drill::DEFAULT_RETRACT_ABOVE, clearance: stock_top + drill::DEFAULT_CLEARANCE_ABOVE };
            let (moves, found) = thread::thread_mill(&geometry.threads, &spec, tool, &feeds, heights, stop)?;
            findings = found;
            moves
        }
        Strategy::Bore { internal, passes, pitch, finishing_passes, spring_pass, direction, .. } => {
            let climb = match direction {
                CutDirection::Climb => true,
                CutDirection::Conventional => false,
                // The model refuses Both for a bore (`doc::manufacture`); here too, by name.
                CutDirection::Both => return Err(ToolpathError::Unsupported("a bore cutting both ways")),
            };
            let spec = bore::BoreSpec {
                internal: *internal,
                pitch: *pitch,
                finishing_passes: *finishing_passes,
                spring_pass: *spring_pass,
                climb,
                ae_limit: preset_stepover(op, tool),
            };
            let (moves, found) = bore::bore(&geometry.bores, &spec, passes, tool, &feeds, stop)?;
            findings = found;
            moves
        }
        Strategy::Trace { passes, axial_offset, chamfer, .. } => {
            let spec = trace::TraceSpec { axial_offset: *axial_offset, chamfer: chamfer.map(|c| (c.width, c.tip_offset)) };
            let (moves, found) = trace::trace(&geometry.paths, &spec, passes, tool, &feeds, stop)?;
            findings = found;
            moves
        }
        // Engraving's toolpath is made by `solidcraft-cam-engrave` (its own font and the
        // control's engraving cycle), not here.
        Strategy::Engrave(_) => return Err(ToolpathError::Unsupported("engraving here (the engraving crate makes it)")),
        Strategy::Probe(_) => return Err(ToolpathError::Unsupported("probing here (made above)")),
        // Scribing drops imported curves onto the part's surface: `solidcraft-cam-scribe` makes it.
        Strategy::Scribe { .. } => return Err(ToolpathError::Unsupported("scribing here (the scribing crate makes it)")),
        Strategy::DovetailFlanks { .. } => return Err(ToolpathError::Unsupported("dovetail flanks here (made above)")),
        Strategy::ManualNc(_) => return Err(ToolpathError::Unsupported("a Manual NC entry here (cam-model's `ManualNc::toolpath` makes it)")),
        Strategy::Locked(_) => return Err(ToolpathError::Unsupported("an imported toolpath here (its moves are stored in the design, never made)")),
        Strategy::Adaptive3d { .. }
        | Strategy::Parallel3d { .. }
        | Strategy::Scallop3d { .. }
        | Strategy::Pencil3d { .. }
        | Strategy::Contour3d { .. } => {
            return Err(ToolpathError::Unsupported("3D strategies"));
        }
    };
    Ok(Toolpath {
        operation: op.id.clone(),
        tool: tool.id.clone(),
        spindle_rpm: feeds.spindle_rpm,
        coolant: feeds.coolant,
        work_plane,
        moves,
        findings,
    })
}

/// The radial width the operation's tool preset names (its stepover, mm), the limit a bore ring
/// is held to; `None` without a preset or a stepover in it.
fn preset_stepover(op: &Operation, tool: &Tool) -> Option<f64> {
    op.preset.and_then(|i| tool.presets.get(i)).and_then(|p| p.stepover).filter(|v| v.is_finite() && *v > 0.0)
}

/// The Z levels of a multi-depth cut, top down, evenly spaced and none deeper than `stepdown`
/// apart, ending at `bottom + axial_stock_to_leave`. Errors for a hostile or impossible set.
pub fn depth_levels(passes: &Passes) -> Result<Vec<f64>, ToolpathError> {
    check_passes(passes)?;
    let last = passes.bottom + passes.axial_stock_to_leave;
    let span = passes.top - last;
    if span < -solidcraft_math::EPS {
        return Err(ToolpathError::Parameter { name: "bottom height (above the top)", value: passes.bottom });
    }
    if span <= solidcraft_math::EPS {
        return Ok(vec![last]);
    }
    let n = (span / passes.stepdown - 1e-9).ceil().max(1.0);
    if n > MAX_LEVELS as f64 {
        return Err(ToolpathError::TooManyPasses);
    }
    let n = n as usize;
    Ok((1..=n).map(|i| if i == n { last } else { passes.top - span * i as f64 / n as f64 }).collect())
}

/// The shortest arc a toolpath holds (chord and length, mm): a shorter one is written as a line,
/// since a post rounding its ends to one point would make a full circle of it.
pub const MIN_ARC_CHORD: f64 = 0.005;

/// The most depth levels, rings or rows one operation makes before it is refused.
pub const MAX_LEVELS: usize = 10_000;

pub(crate) fn check_passes(p: &Passes) -> Result<(), ToolpathError> {
    let finite = [
        ("top height", p.top),
        ("bottom height", p.bottom),
        ("clearance height", p.clearance_height),
        ("retract height", p.retract_height),
        ("radial stock to leave", p.radial_stock_to_leave),
        ("axial stock to leave", p.axial_stock_to_leave),
        ("lead radius", p.lead_radius),
    ];
    for (name, value) in finite {
        if !value.is_finite() {
            return Err(ToolpathError::Parameter { name, value });
        }
    }
    if !(p.stepdown.is_finite() && p.stepdown > 0.0) {
        return Err(ToolpathError::Parameter { name: "stepdown", value: p.stepdown });
    }
    if p.lead_radius < 0.0 {
        return Err(ToolpathError::Parameter { name: "lead radius", value: p.lead_radius });
    }
    if p.retract_height < p.top {
        return Err(ToolpathError::Parameter { name: "retract height (below the top)", value: p.retract_height });
    }
    if p.clearance_height < p.retract_height {
        return Err(ToolpathError::Parameter { name: "clearance height (below the retract height)", value: p.clearance_height });
    }
    if let Some(a) = p.ramp_angle
        && !(a.is_finite() && a > 0.0 && a <= std::f64::consts::FRAC_PI_2)
    {
        return Err(ToolpathError::Parameter { name: "ramp angle", value: a });
    }
    Ok(())
}
