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
mod between;
mod bite;
mod blend;
pub mod bore;
pub mod bore_cone;
mod build;
pub mod chamfer;
mod clip;
mod close;
pub mod comp;
pub mod contour;
mod corner;
mod crumbs;
mod dilate;
pub mod drill;
pub mod engagement;
pub mod entry;
mod error;
pub mod face;
mod face_within;
mod feet;
pub mod figures;
pub mod fit;
pub mod fixtures;
pub mod floor_left;
mod geom2;
mod grow;
mod heavy;
mod joined;
pub use grow::moved_right;
pub mod keep_clear;
pub(crate) mod landing;
pub use landing::down_on_stock;
pub mod link;
mod middle;
pub mod offset;
mod open_floor;
pub mod outline;
pub mod open_air;
pub mod open_chain;
mod place;
pub mod pocket;
pub mod probe;
pub mod ramp_start;
pub mod remaining;
pub mod resolve;
pub mod rest;
pub mod rough3d;
mod sides;
pub mod slot;
pub mod steer;
pub mod stock_beside;
mod tabs;
pub mod thread;
pub mod trace;
mod trim;
mod turned;
pub mod uncut;
mod weld;

pub use cad_values::{Loop2, Region2, Seg2, Vec2};
pub use drill::Hole;
pub use error::ToolpathError;
pub use open_floor::FloorSides;
pub use thread::ThreadHole;

use std::sync::atomic::{AtomicBool, Ordering};

use solidcraft_cam_model::{
    Compensation, Coolant, CutDirection, FaceDirection, FaceEnds, Finding, FindingKind, HeavyBite, Move, MoveKind, Operation, OperationKind, Passes,
    ProbeLeftOut, Setup, Side, Stock, Strategy, TabPlacement, Tool, Toolpath,
};
use solidcraft_kernel_api::regions::Regions;

/// How the part's walls meet the floor a 2D adaptive clears down to: where a corner radius bigger than the
/// tool's own can be left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Feet {
    /// Drawn sharp, or not known.
    #[default]
    Sharp,
    /// On a radius the part is drawn with, on every floor picked.
    Drawn,
    /// They go on down: the part has no floor there.
    NoFloor,
}

/// The geometry an operation cuts, already resolved into its frame (see [`resolve`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Geometry {
    /// Planar regions in the frame's XY plane: the pocket floor for a pocket, the area enclosed
    /// by the chosen edges for a contour, the area to face for a face (empty = the stock's
    /// outline).
    pub regions: Vec<Region2>,
    /// For a pocket or a 2D adaptive: what each of `regions` stands beside, index for index
    /// (missing = [`FloorSides::Outline`]). An open one is cleared off its open sides, up to the
    /// part's walls, which `obstacles` holds.
    pub floors: Vec<FloorSides>,
    /// For a 2D adaptive: how the part's walls meet the floor it clears down to.
    pub feet: Feet,
    /// For a pocket or a 2D adaptive: the Z of the flat face each of `regions` was picked as, index
    /// for index (`None` or missing: an area with no floor of its own). It is never cut below that
    /// ([`floors_held`]).
    pub floor_heights: Vec<Option<f64>>,
    /// For a face with a picked outline: the highest the part bodies stand (`None`: not known).
    pub part_top: Option<f64>,
    /// Holes for a drill operation.
    pub holes: Vec<Hole>,
    /// Open chains of lines and arcs, each end to end: a slot's centreline.
    pub paths: Vec<Vec<Seg2>>,
    /// The Z of the face the chosen edges are on, for a 2D chamfer (`None`: the stock's top).
    pub top: Option<f64>,
    /// For a 2D chamfer whose picked edges lie at different heights: the Z of each of `regions`
    /// and of `openings`, index for index (George, 2026-12-07: each pick is chamfered at its own
    /// height). Empty, or shorter than its list, the rest are at `top`.
    pub region_tops: Vec<f64>,
    pub opening_tops: Vec<f64>,
    /// For a 2D chamfer, how wide the chamfer already modelled on each of `regions` and of
    /// `openings` is (mm, across the top, from the wall), index for index; 0 or missing for a
    /// sharp edge. The operation's width is cut past it (George, 2026-12-22, like Fusion: width 0
    /// on a modelled chamfer cuts it as modelled).
    pub region_chamfers: Vec<f64>,
    pub opening_chamfers: Vec<f64>,
    /// Holes (or bosses, for an external thread) to thread mill, with their diameters.
    pub threads: Vec<ThreadHole>,
    /// The features a probing operation measures.
    pub probe_targets: Vec<probe::ProbeTarget>,
    /// The solids round them (the part, as prisms, and the fixtures), which a probe's moves are
    /// checked against.
    pub obstacles: Vec<probe::Obstacle>,
    /// A body of the part could not be read, so `obstacles` doesn't have all of it.
    pub part_unread: bool,
    /// The fixtures (a library one by use id, a body of the design by name) that are among a
    /// probing's `obstacles`: checked, so not named as unchecked.
    pub probe_checked: Vec<String>,
    /// For a 2D chamfer: areas enclosed by picked hole edges, the material OUTSIDE each (a
    /// picked hole's loop as a filled region). The chamfer runs inside them. `regions` are the
    /// other way round: material inside, chamfered from outside. For a 2D contour with Open chain
    /// on: the whole loops picked whose air is inside them, cut inside whatever the side says.
    pub openings: Vec<Region2>,
    /// Round holes or bosses to bore, from the picked round wall faces: centre, finished
    /// diameter, what is there now and whether the face is a whole cylinder (the engine fills
    /// them).
    pub bores: Vec<bore::BoreHole>,
    /// The highest material standing over the round holes to bore, read over each whole hole from
    /// the stock left before this operation (the engine fills it). `None`: not read, and the
    /// whole stock's top counts instead.
    pub bore_material_top: Option<f64>,
    /// Loops of walls to bore round that are not one round hole (a slot, any closed pocket
    /// outline; George 2026-12-16 "ramp around it like Bore's helix"): each the area inside the
    /// walls, metal outside, in the frame's XY plane (the engine fills them from picked walls).
    pub wall_loops: Vec<Region2>,
    /// Where the walls of each of `wall_loops` end (absolute Z), index for index; `None` or
    /// missing: bored to the operation's bottom, as [`bore::BoreHole::bottom`].
    pub wall_bottoms: Vec<Option<f64>>,
    /// Slots whose walls open onto the stock's edge: bored round the walls and out through the
    /// mouth, entered from beside the stock ([`bore::OpenSlot`]).
    pub open_slots: Vec<bore::OpenSlot>,
    /// For a 2D contour inside: sides of `regions`' outer loops that run along the part's open
    /// edge (no wall rises from the floor there). The contour carries each one straight out past
    /// the stock, so the passes run the walls' whole length and off the ends.
    pub open_sides: Vec<Seg2>,
    /// The setup's part bodies the picks are not on, as prisms: every 2.5D strategy keeps its
    /// tool out of them as it does out of the fixtures, cuts the rest, and names each one it
    /// left cutting out for ([`FindingKind::PartBlocked`]).
    pub other_parts: Vec<probe::Obstacle>,
    /// The setup's part, as prisms, where the operation is made from other bodies in its place: the
    /// flutes may cut into it, and the rest of the tool, the links and the rapids keep off it.
    pub real_part: Vec<probe::Obstacle>,
    /// For a 2D contour with `open_chain` set: the picked edges as open chains, each with the
    /// face area it runs along and which side of it the tool goes (the engine reads the side).
    pub open_chains: Vec<open_chain::OpenChain>,
    /// For a 2D chamfer: the top each of `open_chains` is cut from and the width of the chamfer
    /// modelled on it, index for index, as `region_tops` and `region_chamfers`.
    pub chain_levels: Vec<(f64, f64)>,
    /// For a 2D contour or chamfer of picked edges: the picked bodies themselves where they stand over
    /// those edges, so a pass never runs through them ([`fixtures::OwnSection`]). For a face with a
    /// picked outline, where they stand over it: said in red where a pass runs into them.
    pub own_part: Vec<fixtures::OwnSection>,
    /// For a 2D contour round the outline of picked faces: their bodies between the bottom and the lowest
    /// of those faces. For one along picked edges: what of their bodies looks up between the bottom and
    /// the lowest of those edges, near them. Said in red where a pass runs into it: the bottom typed is cut.
    pub under_picks: Vec<fixtures::OwnSection>,
    /// For a 2D chamfer with leads: the picked bodies cut across at a few heights from just under each
    /// height the picks are at (`over`) down to the tool's tip, so the way on or off beside one edge
    /// keeps off metal across a narrow slot from it.
    pub beside: Vec<fixtures::OwnSection>,
    /// For a 2D contour of edges picked at several heights: the lowest, over which `own_part`
    /// stands. Said where that leaves cutting out.
    pub lowest_pick: Option<f64>,
    /// For a 2D contour whose loops are not all cut on its `side`: the picks in groups, each cut on
    /// one side by itself, one after the other. The rest of this geometry is then empty.
    pub by_side: Vec<SideGroup>,
    /// The stock, the part and the pieces beside them as boxes: outside them a way down goes at
    /// rapid ([`open_air::open_beside`]). `None`: not known, and every way down there is fed.
    pub metal: Option<open_air::Metal>,
}

/// Loops (or open runs) of a 2D contour cut on one side.
#[derive(Clone, Debug, PartialEq)]
pub struct SideGroup {
    pub side: Side,
    pub geometry: Geometry,
    /// The part body they were picked on, named where its wall cuts another side's pass short.
    pub body: String,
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
    /// Where a descent stops rapiding and goes on at the plunge feed (Z, the operation's frame):
    /// [`feed_plane`]. `None`, or at or above the retract height, feeds down from the retract
    /// height.
    pub feed_plane: Option<f64>,
    /// The most a light adaptive cut is sped up, as a multiple of the cutting feed:
    /// [`adaptive::FEED_UP_MAX`], or 1 with the operation's speed-up off.
    pub light_cuts: f64,
    /// Adaptive cuts its open passes climb and conventional in turn instead of going back to climb
    /// every one (George, 2026-12-23: "sometimes i will run them both ways"). A pass along a wall
    /// still climbs.
    pub both_ways: bool,
    /// An adaptive's feed while the tool cuts nothing, when it was typed: the operation's
    /// `free_feed`. `None`: worked out from the cutting feed ([`Feeds::link_feed`]).
    pub link: Option<f64>,
}

/// The feed height when an operation sets none (mm above the top): 0.2 in.
pub const DEFAULT_FEED_HEIGHT: f64 = 5.08;

/// The Z a descent rapids down to before it feeds (INTERFACES, `Passes.feed_height`): the feed
/// height above the higher of the operation's top and the highest material, `material_top`.
/// `None` when the material's top is not known (stock given as a body with no in-process stock):
/// the descent then feeds from the retract height, as before.
pub fn feed_plane(passes: &Passes, material_top: Option<f64>) -> Option<f64> {
    let top = passes.top.max(material_top?);
    Some(top + passes.feed_height.unwrap_or(DEFAULT_FEED_HEIGHT))
}

impl Feeds {
    /// The feed of an adaptive's links over cut floor: as typed, else [`adaptive::link_feed`] of
    /// the cutting feed.
    pub fn link_feed(&self) -> f64 {
        self.link.unwrap_or_else(|| adaptive::link_feed(self.cutting))
    }

    /// The operation's feeds, or the tool preset it names.
    pub fn of(op: &Operation, tool: &Tool) -> Result<Feeds, ToolpathError> {
        let mut feeds = match op.preset {
            None => Feeds {
                spindle_rpm: op.spindle_rpm,
                cutting: op.cutting_feed,
                plunge: op.plunge_feed,
                ramp: op.plunge_feed,
                coolant: op.coolant,
                feed_plane: None,
                light_cuts: 1.0,
                both_ways: false,
                link: None,
            },
            Some(i) => {
                let p = tool.presets.get(i).ok_or_else(|| ToolpathError::NoPreset { tool: tool.id.clone(), preset: i })?;
                Feeds {
                    spindle_rpm: p.spindle_rpm,
                    cutting: p.cutting_feed,
                    plunge: p.plunge_feed,
                    ramp: p.ramp_feed,
                    coolant: p.coolant,
                    feed_plane: None,
                    light_cuts: 1.0,
                    both_ways: false,
                    link: None,
                }
            }
        };
        if op.speed_up_light_cuts {
            feeds.light_cuts = adaptive::FEED_UP_MAX;
        }
        feeds.both_ways = op.both_ways;
        feeds.link = op.free_feed;
        for (name, v) in [
            ("spindle speed", feeds.spindle_rpm),
            ("cutting feed", feeds.cutting),
            ("plunge feed", feeds.plunge),
            ("ramp feed", feeds.ramp),
            ("feed when not cutting", feeds.link_feed()),
        ] {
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
    /// Corner radius, mm: 0 for a flat end, the cutting radius for a ball.
    pub corner: f64,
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
        Cutter::at_the_end(tool)
    }

    /// The cutter of `tool` for `strategy`. A dovetail mill goes along a contour by its end, where
    /// it is widest: no wall is cut by more than that. Everywhere else as [`Cutter::of`].
    fn along(tool: &Tool, strategy: &Strategy) -> Result<Cutter, ToolpathError> {
        if tool.kind == solidcraft_cam_model::ToolKind::DovetailMill && matches!(strategy, Strategy::Contour2d { .. }) {
            return Cutter::at_the_end(tool);
        }
        Cutter::of(tool)
    }

    /// The size of the tool's end, whatever its sides do above it.
    fn at_the_end(tool: &Tool) -> Result<Cutter, ToolpathError> {
        let r = tool.diameter / 2.0;
        if !(r.is_finite() && r > 0.0) {
            return Err(ToolpathError::Parameter { name: "tool diameter", value: tool.diameter });
        }
        Ok(Cutter { radius: r, centre_cutting: tool.centre_cutting, corner: tool.round_end() })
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

/// The Z of the stock's top in the toolpath's frame: from the stock's own shape, or, for stock
/// carried from another setup (or given as a body), from the in-process stock `remaining`.
fn stock_top_of(stock: &Stock, plane: Option<&face::WorkPlane>, remaining: Option<&dyn remaining::Remaining>) -> Result<f64, ToolpathError> {
    match (stock, remaining) {
        (Stock::FromSetup { .. } | Stock::Body { .. }, Some(rem)) => {
            rem.top().ok_or(ToolpathError::Unsupported("heights from stock that holds no material"))
        }
        _ => face::stock_top(stock, plane),
    }
}

/// [`generate_until`] that never stops early.
pub fn generate<K: Regions>(kernel: &K, setup: &Setup, op: &Operation, tool: &Tool, geometry: &Geometry) -> Result<Toolpath, ToolpathError> {
    generate_until(kernel, setup, op, tool, geometry, Stop::NEVER)
}

/// Generates the toolpath of `op` (which must be one of `setup`'s operations or use its frame)
/// with `tool`, on `geometry`. `kernel` is any kernel's planar-region operations.
/// Stops with [`ToolpathError::Cancelled`] once `stop` is set. Not given the stock left by the
/// operations before, so a rest operation is refused ([`generate_with`]).
pub fn generate_until<K: Regions>(
    kernel: &K,
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    geometry: &Geometry,
    stop: Stop,
) -> Result<Toolpath, ToolpathError> {
    generate_with(kernel, setup, op, tool, geometry, None, None, stop)
}

/// [`generate_until`] given `remaining`, the stock the operations before `op` left (from the
/// conservative in-process stock only: [`remaining`]), which a 2D pocket or adaptive with
/// `rest` on clears only where it holds material ([`rest`]), and which a 2D contour with several
/// stepovers trims its roughing passes to ([`contour::contour_passes_around`]). Every other
/// strategy ignores it.
/// A rest operation with no `remaining` is not cut as a whole pocket.
///
/// Never refuses (George, 2026-12-08: "I want things to go through by default, the programmer
/// takes all responsibility for what gets sent out ... Same goes for generating toolpaths"):
/// whatever stops a strategy (a value it can't use, a tool that doesn't suit it, a strategy not
/// built yet, nothing to cut) gives an empty toolpath with a red [`FindingKind::NotMade`] saying
/// why, at the first point of the geometry ([`not_made`]). Only a stop asked for
/// ([`ToolpathError::Cancelled`]) is an error.
#[expect(clippy::too_many_arguments, reason = "the operation's setup, tool, geometry, stock left and fixtures, the kernel and a stop")]
pub fn generate_with<K: Regions>(
    kernel: &K,
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    geometry: &Geometry,
    remaining: Option<&dyn remaining::Remaining>,
    fixtures: Option<&dyn fixtures::Fixtures>,
    stop: Stop,
) -> Result<Toolpath, ToolpathError> {
    // Outlines from another CAD's file may not quite close: they are closed before anything reads
    // them (George's bar, 2026-12-23).
    let closed = weld::geometry(geometry);
    let geometry = closed.as_ref().unwrap_or(geometry);
    let made = made_to_floors(kernel, setup, op, tool, geometry, remaining, fixtures, stop).or_else(|e| {
        // Floors run off their open sides can come to an outline the kernel refuses further on: cut
        // as picked then, and said, as where the run off itself fails.
        let Some(walls) = walled(op, geometry).filter(|_| matches!(e, ToolpathError::Kernel(_)) && stop.check().is_ok()) else { return Err(e) };
        let Ok(mut t) = made_to_floors(kernel, setup, op, tool, &walls, remaining, fixtures, stop) else { return Err(e) };
        t.findings.push(cut_as_walls(geometry, cuts_down_to(op).unwrap_or_default(), &e));
        Ok(t)
    });
    // The stop also ends a boolean part way, which then answers as one that failed.
    stop.check()?;
    match made {
        Err(ToolpathError::Cancelled) => Err(ToolpathError::Cancelled),
        Err(e) => {
            // The kernel's own words are for whoever mends it, never for the panel.
            if let ToolpathError::Kernel(why) = &e {
                log::warn!("{}: no toolpath made: {why}", op.name);
            }
            Ok(not_made(op, tool, geometry, &e))
        }
        Ok(mut t) => {
            if let Some(fx) = fixtures {
                let less = cuts_down_to(op).map(|low| fixtures::cut_with_less(&t.findings, fx, low)).unwrap_or_default();
                fixtures::call_by_piece(&mut t.findings, fx, tool);
                fixtures::say_less(&mut t.findings, &less);
            }
            say_nothing_cut(&mut t);
            Ok(t)
        }
    }
}

/// The picks of `op`, a pocket or adaptive, with the open sides of their floors as walls; `None` where
/// none is open.
fn walled(op: &Operation, geometry: &Geometry) -> Option<Geometry> {
    let clears = matches!(op.kind.strategy()?, Strategy::Pocket2d { .. } | Strategy::Adaptive2d { .. });
    (clears && geometry.floors.iter().any(|f| f.run_off())).then(|| Geometry { floors: Vec::new(), ..geometry.clone() })
}

/// The note at the first pick where a floor's open sides are cut as walls, since `why`.
fn cut_as_walls(geometry: &Geometry, bottom: f64, why: &ToolpathError) -> Finding {
    let at = geometry.regions.iter().find_map(|r| r.outer.segs.first()).map(solidcraft_math::Seg2Geom::start).unwrap_or_default();
    let text = format!("The open sides of this floor could not be worked out ({why}), so they are cut as walls");
    Finding { at: [at.x, at.y, bottom], kind: FindingKind::note(&text, &[]) }
}

/// The lowest height `op` cuts to, for a strategy that clears or goes round down to its bottom.
fn cuts_down_to(op: &Operation) -> Option<f64> {
    match op.kind.strategy()? {
        Strategy::Pocket2d { passes, .. } | Strategy::Adaptive2d { passes, .. } => Some(passes.bottom + passes.axial_stock_to_leave),
        Strategy::Contour2d { passes, .. } | Strategy::Face { passes, .. } => Some(passes.bottom),
        _ => None,
    }
}

/// An empty toolpath always says so in red before anything else, and what stopped it (George,
/// 2026-12-24: "i want toolpaths to be clear about why they are not generating when they fail").
fn say_nothing_cut(t: &mut Toolpath) {
    let cuts = t.moves.iter().any(|m| !(m.kind.is_marker() || m.kind == MoveKind::Rapid));
    if cuts || t.findings.iter().any(|f| matches!(f.kind, FindingKind::NotMade { .. })) {
        return;
    }
    let in_the_way: Vec<(&Finding, &String)> = t
        .findings
        .iter()
        .filter_map(|f| match &f.kind {
            FindingKind::FixtureBlocked { fixture: what, .. } | FindingKind::PartBlocked { body: what, .. } => Some((f, what)),
            _ => None,
        })
        .collect();
    let mut names: Vec<&str> = in_the_way.iter().map(|(_, what)| what.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    let why = match names.as_slice() {
        [] if t.findings.iter().any(|f| matches!(f.kind, FindingKind::WiderThanHole { cut: false, .. })) => {
            "Nothing cut: the tool is too big for what is picked".to_string()
        }
        [] => "Nothing cut: no moves are left to make".to_string(),
        [one] => format!("Nothing cut: {one} is in the way"),
        [most @ .., last] => format!("Nothing cut: {} and {last} are in the way", most.join(", ")),
    };
    let probed = t.findings.iter().find_map(|f| match &f.kind {
        FindingKind::ProbeCycleLeftOut { why, .. } => Some(*why),
        _ => None,
    });
    let why = probed.map_or(why, |p| nothing_probed(p).to_string());
    // A name's own braces would read as a length.
    let why = why.replace(['{', '}'], "");
    let at = in_the_way.first().map(|(f, _)| f.at).or(t.findings.first().map(|f| f.at)).unwrap_or_default();
    t.findings.insert(0, Finding { at, kind: FindingKind::NotMade { why, lengths: Vec::new() } });
}

/// Why a probe toolpath with every pick left out measures nothing, from the first one left out.
fn nothing_probed(why: ProbeLeftOut) -> &'static str {
    match why {
        ProbeLeftOut::NoClearApproach => "Nothing probed: something is in the way where the probe comes down. Move what it measures, or the fixture",
        ProbeLeftOut::WallTooShort => {
            "Nothing probed: the wall is too short for the probe at this depth. Measure nearer its top, or use a smaller ball"
        }
        ProbeLeftOut::FixtureUnder => {
            "Nothing probed: a fixture is too close under the ball. Move the fixture, hold the part higher, or type a smaller depth"
        }
        ProbeLeftOut::Collision => "Nothing probed: the probe would touch something besides what it measures, a jaw or another wall",
        ProbeLeftOut::TooNarrow => "Nothing probed: the picked feature is too narrow for the probe. Use a smaller ball",
        ProbeLeftOut::NotSupported => "Nothing probed: this kind of probing can't be posted yet. Pick another",
    }
}

/// The empty toolpath of `op` that `e` stopped. It always carries one [`FindingKind::NotMade`]
/// saying why in shop words ("Nothing cut: ..."), its lengths kept out of the words so each
/// reader writes them in the design's units; Post holds it. A hole too narrow, a piece with no
/// room to enter or floor not reached also keep their own kind at their own place.
pub fn not_made(op: &Operation, tool: &Tool, geometry: &Geometry, e: &ToolpathError) -> Toolpath {
    let z = geometry.top.unwrap_or(0.0);
    let note = |text: String, lengths: &[f64]| (text, lengths.to_vec(), None);
    let (why, lengths, own): (String, Vec<f64>, Option<Finding>) = match e {
        ToolpathError::TooNarrow { x, y, needs } => (
            format!("Nothing cut: the picked area is too narrow for tool {} ({{}} across). It needs {{}} of room: use a smaller tool", tool.number),
            vec![tool.diameter, *needs],
            Some(Finding { at: [*x, *y, z], kind: FindingKind::TooNarrow { needs: *needs } }),
        ),
        ToolpathError::NoEntry { x, y, helix_diameter } => (
            "Nothing cut: there is no room to helix in. The smallest helix tried needs a {} hole: drill a start hole, or use a smaller tool".into(),
            vec![*helix_diameter],
            Some(Finding { at: [*x, *y, z], kind: FindingKind::NoEntry { helix_diameter: *helix_diameter } }),
        ),
        ToolpathError::Unreached { x, y } => (
            format!("Nothing cut: tool {} ({{}} across) can't get to the picked floor. Use a smaller tool, or check the stock to leave", tool.number),
            vec![tool.diameter],
            Some(Finding { at: [*x, *y, z], kind: FindingKind::Unreached }),
        ),
        // The names say what a value has to be where it isn't plain: "bottom (not below the top)".
        ToolpathError::Parameter { name, value } => {
            let is = match *value {
                _ if name.contains('(') => "",
                v if !v.is_finite() => ": it is not a number",
                0.0 => ": it is 0",
                v if v < 0.0 => ": it is below 0",
                _ => "",
            };
            note(format!("Nothing cut: check the {name}{is}"), &[])
        }
        ToolpathError::NoPreset { .. } => {
            note(format!("Nothing cut: tool {} no longer has the speeds and feeds picked here. Pick them again, or type them", tool.number), &[])
        }
        ToolpathError::Unsupported(what) => note(format!("Nothing cut: this can't be made yet: {what}"), &[]),
        ToolpathError::FreeForm => note(
            "Nothing cut: a picked edge is a free curve, and this toolpath follows lines and arcs only. Pick other edges, or use a 3D toolpath"
                .into(),
            &[],
        ),
        ToolpathError::TaperedTool { number, .. } => {
            note(format!("Nothing cut: tool {number} is tapered, and this toolpath needs a straight one"), &[])
        }
        ToolpathError::NoGeometry if nothing_read(geometry) && has_picks(op) => {
            note("Nothing cut: none of the picks could be read. Pick them again".into(), &[])
        }
        ToolpathError::NoGeometry if nothing_read(geometry) => note("Nothing cut: nothing is picked".into(), &[]),
        ToolpathError::NoGeometry => note("Nothing cut: nothing is left to cut where you picked".into(), &[]),
        ToolpathError::ToolDoesNotFit => note(
            format!("Nothing cut: tool {} ({{}} across) fits nowhere in the picked area. Use a smaller tool, or leave less stock", tool.number),
            &[tool.diameter],
        ),
        ToolpathError::NotAThreadMill { number, .. } => note(format!("Nothing cut: tool {number} is not a thread mill. Pick a thread mill"), &[]),
        ToolpathError::ToothPitch { number, tooth_pitch, pitch, .. } => note(
            format!(
                "Nothing cut: tool {number}'s teeth are {{}} apart, and this thread's pitch is {{}}. Pick a thread mill of that pitch, or one with a single tooth"
            ),
            &[*tooth_pitch, *pitch],
        ),
        ToolpathError::ProfileAngle { number, degrees, .. } => {
            note(format!("Nothing cut: tool {number} cuts a {degrees}° thread, and the depth is figured for 60°. Type the thread depth"), &[])
        }
        ToolpathError::TooManyPasses => note("Nothing cut: it would take too many passes. Type a bigger stepdown or stepover".into(), &[]),
        ToolpathError::Kernel(_) => {
            note("Nothing cut: the tool's path along this shape could not be worked out. Leaving a little more or less stock may get past it. Please report it".into(), &[])
        }
        ToolpathError::Probe(why) => note(format!("Nothing probed: {why}"), &[]),
        ToolpathError::Remaining(why) => {
            note(format!("Nothing cut: the stock left by the toolpaths before this one could not be worked out ({why})"), &[])
        }
        ToolpathError::Fixtures(why) => note(format!("Nothing cut: the setup's fixtures could not be read ({why})"), &[]),
        ToolpathError::Cancelled => note("Nothing cut: stopped".into(), &[]),
    };
    let mut t = nothing_made(op, tool, geometry, why, lengths);
    if let Some(own) = own {
        if let Some(f) = t.findings.first_mut() {
            f.at = own.at;
        }
        t.findings.push(own);
    }
    t
}

/// Whether the operation names faces, edges, holes or curves to cut.
fn has_picks(op: &Operation) -> bool {
    let Some(strategy) = op.kind.strategy() else { return false };
    match strategy {
        Strategy::Contour2d { silhouette: Some(_), .. } => true,
        Strategy::Face { boundary: Some(_), .. } => true,
        Strategy::Face { outline: picks, .. }
        | Strategy::Contour2d { edges: picks, .. }
        | Strategy::Slot { edges: picks, .. }
        | Strategy::Chamfer2d { edges: picks, .. }
        | Strategy::Pocket2d { faces: picks, .. }
        | Strategy::Adaptive2d { faces: picks, .. }
        | Strategy::Drill { holes: picks, .. }
        | Strategy::ThreadMill { holes: picks, .. }
        | Strategy::Bore { holes: picks, .. } => !picks.is_empty(),
        Strategy::Trace { curves, sketch_curves, .. } => !curves.is_empty() || !sketch_curves.is_empty(),
        _ => false,
    }
}

/// Whether there is nothing for the strategies to cut: nothing picked, or nothing picked could be
/// read.
fn nothing_read(g: &Geometry) -> bool {
    g.regions.is_empty()
        && g.holes.is_empty()
        && g.paths.is_empty()
        && g.threads.is_empty()
        && g.openings.is_empty()
        && g.bores.is_empty()
        && g.wall_loops.is_empty()
        && g.open_slots.is_empty()
        && g.open_chains.is_empty()
        && g.by_side.iter().all(|s| nothing_read(&s.geometry))
}

/// The empty toolpath of `op` (no moves, spindle 0, coolant off, the op's work plane) with one
/// red [`FindingKind::NotMade`] saying `why`: one plain sentence, each length a `{}` read from
/// `lengths` (mm). It sits at the first point of `geometry` (a region's start, else a hole, else a
/// path's start) at its top, else at the frame's origin. For a caller that can't even read the
/// operation's geometry, and for [`not_made`].
pub fn nothing_made(op: &Operation, tool: &Tool, geometry: &Geometry, why: String, lengths: Vec<f64>) -> Toolpath {
    use solidcraft_math::prelude::*;
    let work_plane = match &op.kind {
        OperationKind::Positional { origin, x_axis, z_axis, .. } => Some((*origin, *x_axis, *z_axis)),
        _ => None,
    };
    let z = geometry.top.unwrap_or(0.0);
    let at = geometry
        .regions
        .first()
        .or_else(|| geometry.by_side.iter().find_map(|s| s.geometry.regions.first()))
        .and_then(|r| r.outer.segs.first())
        .map(|s| s.start())
        .or_else(|| geometry.holes.first().map(|h| h.at))
        .or_else(|| geometry.paths.first().and_then(|p| p.first()).map(|s| s.start()))
        .map_or([0.0, 0.0, z], |p| [p.x, p.y, z]);
    Toolpath {
        operation: op.id.clone(),
        tool: tool.id.clone(),
        spindle_rpm: 0.0,
        coolant: Coolant::Off,
        work_plane,
        moves: Vec::new(),
        findings: vec![Finding { at, kind: FindingKind::NotMade { why, lengths } }],
        control_profile: None,
    }
}

/// Whether a picked floor at `height` stands over `lowest`, the lowest an operation cuts there
/// ([`lowest_cut`]), past what two readings of one height can differ by.
#[must_use]
pub fn floor_over(height: f64, lowest: f64) -> bool {
    height > lowest + 0.01
}

/// The lowest height `passes` cut to: the bottom, and the stock left on it.
#[must_use]
pub fn lowest_cut(passes: &solidcraft_cam_model::Passes) -> f64 {
    passes.bottom + passes.axial_stock_to_leave.max(0.0)
}

/// The areas a pocket or 2D adaptive cuts to a floor of their own instead of its bottom, as (floor,
/// indices into `regions`), highest floor first; `None`: the bottom is below no picked floor. From
/// outside the stock with an outline among the picks, a floor over the bottom is the engine's to
/// read as part that stays. That needs the stock's size (`stock_known`): in stock given as a body or
/// left by another setup the picks themselves are cleared, so there a floor holds as any other
/// (Fern, 2026-12-24: an island's top was cut down to the bottom).
fn floors_held(strategy: &Strategy, geometry: &Geometry, stock_known: bool) -> Option<Vec<(f64, Vec<usize>)>> {
    let (Strategy::Pocket2d { passes, .. } | Strategy::Adaptive2d { passes, .. }) = strategy else { return None };
    let from_outside = matches!(strategy, Strategy::Adaptive2d { from_outside: true, .. });
    let outline = |i: usize| geometry.floors.get(i).is_none_or(|f| *f == FloorSides::Outline);
    if from_outside && stock_known && (0..geometry.regions.len()).any(outline) {
        return None;
    }
    let held = |i: usize| geometry.floor_heights.get(i).copied().flatten().filter(|h| h.is_finite() && floor_over(*h, lowest_cut(passes)));
    if !(0..geometry.regions.len()).any(|i| held(i).is_some()) {
        return None;
    }
    let mut groups: Vec<(f64, Vec<usize>)> = Vec::new();
    for i in 0..geometry.regions.len() {
        let floor = held(i).unwrap_or(passes.bottom);
        match groups.iter_mut().find(|(z, _)| (*z - floor).abs() <= geom2::TOL) {
            Some((_, of)) => of.push(i),
            None => groups.push((floor, vec![i])),
        }
    }
    groups.sort_by(|a, b| b.0.total_cmp(&a.0));
    Some(groups)
}

/// [`made`], with a picked floor over the bottom cut down to itself and no deeper, and that said in
/// red: the bottom is one height for every pick, and a floor under it is part (SurfCAM row 215,
/// 2026-12-24: .750 in cut out from under a finished floor).
#[expect(clippy::too_many_arguments, reason = "the same inputs as generate_with, which it serves")]
fn made_to_floors<K: Regions>(
    kernel: &K,
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    geometry: &Geometry,
    remaining: Option<&dyn remaining::Remaining>,
    fixtures: Option<&dyn fixtures::Fixtures>,
    stop: Stop,
) -> Result<Toolpath, ToolpathError> {
    if !geometry.by_side.is_empty() {
        return made_by_side(kernel, setup, op, tool, geometry, remaining, fixtures, stop);
    }
    let asked = match &op.kind {
        OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => {
            let stock_known = !matches!(setup.stock, Stock::Body { .. } | Stock::FromSetup { .. });
            floors_held(s, geometry, stock_known).map(|groups| (s, groups))
        }
        OperationKind::MultiAxis(_) => None,
    };
    let Some((Strategy::Pocket2d { passes, .. } | Strategy::Adaptive2d { passes, .. }, groups)) = asked else {
        return made(kernel, setup, op, tool, geometry, remaining, fixtures, stop);
    };
    let mut out: Option<Toolpath> = None;
    let mut findings: Vec<Finding> = Vec::new();
    let mut refused = None;
    for (floor, of) in groups {
        let held = floor_over(floor, lowest_cut(passes));
        let at = of.first().and_then(|i| geometry.regions.get(*i)).and_then(|r| r.outer.segs.first()).map_or([0.0, 0.0, floor], |s| {
            use solidcraft_math::prelude::*;
            let p = s.start();
            [p.x, p.y, floor]
        });
        if held {
            findings.push(Finding { at, kind: FindingKind::LeftUncut { why: STOPS_AT_FLOOR.to_string(), lengths: vec![passes.bottom, floor] } });
        }
        let mut one = op.clone();
        if let OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } = &mut one.kind
            && let Strategy::Pocket2d { passes, .. } | Strategy::Adaptive2d { passes, .. } = s
        {
            passes.bottom = floor;
        }
        let of_group = Geometry {
            regions: of.iter().filter_map(|i| geometry.regions.get(*i).cloned()).collect(),
            floors: of.iter().map(|i| geometry.floors.get(*i).copied().unwrap_or_default()).collect(),
            floor_heights: Vec::new(),
            ..geometry.clone()
        };
        let next = match made(kernel, setup, &one, tool, &of_group, remaining, fixtures, stop) {
            Ok(t) => t,
            Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled),
            Err(e) => {
                // One floor that can't be cut is said, and the others are still cut.
                findings.push(group_left_uncut(&one, tool, &of_group, &e, at));
                refused = refused.or(Some(e));
                continue;
            }
        };
        match &mut out {
            None => out = Some(next),
            Some(all) => add_group(all, next),
        }
    }
    match (out, refused) {
        (Some(mut t), _) => {
            findings.append(&mut t.findings);
            t.findings = findings;
            Ok(t)
        }
        (None, Some(e)) => Err(e),
        (None, None) => Err(ToolpathError::NoGeometry),
    }
}

/// In red at `at`: the group of `op`'s picks in `geometry` that `e` stopped.
fn group_left_uncut(op: &Operation, tool: &Tool, geometry: &Geometry, e: &ToolpathError, at: [f64; 3]) -> Finding {
    let said = |f: Finding| if let FindingKind::NotMade { why, lengths } = f.kind { Some((why, lengths)) } else { None };
    let (why, lengths) = not_made(op, tool, geometry, e).findings.into_iter().find_map(said).unwrap_or_default();
    Finding { at, kind: FindingKind::LeftUncut { why, lengths } }
}

/// [`made`] for a 2D contour whose loops are cut on different sides: each group as a contour of its
/// own, one after the other. The picked start and each picked tab go to the group they are nearest;
/// a loop cut on the line takes no cutter compensation (there is no wall).
#[expect(clippy::too_many_arguments, reason = "the same inputs as generate_with, which it serves")]
fn made_by_side<K: Regions>(
    kernel: &K,
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    geometry: &Geometry,
    remaining: Option<&dyn remaining::Remaining>,
    fixtures: Option<&dyn fixtures::Fixtures>,
    stop: Stop,
) -> Result<Toolpath, ToolpathError> {
    use solidcraft_math::prelude::*;
    let work_plane = match &op.kind {
        OperationKind::Positional { origin, x_axis, z_axis, .. } => Some((*origin, *x_axis, *z_axis)),
        _ => None,
    };
    // Closed first: whether one outline stands inside another can't be told of a loose one.
    let mut groups = geometry.by_side.clone();
    for g in &mut groups {
        if let Some(closed) = weld::geometry(&g.geometry) {
            g.geometry = closed;
        }
    }
    let mut findings = sides::keep_apart(kernel, &mut groups, op, tool);
    let loops: Vec<Vec<&[Seg2]>> = groups
        .iter()
        .map(|g| {
            let closed = g.geometry.regions.iter().chain(&g.geometry.openings).flat_map(Region2::loops).map(|l| l.segs.as_slice());
            closed.chain(g.geometry.open_chains.iter().map(|c| c.chain.as_slice())).collect()
        })
        .collect();
    let nearest = |p: [f64; 3]| {
        let q = tabs::point_in_op_frame(p, &setup.wcs, work_plane.as_ref());
        tabs::nearest_group(&loops, Vec2::new(q[0], q[1]))
    };
    let mut out: Option<Toolpath> = None;
    let mut refused = None;
    for (k, group) in groups.iter().enumerate() {
        let mut one = op.clone();
        if let OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } = &mut one.kind {
            let picks = if let Strategy::Contour2d { edges, .. } = &*s { edges.clone() } else { Vec::new() };
            *s = s.contour_on(group.side, picks).ok_or(ToolpathError::Unsupported("a side for each loop (a 2D contour's only)"))?;
            if let Strategy::Contour2d { tabs, entry, .. } = s {
                *entry = entry.filter(|p| nearest(*p) == Some(k));
                if let Some(solidcraft_cam_model::Tabs { placement: TabPlacement::At { points }, .. }) = tabs {
                    points.retain(|p| nearest(*p) == Some(k));
                    if points.is_empty() {
                        *tabs = None;
                    }
                }
            }
        }
        if group.side == Side::On {
            one.compensation = solidcraft_cam_model::Compensation::Computer;
        }
        // The setup's other part bodies, and its part, are read once, for all of them.
        let of_group = Geometry { other_parts: geometry.other_parts.clone(), real_part: geometry.real_part.clone(), ..group.geometry.clone() };
        let next = match made(kernel, setup, &one, tool, &of_group, remaining, fixtures, stop) {
            Ok(t) => t,
            Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled),
            Err(e) => {
                // One group that can't be cut is said, and the others are still cut.
                let z = group.geometry.top.unwrap_or(0.0);
                let at = loops.get(k).and_then(|l| l.first()?.first()).map_or([0.0, 0.0, z], |s| [s.start().x, s.start().y, z]);
                findings.push(group_left_uncut(&one, tool, &of_group, &e, at));
                refused = refused.or(Some(e));
                continue;
            }
        };
        match &mut out {
            None => out = Some(next),
            Some(all) => add_group(all, next),
        }
    }
    match (out, refused) {
        (Some(mut t), _) => {
            findings.append(&mut t.findings);
            t.findings = findings;
            Ok(t)
        }
        (None, Some(e)) => Err(e),
        (None, None) => Err(ToolpathError::NoGeometry),
    }
}

/// Said in red where the bottom is below a picked floor ({the bottom}, {the floor}).
pub const STOPS_AT_FLOOR: &str =
    "The bottom height ({}) is below the floor you picked, so the cut stops at the floor ({}). Set the bottom to the floor, or pick what is lower";

/// `next`, cut after `all` by the same operation.
fn add_group(all: &mut Toolpath, next: Toolpath) {
    // Each part starts and ends at clearance; the control's profile stays one for one with the moves.
    if all.control_profile.is_some() || next.control_profile.is_some() {
        let mut profile = all.control_profile.take().unwrap_or_else(|| all.moves.clone());
        profile.extend(next.control_profile.unwrap_or_else(|| next.moves.clone()));
        all.control_profile = Some(profile);
    }
    all.moves.extend(next.moves);
    for f in next.findings {
        let again = match &f.kind {
            FindingKind::Note { .. } | FindingKind::FixtureUnchecked { .. } | FindingKind::DeeperThanFlutes { .. } => {
                all.findings.iter().any(|had| had.kind == f.kind)
            }
            _ => all.findings.contains(&f),
        };
        if !again {
            all.findings.push(f);
        }
    }
}

/// [`generate_with`] before its refusals become findings.
#[expect(clippy::too_many_arguments, reason = "the same inputs as generate_with, which it serves")]
fn made<K: Regions>(
    kernel: &K,
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    geometry: &Geometry,
    remaining: Option<&dyn remaining::Remaining>,
    fixtures: Option<&dyn fixtures::Fixtures>,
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
        // Picks on the stock or the workholding come with what stands round them (the engine reads
        // both from exact faces); only the stock asked for as a whole is worked out here.
        let (targets, obstacles) = if settings.from_stock && settings.picks.is_empty() {
            if work_plane.is_some() {
                return Err(ToolpathError::Unsupported("probing from the stock on a tilted work plane"));
            }
            probe::onto_stock(settings.probe, &geometry.probe_targets, &geometry.obstacles, &setup.stock)?
        } else {
            (geometry.probe_targets.clone(), geometry.obstacles.clone())
        };
        let highest = targets.iter().map(|t| probe::top_of(&t.feature)).fold(f64::NEG_INFINITY, f64::max);
        // Over the tallest fixture too: a jaw may stand higher than the stock in it.
        let highest =
            obstacles.iter().filter(|o| o.kind != probe::ObstacleKind::Part).map(|o| o.top).filter(|t| t.is_finite()).fold(highest, f64::max);
        let clearance = face::stock_top(&setup.stock, work_plane.as_ref()).map_or(highest, |t| t.max(highest)) + drill::DEFAULT_CLEARANCE_ABOVE;
        let bands = probe::tool_bands(tool)?;
        let (mut moves, mut findings) = probe::probe(kernel, settings, &targets, &obstacles, &bands, clearance)?;
        // Only the fixture is measured and the stock in it is in the way: made for the empty
        // fixture, and said.
        if settings.only_workholding() && findings.iter().any(|f| matches!(f.kind, FindingKind::ProbeCycleLeftOut { .. })) {
            let empty: Vec<probe::Obstacle> = obstacles.iter().filter(|o| o.kind != probe::ObstacleKind::Part).cloned().collect();
            let (more, left) = probe::probe(kernel, settings, &targets, &empty, &bands, clearance)?;
            if more.len() > moves.len() {
                let at = more.iter().find(|m| m.kind != MoveKind::Rapid).map_or([0.0, 0.0, clearance], |m| m.to);
                (moves, findings) = (more, left);
                findings.insert(0, solidcraft_cam_model::Finding { at, kind: FindingKind::ProbeEmptyFixture });
            }
        }
        // A library fixture that is not among the obstacles is named as unchecked, never passed
        // over in silence.
        if !setup.workholding.is_empty() {
            let at = moves.iter().find(|m| m.kind != solidcraft_cam_model::MoveKind::Rapid).map_or([0.0, 0.0, clearance], |m| m.to);
            let checked = |k: &FindingKind| matches!(k, FindingKind::FixtureUnchecked { fixture, .. } if geometry.probe_checked.contains(fixture));
            findings.extend(
                probe::workholding_unchecked(&setup.workholding)
                    .into_iter()
                    .filter(|k| !checked(k))
                    .map(|kind| solidcraft_cam_model::Finding { at, kind }),
            );
        }
        // The setup's fixtures given for the keep-out are not among a probe's obstacles either,
        // but for those the engine read: each is named as not checked by this strategy, so Post
        // warns about it.
        if let Some(fx) = fixtures {
            let at = moves.iter().find(|m| m.kind != MoveKind::Rapid).or(moves.first()).map_or([0.0, 0.0, clearance], |m| m.to);
            findings.extend(fixtures::unchecked_findings(fx, at));
            let checked = |k: &FindingKind| matches!(k, FindingKind::FixtureUnchecked { fixture, .. } if geometry.probe_checked.contains(fixture));
            findings.extend(fixtures::not_checked_by(fx, strategy_words(strategy), at).into_iter().filter(|f| !checked(&f.kind)));
        }
        return Ok(Toolpath {
            operation: op.id.clone(),
            tool: tool.id.clone(),
            spindle_rpm: 0.0,
            coolant: Coolant::Off,
            work_plane,
            moves,
            findings,
            control_profile: None,
        });
    }
    // A contour nobody typed a stepdown for (0) goes down in as few even passes as the flutes
    // reach (George, 2026-12-23); one pass where they reach the bottom.
    let mut held = None;
    if let Strategy::Contour2d { passes, .. } = strategy
        && passes.stepdown == 0.0
        && let Some(flutes) = flutes_of(tool)
    {
        let mut within = strategy.clone();
        if let Strategy::Contour2d { passes, .. } = &mut within {
            let deep = passes.top - passes.bottom - passes.axial_stock_to_leave;
            passes.stepdown = one_pass(deep, flutes, tool.round_end()) + FLUTE_SLACK;
        }
        held = Some(within);
    }
    let strategy = held.as_ref().unwrap_or(strategy);
    let mut feeds = Feeds::of(op, tool)?;
    // The feed height: descents rapid to it, then feed (INTERFACES, `Passes.feed_height`).
    if let Strategy::Face { passes, .. }
    | Strategy::Contour2d { passes, .. }
    | Strategy::Slot { passes, .. }
    | Strategy::Pocket2d { passes, .. }
    | Strategy::Adaptive2d { passes, .. }
    | Strategy::Bore { passes, .. } = strategy
    {
        if let Some(h) = passes.feed_height
            && !(h.is_finite() && h >= 0.0)
        {
            return Err(ToolpathError::Parameter { name: "feed height", value: h });
        }
        // Carried stock (Vera, #184): the Conservative stock's highest point, which is at or
        // above its top under the tool anywhere; a stock with nothing known feeds from retract.
        // A bore's tool comes down inside its own hole, so only what stands over the holes counts:
        // one down in a counterbore already cut feeds from just over its own top.
        let over_holes = geometry.bore_material_top.filter(|_| matches!(strategy, Strategy::Bore { internal: true, .. }));
        feeds.feed_plane = feed_plane(passes, over_holes.or_else(|| stock_top_of(&setup.stock, work_plane.as_ref(), remaining).ok()));
    }
    let cutter = Cutter::along(tool, strategy)?;
    let mut findings = Vec::new();
    // Whether the strategy placed cutter compensation leads for a compensation at the control;
    // elsewhere such an operation is cut as Computer and named (George's go-through rule).
    let mut comp_placed = false;
    // How deep one pass goes and the wall it goes down beside, where the strategy lays its own passes.
    let mut own_depth: Option<(f64, f64)> = None;
    // The setup's fixtures (cam-plan "Plan - Fixture keep-out"): unchecked ones are named on
    // every operation; area clearing keeps out of the checked ones, and every other strategy
    // names them as not checked yet, so Post holds the program.
    let keeps_out = matches!(
        strategy,
        Strategy::Face { .. }
            | Strategy::Contour2d { .. }
            | Strategy::Slot { .. }
            | Strategy::Chamfer2d { .. }
            | Strategy::Pocket2d { .. }
            | Strategy::Adaptive2d { .. }
            | Strategy::Drill { .. }
            | Strategy::ThreadMill { .. }
            | Strategy::Bore { .. }
            | Strategy::Trace { .. }
    );
    // Beside the fixtures, the setup's other part bodies. Clearing from outside a box of stock
    // already keeps off every part body (`geometry.obstacles`).
    let workholding = fixtures;
    // Picks that are all floors beside the part's walls are cleared themselves, from their open
    // sides: read as the part that stays, they were left whole (George's SurfCAM bar, 2026-12-22).
    let all_floors =
        !geometry.regions.is_empty() && (0..geometry.regions.len()).all(|i| geometry.floors.get(i).is_some_and(|f| *f != FloorSides::Outline));
    let clears_round_the_part = matches!(strategy, Strategy::Adaptive2d { from_outside: true, .. })
        && !all_floors
        && face::stock_outline(&setup.stock, work_plane.as_ref()).is_ok();
    let other_parts: &[probe::Obstacle] = if keeps_out && !clears_round_the_part { &geometry.other_parts } else { &[] };
    let real: &[probe::Obstacle] = if keeps_out { &geometry.real_part } else { &[] };
    let stock = match strategy {
        Strategy::Face { passes, .. }
        | Strategy::Contour2d { passes, .. }
        | Strategy::Slot { passes, .. }
        | Strategy::Pocket2d { passes, .. }
        | Strategy::Adaptive2d { passes, .. }
        | Strategy::Bore { passes, .. }
        | Strategy::Trace { passes, .. } => passes.radial_stock_to_leave,
        _ => 0.0,
    };
    let own: &[fixtures::OwnSection] = match strategy {
        Strategy::Contour2d { side: Side::Inside | Side::Outside, .. } | Strategy::Chamfer2d { .. } => &geometry.own_part,
        _ => &[],
    };
    let surroundings = fixtures::Surroundings {
        fixtures: workholding,
        parts: other_parts,
        real,
        own,
        stock,
        stop,
        not_kept: Default::default(),
        grown: Default::default(),
    };
    let alone = workholding.is_none() && other_parts.is_empty() && real.is_empty() && own.is_empty();
    let fixtures: Option<&dyn fixtures::Fixtures> = if alone { None } else { Some(&surroundings) };
    // Whether the tool may come down at rapid over a place outside the metal: by the setup's own
    // fixtures, as none at all is not known.
    let bands = fixtures::Column::of(tool).bands;
    let beside = |at: Vec2, z: f64| match (&geometry.metal, workholding) {
        (Some(metal), Some(fx)) if keeps_out => open_air::open_beside(at, z, &bands, metal, fx),
        _ => Ok(false),
    };
    let parts: Vec<&str> = other_parts.iter().chain(real).map(|o| o.name.as_str()).chain(own.iter().map(|o| o.name.as_str())).collect();
    let moves = match strategy {
        Strategy::Face { passes, ends, finish_depth, direction, outline, boundary } => {
            let whole = outline.is_empty() && boundary.is_none();
            let ends = ends.unwrap_or_else(|| FaceEnds::for_tool(tool.diameter));
            // A tool given a corner radius after the stepover was set.
            let flat = Passes { stepover: face::stepover_for(cutter, passes.stepover), ..passes.clone() };
            let filled = (passes.stepover - face::USUAL_STEPOVER * tool.diameter).abs() < 1e-3 * tool.diameter;
            let closer = (flat.stepover < passes.stepover && !filled).then_some(flat.stepover);
            let passes = &flat;
            let area = if !geometry.regions.is_empty() {
                Some(face::regions_bounds(&geometry.regions)?)
            } else {
                match (&setup.stock, remaining) {
                    // Stock carried from another setup (or a body): face what it holds between the
                    // face's bottom and the stock's top, read from the in-process stock.
                    (Stock::FromSetup { .. } | Stock::Body { .. }, Some(rem)) => face::carried_outline(rem, passes.bottom)?,
                    _ => Some(face::stock_outline(&setup.stock, work_plane.as_ref())?),
                }
            };
            // The metal a picked face stands in; the area itself where that isn't known, or can't be
            // read: it is only for a note, so the Face is made without it.
            let around = match (&setup.stock, remaining) {
                _ if geometry.regions.is_empty() => None,
                (_, Some(rem)) => match face::carried_outline(rem, passes.bottom) {
                    Ok(outline) => outline,
                    Err(_) => {
                        stop.check()?;
                        None
                    }
                },
                (stock, None) => face::stock_extent(stock, work_plane.as_ref())
                    .ok()
                    .filter(|(_, hi)| hi[2] > passes.bottom)
                    .map(|(lo, hi)| ([lo[0], lo[1]], [hi[0], hi[1]])),
            };
            // With no face picked the area is the stock itself.
            let metal = around.or(area.filter(|_| geometry.regions.is_empty()));
            let outline = metal.or(area).unwrap_or(([0.0; 2], [0.0; 2]));
            // Nothing of the part stands higher than the face.
            let nothing_higher = geometry.part_top.is_some_and(|t| t <= passes.bottom + geom2::TOL);
            // An outline picked to face inside of: the rows stop at it.
            let within = match whole || geometry.regions.is_empty() {
                true => None,
                false => {
                    // Over fixtures the depths are the same: only the heights above them go up.
                    let levels = face::levels(passes, *finish_depth)?;
                    let beside = nothing_higher.then_some(tool.diameter);
                    Some(face_within::Within::new(kernel, &geometry.regions, &levels, passes.top, remaining, beside, stop)?)
                }
            };
            // None of the picks could be read, which the caller has said: the whole stock is not what
            // was asked for.
            let unread = !whole && geometry.regions.is_empty();
            let area = area.filter(|_| !unread && within.as_ref().is_none_or(|w| !w.is_empty()));
            // Out to the stock left round the outline, where that is faced too.
            let faced = within.as_ref().filter(|_| nothing_higher).and_then(face_within::Within::bounds);
            let area = area.map(|([x0, y0], [x1, y1])| match faced {
                Some((lo, hi)) => ([x0.min(lo[0]), y0.min(lo[1])], [x1.max(hi[0]), y1.max(hi[1])]),
                None => ([x0, y0], [x1, y1]),
            });
            // The strip of stock beside a part no higher than the face is run off at the ends of the
            // passes, up to a tool's diameter of it, not come down on.
            let mut ends = ends;
            if let (Some(_), Some((lo, hi)), Some((l, h))) = (&within, area, metal)
                && nothing_higher
            {
                let past = [lo[0] - l[0], lo[1] - l[1], h[0] - hi[0], h[1] - hi[1]].into_iter().fold(0.0, f64::max);
                if past <= tool.diameter {
                    ends.extension = ends.extension.max(past + cutter.radius + face::RUN_OUT);
                }
            }
            type Inside<'w> = Option<&'w face_within::Within>;
            let rows =
                |area: face::Rect, metal: Option<face::Rect>, outline: face::Rect, fixtures: Option<&dyn fixtures::Fixtures>, within: Inside<'_>| {
                    match fixtures {
                        Some(fx) => face_around(kernel, (area, within), metal, cutter, passes, *finish_depth, ends, &feeds, fx, tool, stop),
                        None if let Some(within) = within => {
                            check_passes(passes)?;
                            let levels = face::levels(passes, *finish_depth)?;
                            within.cut(&face::row_centres(area, cutter, passes.stepover)?, &levels, cutter, passes, ends, &feeds, stop)
                        }
                        None => {
                            let moves = face::face_in(area, metal, cutter, passes, &face::levels(passes, *finish_depth)?, ends, &feeds)?;
                            Ok((moves, over_stock(area, outline, cutter, passes, ends).into_iter().collect()))
                        }
                    }
                };
            match area {
                Some(area) => {
                    let along_x = || rows(area, metal, outline, fixtures, within.as_ref());
                    let along_y = || {
                        let fixtures = fixtures.map(turned::Turned::new);
                        let fixtures = fixtures.as_ref().map(|f| f as &dyn fixtures::Fixtures);
                        let (mut moves, mut found) = rows(
                            turned::rect(area),
                            metal.map(turned::rect),
                            turned::rect(outline),
                            fixtures,
                            within.as_ref().map(face_within::Within::turned).as_ref(),
                        )?;
                        turned::turned_back(&mut moves, &mut found);
                        Ok::<_, ToolpathError>((moves, found))
                    };
                    let (moves, found) = match direction {
                        FaceDirection::AlongX => along_x()?,
                        FaceDirection::AlongY => along_y()?,
                        FaceDirection::Automatic => {
                            let x = along_x()?;
                            // What each way could not be kept off is told for the way used alone.
                            let lost_x = surroundings.take_not_kept();
                            let y = match along_y() {
                                Ok(y) => Some(y).filter(|y| face::along_y_is_better(&x, y)),
                                Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled),
                                // Along X then: it could be made.
                                Err(_) => None,
                            };
                            match y {
                                Some(y) => y,
                                None => {
                                    surroundings.take_not_kept();
                                    surroundings.put_not_kept(lost_x);
                                    x
                                }
                            }
                        }
                    };
                    findings.extend(found);
                    if let (Some(stepover), Some(at)) = (closer, moves.first()) {
                        findings.push(Finding { at: at.to, kind: FindingKind::note(face::CLOSER, &[stepover]) });
                    }
                    findings.extend(face_within::into_walls(&moves, &geometry.own_part, (face_within::INTO_WALL, 0.0), tool, stop)?);
                    moves
                }
                None if unread => Vec::new(),
                // Carried stock holding nothing between the face's bottom and its top: nothing to
                // face. Said as a finding at the face's bottom, never a silent empty toolpath (Ben, #158).
                None => {
                    findings.push(Finding {
                        at: [0.0, 0.0, passes.bottom],
                        kind: FindingKind::note(
                            match within {
                                Some(_) => "Nothing to face: no stock stands over the face's bottom inside the picked outline",
                                None => "Nothing to face: the stock carried from the setup before stands no higher than the face's bottom",
                            },
                            &[],
                        ),
                    });
                    Vec::new()
                }
            }
        }
        // Only the picked edges, as open chains (Verify Vera, 2026-12-20); picks that closed a
        // whole loop come as `regions`, and those with their air inside as `openings` (a hole):
        // each is cut round as a closed contour on its own air side (Verify Vera on #577).
        Strategy::Contour2d {
            passes,
            side,
            stepovers,
            finish_passes,
            finish_stepover,
            tabs,
            entry,
            open_chain: true,
            spring_pass,
            full_passes,
            ..
        } if !geometry.open_chains.is_empty() || !(geometry.openings.is_empty() || geometry.regions.is_empty()) => {
            let keep = fixtures.map(|fx| fixtures::KeepOut::new(fx, tool, passes));
            let lifted = fixtures.map(|fx| fixtures::KeepOut::lift(fx, passes));
            let passes = lifted.as_ref().unwrap_or(passes);
            // The loops picked whole get compensation leads; the runs cut end to end have none yet.
            let comp = comp::Comp::of(op.compensation, passes, cutter.radius);
            comp_placed = true;
            let stock = face::stock_outline(&setup.stock, work_plane.as_ref()).ok();
            let part: Vec<&probe::Obstacle> = geometry.obstacles.iter().filter(|o| o.kind == probe::ObstacleKind::Part).collect();
            let run = open_chain::RunOut { stock, part: &part, whole_part: !geometry.part_unread, floor: passes.bottom };
            let mut moves = Vec::new();
            if !geometry.open_chains.is_empty() {
                let (open, found) = open_chain::open_chain_passes(
                    kernel,
                    &geometry.open_chains,
                    cutter,
                    passes,
                    *stepovers,
                    *finish_passes,
                    *finish_stepover,
                    flutes_of(tool),
                    &run,
                    keep.as_ref(),
                    remaining,
                    contour::Laps { full_passes: *full_passes, repeat_finish: *spring_pass },
                    Some(&beside),
                    &feeds,
                    stop,
                )?;
                moves = open;
                findings = found;
                if comp.is_some() {
                    let at = moves.iter().find(|m| !(m.kind.is_marker() || m.kind == MoveKind::Rapid)).map_or([0.0, 0.0, passes.bottom], |m| m.to);
                    findings.push(comp::open_chain(at));
                }
                if stock.is_none() {
                    findings.push(Finding {
                        at: [0.0, 0.0, passes.bottom],
                        kind: FindingKind::note(
                            "The stock's size is not known, so the open contour runs out only {} past each end",
                            &[cutter.radius + open_chain::OPEN_RUN_OUT],
                        ),
                    });
                }
            }
            // The outlines together, so the pass round one never cuts into another standing closer
            // than the tool (Verify Vera, 2026-12-23). The holes one at a time: one the tool is too
            // big for is said, and the rest is still cut.
            let outlines = std::iter::once((geometry.regions.as_slice(), *side)).filter(|(r, _)| !r.is_empty());
            let holes = geometry.openings.iter().map(|r| (std::slice::from_ref(r), Side::Inside));
            let closed: Vec<(&[Region2], Side)> = outlines.chain(holes).collect();
            // The tabs and the picked start go to the loop each belongs to. An open run carries
            // neither, and says so (Verify Vera on #695).
            let runs = geometry.open_chains.iter().map(|c| vec![c.chain.as_slice()]);
            let groups: Vec<Vec<&[cad_values::Seg2]>> =
                closed.iter().map(|(r, _)| r.iter().flat_map(Region2::loops).map(|l| l.segs.as_slice()).collect()).chain(runs).collect();
            let shared = tabs.as_ref().map(|t| tabs::share(&tabs::in_op_frame(t, &setup.wcs, work_plane.as_ref()), &groups));
            let start = entry.map(|p| {
                let q = tabs::point_in_op_frame(p, &setup.wcs, work_plane.as_ref());
                Vec2::new(q[0], q[1])
            });
            let start_on = start.and_then(|q| tabs::nearest_group(&groups, q));
            for (k, c) in geometry.open_chains.iter().enumerate() {
                let k = closed.len() + k;
                let at = c.chain.first().map(solidcraft_math::Seg2Geom::start).unwrap_or_default();
                if let Some(t) = shared.as_ref().and_then(|s| s.get(k)?.as_ref()) {
                    let at = match &t.placement {
                        TabPlacement::At { points } => points.first().map_or(at, |p| Vec2::new(p[0], p[1])),
                        TabPlacement::Even { .. } => at,
                    };
                    let why = "the tabs on the open part of this contour; hold the part another way".to_string();
                    findings.push(Finding { at: [at.x, at.y, passes.bottom], kind: FindingKind::PickLeftOut { pick: String::new(), why } });
                }
                if start_on == Some(k) {
                    let text = "The picked start is not used on an open contour: the tool comes in at its end";
                    findings.push(Finding { at: [at.x, at.y, passes.bottom], kind: FindingKind::note(text, &[]) });
                }
            }
            for (k, (region, side)) in closed.into_iter().enumerate() {
                let around = contour::contour_passes_around(
                    kernel,
                    region,
                    cutter,
                    side,
                    passes,
                    *stepovers,
                    *finish_passes,
                    *finish_stepover,
                    flutes_of(tool),
                    shared.as_ref().and_then(|s| s.get(k)?.as_ref()),
                    start.filter(|_| start_on == Some(k)),
                    keep.as_ref(),
                    comp.as_ref(),
                    remaining,
                    contour::Laps { full_passes: *full_passes, repeat_finish: *spring_pass },
                    &feeds,
                    stop,
                );
                match around {
                    Ok((closed, more)) => {
                        moves.extend(closed);
                        findings.extend(more);
                    }
                    Err(ToolpathError::ToolDoesNotFit) => {
                        let at = region.first().and_then(|r| r.outer.segs.first()).map(solidcraft_math::Seg2Geom::start).unwrap_or_default();
                        let why = format!("A picked loop was left out: tool {} does not fit along it", tool.number);
                        findings.push(Finding { at: [at.x, at.y, passes.bottom], kind: FindingKind::PickLeftOut { pick: String::new(), why } });
                    }
                    Err(e) => return Err(e),
                }
            }
            if moves.is_empty() {
                return Err(ToolpathError::ToolDoesNotFit);
            }
            let asked = (-passes.radial_stock_to_leave).max(0.0);
            findings.extend(face_within::into_walls(&moves, &geometry.under_picks, (face_within::INTO_BELOW_EDGES, asked), tool, stop)?);
            moves
        }
        Strategy::Contour2d {
            passes, side, stepovers, finish_passes, finish_stepover, tabs, entry, spring_pass, full_passes, silhouette, ..
        } => {
            let comp = comp::Comp::of(op.compensation, passes, cutter.radius);
            comp_placed = true;
            let entry = entry.map(|p| {
                let q = tabs::point_in_op_frame(p, &setup.wcs, work_plane.as_ref());
                Vec2::new(q[0], q[1])
            });
            // Among fixtures: the heights raised over them, each pass cut where it would enter one.
            let keep = fixtures.map(|fx| fixtures::KeepOut::new(fx, tool, passes));
            let lifted = fixtures.map(|fx| fixtures::KeepOut::lift(fx, passes));
            // A floor running out to the part's open edge (a slot across the part): carried out
            // past the stock, so the passes run the walls off both ends (the trial part's
            // look-alike, 2026-12-19: the shop's slot contour runs the whole slot).
            let mut opened_notes = Vec::new();
            let mut entry = entry;
            let opened;
            // Whole holes picked with Open chain on, and nothing else: cut inside them.
            let holes_only = geometry.regions.is_empty() && !geometry.openings.is_empty();
            let side = if holes_only { &Side::Inside } else { side };
            let regions = if holes_only {
                &geometry.openings
            } else if *side == Side::Inside && !geometry.open_sides.is_empty() {
                // The passes are offset in by the radius (and stock): the tool's centre still ends
                // its radius and the run-out past the stock.
                let reach = 2.0 * cutter.radius
                    + bore::OPEN_RUN_OUT
                    + passes.radial_stock_to_leave.max(0.0)
                    + f64::from(*finish_passes) * finish_stepover.max(0.0)
                    + f64::from(stepovers.saturating_sub(1)) * passes.stepover.max(0.0);
                let stock = face::stock_outline(&setup.stock, work_plane.as_ref()).ok();
                let part: Vec<&probe::Obstacle> = geometry
                    .obstacles
                    .iter()
                    .filter(|o| o.kind == probe::ObstacleKind::Part && o.top > passes.bottom + fixtures::PART_TOUCH)
                    .collect();
                let o = opened_ends(kernel, &geometry.regions, &geometry.open_sides, stock, reach, &part, passes.bottom)?;
                opened_notes = o.notes;
                // Come in on a run-out, in the air past the stock, unless a start was picked
                // (Verify Vera on #541).
                if entry.is_none() {
                    entry = o.entry;
                }
                opened = o.regions;
                &opened
            } else {
                &geometry.regions
            };
            let (moves, found) = contour::contour_passes_around(
                kernel,
                regions,
                cutter,
                *side,
                lifted.as_ref().unwrap_or(passes),
                *stepovers,
                *finish_passes,
                *finish_stepover,
                flutes_of(tool),
                tabs.as_ref().map(|t| tabs::in_op_frame(t, &setup.wcs, work_plane.as_ref())).as_ref(),
                entry,
                keep.as_ref(),
                comp.as_ref(),
                remaining,
                contour::Laps { full_passes: *full_passes, repeat_finish: *spring_pass },
                &feeds,
                stop,
            )?;
            findings = found;
            findings.extend(opened_notes);
            let asked = (-passes.radial_stock_to_leave).max(0.0);
            let said = if silhouette.is_some() { face_within::INTO_BELOW } else { face_within::INTO_BELOW_EDGES };
            findings.extend(face_within::into_walls(&moves, &geometry.under_picks, (said, asked), tool, stop)?);
            // Roughing passes asked for: say so when they leave stock standing past the outermost.
            if *stepovers > 1
                && let Ok(outline) = face::stock_outline(&setup.stock, work_plane.as_ref())
            {
                let outermost =
                    passes.radial_stock_to_leave + f64::from(*finish_passes) * finish_stepover + f64::from(stepovers - 1) * passes.stepover;
                let z = passes.bottom + passes.axial_stock_to_leave;
                // Only a note about the stock: one that can't be worked out loses no toolpath.
                match contour::stock_past_outermost(kernel, regions, cutter, *side, outline, outermost, passes.stepover, z, stop) {
                    Ok(left) => findings.extend(left),
                    Err(ToolpathError::Kernel(why)) => {
                        log::warn!("{}: stock past the roughing passes not checked: {why}", op.name);
                        let at = moves.last().map_or([0.0, 0.0, z], |m| m.to);
                        findings.push(Finding { at, kind: FindingKind::note(STOCK_PAST_UNCHECKED_NOTE, &[]) });
                    }
                    Err(e) => return Err(e),
                }
            }
            moves
        }
        // Rest machining reads the stock the operations before left: without it, refused, never
        // cut as a whole pocket (cam-plan "Plan - 2.5D rest machining").
        Strategy::Pocket2d { rest: true, .. } | Strategy::Adaptive2d { rest: true, .. } if remaining.is_none() => {
            return Err(ToolpathError::Unsupported("rest machining (needs the stock the toolpaths before left)"));
        }
        Strategy::Pocket2d { passes, rest, .. } => {
            let off = floors_run_off(kernel, geometry, setup, work_plane.as_ref(), cutter, passes, None)?;
            let regions = off.regions.as_slice();
            let rem = if *rest { remaining } else { None };
            let comp = comp::Comp::of(op.compensation, passes, cutter.radius);
            comp_placed = rem.is_none();
            let (moves, found) = match fixtures {
                Some(fx) => clear_around(kernel, regions, cutter, passes, &feeds, Around::Pocket(comp.as_ref()), rem, fx, tool, stop)?,
                None => match rem {
                    Some(rem) => rest::pocket_rest(kernel, regions, cutter, passes, &feeds, rem, stop)?,
                    None => pocket::pocket_with(kernel, regions, cutter, passes, &feeds, false, comp.as_ref(), stop)?,
                },
            };
            findings = found;
            findings.extend(off.note);
            moves
        }
        Strategy::Drill { cycle, chamfer, tip_through, break_through, through_only, to_stock_bottom, bottom_face, feed_height, .. } => {
            let wide = |h: &drill::Hole| drill::too_wide(h, tool, *cycle, chamfer.is_some(), bottom_face.is_some());
            // A hole chamfer: each hole plunged as deep as the tool's point makes the chamfer.
            let chamfered;
            let geometry_holes: &[drill::Hole] = match chamfer {
                Some(c) => {
                    if matches!(cycle, solidcraft_cam_model::DrillCycle::Tap { .. }) {
                        return Err(ToolpathError::Unsupported("a hole chamfer in a tapping cycle"));
                    }
                    let (holes, found) = drill::chamfer_holes(&geometry.holes, tool, *c)?;
                    findings.extend(found);
                    chamfered = holes;
                    // Every hole named and left out: an empty operation with its findings.
                    &chamfered
                }
                None => &geometry.holes,
            };
            let all_left_out = geometry_holes.is_empty() && !geometry.holes.is_empty();
            let stock_bottom = face::stock_extent(&setup.stock, work_plane.as_ref())?.0[2];
            let reached: Vec<drill::Hole> = geometry_holes
                .iter()
                .map(|h| if *to_stock_bottom && bottom_face.is_none() && chamfer.is_none() { drill::to_stock_bottom(h, stock_bottom) } else { *h })
                .collect();
            // Rapids between holes run above the stock, and never below the highest R plane.
            let top = stock_top_of(&setup.stock, work_plane.as_ref(), remaining)?;
            let above = feed_height.unwrap_or(drill::DEFAULT_RETRACT_ABOVE);
            let clearance = reached.iter().fold(top + drill::DEFAULT_CLEARANCE_ABOVE, |z, h| z.max(h.top + above));
            // A chamfer's depth is the chamfer's own: going through the part is for drilling.
            let extra = if chamfer.is_some() { 0.0 } else { drill::extra_depth(*cycle, *tip_through, *break_through, tool)? };
            let by_hole = *through_only && chamfer.is_none() && bottom_face.is_none();
            let point = if by_hole { drill::extra_depth(*cycle, true, 0.0, tool).unwrap_or(0.0) } else { 0.0 };
            let deep: Vec<drill::Hole> =
                reached.iter().map(|h| drill::Hole { depth: h.depth + drill::extra_of(h, extra, point, by_hole, stock_bottom), ..*h }).collect();
            // Material standing over a hole lifts its R plane; the rapids between stay over it.
            let clearance = deep.iter().map(|h| h.r_plane(above)).fold(clearance, f64::max);
            if !by_hole {
                findings.extend(drill::through_findings(&reached, extra, stock_bottom));
            }
            let drill = |holes: &[drill::Hole], clearance: f64| drill::drill(holes, *cycle, clearance, above, feeds.plunge);
            match fixtures {
                Some(fx) => {
                    let clearance = fixtures::KeepOut::clearance_over(fx, clearance);
                    let keep = fixtures::KeepOut::for_holes(fx, tool, clearance);
                    let way = |h: &drill::Hole| {
                        Ok(Some(HoleWay { at: h.at, reach: MIN_HOLE_REACH, start: h.r_plane(above), top: h.top, bottom: h.top - h.depth }))
                    };
                    let mut met = Vec::new();
                    let kept = holes_cut_among(kernel, &deep, way, &keep, (&parts, IntoParts::Cut), &mut met, stop)?;
                    // A tool too big for its hole is why it meets the part beside it: that alone is said,
                    // but where a tool of the hole's own size would meet the part too.
                    let in_the_part = |f: &Finding| match &f.kind {
                        FindingKind::FixtureBlocked { fixture, .. } => parts.contains(&fixture.as_str()),
                        kind => matches!(kind, FindingKind::DrillsIntoPart { .. }),
                    };
                    let mut said = Vec::with_capacity(met.len());
                    for f in met {
                        let too_wide = deep.iter().find(|h| h.at.x == f.at[0] && h.at.y == f.at[1] && wide(h).is_some());
                        if let (true, Some(h), Some(across)) = (in_the_part(&f), too_wide, too_wide.and_then(|h| h.diameter)) {
                            let fits = Tool { diameter: across, shaft_diameter: tool.shaft_diameter.min(across), holder: None, ..tool.clone() };
                            let keep = fixtures::KeepOut::for_holes(fx, &fits, clearance);
                            let mut own_size = Vec::new();
                            holes_cut_among(kernel, std::slice::from_ref(h), way, &keep, (&parts, IntoParts::Cut), &mut own_size, stop)?;
                            if !own_size.iter().any(in_the_part) {
                                continue;
                            }
                        }
                        said.push(f);
                    }
                    let met = said;
                    findings.extend(met);
                    findings.extend(deep.iter().filter_map(|h| {
                        let kind = wide(h)?;
                        let cut = kept.iter().any(|k| k.at == h.at && k.top == h.top);
                        Some(Finding { at: [h.at.x, h.at.y, h.top], kind: if cut { kind } else { drill::not_cut(kind) } })
                    }));
                    if kept.is_empty() && (all_left_out || !deep.is_empty()) { Vec::new() } else { drill(&kept, clearance)? }
                }
                None if all_left_out => Vec::new(),
                None => {
                    findings.extend(deep.iter().filter_map(|h| Some(Finding { at: [h.at.x, h.at.y, h.top], kind: wide(h)? })));
                    drill(&deep, clearance)?
                }
            }
        }
        Strategy::Slot { passes, .. } => match fixtures {
            Some(fx) => {
                let keep = fixtures::KeepOut::new(fx, tool, passes);
                let (moves, found) = slot::slot_around(kernel, &geometry.paths, &fixtures::KeepOut::lift(fx, passes), &keep, &feeds, stop)?;
                findings = found;
                moves
            }
            None => slot::slot(&geometry.paths, passes, &feeds, stop)?,
        },
        Strategy::Chamfer2d { width, tip_offset, profile, cusp, past_model, leads, .. } => {
            let stock_top = stock_top_of(&setup.stock, work_plane.as_ref(), remaining)?;
            let levels = chamfer_levels(geometry, geometry.top.unwrap_or(stock_top));
            // Retract and clearance over the stock and over the highest picked edge.
            let over = levels.iter().map(|l| l.top).fold(stock_top, f64::max);
            let mut retract = over + drill::DEFAULT_RETRACT_ABOVE;
            let mut clearance = over + drill::DEFAULT_CLEARANCE_ABOVE;
            // Among fixtures: the heights raised over them, each loop cut where it would enter
            // one. The keep-out is read at every level's own cutting height (`chamfer_around`
            // takes `K(z)` at that level's top less the chamfer depth).
            let keep = fixtures.map(|fx| {
                retract = fixtures::KeepOut::clearance_over(fx, retract);
                clearance = clearance.max(retract);
                fixtures::KeepOut::for_holes(fx, tool, retract)
            });
            // Wear comp only, on a pointed tool's one pass (a stepped edge is cut as Computer): the chamfer's tool centre runs `d` off the edge, not the tool
            // radius the control offsets by, so Control is cut as Computer with a note.
            let one_pass = tool.tip_angle.is_some() && profile.is_chamfer();
            let comp = match op.compensation {
                Compensation::Wear | Compensation::InverseWear if one_pass => comp::Comp::with_leads(
                    op.compensation,
                    Some(leads.unwrap_or(solidcraft_cam_model::Leads::for_tool(tool.diameter))),
                    0.0,
                    tool.diameter / 2.0,
                ),
                _ => None,
            };
            // With no comp at the control the operation's own leads (George, 2026-12-07: arc on and
            // off); one saved without any goes straight down beside the edge as it did.
            let plain = leads.filter(|_| comp.is_none()).and_then(comp::plain_leads);
            comp_placed = one_pass && (comp.is_some() || op.compensation == Compensation::Control);
            let mut moves = Vec::new();
            // One pass goes the tip's depth down; steps take a hair at a time.
            let widest = |l: &ChamferLevel| solidcraft_cam_model::chamfer_whole_width(*width, l.modelled, *past_model);
            let tip = |w: f64| chamfer::tip_depth(tool, *profile, w, *tip_offset);
            own_depth = levels.iter().map(widest).filter_map(tip).reduce(f64::max).filter(|_| one_pass).map(|deep| (deep, 0.0));
            // Highest level first, each picked loop at its own height; every level ends at
            // clearance, so the move to the next comes over everything.
            for ChamferLevel { top, modelled, regions, openings, chains } in &levels {
                let heights = chamfer::ChamferHeights { top: *top, retract, clearance };
                // The width past a modelled chamfer, so the whole chamfer from the sharp corner it
                // replaced is the model's plus the operation's. An operation saved before Width
                // meant that is cut as it was, never twice as wide, and shown red until saved.
                let whole = solidcraft_cam_model::chamfer_whole_width(*width, *modelled, *past_model);
                if !*past_model && *modelled > 0.0 {
                    let at = regions
                        .iter()
                        .chain(openings)
                        .find_map(|r| r.outer.segs.first())
                        .or_else(|| chains.iter().find_map(|c| c.chain.first()))
                        .map(solidcraft_math::Seg2Geom::start);
                    if let Some(p) = at {
                        findings.push(Finding {
                            at: [p.x, p.y, *top],
                            kind: FindingKind::ChamferWidthUnconfirmed { width: *width, modelled: *modelled },
                        });
                    }
                }
                let ways = |comp| chamfer::WaysOn { comp, beside: &geometry.beside, modelled: *modelled };
                // A pointed tool cuts a chamfer in one pass; anything else is cut in steps (George,
                // 2026-12-21: ball mills, and edge rounds).
                let cut = if one_pass {
                    chamfer::chamfer_around(
                        kernel,
                        regions,
                        openings,
                        chains,
                        tool,
                        whole,
                        *tip_offset,
                        heights,
                        keep.as_ref(),
                        (comp.as_ref().map(ways), plain.as_ref().map(ways)),
                        &feeds,
                        stop,
                    )
                } else {
                    chamfer::chamfer_stepped(
                        kernel,
                        regions,
                        openings,
                        chains,
                        tool,
                        *profile,
                        whole,
                        *cusp,
                        heights,
                        keep.as_ref(),
                        plain.as_ref().map(ways),
                        &feeds,
                        stop,
                    )
                };
                match cut {
                    Ok((m, found)) => {
                        moves.extend(m);
                        findings.extend(found);
                    }
                    // A level the tool reaches nowhere is named and the others are cut
                    // (George's rule: a toolpath, never a refusal); alone, it refuses as before.
                    Err(ToolpathError::TooNarrow { x, y, needs }) if levels.len() > 1 => {
                        findings.push(Finding { at: [x, y, *top], kind: FindingKind::TooNarrow { needs } });
                    }
                    Err(e) => return Err(e),
                }
            }
            if moves.is_empty() {
                // Every level too narrow: refused as a single level is.
                if let Some(f) = findings.iter().find(|f| matches!(f.kind, FindingKind::TooNarrow { .. }))
                    && let FindingKind::TooNarrow { needs } = f.kind
                {
                    return Err(ToolpathError::TooNarrow { x: f.at[0], y: f.at[1], needs });
                }
            }
            if one_pass
                && op.compensation == Compensation::Control
                && let Some(m) = moves.iter().find(|m| !(m.kind.is_marker() || m.kind == MoveKind::Rapid))
            {
                findings.push(Finding { at: m.to, kind: FindingKind::note(solidcraft_cam_model::comp_notes::CHAMFER_CONTROL, &[]) });
            }
            moves
        }
        Strategy::Adaptive2d { passes, optimal_load, from_outside, heavy_bite, rest, new_passes, corner_to_leave, .. } => {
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
            // George 2026-12-16 ("cut like Fusion", his card): passes grown from the entry, not
            // blended loops.
            let style = match heavy_bite {
                _ if *new_passes && !feeds.both_ways => adaptive::FrontStyle::Steered,
                HeavyBite::SlowFeed => adaptive::FrontStyle::Sharp,
                HeavyBite::EvenBite => adaptive::FrontStyle::Rounded,
            };
            // A load past the most the passes can take without leaving stock standing is cut at that
            // and said, never refused (George's go-through rule; his .600 in on a .75 in tool is it).
            let most = adaptive::most_load(style) * cutter.radius;
            let over = optimal_load.is_finite() && *optimal_load > most + geom2::TOL;
            // (A load typed as exactly the most can come out a rounding past it.)
            let load = if optimal_load.is_finite() && *optimal_load > most { most } else { *optimal_load };
            // From outside the stock (cam-plan "Plan - 2D adaptive from outside the stock";
            // George, 2026-12-09: "2d as well"): the picks are the part, and what is cleared is
            // the stock round it, past its edge by the run-out, entered straight down in the air
            // beside the stock. The stock is read as a box (round stock by its box, a superset).
            let outside = match *from_outside && !all_floors {
                true => face::stock_outline(&setup.stock, work_plane.as_ref()).ok(),
                false => None,
            };
            // `wide`: the passes that stay farthest from the walls, which say how far out past the stock
            // the area runs. `foot`: how far off the walls it is cut already, to step a radius up from. The
            // area cleared goes in `area`.
            let clear = |passes: &Passes, wide: &Passes, foot: Option<&corner::Before>, area: &mut Vec<Region2>| match outside {
                Some(outline) => {
                    let stock = vec![rect_region(outline)];
                    let beside = rest::Beside {
                        outline: &stock,
                        top: face::stock_top(&setup.stock, work_plane.as_ref())?,
                        column: fixtures::Column::of(tool),
                    };
                    // Grown so the tool centres reach the run-out past the widest reach the tool
                    // comes down beside the stock with (at the deepest level): that ring is the
                    // air the levels are entered from.
                    let reach = beside.reach(passes.bottom).max(cutter.radius);
                    let grown =
                        offset::offset_regions_until(kernel, &stock, cutter.radius + reach + wide.radial_stock_to_leave + face::RUN_OUT, stop)?;
                    // The part whole: a pocket inside it is not this operation's. The picks, and
                    // every slab of the part's own prisms that the levels reach (from the
                    // bottom up: the tool's column stands over each level), so a part reaching
                    // out further below a picked face is kept too.
                    let mut part: Vec<Region2> = geometry
                        .regions
                        .iter()
                        .enumerate()
                        // A floor picked beside a top is stock to clear, not part to keep.
                        .filter(|(i, _)| geometry.floors.get(*i).is_none_or(|f| *f == FloorSides::Outline))
                        .map(|(_, g)| Region2 { outer: g.outer.clone(), holes: Vec::new() })
                        .collect();
                    part.extend(
                        geometry
                            .obstacles
                            .iter()
                            .filter(|o| o.kind == probe::ObstacleKind::Part && o.top > passes.bottom + fixtures::PART_TOUCH)
                            .flat_map(|o| o.regions.iter().map(|r| Region2 { outer: r.outer.clone(), holes: Vec::new() })),
                    );
                    let floor = match part.is_empty() {
                        true => grown,
                        false => kernel
                            .region_boolean(&grown, &part, solidcraft_kernel_api::BoolOp::Cut, offset::BOOLEAN_TOLERANCE)
                            .map_err(ToolpathError::kernel)?,
                    };
                    area.clone_from(&floor);
                    let left = foot
                        .map(|f| {
                            f.left(
                                kernel,
                                &floor,
                                Some(outline),
                                cutter,
                                rest.then_some(remaining).flatten(),
                                fixtures.map(|fx| (fx, tool)),
                                passes,
                                stop,
                            )
                        })
                        .transpose()?;
                    let rem = left.as_ref().map(|l| l as &dyn remaining::Remaining).or(if *rest { remaining } else { None });
                    let (moves, mut found) = match fixtures {
                        Some(fx) => {
                            let lifted = fixtures::KeepOut::lift(fx, passes);
                            let mut keep = fixtures::KeepOut::new(fx, tool, passes);
                            rest::adaptive_levels(kernel, &floor, cutter, &lifted, load, &feeds, style, rem, Some(&mut keep), Some(&beside), stop)?
                        }
                        None => rest::adaptive_levels(kernel, &floor, cutter, passes, load, &feeds, style, rem, None, Some(&beside), stop)?,
                    };
                    found.extend(left.and_then(|l| l.narrow));
                    Ok((moves, found))
                }
                None => {
                    let off = floors_run_off(kernel, geometry, setup, work_plane.as_ref(), cutter, wide, Some(tool))?;
                    let regions = off.regions.as_slice();
                    *area = regions.to_vec();
                    // Run off its open sides past stock of a known size: entered straight down in
                    // the air there, as from outside.
                    let stock = off.outline.filter(|_| off.ran_off).map(|o| vec![rect_region(o)]);
                    let beside = match &stock {
                        Some(stock) => Some(rest::Beside {
                            outline: stock,
                            top: face::stock_top(&setup.stock, work_plane.as_ref())?,
                            column: fixtures::Column::of(tool),
                        }),
                        None => None,
                    };
                    let left = foot
                        .map(|f| {
                            f.left(
                                kernel,
                                regions,
                                off.outline,
                                cutter,
                                rest.then_some(remaining).flatten(),
                                fixtures.map(|fx| (fx, tool)),
                                passes,
                                stop,
                            )
                        })
                        .transpose()?;
                    let (rest, remaining) = match &left {
                        Some(left) => (true, Some(left as &dyn remaining::Remaining)),
                        None => (*rest, remaining),
                    };
                    let (moves, mut found) = match (rest, remaining, &beside) {
                        (rest, rem, Some(beside)) => {
                            let rem = if rest { rem } else { None };
                            match fixtures {
                                Some(fx) => {
                                    let lifted = fixtures::KeepOut::lift(fx, passes);
                                    let mut keep = fixtures::KeepOut::new(fx, tool, passes);
                                    rest::adaptive_levels(
                                        kernel,
                                        regions,
                                        cutter,
                                        &lifted,
                                        load,
                                        &feeds,
                                        style,
                                        rem,
                                        Some(&mut keep),
                                        Some(beside),
                                        stop,
                                    )?
                                }
                                None => rest::adaptive_levels(kernel, regions, cutter, passes, load, &feeds, style, rem, None, Some(beside), stop)?,
                            }
                        }
                        (rest, rem, None) if fixtures.is_some() => {
                            let fx = fixtures.ok_or(ToolpathError::Unsupported("fixtures"))?;
                            let how = Around::Adaptive { ae: load, style };
                            clear_around(kernel, regions, cutter, passes, &feeds, how, if rest { rem } else { None }, fx, tool, stop)?
                        }
                        (true, Some(rem), None) => {
                            let beside = beside_what_is_left(rem, tool);
                            rest::adaptive_levels(kernel, regions, cutter, passes, load, &feeds, style, Some(rem), None, beside.as_ref(), stop)?
                        }
                        _ => adaptive::adaptive_with(kernel, regions, cutter, passes, load, &feeds, style, stop)?,
                    };
                    found.extend(off.note.filter(|_| foot.is_none()));
                    // Stock given as a body (or carried from a setup) has no box to enter beside
                    // yet: entered by helix, and said so (George's rule: a toolpath, never a refusal).
                    if *from_outside && !all_floors && foot.is_none() {
                        let at = moves.iter().find(|m| !m.kind.is_marker()).map_or([0.0, 0.0, passes.top], |m| m.to);
                        found.push(Finding {
                            at,
                            kind: FindingKind::note(
                                "Entered by helix, not from outside the stock: entering from outside reads a box or round stock",
                                &[],
                            ),
                        });
                    }
                    found.extend(left.and_then(|l| l.narrow));
                    Ok((moves, found))
                }
            };
            let asked = corner_to_leave.map(|r| r - passes.axial_stock_to_leave.max(0.0)).filter(|r| *r > tool.round_end() + corner::LEAST);
            let own = match geometry.feet {
                Feet::Sharp => None,
                Feet::Drawn => Some(
                    "The part is drawn with its own radius where the walls meet this floor, so that one is left and not the {} corner radius to leave",
                ),
                Feet::NoFloor => Some(
                    "The part has no floor at the bottom of this cut for its walls to meet, so the {} corner radius to leave has no corner to go in",
                ),
            };
            let (moves, found) = match (asked, own) {
                (Some(radius), None) => corner::stepped_up(passes, radius, tool.round_end(), tool.diameter, clear)?,
                (Some(_), Some(text)) => {
                    let (moves, mut found) = clear(passes, passes, None, &mut Vec::new())?;
                    let at = moves.iter().find(|m| !m.kind.is_marker()).map_or([0.0, 0.0, passes.top], |m| m.to);
                    found.push(Finding { at, kind: FindingKind::note(text, &[corner_to_leave.unwrap_or_default()]) });
                    (moves, found)
                }
                (None, _) => clear(passes, passes, None, &mut Vec::new())?,
            };
            findings = found;
            if over {
                let at =
                    moves.iter().find(|m| !(m.kind.is_marker() || m.kind == MoveKind::Rapid)).map_or([0.0, 0.0, passes.top], |m| m.to);
                findings.push(Finding { at, kind: FindingKind::note(LOAD_OVER_MOST_NOTE, &[*optimal_load, most]) });
            }
            let ridge = adaptive::floor_ridge(cutter.radius, cutter.corner, load);
            let floor = passes.bottom + passes.axial_stock_to_leave;
            // With stock left on the floor a finish takes the ridges with it.
            if ridge > adaptive::FLOOR_RIDGE_LEAST
                && passes.axial_stock_to_leave < adaptive::FLOOR_RIDGE_LEAST
                && let Some(cut) = moves.iter().find(|m| !m.kind.is_marker() && m.to[2] <= floor + geom2::TOL)
            {
                findings.push(Finding { at: cut.to, kind: FindingKind::note(adaptive::FLOOR_RIDGE_NOTE, &[ridge]) });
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
            feed_at,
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
                feed_at: *feed_at,
            };
            let stock_top = stock_top_of(&setup.stock, work_plane.as_ref(), remaining)?;
            let clearance = stock_top + drill::DEFAULT_CLEARANCE_ABOVE;
            let clearance = fixtures.map_or(clearance, |fx| fixtures::KeepOut::clearance_over(fx, clearance));
            let heights = thread::ThreadHeights { retract_above: drill::DEFAULT_RETRACT_ABOVE, clearance };
            // Control's part edge isn't worked out for a helix, so it is cut as Computer and named.
            comp_placed = matches!(op.compensation, Compensation::Wear | Compensation::InverseWear);
            let mill = |holes: &[thread::ThreadHole], without: &[thread::ThreadHole]| {
                thread::thread_mill(holes, &spec, tool, &feeds, heights, comp_placed.then_some(thread::ThreadComp { without }), stop)
            };
            // The bosses with room beside the fixtures for the thread but not for its compensation
            // leads: cut without them and named, never left out for them.
            let mut without = Vec::new();
            let kept = match fixtures {
                Some(fx) => {
                    let keep = fixtures::KeepOut::for_holes(fx, tool, clearance);
                    let clear = |holes: &[thread::ThreadHole], without: &[thread::ThreadHole], findings: &mut Vec<Finding>| {
                        let way = |h: &thread::ThreadHole| Ok(HoleWay::of(&mill(std::slice::from_ref(h), without)?.0, h.at, h.top));
                        if *internal {
                            holes_cut_among(kernel, holes, way, &keep, (&parts, IntoParts::LeftOut), findings, stop)
                        } else {
                            holes_clear_of(kernel, holes, way, &keep, findings, stop)
                        }
                    };
                    // Inside, the leads stay in the hole.
                    if comp_placed && !*internal {
                        for h in &geometry.threads {
                            let one = std::slice::from_ref(h);
                            if clear(one, &[], &mut Vec::new())?.is_empty() && !clear(one, one, &mut Vec::new())?.is_empty() {
                                without.push(*h);
                            }
                        }
                    }
                    clear(&geometry.threads, &without, &mut findings)?
                }
                None => geometry.threads.clone(),
            };
            // Every hole skipped for a fixture: the operation is still made, with no moves. No
            // holes at all stays an error, as without fixtures.
            if kept.is_empty() && !geometry.threads.is_empty() {
                Vec::new()
            } else {
                let (moves, found) = mill(&kept, &without)?;
                findings.extend(found);
                moves
            }
        }
        Strategy::Bore { internal, passes, pitch, radial_passes, finishing_passes, spring_pass, direction, .. } => {
            let climb = match direction {
                CutDirection::Climb => true,
                CutDirection::Conventional => false,
                // The model refuses Both for a bore (`doc::manufacture`); here too, by name.
                CutDirection::Both => return Err(ToolpathError::Unsupported("a bore cutting both ways")),
            };
            let spec = bore::BoreSpec {
                internal: *internal,
                pitch: *pitch,
                radial_passes: *radial_passes,
                finishing_passes: *finishing_passes,
                spring_pass: *spring_pass,
                climb,
                ae_limit: preset_stepover(op, tool),
            };
            // Among fixtures: the heights raised over them, and holes cut as drilled ones are
            // ([`holes_cut_among`]); a boss only when every tool centre round it stays out of the
            // keep-out ([`holes_clear_of`]).
            let lifted = fixtures.map(|fx| fixtures::KeepOut::lift(fx, passes));
            let passes = lifted.as_ref().unwrap_or(passes);
            // The wall's ring of each round hole or boss. Control's part edge isn't worked out for
            // a helix, so it is cut as Computer and named, as slots' and pockets' walls are.
            let comp = match op.compensation {
                Compensation::Wear | Compensation::InverseWear => comp::Comp::of(op.compensation, passes, tool.diameter / 2.0),
                _ => None,
            };
            comp_placed = comp.is_some();
            let cut = |holes: &[bore::BoreHole], comp: Option<bore::BoreComp<'_>>| bore::bore(holes, &spec, passes, tool, &feeds, comp, stop);
            // The holes with room beside the fixtures for the cut but not for its compensation
            // leads, which are longer: cut without them and named, never left out for them.
            let mut without = Vec::new();
            let kept = match fixtures {
                Some(fx) => {
                    let keep = fixtures::KeepOut::new(fx, tool, passes);
                    // Each hole's own way in, less the compensation leads of those in `without`.
                    let clear = |holes: &[bore::BoreHole], without: &[bore::BoreHole], findings: &mut Vec<Finding>| {
                        let way = |h: &bore::BoreHole| {
                            let comp = comp.as_ref().filter(|_| !without.contains(h)).map(bore::BoreComp::all);
                            Ok(HoleWay::of(&cut(std::slice::from_ref(h), comp)?.0, h.at, passes.top))
                        };
                        if *internal {
                            holes_cut_among(kernel, holes, way, &keep, (&parts, IntoParts::LeftOut), findings, stop)
                        } else {
                            holes_clear_of(kernel, holes, way, &keep, findings, stop)
                        }
                    };
                    if comp.is_some() {
                        // The fixtures one hole's tool runs into, cut with its leads or without.
                        let hits = |h: &bore::BoreHole, without: &[bore::BoreHole]| -> Result<Vec<Finding>, ToolpathError> {
                            let mut found = Vec::new();
                            clear(std::slice::from_ref(h), without, &mut found)?;
                            found.retain(|f| matches!(f.kind, FindingKind::FixtureBlocked { .. } | FindingKind::DrillsIntoFixture { .. }));
                            Ok(found)
                        };
                        for h in &geometry.bores {
                            let with = hits(h, &[])?;
                            if !with.is_empty() && with != hits(h, std::slice::from_ref(h))? {
                                without.push(*h);
                            }
                        }
                    }
                    clear(&geometry.bores, &without, &mut findings)?
                }
                None => geometry.bores.clone(),
            };
            let comp = comp.as_ref().map(|comp| bore::BoreComp { comp, without: &without });
            // A turn goes a pitch down the wall. A cone's wall opens upward, away from the shank.
            let round = kept.iter().filter(|h| h.full && h.cone.is_none()).map(|h| h.down_to(passes));
            let own = |i| geometry.wall_bottoms.get(i).copied().flatten();
            let loops = (0..geometry.wall_loops.len()).map(own).chain(geometry.open_slots.iter().map(|s| s.bottom));
            let lowest = round.chain(loops.map(|b| b.unwrap_or(passes.bottom) + passes.axial_stock_to_leave)).reduce(f64::min);
            let turn = pitch.unwrap_or_else(|| bore::default_pitch(tool.diameter));
            own_depth = lowest.map(|z| (passes.top - z).max(0.0)).map(|deep| (turn.min(deep), deep));
            // Every hole skipped for a fixture: the operation is still made, with no moves.
            let mut moves = if kept.is_empty() {
                Vec::new()
            } else {
                let (moves, found) = cut(&kept, comp)?;
                findings.extend(found);
                moves
            };
            if radial_passes.is_some()
                && let Some(first) = geometry
                    .wall_loops
                    .first()
                    .and_then(|w| w.outer.segs.first())
                    .or_else(|| geometry.open_slots.first().and_then(|s| s.walls.first()))
            {
                use solidcraft_math::prelude::*;
                let at = first.start();
                findings.push(Finding {
                    at: [at.x, at.y, passes.top],
                    kind: FindingKind::note("The number of passes is for round holes: the slots and pockets are cleared whole", &[]),
                });
            }
            // Loops of walls (a slot, a pocket's outline), and slots open to the stock's edge
            // carried out past it, each kept only clear of the fixtures.
            let r = tool.diameter / 2.0;
            type Wall = (Region2, Option<cad_values::Vec2>);
            let mut walls: Vec<(Wall, Option<f64>)> =
                geometry.wall_loops.iter().enumerate().map(|(i, w)| ((w.clone(), None), geometry.wall_bottoms.get(i).copied().flatten())).collect();
            for slot in &geometry.open_slots {
                match slot.opened(r) {
                    Some(w) => walls.push(((w, Some(slot.out)), slot.bottom)),
                    None => {
                        use solidcraft_math::prelude::*;
                        let at = slot.walls.first().map(|s| s.start()).unwrap_or_default();
                        findings.push(Finding {
                            at: [at.x, at.y, passes.top],
                            kind: FindingKind::note("The slot's walls make no area to bore: it is left out", &[]),
                        });
                    }
                }
            }
            if let Some(fx) = fixtures {
                let keep = fixtures::KeepOut::new(fx, tool, passes);
                let mut kept = Vec::new();
                use solidcraft_math::prelude::*;
                // The tool's centre stays its radius and the stock left inside the walls (and the
                // open slot's run-out): the loop is kept when no keep-out reaches the centres at
                // the bottom. The walls themselves would leave out a loop whose neighbour only
                // stands behind the wall (Verify Vera, 2026-12-22). No room for a centre at all is
                // the strategy's to name.
                let inset = r + passes.radial_stock_to_leave;
                for ((w, out), bottom) in walls {
                    let low = bottom.unwrap_or(passes.bottom);
                    let centres = offset::offset_regions_until(kernel, std::slice::from_ref(&w), -inset, stop)?;
                    match keep.blocking(kernel, &centres, low)? {
                        Some(fixture) => {
                            let at = w.outer.segs.first().map(|s| s.start()).unwrap_or_default();
                            findings.push(Finding { at: [at.x, at.y, low], kind: FindingKind::FixtureBlocked { fixture, length: 0.0 } });
                        }
                        None => kept.push(((w, out), bottom)),
                    }
                }
                walls = kept;
            }
            // Only round holes and bosses are compensated.
            if comp_placed && let Some(p) = walls.first().and_then(|((w, _), _)| w.outer.segs.first()) {
                use solidcraft_math::prelude::*;
                let p = p.start();
                findings.push(comp::not_built([p.x, p.y, passes.top]));
            }
            // Those that go to one depth together, in the order their depths come up.
            let mut depths: Vec<(Option<f64>, Vec<Wall>)> = Vec::new();
            for (wall, bottom) in walls {
                match depths.iter_mut().find(|(b, _)| *b == bottom) {
                    Some((_, same)) => same.push(wall),
                    None => depths.push((bottom, vec![wall])),
                }
            }
            for (bottom, walls) in depths {
                if let (Some(z), Some((w, _))) = (bottom, walls.first())
                    && z + passes.axial_stock_to_leave >= passes.top
                {
                    use solidcraft_math::prelude::*;
                    let at = w.outer.segs.first().map(|s| s.start()).unwrap_or_default();
                    findings.push(Finding {
                        at: [at.x, at.y, passes.top],
                        kind: FindingKind::note("The heights leave none of this slot or pocket to cut", &[]),
                    });
                    continue;
                }
                let to = solidcraft_cam_model::Passes { bottom: bottom.unwrap_or(passes.bottom), ..passes.clone() };
                let (closed, open): (Vec<_>, Vec<_>) = walls.into_iter().partition(|(_, out)| out.is_none());
                let closed: Vec<Region2> = closed.into_iter().map(|(w, _)| w).collect();
                let open: Vec<(Region2, cad_values::Vec2)> = open.into_iter().filter_map(|(w, out)| out.map(|o| (w, o))).collect();
                if !closed.is_empty() {
                    let (more, found) = bore::wall_loops(kernel, &closed, &spec, &to, tool, &feeds, stop)?;
                    findings.extend(found);
                    moves.extend(more);
                }
                if !open.is_empty() {
                    let (more, found) = bore::open_slots(kernel, &open, &spec, &to, tool, &feeds, stop)?;
                    findings.extend(found);
                    moves.extend(more);
                }
            }
            moves
        }
        Strategy::Trace { passes, axial_offset, chamfer, .. } => {
            let spec = trace::TraceSpec { axial_offset: *axial_offset, chamfer: chamfer.map(|c| (c.width, c.tip_offset)) };
            let (moves, found) = match fixtures {
                Some(fx) => {
                    let lifted = fixtures::KeepOut::lift(fx, passes);
                    let keep = fixtures::KeepOut::new(fx, tool, &lifted);
                    trace::trace_around(kernel, &geometry.paths, &spec, &lifted, tool, &keep, &feeds, stop)?
                }
                None => trace::trace(&geometry.paths, &spec, passes, tool, &feeds, stop)?,
            };
            own_depth = Some((deepest_pass(passes.top, &trace::levels(&spec, passes, tool)?.1), 0.0));
            findings = found;
            moves
        }
        // Engraving's toolpath is made by `solidcraft-cam-engrave` (its own font and the
        // control's engraving cycle), not here.
        Strategy::Engrave(_) => return Err(ToolpathError::Unsupported("engraving here (the engraving crate makes it)")),
        Strategy::Probe(_) => return Err(ToolpathError::Unsupported("probing here (made above)")),
        // Scribing drops imported curves onto the part's surface: `solidcraft-cam-scribe` makes it.
        Strategy::Scribe { .. } => return Err(ToolpathError::Unsupported("scribing here (the scribing crate makes it)")),
        Strategy::DovetailFlanks { .. } => return Err(ToolpathError::Unsupported("dovetail flanks (not built yet: plan \"Dovetail pre-op OP 40\")")),
        Strategy::ManualNc(_) => return Err(ToolpathError::Unsupported("a Manual NC entry here (cam-model's `ManualNc::toolpath` makes it)")),
        Strategy::Locked(_) => return Err(ToolpathError::Unsupported("an imported toolpath here (its moves are stored in the design, never made)")),
        Strategy::Adaptive3d { .. }
        | Strategy::Parallel3d { .. }
        | Strategy::Flow3d { .. }
        | Strategy::Blend3d { .. }
        | Strategy::Scallop3d { .. }
        | Strategy::Pencil3d { .. }
        | Strategy::Contour3d { .. }
        | Strategy::SteepShallow3d { .. } => {
            return Err(ToolpathError::Unsupported("3D strategies here (cam-surface makes them)"));
        }
    };
    // Descents feed only the last bit over floor this operation has cut (SurfCAM row 18).
    let stock_top = stock_top_of(&setup.stock, work_plane.as_ref(), remaining).ok();
    let moves = match strategy {
        Strategy::Face { passes, .. }
        | Strategy::Contour2d { passes, .. }
        | Strategy::Slot { passes, .. }
        | Strategy::Pocket2d { passes, .. }
        | Strategy::Adaptive2d { passes, .. } => {
            let outline = face::stock_outline(&setup.stock, work_plane.as_ref()).ok();
            match entry::ClearEntry::of(tool, stock_top, passes.top, passes.radial_stock_to_leave, outline) {
                Some(e) => {
                    let feet = feet::Feet {
                        radius: cutter.radius,
                        corner: cutter.corner,
                        flutes: tool.flute_length,
                        cutting: feeds.cutting,
                        plunge: feeds.plunge,
                        top: stock_top.map_or(passes.top, |t| t.max(passes.top)),
                        stock: outline,
                    };
                    // The keep-out at each depth asked about, read once.
                    let read = std::cell::RefCell::new(Vec::new());
                    let free = |from: Vec2, to: Vec2, z: f64| {
                        let Some(fx) = fixtures else { return Ok(true) };
                        let mut read = read.borrow_mut();
                        if !read.iter().any(|(at, _)| *at == z) {
                            let lifted = fixtures::KeepOut::lift(fx, passes);
                            read.push((z, fixtures::KeepOut::new(fx, tool, &lifted).at(kernel, z)?));
                        }
                        let Some((_, fence)) = read.iter().find(|(at, _)| *at == z) else { return Ok(false) };
                        // Where it starts it already is, on the edge of the keep-out as often as not.
                        clip::clear_of(kernel, &[solidcraft_math::Seg2::Line { a: from + (to - from) * 0.05, b: to }], fence, stop)
                    };
                    feet.keep_off(entry::rapids_down(&moves, &e, &beside, stop)?, &free, stop)?
                }
                None => moves,
            }
        }
        _ => moves,
    };
    // Named where the operation starts cutting (a fixture that can't be sectioned has no place
    // of its own); a checked fixture a strategy doesn't keep out of yet, at the fixture.
    let mut fixture_findings = Vec::new();
    // Said, never silently ignored: these run on the picked line, with no side to leave stock on.
    if let Strategy::Trace { passes, .. } | Strategy::Slot { passes, .. } = strategy
        && passes.radial_stock_to_leave != 0.0
        && let Some(at) = moves.first().map(|m| m.to)
    {
        let text = "The stock to leave on the sides was not used: the tool runs on the picked line. To cut one side of an edge, use a 2D Contour with Open chain";
        fixture_findings.push(Finding { at, kind: FindingKind::note(text, &[]) });
    }
    if let Some(m) = moves.iter().find(|m| !(m.kind.is_marker() || m.kind == MoveKind::Rapid)) {
        fixture_findings.extend(flute_findings(strategy, own_depth, tool, m.to)?);
    }
    if let Some(fx) = fixtures {
        let at = moves.iter().find(|m| !(m.kind.is_marker() || m.kind == MoveKind::Rapid)).or(moves.first()).map(|m| m.to).unwrap_or([0.0; 3]);
        fixture_findings.extend(fixtures::unchecked_findings(fx, at));
        fixture_findings.extend(surroundings.not_kept_findings(at));
        if !keeps_out {
            fixture_findings.extend(fixtures::not_checked_by(fx, strategy_words(strategy), at));
        } else if workholding.is_some() && !fixtures::Column::of(tool).holder && !moves.is_empty() {
            let text = "The tool has no holder: only its flutes and shank were kept out of the fixtures";
            fixture_findings.push(Finding { at, kind: FindingKind::note(text, &[]) });
        }
    }
    // Compensation at the control (cam-plan "Plan - Cutter compensation"): named where the
    // strategy places no leads for it; for Control, the part's edge the post writes.
    let mut moves = moves;
    let mut control_profile = None;
    if op.compensation != Compensation::Computer {
        let at = moves.iter().find(|m| !(m.kind.is_marker() || m.kind == MoveKind::Rapid)).or(moves.first()).map_or([0.0; 3], |m| m.to);
        if !comp_placed {
            findings.push(comp::not_built(at));
        } else if op.compensation == Compensation::Control {
            let (kept, profile, left_out) = comp::control_profile(moves, cutter.radius);
            moves = kept;
            control_profile = profile;
            if let Some(&at) = left_out.first() {
                findings.push(Finding { at, kind: FindingKind::note(solidcraft_cam_model::comp_notes::TIGHT_CORNER, &[]) });
            }
        }
    }
    Ok(Toolpath {
        operation: op.id.clone(),
        tool: tool.id.clone(),
        spindle_rpm: feeds.spindle_rpm,
        coolant: feeds.coolant,
        work_plane,
        moves,
        findings: said_over(geometry, strategy, fixture_findings.into_iter().chain(findings).map(|f| in_the_way_of(f, &parts)).collect()),
        control_profile,
    })
}

/// `findings`, with what to do where a contour of edges at several heights is kept out of the
/// picked part itself.
fn said_over(geometry: &Geometry, strategy: &Strategy, mut findings: Vec<Finding>) -> Vec<Finding> {
    let own = |body: &str| geometry.own_part.iter().any(|o| o.name == body);
    let blocked = |f: &&Finding| matches!(&f.kind, FindingKind::PartBlocked { body, .. } if own(body));
    if let (Strategy::Contour2d { .. }, Some(z), Some(at)) = (strategy, geometry.lowest_pick, findings.iter().find(blocked).map(|f| f.at)) {
        let text = "The edges are picked at different heights, so nothing is cut into the part above the lowest one, at Z {}. To cut what is left out, make one Contour for each height";
        findings.push(Finding { at, kind: FindingKind::note(text, &[z]) });
    }
    findings
}

/// `f` as it is said: cutting left out for one of `parts` (part bodies of the setup, by name)
/// names the body as a part, in red, not as a fixture.
fn in_the_way_of(f: Finding, parts: &[&str]) -> Finding {
    match f.kind {
        FindingKind::FixtureBlocked { fixture, length } if parts.contains(&fixture.as_str()) => {
            Finding { at: f.at, kind: FindingKind::PartBlocked { body: fixture, length } }
        }
        kind => Finding { at: f.at, kind },
    }
}

/// How [`clear_around`] clears each level.
#[derive(Clone, Copy)]
enum Around<'a> {
    /// With cutter compensation at the control on the wall ring, where no fixture is in the way.
    Pocket(Option<&'a comp::Comp>),
    Adaptive { ae: f64, style: adaptive::FrontStyle },
}

/// How the tool goes into one hole, or round one boss.
#[derive(Clone, Copy, Debug)]
struct HoleWay {
    at: Vec2,
    /// The radius round `at` that holds every tool center (orbits and lead arcs included).
    reach: f64,
    /// Where the tool comes down to at rapid before it feeds: over the hole, or in it when a
    /// rapid ever ends further down.
    start: f64,
    /// The hole's top, and the deepest the tool's tip goes.
    top: f64,
    bottom: f64,
}

impl HoleWay {
    /// Read off the `moves` that cut the one at `at`; `None` when they cut nothing.
    fn of(moves: &[Move], at: Vec2, top: f64) -> Option<Self> {
        use solidcraft_math::prelude::*;
        let (mut reach, mut start, mut bottom) = (MIN_HOLE_REACH, f64::INFINITY, f64::INFINITY);
        for m in moves {
            let to = Vec2::new(m.to[0], m.to[1]);
            match &m.kind {
                MoveKind::Section { .. } | MoveKind::Compensation { .. } => continue,
                // Every point of an arc lies within its radius of its center.
                MoveKind::Arc { center, .. } => {
                    let o = Vec2::new(center[0], center[1]);
                    reach = reach.max(o.dist(at) + to.dist(o));
                }
                MoveKind::Cycle { depth, .. } => bottom = bottom.min(m.to[2] - depth),
                _ => {}
            }
            reach = reach.max(to.dist(at));
            bottom = bottom.min(m.to[2]);
            if m.to[2] >= top || m.kind == MoveKind::Rapid {
                start = start.min(m.to[2]);
            }
        }
        bottom.is_finite().then_some(Self { at, reach, start: if start.is_finite() { start } else { top.max(bottom) }, top, bottom })
    }

    fn disc(&self) -> [Region2; 1] {
        [Region2 { outer: Loop2::circle(self.at, self.reach), holes: Vec::new() }]
    }
}

/// The bosses of a boring or thread-milling operation clear of the fixtures (cam-plan "Plan -
/// Fixture keep-out", holes): one is kept only when the disc holding every tool center of its own
/// moves ([`HoleWay`]) stays out of `K` at its deepest point, which covers every height from the
/// links down. A blocked one is skipped whole, never cut partway, with one
/// [`FindingKind::FixtureBlocked`] finding at its center at that depth.
fn holes_clear_of<K: Regions, H: Clone>(
    kernel: &K,
    holes: &[H],
    way: impl Fn(&H) -> Result<Option<HoleWay>, ToolpathError>,
    keep: &fixtures::KeepOut<'_>,
    findings: &mut Vec<Finding>,
    stop: Stop,
) -> Result<Vec<H>, ToolpathError> {
    let mut kept = Vec::with_capacity(holes.len());
    for h in holes {
        stop.check()?;
        let blocked = match way(h)? {
            Some(w) => keep.blocking(kernel, &w.disc(), w.bottom)?.map(|fixture| (fixture, w)),
            None => None,
        };
        match blocked {
            Some((fixture, w)) => {
                findings.push(Finding { at: [w.at.x, w.at.y, w.bottom], kind: FindingKind::FixtureBlocked { fixture, length: 0.0 } });
            }
            None => kept.push(h.clone()),
        }
    }
    Ok(kept)
}

/// What becomes of a hole whose tool would go into another part body on its way down.
#[derive(Clone, Copy, PartialEq)]
enum IntoParts {
    Cut,
    LeftOut,
}

/// The holes of a drilling, boring or thread-milling operation cut among fixtures. In a hole the
/// tool has nowhere else to go, so one it can start is cut to its bottom (George, 2026-12-24:
/// through holes over the parallels and close inside the jaws were left out, and with every hole
/// so the operation made nothing):
/// - the tool goes into a fixture as it feeds down: in red, how far
///   ([`FindingKind::DrillsIntoFixture`]).
/// - over the hole's top the tool or its holder comes closer than the distance kept off: one note
///   for all such holes. Inside the part a jaw beside the hole or a parallel right under it is not
///   in the way, and nothing is said.
///
/// Left out is only a hole the tool can't come down to: it would touch a fixture on the rapid way
/// to [`HoleWay::start`], a clamp on top. And, as every strategy keeps out of them, one that would
/// go into another part body (`parts`), but a drill, which cuts it and says how far it goes in
/// ([`FindingKind::DrillsIntoPart`]): a hole left out for a body beside it is easily missed.
fn holes_cut_among<K: Regions, H: Clone>(
    kernel: &K,
    holes: &[H],
    way: impl Fn(&H) -> Result<Option<HoleWay>, ToolpathError>,
    keep: &fixtures::KeepOut<'_>,
    (parts, into_parts): (&[&str], IntoParts),
    findings: &mut Vec<Finding>,
    stop: Stop,
) -> Result<Vec<H>, ToolpathError> {
    let touching = keep.touching();
    // The fixture nearer than what is kept off it, and whether it is nearer than half of that.
    let nearness = |w: &HoleWay| -> Result<Option<(String, bool)>, ToolpathError> {
        let near = |off: f64| keep.near_over(kernel, w.at, w.reach, (w.bottom, w.top), off);
        let Some(name) = near(keep.kept_off())? else { return Ok(None) };
        Ok(Some(near(0.5 * keep.kept_off())?.map_or((name, false), |name| (name, true))))
    };
    let mut close: Vec<(String, [f64; 3], bool)> = Vec::new();
    let mut kept = Vec::with_capacity(holes.len());
    for h in holes {
        stop.check()?;
        let Some(w) = way(h)? else {
            kept.push(h.clone());
            continue;
        };
        // A fixture is read up to `FIXTURE_SECTION_TOL` larger than it is: a tip that stops on it,
        // at rapid too, goes nowhere into it.
        let (bottom, disc) = (w.bottom, w.disc());
        let start = w.start.max(bottom + 2.0 * fixtures::FIXTURE_SECTION_TOL);
        let at = |z: f64| [w.at.x, w.at.y, z];
        let Some(mut hit) = touching.blocking(kernel, &disc, bottom)? else {
            kept.push(h.clone());
            if let Some((near, half)) = nearness(&w)? {
                close.push((near, at(w.top), half));
            }
            continue;
        };
        let mut on_top = touching.blocking(kernel, &disc, start)?;
        if on_top.is_none() && into_parts == IntoParts::LeftOut && !parts.is_empty() {
            on_top = touching.blocking_among(kernel, &disc, bottom + 2.0 * fixtures::FIXTURE_SECTION_TOL, Some(parts))?;
        }
        if let Some(name) = on_top {
            let fixture = touching.piece(name, w.at, w.reach, start);
            findings.push(Finding { at: at(start), kind: FindingKind::FixtureBlocked { fixture, length: 0.0 } });
            continue;
        }
        kept.push(h.clone());
        // Where it first touches on the way down: clear at `clear`, touching at `into`.
        let (mut clear, mut into) = (start, bottom);
        while clear - into > fixtures::FIXTURE_SECTION_TOL / 4.0 {
            stop.check()?;
            let middle = 0.5 * (clear + into);
            match touching.blocking(kernel, &disc, middle)? {
                Some(first) => (into, hit) = (middle, first),
                None => clear = middle,
            }
        }
        if into - bottom > fixtures::FIXTURE_SECTION_TOL {
            let depth = into - bottom;
            let kind = if parts.contains(&hit.as_str()) {
                FindingKind::DrillsIntoPart { body: hit, depth }
            } else {
                FindingKind::DrillsIntoFixture { fixture: touching.piece(hit, w.at, w.reach, into), depth }
            };
            findings.push(Finding { at: at(into), kind });
        } else if let Some((near, half)) = nearness(&w)? {
            close.push((near, at(w.top), half));
        }
    }
    for half in [true, false] {
        let mut those = close.iter().filter(|(_, _, h)| *h == half);
        let Some((name, at, _)) = those.next() else { continue };
        let name = name.replace(['{', '}'], "");
        let text = match (half, 1 + those.count()) {
            (true, 1) => format!("The tool passes {name} with less than half of the {{}} kept off fixtures. It does not touch it as set up: check that it stands there"),
            (true, n) => {
                format!("At {n} holes the tool passes {name} with less than half of the {{}} kept off fixtures. It does not touch it as set up: check that it stands there")
            }
            (false, 1) => format!("The tool passes {name} with over half of the {{}} kept off fixtures, and does not touch it"),
            (false, n) => format!("At {n} holes the tool passes {name} with over half of the {{}} kept off fixtures, without touching it"),
        };
        findings.push(Finding { at: *at, kind: FindingKind::note(text, &[keep.kept_off()]) });
    }
    Ok(kept)
}

/// The least radius of the disc a hole's tool centers are checked in (mm).
const MIN_HOLE_REACH: f64 = fixtures::HOLE_CENTRE;

/// Area clearing among fixtures. The retract and clearance heights are raised over the tallest
/// fixture ([`fixtures::KeepOut::lift`]). Where no fixture reaches the tool centres at any level,
/// the operation is cut as without fixtures (with those heights); otherwise level by level, each
/// level's tool centres less the keep-out, the first fixture in the way of each named
/// ([`fixtures::KeepOut::cut`]).
#[allow(clippy::too_many_arguments)]
fn clear_around<K: Regions>(
    kernel: &K,
    floor: &[Region2],
    cutter: Cutter,
    passes: &Passes,
    feeds: &Feeds,
    how: Around<'_>,
    remaining: Option<&dyn remaining::Remaining>,
    fx: &dyn fixtures::Fixtures,
    tool: &Tool,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    let lifted = fixtures::KeepOut::lift(fx, passes);
    let mut keep = fixtures::KeepOut::new(fx, tool, passes);
    if matches!(how, Around::Pocket(_)) {
        keep = keep.with_stock(passes.radial_stock_to_leave);
    }
    let centres = offset::offset_regions_until(kernel, floor, -(cutter.radius + passes.radial_stock_to_leave), stop)?;
    let reaches = keep.reaches(kernel, &centres, &depth_levels(&lifted)?)?;
    let (keep, mut findings) = if reaches { (Some(&mut keep), Vec::new()) } else { (None, Vec::new()) };
    let (moves, found) = match (how, remaining, keep) {
        (Around::Pocket(comp), None, None) => pocket::pocket_with(kernel, floor, cutter, &lifted, feeds, false, comp, stop)?,
        (Around::Adaptive { ae, style }, None, None) => adaptive::adaptive_with(kernel, floor, cutter, &lifted, ae, feeds, style, stop)?,
        (Around::Pocket(comp), rem, keep) => {
            let (moves, mut found) = rest::pocket_levels(kernel, floor, cutter, &lifted, feeds, rem, keep, stop)?;
            // Rest machining is named by the caller, which places no compensation there.
            if comp.is_some() && rem.is_none() {
                let at = moves.iter().find(|m| !(m.kind.is_marker() || m.kind == MoveKind::Rapid)).map_or([0.0, 0.0, passes.bottom], |m| m.to);
                found.push(comp::round_fixtures(at));
            }
            (moves, found)
        }
        (Around::Adaptive { ae, style }, rem, keep) => {
            let beside = rem.and_then(|rem| beside_what_is_left(rem, tool));
            rest::adaptive_levels(kernel, floor, cutter, &lifted, ae, feeds, style, rem, keep, beside.as_ref(), stop)?
        }
    };
    findings.extend(found);
    Ok((moves, findings))
}

/// What an adaptive's rest machining comes down beside: the stock left, and how wide the tool is.
fn beside_what_is_left(rem: &dyn remaining::Remaining, tool: &Tool) -> Option<rest::Beside<'static>> {
    rem.top().map(|top| rest::Beside { outline: &[], top, column: fixtures::Column::of(tool) })
}

/// What a face says when its tool comes down with stock under it: three of [`over_stock`], then its
/// rings. Of its two ways the one that says none of these is taken.
const DOWN_ON_STOCK: [&str; 5] = [
    "The picked face is smaller than the stock: passes end {} short of the stock's edge, so the tool comes down on top of it unless it is already cut away there. A face mill can't do that",
    "The picked face is smaller than the stock: passes end only {} past the stock, less than half the tool, so the tool comes down with its edge over it unless it is already cut away there",
    "Passes end {} past the stock, less than half the tool: the tool comes down with its edge over the stock, which a face mill can't do",
    "Faced rings start inside the stock: each level goes in by a ramp or plunge, which a face mill can't do",
    face_within::DOWN_BESIDE,
];

/// A finding when a facing pass's ends stop less than half the cutter past `stock`, the outline of
/// the metal standing over the face's bottom (a picked face can be smaller than it): the tool comes
/// down onto each depth with its edge, or all of it, over the metal there.
fn over_stock(area: face::Rect, stock: face::Rect, cutter: Cutter, passes: &Passes, ends: FaceEnds) -> Option<Finding> {
    let ([x0, y0], [x1, _]) = area;
    let past = ends.extension + (stock.0[0] - x0).min(x1 - stock.1[0]);
    let smaller = past < ends.extension - geom2::TOL;
    let text = match (past < 0.0, smaller) {
        (true, _) => DOWN_ON_STOCK[0],
        (false, true) => DOWN_ON_STOCK[1],
        (false, false) => DOWN_ON_STOCK[2],
    };
    (past < cutter.radius - geom2::TOL).then(|| Finding { at: [x0, y0, passes.top], kind: FindingKind::note(text, &[past.abs()]) })
}

/// Facing among fixtures: as [`face::face`] where no fixture reaches the face's tool centres
/// (with the heights raised over the fixtures), otherwise rings round the fixtures over the same
/// tool centres (the pocket of the area grown by the tool radius), with a note saying so.
#[allow(clippy::too_many_arguments)]
fn face_around<K: Regions>(
    kernel: &K,
    (area, within): (face::Rect, Option<&face_within::Within>),
    metal: Option<face::Rect>,
    cutter: Cutter,
    passes: &Passes,
    finish: f64,
    ends: FaceEnds,
    feeds: &Feeds,
    fx: &dyn fixtures::Fixtures,
    tool: &Tool,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    let lifted = fixtures::KeepOut::lift(fx, passes);
    let outline = metal.unwrap_or(area);
    let ([x0, y0], [x1, y1]) = area;
    let rect = |[x0, y0]: [f64; 2], [x1, y1]: [f64; 2]| {
        let (a, b, c, d) = (Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1));
        vec![Region2 {
            outer: Loop2 { segs: vec![Seg2::Line { a, b }, Seg2::Line { a: b, b: c }, Seg2::Line { a: c, b: d }, Seg2::Line { a: d, b: a }] },
            holes: vec![],
        }]
    };
    let centres = rect([x0, y0], [x1, y1]);
    let mut keep = fixtures::KeepOut::new(fx, tool, passes).with_stock(passes.radial_stock_to_leave);
    // Every tool centre of the rows, entries and run-outs past the stock included (Verify Vera,
    // #209); one row is a line, so the rectangle is opened by [`SWEPT_OPENING`] to make it a
    // region the kernel takes.
    let sweep_of = |ends: FaceEnds| -> Result<Vec<Region2>, ToolpathError> {
        let ([sx0, sy0], [sx1, sy1]) = face::swept(area, cutter, passes.stepover, ends)?;
        Ok(rect([sx0, sy0 - SWEPT_OPENING], [sx1, sy1 + SWEPT_OPENING]))
    };
    let sweep = sweep_of(ends)?;
    let levels = face::levels(&lifted, finish)?;
    // The rows at `levels`, inside the picked outline where there is one: never outside the sweep.
    let rows = |levels: &[f64], by: FaceEnds| -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
        match within {
            Some(within) => within.cut(&face::row_centres(area, cutter, passes.stepover)?, levels, cutter, &lifted, by, feeds, stop),
            None => {
                let moves = face::face_in(area, metal, cutter, &lifted, levels, by, feeds)?;
                Ok((moves, over_stock(area, outline, cutter, passes, by).into_iter().collect()))
            }
        }
    };
    if x1 - x0 <= geom2::TOL || y1 - y0 <= geom2::TOL {
        // Too thin to face in rings round a fixture: the rows when clear of every fixture, else
        // nothing, with the fixture in the way named (Verify Vera, #209).
        for &z in &levels {
            for (fixture, k) in keep.together_at(kernel, z)? {
                let taken = kernel
                    .region_boolean(&sweep, &k, solidcraft_kernel_api::BoolOp::Intersect, offset::BOOLEAN_TOLERANCE)
                    .map_err(ToolpathError::kernel)?;
                if !taken.is_empty() {
                    return Ok((Vec::new(), vec![Finding { at: [x0, y0, z], kind: FindingKind::FixtureBlocked { fixture, length: 0.0 } }]));
                }
            }
        }
        return rows(&levels, ends);
    }
    if !keep.reaches(kernel, &sweep, &levels)? {
        return rows(&levels, ends);
    }
    // Rows that only just leave the stock may still clear what the longer ones run into.
    let short = FaceEnds { extension: ends.extension.min(cutter.radius + face::RUN_OUT), arc_radius: 0.0 };
    let shortened = Finding {
        at: [x0, y0, passes.top],
        kind: FindingKind::note(
            "Passes end {} past the stock with no arc down or up: a fixture or another part body is just outside that",
            &[short.extension],
        ),
    };
    if short != ends && !keep.reaches(kernel, &sweep_of(short)?, &levels)? {
        let (moves, more) = rows(&levels, short)?;
        return Ok((moves, [shortened].into_iter().chain(more).collect()));
    }
    // Only jaws under the face, and nothing standing beside it: rows as deep as the tool touches
    // nothing, with how close they run said, and in red where they stop over a jaw (George's card,
    // 2026-12-26). Rings stopped over the jaws and plunged, which a face mill can't do.
    // Under .001 in counts as touching: no vise is placed that well.
    let touching = keep.over_by(fixtures::LESS_STEP.min(keep.kept_over()));
    // The ends that go the deepest: how many depths clear, and the longer of two alike.
    let mut deepest: Option<(usize, FaceEnds)> = None;
    for by in [ends, short] {
        let sweep = sweep_of(by)?;
        let mut clear = 0;
        while let Some(&z) = levels.get(clear)
            && !touching.reaches(kernel, &sweep, &[z])?
        {
            clear += 1;
        }
        if clear > deepest.map_or(0, |(n, _)| n) {
            deepest = Some((clear, by));
        }
    }
    if let Some((clear, by)) = deepest
        && let Some(&last) = clear.checked_sub(1).and_then(|i| levels.get(i))
    {
        // Before it stops over what stands there: the way across that is clear at every depth.
        if clear < levels.len()
            && let Some(made) = face_beside(kernel, (area, metal), cutter, &lifted, [ends, short], feeds, &keep, &levels, shortened.clone())?
            && !made.1.iter().any(|f| matches!(f.kind, FindingKind::FixtureBlocked { .. }))
        {
            return Ok(made);
        }
        let sweep = sweep_of(by)?;
        let mut found = Vec::new();
        if let Some(&z) = levels.get(clear) {
            if let Some(fixture) = touching.blocking(kernel, &sweep, z)? {
                found.push(Finding { at: [x0, y0, z], kind: FindingKind::FixtureBlocked { fixture, length: 0.0 } });
            }
            let why = "Faced to {} only, over what stands in the way: the last {} is left on the whole face".to_string();
            let lengths = vec![last, (last - levels.last().copied().unwrap_or(last)).max(0.0)];
            found.push(Finding { at: [x0, y0, z], kind: FindingKind::LeftUncut { why, lengths } });
        }
        found.extend(close_over(kernel, &keep, &sweep, last)?);
        found.extend((by != ends).then_some(shortened));
        let (moves, more) = rows(levels.get(..clear).unwrap_or(&levels), by)?;
        found.extend(more);
        return Ok((moves, found));
    }
    if tool.kind == solidcraft_cam_model::ToolKind::FaceMill
        && let Some(made) = face_beside(kernel, (area, metal), cutter, &lifted, [ends, short], feeds, &keep, &levels, shortened)?
    {
        return Ok(made);
    }
    let floor = offset::offset_regions_until(kernel, &centres, cutter.radius + passes.radial_stock_to_leave, stop)?;
    let (moves, mut findings) = rest::pocket_levels(kernel, &floor, cutter, &lifted, feeds, None, Some(&mut keep), stop)?;
    findings.push(Finding {
        at: [x0, y0, passes.top],
        kind: FindingKind::note(
            "Faced in rings round what stands in the way instead of rows: a fixture or another part body is where the rows would run",
            &[],
        ),
    });
    if finish > 0.0 {
        let text = "The finish depth of {} was not used: the rings go down in even depths";
        findings.push(Finding { at: [x0, y0, passes.top], kind: FindingKind::note(text, &[finish]) });
    }
    // The rings start inside the stock, so each level goes in by a ramp, helix or plunge: a face
    // mill that can't do that needs a pocketing tool here (Bench Ben, #209).
    if let Some(m) = moves.iter().find(|m| !(m.kind.is_marker() || m.kind == MoveKind::Rapid)) {
        findings.push(Finding { at: m.to, kind: FindingKind::note(DOWN_ON_STOCK[3], &[]) });
    }
    Ok((moves, findings))
}

/// A face mill's rows between what stands beside the face, a vise's jaws higher than the stock:
/// straight passes that start and end off the stock, along X or along Y, whichever leaves less, and
/// in red what stands where the others would run. Rings go in by a plunge there, which a face mill
/// can't do (2026-12-26). They start from the side nothing stands at, with one stepover of cut, and
/// run over what is lower than the face with how close said. `areas` are the face's and the stock's,
/// `shortened` what is said of the second of `ends`. `None` where no such pass gets by: a clamp in
/// the middle, or something at both ends of every way across.
#[allow(clippy::too_many_arguments)]
fn face_beside<K: Regions>(
    kernel: &K,
    (area, metal): (face::Rect, Option<face::Rect>),
    cutter: Cutter,
    passes: &Passes,
    ends: [FaceEnds; 2],
    feeds: &Feeds,
    keep: &fixtures::KeepOut<'_>,
    levels: &[f64],
    shortened: Finding,
) -> Result<Option<(Vec<Move>, Vec<Finding>)>, ToolpathError> {
    /// One way across: its rows' first and last centre, in the order they are cut.
    struct Way<'n> {
        /// What is left beside the rows (mm²).
        left: f64,
        /// Something stands where the first row would take only a stepover.
        full: bool,
        across: bool,
        by: FaceEnds,
        rows: [f64; 2],
        /// Who stands beside it, how wide a strip it leaves, and the stock's edge there.
        beside: Vec<(&'n str, f64, f64)>,
    }
    // The keep-outs a hair off, so a row on the edge of one is clear of it, opened to a region too.
    const OFF: f64 = 2.0 * SWEPT_OPENING;
    let r = cutter.radius;
    let touching = keep.over_by(fixtures::LESS_STEP.min(keep.kept_over()));
    let mut standing: Vec<(String, [[f64; 2]; 2])> = Vec::new();
    for &z in levels {
        for (name, k) in touching.together_at(kernel, z)? {
            for region in &k {
                let ([x0, y0], [x1, y1]) = face::regions_bounds(std::slice::from_ref(region))?;
                standing.push((name.clone(), [[x0 - OFF, y0 - OFF], [x1 + OFF, y1 + OFF]]));
            }
        }
    }
    // A quarter turn, and back: rows along Y are rows along X of the area turned.
    let turn = |[x, y]: [f64; 2]| [y, -x];
    let back = |[x, y, z]: [f64; 3]| [-y, x, z];
    let turned = |[a, b]: [[f64; 2]; 2]| {
        let (a, b) = (turn(a), turn(b));
        [[a[0].min(b[0]), a[1].min(b[1])], [a[0].max(b[0]), a[1].max(b[1])]]
    };
    let mut best: Option<Way<'_>> = None;
    for across in [false, true] {
        let of = |r: [[f64; 2]; 2]| if across { turned(r) } else { r };
        let [low, high] = of([area.0, area.1]);
        let up = face::first_and_last((low, high), cutter, passes.stepover)?;
        let one = up[1] - up[0] <= geom2::TOL;
        // The same rows from the other side: the first takes one stepover of the far edge.
        let down = up.map(|y| low[1] + high[1] - y);
        for [first, last] in [up, down] {
            let whole = [first.min(last), first.max(last)];
            'ends: for by in ends {
                let ([x0, _], [x1, _]) = face::swept((low, high), cutter, passes.stepover, by)?;
                let mut rows = if one { [f64::NEG_INFINITY, f64::INFINITY] } else { whole };
                let mut beside = Vec::new();
                for (name, stands) in &standing {
                    let [a, b] = of(*stands);
                    let passed = b[1] <= whole[0] || a[1] >= whole[1].max(whole[0] + SWEPT_OPENING);
                    if b[0] <= x0 || a[0] >= x1 || (passed && !one) {
                        continue;
                    }
                    // In the middle, with stock to cut on both sides of it, rows go by on neither.
                    let middle = if one { [low[1] - r, high[1] + r] } else { whole };
                    if a[1] > middle[0] && b[1] < middle[1] {
                        continue 'ends;
                    }
                    // It takes the rows at the edge it stands at.
                    if a[1] + b[1] < low[1] + high[1] {
                        rows[0] = rows[0].max(b[1]);
                        beside.push((name.as_str(), b[1] - r - low[1], low[1]));
                    } else {
                        rows[1] = rows[1].min(a[1]);
                        beside.push((name.as_str(), high[1] - a[1] - r, high[1]));
                    }
                }
                if rows[1] < rows[0] {
                    continue;
                }
                // One row alone moves over to the side with room, as long as it cuts there.
                if one {
                    rows = [up[0].max(rows[0]).min(rows[1]); 2];
                    if rows[0] - r >= high[1] || rows[0] + r <= low[1] {
                        continue;
                    }
                } else if rows[0] > whole[0] && rows[0] + r > high[1] + geom2::TOL {
                    // The row beside what stands there takes all there is to the far edge.
                    rows[1] = rows[0];
                } else if rows[1] < whole[1] && rows[1] - r < low[1] - geom2::TOL {
                    rows[0] = rows[1];
                }
                let left = ((rows[0] - r - low[1]).max(0.0) + (high[1] - rows[1] - r).max(0.0)) * (high[0] - low[0]);
                let full = rows[1] > rows[0] && if first < last { rows[0] > whole[0] } else { rows[1] < whole[1] };
                let better = |b: &Way<'_>| left < b.left - geom2::TOL || (left < b.left + geom2::TOL && b.full && !full);
                if best.as_ref().is_none_or(better) {
                    let rows = if first < last { rows } else { [rows[1], rows[0]] };
                    best = Some(Way { left, full, across, by, rows, beside });
                }
            }
        }
    }
    let Some(Way { full, across, by, rows, beside, .. }) = best else { return Ok(None) };
    let of = |r: [[f64; 2]; 2]| if across { turned(r) } else { r };
    let to = |p: [f64; 3]| if across { back(p) } else { p };
    let [low, high] = of([area.0, area.1]);
    let around = metal.map(|m| of([m.0, m.1])).map(|[low, high]| (low, high));
    let mut moves = face::face_between((low, high), around, rows, cutter, passes, levels, by, feeds)?;
    for m in &mut moves {
        m.to = to(m.to);
        if let MoveKind::Arc { center, normal, .. } = &mut m.kind {
            (*center, *normal) = (to(*center), to(*normal));
        }
    }
    let z = levels.last().copied().unwrap_or(passes.bottom);
    let mut findings: Vec<Finding> = Vec::new();
    let mut widest = 0.0_f64;
    for (name, wide, y) in beside.into_iter().filter(|b| b.1 > geom2::TOL) {
        widest = widest.max(wide);
        let at = to([0.5 * (low[0] + high[0]), y, z]);
        let kind = FindingKind::FixtureBlocked { fixture: name.to_string(), length: 0.0 };
        if !findings.iter().any(|f| f.kind == kind && f.at == at) {
            findings.push(Finding { at, kind });
        }
    }
    let start = to([low[0], rows[0], passes.top]);
    if widest > 0.0 {
        let text = "Faced in straight passes between what stands beside the face: up to {} of the stock is left along it";
        let kind = FindingKind::LeftUncut { why: text.to_string(), lengths: vec![widest] };
        findings.push(Finding { at: findings.first().map_or(start, |f| f.at), kind });
    }
    let wide = high[1].min(rows[0] + r) - low[1].max(rows[0] - r);
    if full && wide > passes.stepover + geom2::TOL {
        let text = "The first pass cuts {} wide, more than the stepover: something stands where it would start with less";
        findings.push(Finding { at: start, kind: FindingKind::note(text, &[wide]) });
    }
    // What the rows run over, lower than the face.
    let ([x0, _], [x1, _]) = face::swept((low, high), cutter, passes.stepover, by)?;
    let (y0, y1) = (rows[0].min(rows[1]) - SWEPT_OPENING, rows[0].max(rows[1]) + SWEPT_OPENING);
    let ([ax, ay, _], [bx, by_, _]) = (to([x0, y0, z]), to([x1, y1, z]));
    let sweep = [rect_region(([ax.min(bx), ay.min(by_)], [ax.max(bx), ay.max(by_)]))];
    findings.extend(close_over(kernel, keep, &sweep, z)?);
    if by != ends[0] {
        findings.push(shortened);
    }
    findings.extend(over_stock((low, high), around.unwrap_or((low, high)), cutter, passes, by).map(|f| Finding { at: to(f.at), ..f }));
    Ok(Some((moves, findings)))
}

/// How close the tip runs over what is lower than it under tool centres `sweep` at height `z`, when
/// that is less than the distance kept off fixtures (George's card, 2026-12-26).
fn close_over<K: Regions>(kernel: &K, keep: &fixtures::KeepOut<'_>, sweep: &[Region2], z: f64) -> Result<Option<Finding>, ToolpathError> {
    use solidcraft_math::prelude::*;
    let Some((name, gap)) = keep.runs_over(kernel, sweep, z)? else { return Ok(None) };
    let ([x0, y0], [x1, y1]) = face::regions_bounds(sweep)?;
    let (middle, reach) = (Vec2::new(0.5 * (x0 + x1), 0.5 * (y0 + y1)), 0.5 * (x1 - x0).det_hypot(y1 - y0));
    let name = keep.piece(name, middle, reach, z - keep.kept_over()).replace(['{', '}'], "");
    let text = format!("The tool runs {{}} over {name}, closer than the {{}} kept off fixtures, and does not touch it");
    Ok(Some(Finding { at: [x0, y0, z], kind: FindingKind::note(text, &[gap, keep.kept_over()]) }))
}

/// What [`opened_ends`] gives a 2D contour inside: the area it may sweep, a point out on a
/// run-out to come in at (when any side was carried out), and notes on sides left closed.
struct OpenedEnds {
    regions: Vec<Region2>,
    entry: Option<Vec2>,
    notes: Vec<Finding>,
}

/// The areas a pocket or adaptive clears for its picks ([`floors_run_off`]).
struct FloorsRunOff {
    regions: Vec<Region2>,
    ran_off: bool,
    /// The stock's outline, when its size is known.
    outline: Option<face::Rect>,
    note: Option<Finding>,
}

/// The picked floors, the open ones run off their open sides ([`open_floor::run_off`]) far
/// enough for the tool to leave the stock where the floor runs out to the part's edge. `beside`:
/// the tool, when it comes down in the air there.
fn floors_run_off<K: Regions>(
    kernel: &K,
    geometry: &Geometry,
    setup: &Setup,
    work_plane: Option<&face::WorkPlane>,
    cutter: Cutter,
    passes: &Passes,
    beside: Option<&Tool>,
) -> Result<FloorsRunOff, ToolpathError> {
    let outline = face::stock_outline(&setup.stock, work_plane).ok();
    let as_picked = |note| FloorsRunOff { regions: geometry.regions.clone(), ran_off: false, outline, note };
    if !geometry.floors.iter().any(|f| f.run_off()) {
        return Ok(as_picked(None));
    }
    // What stands over the depth being cut (the tool's column passes through every height above
    // it), and the whole part for how far the stock stands past it.
    let part = |above: f64| -> Vec<Region2> {
        let kept = geometry.obstacles.iter().filter(|o| o.kind == probe::ObstacleKind::Part && o.top > above + fixtures::PART_TOUCH);
        kept.flat_map(|o| o.regions.iter().cloned()).collect()
    };
    let standing = part(passes.bottom);
    let whole = part(f64::NEG_INFINITY);
    let leave = passes.radial_stock_to_leave.max(0.0);
    let mut out = 2.0 * cutter.radius + leave + face::RUN_OUT;
    if let (Some(tool), Some(_)) = (beside, outline) {
        let column = fixtures::Column::of(tool);
        let stock = rest::Beside { outline: &[], top: face::stock_top(&setup.stock, work_plane)?, column };
        out = out.max(cutter.radius + stock.reach(passes.bottom) + leave + face::RUN_OUT);
    }
    let run_off = |regions: &[Region2], standing: &[Region2], whole: &[Region2], outline: Option<face::Rect>| {
        let past = outline.map_or(0.0, |o| open_floor::stock_past(o, whole));
        let within = match outline {
            // Clearly past where the strips end: the kernel can't tell two edges a hair apart.
            Some(o) => Some(offset::offset_regions(kernel, &[rect_region(o)], out + open_floor::CLEARLY)?),
            None => None,
        };
        let off = open_floor::RunOff {
            standing,
            whole,
            within: within.as_deref(),
            over_part: out,
            past_part: past + out,
            stock: outline,
            radius: cutter.radius,
        };
        open_floor::run_off(kernel, regions, &geometry.floors, &off)
    };
    // The faces, sections and box of a part from another CAD have their corners a hair off each
    // other, and the kernel refuses edges that lie nearly on one line: tried again lined up.
    let made = run_off(&geometry.regions, &standing, &whole, outline).or_else(|e| {
        let ([regions, standing, whole], outline) = open_floor::lined_up([&geometry.regions, &standing, &whole], outline);
        run_off(&regions, &standing, &whole, outline).map_err(|_| e)
    });
    match made {
        Ok((regions, ran_off)) => Ok(FloorsRunOff { regions, ran_off, outline, note: None }),
        // Cut as picked, and said: a toolpath, never a refusal.
        Err(e) => Ok(as_picked(Some(cut_as_walls(geometry, passes.bottom, &e)))),
    }
}

/// `regions` with each of their outer loops' `open` sides carried straight out, square to the
/// side, past the `stock` rectangle (when known) by `reach`: the area a 2D contour inside may
/// sweep where the floor runs out to the part's open edge. Only straight sides are carried out.
///
/// A side is carried out only when its whole strip is clear of the part (Verify Vera on #541):
/// the strip, kept a hair inside its own long edges (they carry on the walls' lines), meets
/// none of `part`'s regions (the part's sections, as stacked prisms, at every height from the
/// floor `floor` to the top). Else the side stays closed, with a note.
fn opened_ends<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    open: &[Seg2],
    stock: Option<face::Rect>,
    reach: f64,
    part: &[&probe::Obstacle],
    floor: f64,
) -> Result<OpenedEnds, ToolpathError> {
    use solidcraft_math::prelude::*;
    // Each strip starts this far inside the side, so the union never meets edge to edge.
    const OVERLAP: f64 = 0.01;
    // The part check keeps this far inside the strip's long edges and off the side itself.
    const HAIR: f64 = 1e-5;
    let polygon = |mut pts: Vec<Vec2>| {
        let mut lp = Loop2::polygon(&pts);
        if lp.signed_area() < 0.0 {
            pts.reverse();
            lp = Loop2::polygon(&pts);
        }
        Region2 { outer: lp, holes: Vec::new() }
    };
    let mut out = OpenedEnds { regions: Vec::new(), entry: None, notes: Vec::new() };
    if stock.is_none() {
        let at = open.first().map(|s| s.start()).unwrap_or_default();
        out.notes.push(Finding {
            at: [at.x, at.y, floor],
            kind: FindingKind::note(
                "The stock's size is not known here, so the contour's open ends run out only {} past the part: check they clear the stock",
                &[reach],
            ),
        });
    }
    for r in regions {
        let turn = if r.outer.signed_area() >= 0.0 { 1.0 } else { -1.0 };
        let mut strips = Vec::new();
        for s in r.outer.segs.iter().filter(|s| open.contains(s)) {
            let Seg2::Line { a, b } = *s else { continue };
            let Some(t) = (b - a).normalized() else { continue };
            // Outward: on the right of a counter-clockwise loop.
            let n = Vec2::new(t.y, -t.x) * turn;
            let beyond = stock
                .map(|([x0, y0], [x1, y1])| {
                    [Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)].iter().map(|c| (*c - a).dot(n)).fold(0.0, f64::max)
                })
                .unwrap_or(0.0);
            let far = n * (beyond + reach);
            let (ia, ib) = (a + t * HAIR, b - t * HAIR);
            let probe = polygon(vec![ia + n * HAIR, ia + far, ib + far, ib + n * HAIR]);
            // One region at a time, as a prism's may overlap one another, which the kernel refuses; one
            // it can't read counts as in the way, the safe side.
            let blocked = part.iter().flat_map(|o| &o.regions).any(|r| {
                kernel
                    .region_boolean(
                        std::slice::from_ref(&probe),
                        std::slice::from_ref(r),
                        solidcraft_kernel_api::BoolOp::Intersect,
                        offset::BOOLEAN_TOLERANCE,
                    )
                    .map_or(true, |met| !met.is_empty())
            });
            let mid = a + (b - a) * 0.5;
            if blocked {
                out.notes.push(Finding {
                    at: [mid.x, mid.y, floor],
                    kind: FindingKind::note(
                        "The part stands past this open end of the contour, so it is cut as a wall instead of run out past the stock",
                        &[],
                    ),
                });
                continue;
            }
            out.entry.get_or_insert(mid + far);
            let back = n * OVERLAP;
            strips.push(polygon(vec![a - back, a + far, b + far, b - back]));
        }
        if strips.is_empty() {
            out.regions.push(r.clone());
            continue;
        }
        let joined = kernel
            .region_boolean(std::slice::from_ref(r), &strips, solidcraft_kernel_api::BoolOp::Union, offset::BOOLEAN_TOLERANCE)
            .map_err(ToolpathError::kernel)?;
        out.regions.extend(joined);
    }
    Ok(out)
}

/// A rectangle (low and high corners) as a region.
fn rect_region(([x0, y0], [x1, y1]): face::Rect) -> Region2 {
    let (a, b, c, d) = (Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1));
    Region2 {
        outer: Loop2 { segs: vec![Seg2::Line { a, b }, Seg2::Line { a: b, b: c }, Seg2::Line { a: c, b: d }, Seg2::Line { a: d, b: a }] },
        holes: vec![],
    }
}

/// How far a face's swept rows are opened each way to make a region of a single row (mm): a
/// sliver much thinner is refused by the kernel.
const SWEPT_OPENING: f64 = 0.01;

/// A strategy named in a finding's words.
fn strategy_words(s: &Strategy) -> &'static str {
    match s {
        Strategy::Face { .. } => "face",
        Strategy::Contour2d { .. } => "2D contour",
        Strategy::Slot { .. } => "slot",
        Strategy::Pocket2d { .. } => "pocket",
        Strategy::Adaptive2d { .. } => "2D adaptive",
        Strategy::Drill { .. } => "drill",
        Strategy::Chamfer2d { .. } => "2D chamfer",
        Strategy::ThreadMill { .. } => "thread mill",
        Strategy::Engrave(_) => "engrave",
        Strategy::Bore { .. } => "bore",
        Strategy::Trace { .. } => "trace",
        Strategy::Probe(_) => "probe",
        Strategy::Scribe { .. } => "scribe",
        _ => "3D",
    }
}

/// The radial width the operation's tool preset names (its stepover, mm), the limit a bore ring
/// is held to; `None` without a preset or a stepover in it.
fn preset_stepover(op: &Operation, tool: &Tool) -> Option<f64> {
    op.preset.and_then(|i| tool.presets.get(i)).and_then(|p| p.stepover).filter(|v| v.is_finite() && *v > 0.0)
}

/// What a 2D chamfer cuts at one height.
struct ChamferLevel {
    top: f64,
    /// How wide the chamfer modelled there is across the top (mm); 0 for a sharp edge.
    modelled: f64,
    regions: Vec<Region2>,
    openings: Vec<Region2>,
    /// Edges picked on their own.
    chains: Vec<open_chain::OpenChain>,
}

/// A 2D chamfer's picks grouped by height and modelled chamfer, highest first, each loop at its
/// `region_tops`/`opening_tops` entry or else at `top`, with its
/// `region_chamfers`/`opening_chamfers` entry or else 0, and each open chain at its
/// `chain_levels` entry. Heights (and
/// modelled widths) closer than [`LEVEL_TOL`] are one level. Always at least one level (empty
/// lists at `top` when nothing was picked), so the strategy reports as before.
fn chamfer_levels(g: &Geometry, top: f64) -> Vec<ChamferLevel> {
    fn at(levels: &mut Vec<ChamferLevel>, z: f64, modelled: f64) -> &mut ChamferLevel {
        let i = levels.iter().position(|l| (l.top - z).abs() <= LEVEL_TOL && (l.modelled - modelled).abs() <= LEVEL_TOL).unwrap_or(levels.len());
        if i == levels.len() {
            levels.push(ChamferLevel { top: z, modelled, regions: Vec::new(), openings: Vec::new(), chains: Vec::new() });
        }
        &mut levels[i]
    }
    let read = |z: Option<f64>, modelled: Option<f64>| {
        (z.filter(|z| z.is_finite()).unwrap_or(top), modelled.filter(|m| m.is_finite()).unwrap_or(0.0).max(0.0))
    };
    let mut levels: Vec<ChamferLevel> = Vec::new();
    for (i, r) in g.regions.iter().enumerate() {
        let (z, modelled) = read(g.region_tops.get(i).copied(), g.region_chamfers.get(i).copied());
        at(&mut levels, z, modelled).regions.push(r.clone());
    }
    for (i, r) in g.openings.iter().enumerate() {
        let (z, modelled) = read(g.opening_tops.get(i).copied(), g.opening_chamfers.get(i).copied());
        at(&mut levels, z, modelled).openings.push(r.clone());
    }
    for (i, c) in g.open_chains.iter().enumerate() {
        let level = g.chain_levels.get(i);
        let (z, modelled) = read(level.map(|l| l.0), level.map(|l| l.1));
        at(&mut levels, z, modelled).chains.push(c.clone());
    }
    if levels.is_empty() {
        at(&mut levels, top, 0.0);
    }
    levels.sort_by(|a, b| b.top.total_cmp(&a.top).then(a.modelled.total_cmp(&b.modelled)));
    levels
}

/// Two chamfer picks closer in height than this (mm) are cut as one level.
const LEVEL_TOL: f64 = 1e-6;

/// Said when a contour's roughing passes can't be held against the stock's outline.
pub const STOCK_PAST_UNCHECKED_NOTE: &str = "Stock past the roughing passes was not checked: look for any left standing outside them";

/// The note on a 2D adaptive whose optimal load is more than its passes take
/// ([`adaptive::most_load`]): its lengths are the load asked for and the load it was cut at.
pub const LOAD_OVER_MOST_NOTE: &str = "The optimal load {} is more than this tool can take without leaving stock standing: cut at {}";

/// The Z levels of a multi-depth cut, top down, evenly spaced and none deeper than `stepdown`
/// apart, ending at `bottom + axial_stock_to_leave`; a `stepdown` of 0 is one level at full depth.
/// Errors for a hostile or impossible set.
pub fn depth_levels(passes: &Passes) -> Result<Vec<f64>, ToolpathError> {
    check_passes(passes)?;
    let last = passes.bottom + passes.axial_stock_to_leave;
    let span = passes.top - last;
    if span < -solidcraft_math::EPS {
        return Err(ToolpathError::Parameter { name: "bottom height (above the top)", value: passes.bottom });
    }
    if span <= solidcraft_math::EPS || passes.stepdown == 0.0 {
        return Ok(vec![last]);
    }
    let n = (span / passes.stepdown - 1e-9).ceil().max(1.0);
    if n > MAX_LEVELS as f64 {
        return Err(ToolpathError::TooManyPasses);
    }
    let n = n as usize;
    Ok((1..=n).map(|i| if i == n { last } else { passes.top - span * i as f64 / n as f64 }).collect())
}

/// How far past the flutes (mm) a pass may go and still count as within them: 1.000 of depth on
/// 1.000 of flute is one pass, whatever the last digits of either say.
pub const FLUTE_SLACK: f64 = 0.01;

/// The deepest one pass of `tool` goes, mm: its flutes. `None` where the tool has no flute length on record.
fn flutes_of(tool: &Tool) -> Option<f64> {
    Some(tool.flute_length).filter(|f| f.is_finite() && *f > 0.0)
}

/// The deepest one of the passes that take `deep` (mm) goes with `flutes` (mm) and a corner radius
/// of `corner`. Where one pass does it, the flutes; where it takes more, less the corner, so each
/// cuts away the foot the corner of the one above left on the wall: at the full flutes it stayed on
/// the finished wall as a rib at every depth. Never under half the flutes.
fn one_pass(deep: f64, flutes: f64, corner: f64) -> f64 {
    if deep <= flutes + FLUTE_SLACK { flutes } else { (flutes - corner.max(0.0)).max(0.5 * flutes) }
}

/// How many even passes, and how deep each (mm), take `deep` (mm) with none past the flutes of
/// `tool`, nor leaving its corner's foot on the wall. `None` where the depth or the flutes are not
/// a length above zero.
pub fn flute_passes(deep: f64, tool: &Tool) -> Option<(usize, f64)> {
    let flutes = flutes_of(tool)?;
    let n = (deep / (one_pass(deep, flutes, tool.round_end()) + FLUTE_SLACK) - 1e-9).ceil().max(1.0);
    (deep > 0.0 && n.is_finite() && n <= MAX_LEVELS as f64).then(|| (n as usize, deep / n))
}

/// The Z levels of a cut nobody typed a stepdown for: one at full depth where the `flutes` (mm)
/// reach, else as few even ones as stay within them (George, 2026-12-23) and leave no rib of a
/// `corner` radius ([`flute_passes`]).
pub(crate) fn flute_levels(passes: &Passes, flutes: Option<f64>, corner: f64) -> Result<Vec<f64>, ToolpathError> {
    let deep = passes.top - passes.bottom - passes.axial_stock_to_leave;
    depth_levels(&Passes { stepdown: flutes.map_or(0.0, |f| one_pass(deep, f, corner) + FLUTE_SLACK), ..passes.clone() })
}

/// The deepest (mm) one of the passes at `levels`, the first from `top`.
fn deepest_pass(top: f64, levels: &[f64]) -> f64 {
    let above = std::iter::once(top).chain(levels.iter().copied());
    above.zip(levels).map(|(a, z)| a - z).fold(0.0, f64::max)
}

/// What the flutes say about the passes of a cut, at `at`: red where a pass is deeper than they are,
/// and a note where the tool has no flute length to check against. For a contour also how a finish
/// goes in more depths than one, and for it and a bore where a shank as wide as the cutter runs beside
/// the wall. `own`: how deep (mm) one pass goes, and the wall the tool runs down beside, for a cut that
/// lays its own passes.
fn flute_findings(strategy: &Strategy, own: Option<(f64, f64)>, tool: &Tool, at: [f64; 3]) -> Result<Vec<Finding>, ToolpathError> {
    let passes = match strategy {
        Strategy::Face { passes, .. }
        | Strategy::Contour2d { passes, .. }
        | Strategy::Slot { passes, .. }
        | Strategy::Pocket2d { passes, .. }
        | Strategy::Adaptive2d { passes, .. } => Some(passes),
        _ => None,
    };
    let (cut, wall) = match (passes, own) {
        (Some(p), _) => {
            let beside = matches!(strategy, Strategy::Contour2d { side: Side::Inside | Side::Outside, .. });
            (deepest_pass(p.top, &depth_levels(p)?), if beside { p.top - p.bottom - p.axial_stock_to_leave } else { 0.0 })
        }
        (None, Some(own)) => own,
        (None, None) => return Ok(Vec::new()),
    };
    let found = |kind| Finding { at, kind };
    let Some(flutes) = flutes_of(tool) else {
        return Ok(vec![found(FindingKind::note("No flute length on this tool, so the depth of the passes is not checked", &[]))]);
    };
    if cut > flutes + FLUTE_SLACK + 1e-6 {
        return Ok(vec![found(FindingKind::DeeperThanFlutes { cut, flutes })]);
    }
    let mut out = Vec::new();
    if let Strategy::Contour2d { finish_passes: 1.., passes, .. } = strategy {
        let finish = flute_levels(passes, Some(flutes), tool.round_end())?;
        if finish.len() > 1 {
            let text = format!("The finish goes round in {} depths of {{}}: the tool has {{}} of flute", finish.len());
            out.push(found(FindingKind::note(&text, &[deepest_pass(passes.top, &finish), flutes])));
        }
    }
    let rubs = rubbing(tool, wall);
    if rubs > FLUTE_SLACK {
        let text = "The shank is as wide as the cutter or wider, and runs beside {} of the wall above the flutes: it can rub there";
        out.push(found(FindingKind::note(text, &[rubs])));
    }
    Ok(out)
}

/// How much of a wall `deep` (mm) the tool's body above its flutes runs beside at the full
/// depth, being as wide as the cutter or wider: 0 where a neck or a thinner shank clears it.
fn rubbing(tool: &Tool, deep: f64) -> f64 {
    let wide = |d: f64| d >= tool.diameter - FLUTE_SLACK;
    let mut from = tool.flute_length;
    let mut rubs = 0.0;
    let mut body = |to: f64, d: f64| {
        let to = to.min(deep);
        if to > from {
            if wide(d) {
                rubs += to - from;
            }
            from = to;
        }
    };
    if let Some(neck) = tool.neck_diameter {
        body(tool.shoulder_length, neck);
    }
    let mut z = tool.shoulder_length.max(tool.flute_length);
    for s in &tool.shaft {
        z += s.height;
        body(z, s.lower_diameter.max(s.upper_diameter));
    }
    body(deep, tool.shaft_diameter);
    rubs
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
    // A stepdown of 0 is one pass at full depth (George, 2026-12-07), not an error.
    if !(p.stepdown.is_finite() && p.stepdown >= 0.0) {
        return Err(ToolpathError::Parameter { name: "stepdown", value: p.stepdown });
    }
    if p.lead_radius < 0.0 {
        return Err(ToolpathError::Parameter { name: "lead radius", value: p.lead_radius });
    }
    if !(p.overlap.is_finite() && p.overlap >= 0.0) {
        return Err(ToolpathError::Parameter { name: "overlap", value: p.overlap });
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
