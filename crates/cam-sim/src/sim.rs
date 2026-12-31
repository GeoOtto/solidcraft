//! Running a toolpath: stock removal with stock collisions ([`simulate`]), and the tool against the
//! part and the fixtures ([`check_part`]).

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use solidcraft_cam_model::{Move, MoveKind, MoveRole, Tool, Toolpath};
use solidcraft_math::{Vec3, Vec3Geom};

use crate::SimError;
use crate::cutter::{Cutter, Piece, ToolPart};
use crate::doubt;
use crate::head::Head;
use crate::motion::{MoveLeftOut, Pose, Span, span_samples, spans_through};
use crate::obstacle::Obstacle;
use crate::plunge::Plunge;
use crate::stock::{Beside, DexelStock, First, Strip};
use crate::work;

/// What went wrong at a move.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventKind {
    /// A rapid move through material (any part of the tool).
    RapidIntoStock { part: ToolPart },
    /// The shank or holder in material on a feed move.
    StockCollision { part: ToolPart },
    /// The flutes inside the part (grown by the stock to leave) on a feed move.
    Gouge,
    /// The shank or holder in the part, or any part of the tool in it on a rapid.
    PartCollision { part: ToolPart },
    /// Any part of the tool in a fixture.
    FixtureCollision { part: ToolPart },
    /// A machine axis past its travel, at the joint value given (mm or radians).
    OutOfTravel { axis: char, value: f64 },
    /// No joint values reach the pose.
    Unreachable,
}

impl EventKind {
    /// A key that is the same for every event of one kind and part.
    fn key(&self) -> (u8, u8) {
        let part = |p: ToolPart| p as u8;
        match *self {
            EventKind::RapidIntoStock { part: p } => (0, part(p)),
            EventKind::StockCollision { part: p } => (1, part(p)),
            EventKind::Gouge => (2, 0),
            EventKind::PartCollision { part: p } => (3, part(p)),
            EventKind::FixtureCollision { part: p } => (4, part(p)),
            EventKind::OutOfTravel { axis, .. } => (5, axis as u8),
            EventKind::Unreachable => (6, 0),
        }
    }
}

/// One finding: the move (index into the toolpath's moves), what, how deep (mm; the deepest pose
/// of that move) and the tool tip at the first pose that showed it.
///
/// For the part and fixtures, the depth is how far the tool's surface is inside the solid, the
/// only thing a check of the surface sees: when the tool cuts right through a feature thinner
/// than itself (a rib, a wall), that is at most half the feature's thickness, not how far the
/// tool went in ([`SimEvent::went_in`] is where that is known).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SimEvent {
    pub move_index: usize,
    pub kind: EventKind,
    pub depth: f64,
    pub at: [f64; 3],
    /// Only for a stock event of a [`crate::StockModel::Conservative`] run: at every pose of the
    /// move that showed it, the flutes and shank shrunk by that run's erosion (see
    /// [`crate::Cutter::shrunk`]) were clear of the stock. That copy keeps a skin up to the erosion
    /// thick along every cut, which the full tool back in its own sweep touches; so this says
    /// the overlap is no deeper into real material than the erosion plus half the
    /// [`SimOptions::collision_step`] (the check runs at sampled poses), plus the dexel cell's
    /// error. Run with a collision step no larger than the cell for "the erosion plus a cell". It
    /// is NOT proof of clearance. The holder is never shrunk: it is wider than the cut, so it never sits
    /// in the skin of a sweep the tool made itself, and a holder event is never within it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub within_erosion: bool,
    /// Only with `within_erosion`: at every pose of the move, every column the part met lies
    /// within the erosion and a cell of a column that a cut had lowered by then, since the setup's
    /// stock was made. So what it met is the skin a cut left, never stock no cut has touched (the
    /// setup's own stock, or one carried from another setup): a hit less than the erosion into
    /// uncut stock is within the erosion too, and stays a problem (Verify Vera, 2026-12-19).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_cut_skin: bool,
    /// Only with `within_erosion`, in a setup whose stock comes from another: as `in_cut_skin`,
    /// but of a column any cut has lowered since the first of those setups' own stock was made,
    /// where that stock was certainly material. True only of the toolpaths this run was given:
    /// whoever reads it must know that they are all of them, and up to date (Verify Vera,
    /// 2026-12-24).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_earlier_cut_skin: bool,
    /// Of the flutes in the part or a fixture on a move down the tool's axis: `depth` is how far
    /// the tool's center went into it along that move (with the stock to leave), not only how far
    /// it is from the nearest face.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub went_in: bool,
    /// Of a part of the tool that came up into stock on a rapid lift straight out of its cut, and
    /// of the shank or holder in stock on any move: how far in from that part's side the stock
    /// reaches, at the move's deepest place. There `depth` is how much of the stock's height the
    /// part goes through, which says nothing of how far it is into it: a ball wider than its neck
    /// by a hair goes up past the whole height of what the neck stood beside. `None` where it isn't
    /// known, where the stock reaches the tool's center, and where it is no less than `depth`: a
    /// holder set down on a wall's top is in by the height, however far the wall reaches under it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aside: Option<Aside>,
}

/// See [`SimEvent::aside`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Aside {
    /// How far in, mm.
    pub by: f64,
    /// It is certainly that far or further ([`crate::sure_hits`]). Else it is what the check's own
    /// stock says, with the skin that keeps and to a cell.
    pub at_least: bool,
}

/// Events, one per move and kind, the deepest kept. All of them are held until the run is over
/// ([`Events::listed`]), so which are listed depends on what they are, never on when or on which
/// core they were found.
#[derive(Default)]
struct Events {
    found: BTreeMap<(usize, (u8, u8)), SimEvent>,
}

impl Events {
    fn add(&mut self, pose: &Pose, kind: EventKind, depth: f64) {
        self.add_within(pose, kind, depth, false, Skin::default(), None);
    }
    /// `within`: this pose's overlap is within the erosion (every pose must be for the event).
    fn add_within(&mut self, pose: &Pose, kind: EventKind, depth: f64, within: bool, skin: Skin, aside: Option<Aside>) {
        let at = [pose.tip.x, pose.tip.y, pose.tip.z];
        self.put(SimEvent {
            move_index: pose.move_index,
            kind,
            depth,
            at,
            within_erosion: within,
            in_cut_skin: within && skin.own,
            in_earlier_cut_skin: within && skin.earlier,
            went_in: false,
            aside,
        });
    }
    /// A move and kind already found keeps its first place and the deepest depth.
    fn put(&mut self, e: SimEvent) {
        self.found
            .entry((e.move_index, e.kind.key()))
            .and_modify(|mine| {
                mine.depth = mine.depth.max(e.depth);
                mine.within_erosion &= e.within_erosion;
                mine.in_cut_skin &= e.in_cut_skin;
                mine.in_earlier_cut_skin &= e.in_earlier_cut_skin;
                mine.aside = mine.aside.zip(e.aside).map(|(a, b)| Aside { by: a.by.max(b.by), at_least: a.at_least || b.at_least });
            })
            .or_insert(e);
    }
    /// The deepest found of a kind on a move so far, mm.
    fn deepest(&self, move_index: usize, kind: &EventKind) -> Option<f64> {
        self.found.get(&(move_index, kind.key())).map(|e| e.depth)
    }
    /// Adds what a later run of poses found, as if its poses had been added here one by one.
    fn take(&mut self, later: Events) {
        for e in later.found.into_values() {
            self.put(e);
        }
    }
    /// The events to report, at most `cap`, in move order, and whether any were left out. Past the
    /// cap the worst of each kind stays whatever the others are; then a hit on a rapid (`rapid`
    /// says which moves are) before one at feed, and a gouge or a fixture hit before a shank or
    /// holder rubbing stock; a plain hit before one within the erosion, and one in a cut's skin,
    /// which is no hit, last of all. Among like ones the deepest, then the earliest (Verify Vera,
    /// 2026-12-23: a thousand rubs must never crowd out a rapid through stock).
    ///
    /// So of each kind, plain and light apart, the deepest ([`SimEvent::how_deep`]) is always listed.
    fn listed(self, cap: usize, rapid: &dyn Fn(usize) -> bool) -> (Vec<SimEvent>, Unlisted) {
        let mut events: Vec<SimEvent> = self.found.into_values().collect();
        if events.len() <= cap {
            return (events, Unlisted::default());
        }
        events.sort_by(|a, b| {
            let light = |e: &SimEvent| {
                let on_rapid = matches!(e.kind, EventKind::RapidIntoStock { .. }) || rapid(e.move_index);
                let rub = matches!(e.kind, EventKind::StockCollision { .. });
                (e.in_cut_skin, !on_rapid, rub, e.within_erosion)
            };
            light(a).cmp(&light(b)).then(b.how_deep().total_cmp(&a.how_deep())).then(a.order().cmp(&b.order()))
        });
        // The first of each kind, plain and light apart, ahead of the rest (a stable sort).
        let mut kinds = std::collections::BTreeSet::new();
        let mut ranked: Vec<(bool, SimEvent)> =
            events.into_iter().map(|e| (!kinds.insert((e.kind.key(), e.within_erosion, e.in_cut_skin, e.in_earlier_cut_skin)), e)).collect();
        ranked.sort_by_key(|(more, _)| *more);
        let rest = ranked.split_off(cap.min(ranked.len()));
        let count = |of: fn(&SimEvent) -> bool| rest.iter().filter(|(_, e)| of(e)).count();
        let unlisted =
            Unlisted { all: rest.len(), in_cut_skin: count(|e| e.in_cut_skin), in_any_cut_skin: count(|e| e.in_cut_skin || e.in_earlier_cut_skin) };
        let mut events: Vec<SimEvent> = ranked.into_iter().map(|(_, e)| e).collect();
        events.sort_by_key(SimEvent::order);
        (events, unlisted)
    }
}

/// How close [`aside`] is read, mm (.0002 in). It is held against the skin the check keeps along a
/// wall to within .001 in, so a reading rounded up by more than that makes a hit of the skin: to a
/// quarter of a cell, a lift beside a wall .0001 in out of line read .005 in over the skin.
const ASIDE_STEP: f64 = 0.005;

/// How far in from its side the stock reaches into a part of the tool, `radius` wide: the most it
/// can be made less all round and still `meets` some, looked for from `from` up, to [`ASIDE_STEP`].
/// `sure`: never more than there is, else never less. Infinite where the stock reaches its center.
fn aside(cell: f64, radius: f64, from: f64, sure: bool, mut meets: impl FnMut(f64) -> bool) -> f64 {
    let fine = ASIDE_STEP.min(cell / 4.0);
    let (mut met, mut clear) = (from, radius - least_radius(cell));
    if !(fine > 0.0 && clear > met) || meets(clear) {
        return f64::INFINITY;
    }
    while clear - met > fine {
        let mid = 0.5 * (met + clear);
        if meets(mid) {
            met = mid;
        } else {
            clear = mid;
        }
    }
    if sure { met } else { clear }
}

/// A part of the tool this wide has a line of the stock in it wherever it stands.
pub(crate) fn least_radius(cell: f64) -> f64 {
    cell * std::f64::consts::FRAC_1_SQRT_2 + 1e-6
}

/// Whether move `m` of `toolpath` is a rapid.
fn on_rapid(toolpath: &Toolpath, m: usize) -> bool {
    toolpath.moves.get(m).is_some_and(|m| matches!(m.kind, MoveKind::Rapid))
}

impl SimEvent {
    /// How far in the tool is: from the side where that is known ([`SimEvent::aside`]), else `depth`.
    #[must_use]
    pub fn how_deep(&self) -> f64 {
        self.aside.map_or(self.depth, |a| a.by)
    }
    /// Where it stands in a report: by move, then by kind.
    fn order(&self) -> (usize, (u8, u8)) {
        (self.move_index, self.kind.key())
    }
}

/// How [`simulate`] samples.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SimOptions {
    /// How far apart poses are checked for collisions with the stock, mm of travel of any point of
    /// the tool.
    pub collision_step: f64,
    /// The largest gap between an arc and its chords, mm.
    pub chord_tol: f64,
    /// Where the tool is before the first move; `None` takes the first move's end.
    pub start: Option<[f64; 3]>,
    /// The most events reported (then the report says it was cut short); the worst are kept.
    pub max_events: usize,
    /// Work out the shortest stick-out that clears too ([`SimReport::stick_out`]), the holder kept
    /// this far off the stock, mm. `None`: not asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortest: Option<f64>,
    /// Only cut, and look for no hit: for a picture of the stock, which is the same either way.
    /// Its report lists what was left out and the volume, and says nothing about hits: an empty
    /// list of events is no answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub only_cut: bool,
}

impl Default for SimOptions {
    fn default() -> Self {
        SimOptions { collision_step: 0.25, chord_tol: 0.005, start: None, max_events: 1000, shortest: None, only_cut: false }
    }
}

/// How many events a report's list leaves out ([`SimReport::events`]), and how many of those only
/// meet the skin the check itself keeps along a cut, which is no hit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unlisted {
    pub all: usize,
    /// Those of [`SimEvent::in_cut_skin`].
    pub in_cut_skin: usize,
    /// Those and the ones of [`SimEvent::in_earlier_cut_skin`].
    pub in_any_cut_skin: usize,
}

impl Unlisted {
    /// Whether every event is listed.
    #[must_use]
    pub fn is_none(&self) -> bool {
        self.all == 0
    }
}

/// What [`simulate`] found.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SimReport {
    /// Material removed, mm³.
    pub removed_volume: f64,
    pub events: Vec<SimEvent>,
    /// Whether more events were found than `max_events`.
    pub truncated: bool,
    /// What `events` leaves out when it is `truncated`.
    #[serde(default, skip_serializing_if = "Unlisted::is_none")]
    pub unlisted: Unlisted,
    /// Moves that could not be followed, in move order: nothing they did was cut or checked, so
    /// each must be shown as a problem, never as clear. The run went on past them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<MoveLeftOut>,
    /// A shank no wider than the flutes brushing the thin skin a Conservative run keeps along
    /// this run's own cuts, on a feed move: not an event (it neither fills `max_events` nor is
    /// red), only counted, one per move and tool part, the deepest kept; in move order. Verify
    /// Vera, 2026-12-10 (Bill's thousand "the shank rubs material" lines, 0.0009 in, on the big plate):
    /// the part is (a) no wider than the cutting radius, (b) within the erosion at every pose of
    /// the move and no deeper than twice it, and (c) the move rides in a cut this run made: at
    /// some pose the part's eroded copy met the stock as it was when the run began, so this run
    /// took that material away. (Where a move enters its own cut, the poses at the cut's edge
    /// cannot tell their skin from an earlier one's, hence "some pose".) A move along a wall
    /// only an earlier run cut never meets that stock, so its hits stay events.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skin_brushes: Vec<SimEvent>,
    /// Feed moves straight down into stock with a tool that has no cutting edge at its middle, one
    /// per move, in move order ([`crate::plunge`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plunges: Vec<Plunge>,
    /// The shortest the tool can stick out of its holder and still clear the stock here, the
    /// spindle too, mm ([`SimOptions::shortest`]). `None` when it wasn't asked for, the tool has no
    /// holder, or nothing up to 20 in clears.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stick_out: Option<f64>,
}

impl SimReport {
    /// The first event (lowest move index) matching `kind`.
    #[must_use]
    pub fn first(&self, kind: impl Fn(&EventKind) -> bool) -> Option<&SimEvent> {
        self.events.iter().find(|e| kind(&e.kind))
    }
}

const PARTS: [ToolPart; 3] = [ToolPart::Flutes, ToolPart::Shank, ToolPart::Holder];
/// Where the machine's spindle stands after [`PARTS`] in a stock check's findings.
const SPINDLE: usize = PARTS.len();

/// Runs `toolpath` with `tool` through `stock`: removes what the flutes cut on feed moves, and
/// reports rapids through material and a shank or holder in material on a feed move.
///
/// # Errors
/// [`SimError`] for a tool or option that cannot be simulated, or past the work caps. A move that
/// cannot be followed is not an error: it is listed in [`SimReport::left_out`] and the run goes on.
pub fn simulate(toolpath: &Toolpath, tool: &Tool, stock: &mut DexelStock, options: &SimOptions) -> Result<SimReport, SimError> {
    simulate_eroded(toolpath, tool, stock, options, Erosion::default())
}

/// How far the flutes are shrunk before they take material out: `across` by a disk square to
/// the axis ([`Cutter::eroded_across`]), `all_round` by a ball ([`Cutter::eroded_flutes`]); with
/// both, by a ball of their sum (which holds the disk and the ball together).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Erosion {
    pub across: f64,
    pub all_round: f64,
}

impl Erosion {
    pub(crate) fn round(d: f64) -> Erosion {
        Erosion { across: 0.0, all_round: d }
    }

    pub(crate) fn total(self) -> f64 {
        self.across.max(0.0) + self.all_round.max(0.0)
    }
}

/// [`simulate`], but the material is taken out by the flutes shrunk by `erode`; the events are
/// still found with the whole tool.
pub(crate) fn simulate_eroded(
    toolpath: &Toolpath,
    tool: &Tool,
    stock: &mut DexelStock,
    options: &SimOptions,
    erode: Erosion,
) -> Result<SimReport, SimError> {
    simulate_eroded_from(toolpath, tool, stock, options, erode, None, &|| false)
}

/// [`simulate_eroded`] with `origin`, the setup's stock before any operation cut it (on the same
/// grid as `stock`): with it a stock event within the erosion is also said to be in a cut's skin
/// when it is ([`SimEvent::in_cut_skin`]); without it (or on another grid) never. Once `cancel`
/// answers true it stops inside the toolpath with [`SimError::Stopped`], `stock` cut part way.
pub(crate) fn simulate_eroded_from(
    toolpath: &Toolpath,
    tool: &Tool,
    stock: &mut DexelStock,
    options: &SimOptions,
    erode: Erosion,
    origin: Option<First<'_>>,
    cancel: &dyn Fn() -> bool,
) -> Result<SimReport, SimError> {
    simulate_asked(toolpath, tool, stock, options, erode, origin, None, None, cancel)
}

/// Which moves [`simulate_asked`] checks, and how far inside the tool a hit must reach.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Asked<'a> {
    /// Only these moves (by index) are checked; every move still cuts.
    pub moves: &'a BTreeSet<usize>,
    /// The whole tool (holder too) is checked this much smaller all round, mm.
    pub inside: f64,
}

/// [`simulate_eroded_from`]; with `asked`, only the moves it names are checked, with the tool
/// drawn in by its `inside` (the cuts are not). With `spindle`
/// ([`Head::over`]), the machine's spindle and head are checked over the tool, on every move.
#[allow(clippy::too_many_arguments)]
pub(crate) fn simulate_asked(
    toolpath: &Toolpath,
    tool: &Tool,
    stock: &mut DexelStock,
    options: &SimOptions,
    erode: Erosion,
    origin: Option<First<'_>>,
    asked: Option<Asked<'_>>,
    spindle: Option<&Head>,
    cancel: &dyn Fn() -> bool,
) -> Result<SimReport, SimError> {
    let cutter = Cutter::from_tool(tool)?;
    let erode_by = erode.total();
    let floor_skin = erode.all_round;
    let shrunk = if erode.all_round > 0.0 {
        Cutter::eroded_flutes(tool, erode_by)?
    } else if erode.across > 0.0 {
        Cutter::eroded_across(tool, erode.across)?
    } else {
        Some(cutter.clone())
    };
    let erode = erode_by;
    let cutter = match asked {
        Some(a) => cutter.shrunk(a.inside, |_| true)?,
        None => cutter,
    };
    // The check under Conservative stock: flutes and shank shrunk by the erosion, holder full.
    let check = if erode > 0.0 { Some(cutter.shrunk(erode, |k| k != ToolPart::Holder)?) } else { None };
    let step = crate::positive("collision_step", options.collision_step)?;
    let (spans, mut left_out) = spans_through(toolpath, options.start, options.chord_tol)?;
    let reach = cutter.length();
    // The poses checked along each span. A move with a span too long to sample is left out whole
    // and listed; the run goes on past it (George's rule: run to the end, mark every problem).
    let spans = sampled(spans, step, reach, &mut left_out);
    let samples: Vec<usize> = spans.iter().map(|(_, n)| *n).collect();
    let spans: Vec<Span> = spans.into_iter().map(|(s, _)| s).collect();
    let spans = &spans[..];
    if options.only_cut {
        let removed_volume = shrunk.as_ref().map_or(Some(0.0), |c| stock.cut_all(c, spans, cancel)).ok_or(SimError::Stopped)?;
        return Ok(SimReport { removed_volume, left_out, ..SimReport::default() });
    }
    // A retract straight up right after a cut climbs out of the column the tool stood in: what it
    // stands in at the start is that pose's envelope, which the cut before it checked. Only the
    // new part is checked, the columns its shoulders and its top sweep from there up (Verify Vera,
    // 2026-12-10: 138 Steep and Shallow and 1,092 Adaptive "rapid into stock" on the big plate were
    // retracts out of their own cut, against the thin layer Conservative stock keeps there).
    let mut climbs: Vec<Option<f64>> = Vec::with_capacity(spans.len());
    for k in 0..spans.len() {
        let after_climb = climbs.last().is_some_and(Option::is_some);
        climbs.push(retract_climb(spans, &toolpath.moves, k, after_climb));
    }
    // The same columns less the erosion, to tell the check's own skin from material, as the tool's
    // own parts are told. A holder's is asked whole, as a holder is, and so is one no longer than
    // the skin at both its ends, of which nothing would be left to meet material. One over a
    // shoulder further down is always less all round, so a short one is not asked whole, up the
    // wall beside it, for nothing.
    let columns = climbs
        .iter()
        .map(|rise| {
            let Some(rise) = rise else { return Ok(None) };
            let less = |(k, (part, stands, c)): (usize, (ToolPart, f64, Cutter))| {
                let inner = match part {
                    _ if erode <= 0.0 => None,
                    ToolPart::Holder => None,
                    _ if k > 0 => c.narrowed(erode),
                    _ => Some(c.shrunk(erode, |_| true)?).filter(|c| c.length() > 0.0),
                };
                Ok((part, stands, c, inner))
            };
            cutter.columns_above(*rise).into_iter().enumerate().map(less).collect::<Result<Vec<_>, SimError>>().map(Some)
        })
        .collect::<Result<Vec<Option<Vec<(ToolPart, f64, Cutter, Option<Cutter>)>>>, SimError>>()?;
    // A span's reach in Y, so a strip of the stock passes over the spans that are nowhere near
    // it: the whole tool is within its largest radius of the tip across a vertical axis, and
    // within its length and that radius of the tip whichever way it leans.
    let wide = cutter.max_radius(|_| true) + 1e-6;
    let reach_y: Vec<(f64, f64)> = spans
        .iter()
        .map(|s| {
            // Straight down, or straight up from below in a setup turned over.
            let upright = (s.axis_from - Vec3::Z).len2() < 1e-18 || (s.axis_from + Vec3::Z).len2() < 1e-18;
            let r = if s.fixed_axis() && upright { wide } else { reach + wide };
            (s.from.y.min(s.to.y) - r, s.from.y.max(s.to.y) + r)
        })
        .collect();
    // The spindle is wide and high: left out whole where it never comes down to the stock's top.
    let stands = spindle.and_then(|_| stock.bounds());
    // The shortest stick-out that clears, only of the run that cuts.
    let shortest = options.shortest.filter(|_| asked.is_none());
    let reach_out = shortest.and_then(|clearance| crate::reach::Reach::of(tool, clearance.max(0.0), spindle.zip(stands)));
    let spindle = spindle.zip(stands).filter(|(h, stands)| spans.iter().any(|s| h.reaches(s, *stands)));
    // Each strip of the stock follows the whole toolpath over its own columns, the strips on
    // every core at once (`DexelStock::in_strips`): what a cut leaves in a column depends on that
    // column alone, and a pose's overlap is the deepest of its columns' and so of the strips'.
    // A shank no wider than the cut may be counted as only brushing its own skin.
    let cut_radius = cutter.max_radius(|k| k == ToolPart::Flutes);
    let cell = stock.cell();
    let radii = PARTS.map(|q| cutter.max_radius(|k| k == q));
    let straight = PARTS.map(|q| cutter.straight_sided(q));
    let narrow: Vec<bool> = PARTS.iter().map(|&q| cutter.max_radius(|k| k == q) <= cut_radius + 1e-9).collect();
    // Where a cut has been, against the setup's first stock: this run's columns as they are at
    // each pose, a strip's own and the few rows past its edges ([`OwnCuts`]).
    // The skin a cut leaves is the erosion thick; a column within it and a cell of a lowered one
    // stands in that skin.
    let at_start = match (&check, origin) {
        (Some(_), Some(o)) if o.stock.same_grid(stock) => Some(stock.clone()),
        _ => None,
    };
    let cut_from = origin.zip(at_start.as_ref());
    let first_stock = cut_from.map(|(first, _)| first);
    let band = erode + stock.cell();
    // Only of the run that cuts: a second look asks about hits already found.
    let middles = if asked.is_none() { crate::plunge::middles(tool, spans, stock.cell()) } else { Vec::new() };
    // `cancel` can be asked on this thread alone, and a long 3D toolpath takes seconds.
    let stop = AtomicBool::new(false);
    let ask = &mut || {
        if !stop.load(Ordering::Relaxed) && cancel() {
            stop.store(true, Ordering::Relaxed);
        }
    };
    let walked = stock.in_strips(ask, |strip| {
        let (y0, y1) = strip.y_extent();
        // The strip as it was when the run began (only under Conservative stock, the only run
        // with a skin): where an eroded part met it, this run's own cut took that material away.
        let began = check.as_ref().map(|_| strip.copy());
        let mut removed = 0.0;
        let mut stretches: Vec<(usize, usize)> = Vec::new();
        let mut found: BTreeMap<(usize, bool, usize), Hit> = BTreeMap::new();
        let mut plunged: BTreeMap<usize, f64> = BTreeMap::new();
        let mut rung = reach_out.as_ref().map_or(0, crate::reach::Reach::least);
        let mut own_cuts =
            cut_from.map(|(origin, at_start)| OwnCuts { spans, reach_y: &reach_y, shrunk: shrunk.as_ref(), band, origin, at_start, beside: None });
        // Up to where the spans are already cut as one, and up to where they are to go one by one.
        let (mut cut_to, mut single_to) = (0, 0);
        for (k, span) in spans.iter().enumerate() {
            if k < cut_to {
                continue;
            }
            let (Some(&(lo, hi)), Some(&n)) = (reach_y.get(k), samples.get(k)) else { continue };
            let near = hi >= y0 && lo <= y1;
            // The chords of an arc and other short level feeds are cut as one where that says all
            // there is to say of them: nothing over the flutes meets the stock as it stands before
            // the first of them cuts, and each of them only leaves less.
            if near
                && k >= single_to
                && let Some(c) = &shrunk
            {
                let run = Strip::level_run(c, spans.get(k..).unwrap_or_default());
                let run = spans.get(k..k + run).unwrap_or_default();
                let run = match asked {
                    Some(a) => run.get(..run.iter().take_while(|s| !a.moves.contains(&s.move_index)).count()).unwrap_or_default(),
                    None => run,
                };
                let over = |strip: &mut Strip<'_>| {
                    PARTS.into_iter().filter(|q| *q != ToolPart::Flutes).all(|q| run.iter().all(|s| strip.clear_along(&cutter, s.from, s.to, |p| p == q)))
                };
                if run.len() > 1 {
                    let plain = middles.get(k..k + run.len()).is_none_or(|m| m.iter().all(Option::is_none))
                        && !spindle.is_some_and(|(h, stands)| run.iter().any(|s| h.reaches(s, stands)))
                        && (asked.is_some() || over(strip))
                        && reach_out.as_ref().is_none_or(|r| {
                            run.iter().zip(samples.get(k..).unwrap_or_default()).all(|(s, &n)| r.climb(strip, s, n, rung) == rung)
                        });
                    if plain {
                        removed += strip.cut_level_run(c, run);
                        cut_to = k + run.len();
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        continue;
                    }
                    single_to = k + run.len();
                }
            }
            // Before the move cuts, as the stock stands under the tool.
            if near
                && let Some(Some(middle)) = middles.get(k)
                && let Some((met, _)) = strip.overlap(middle, span.to, span.axis_from, |_| true, None, None)
            {
                plunged.insert(k, met);
            }
            // What is found once it stops is dropped, so it may end anywhere.
            if stop.load(Ordering::Relaxed) {
                break;
            }
            if near
                && !span.rapid
                && let Some(c) = &shrunk
            {
                removed += strip.cut_span(c, span);
            }
            if let Some(r) = &reach_out {
                rung = r.climb(strip, span, n, rung);
            }
            // The spindle reaches further out than the tool: it is asked of every strip.
            if let Some((head, _)) = spindle.filter(|(h, stands)| h.reaches(span, *stands)) {
                // A move is said once, at its deepest: only what goes deeper yet is of interest.
                let key = (span.move_index, span.rapid, SPINDLE);
                let deeper = found.get(&key).map_or(0.0, |h| h.depth);
                let hit = match head.sweeps(span) {
                    Some(pieces) => pieces.iter().fold(None, |best: Option<(f64, f64)>, s| strip.met_by(s, best.map_or(deeper, |b| b.0)).or(best)),
                    None => spindle_in(strip, &head.round, span, n).map(|(i, depth)| (depth, i as f64 / n.max(1) as f64)),
                };
                if let Some((depth, t)) = hit {
                    let hit = Hit {
                        first: (k, (t * n as f64).round() as usize),
                        depth,
                        within: false,
                        own: false,
                        skin: Skin::default(),
                        aside: f64::INFINITY,
                    };
                    found.entry(key).and_modify(|h| h.depth = h.depth.max(depth)).or_insert(hit);
                }
            }
            if !near {
                continue;
            }
            if asked.is_some_and(|a| !a.moves.contains(&span.move_index)) {
                continue;
            }
            if let Some(Some(columns)) = columns.get(k) {
                for (i, (part, stands, column, inner)) in columns.iter().enumerate() {
                    let foot = span.from + span.axis_from * *stands;
                    let Some((depth, inner_clear)) = strip.overlap(column, foot, span.axis_from, |_| true, inner.as_ref(), first_stock) else {
                        continue;
                    };
                    // Over a shoulder further down the tool lie the levels it cut before this one:
                    // the flutes less the erosion leave a layer of it at their top and one at
                    // their bottom, together across the pocket where a level is as deep as they
                    // are long. No more than those two is not told from them here (a lip that thin
                    // is, by the second look, `process::sure_hits`).
                    let layers = 2.0 * erode / span.axis_from.z.abs().max(0.1) + 1e-6;
                    let mut thin = |c: &Cutter| {
                        let met = strip.overlap(c, foot, span.axis_from, |_| true, Some(c), first_stock);
                        met.is_none_or(|(d, clear)| clear || d <= layers)
                    };
                    let within = inner.as_ref().is_some_and(|c| inner_clear || (i > 0 && thin(c)));
                    let skin = match own_cuts.as_mut() {
                        Some(o) if within => o.in_skin(strip, k, column, foot, span.axis_from, |_| true),
                        _ => Skin::default(),
                    };
                    let p = PARTS.iter().position(|q| q == part).unwrap_or(PARTS.len() - 1);
                    // A hit within the erosion says no length sideways, so it isn't looked for.
                    let aside = if within {
                        0.0
                    } else {
                        let meets =
                            |by: f64| column.narrowed(by).is_some_and(|c| strip.overlap(&c, foot, span.axis_from, |_| true, None, None).is_some());
                        aside(cell, column.max_radius(|_| true), 0.0, asked.is_some(), meets)
                    };
                    found
                        .entry((span.move_index, true, p))
                        .and_modify(|h| {
                            h.depth = h.depth.max(depth);
                            h.within &= within;
                            h.skin.and(skin);
                            h.aside = h.aside.max(aside);
                        })
                        .or_insert(Hit { first: (k, 0), depth, within, own: false, skin, aside });
                }
                continue;
            }
            let first = usize::from(!span.rapid);
            let upright = span.fixed_axis() && span.axis_from.x == 0.0 && span.axis_from.y == 0.0 && span.axis_from.z > 0.0;
            let at = |i: usize| span.at(i as f64 / n as f64);
            for (p, part) in PARTS.into_iter().enumerate() {
                if !span.rapid && part == ToolPart::Flutes {
                    continue;
                }
                // The poses still to look at, the next ones last: a stretch of them is passed
                // over whole where nothing stands under the tool all along it, else it is halved.
                stretches.clear();
                // A second look is mostly at moves back along the tool's own cut, close to the
                // material all the way: the whole span at once, not pose by pose.
                if asked.is_some()
                    && span.fixed_axis()
                    && n >= STRETCH
                    && strip.clear_swept(&cutter, span.from, span.to, span.axis_from, |q| q == part)
                {
                    continue;
                }
                if first <= n {
                    stretches.push((first, n));
                }
                while let Some((from, to)) = stretches.pop()
                    && !stop.load(Ordering::Relaxed)
                {
                    if upright && to - from >= STRETCH {
                        if !strip.clear_along(&cutter, at(from).tip, at(to).tip, |q| q == part) {
                            let mid = from + (to - from) / 2;
                            stretches.push((mid + 1, to));
                            stretches.push((from, mid));
                        }
                        continue;
                    }
                    for i in from..=to {
                        let pose = at(i);
                        let inner = check.as_ref().filter(|_| part != ToolPart::Holder);
                        let key = (span.move_index, span.rapid, p);
                        // Only what reaches further in than the move's poses so far is looked for.
                        let known = found.get(&key);
                        let so_far = known.map_or(0.0, |h| h.aside);
                        // One pose of the move in stock its own cut took is enough, and only a hit
                        // within the skin at every pose is asked about; one pose out of a cut's
                        // skin settles that for the move.
                        let ask_own = known.is_none_or(|h| h.within && !h.own);
                        let ask_skin = known.is_none_or(|h| h.skin != Skin::default());
                        // How far in from its side the part is comes with the first look at a tool
                        // standing straight up; one that leans is asked for again below.
                        let look = if upright && so_far < f64::INFINITY {
                            strip
                                .overlap_and_reach(&cutter, pose.tip, part, inner, first_stock)
                                .map(|(depth, clear, reach)| (depth, clear, Some(reach)))
                        } else {
                            let look = strip.overlap(&cutter, pose.tip, pose.axis, |q| q == part, inner, first_stock);
                            look.map(|(depth, clear)| (depth, clear, None))
                        };
                        if let Some((depth, inner_clear, reach)) = look {
                            let within = inner.is_some() && inner_clear;
                            // Asked only where it can count: a narrow part on a feed move, within.
                            let own = within
                                && ask_own
                                && !span.rapid
                                && narrow.get(p).copied().unwrap_or(false)
                                && match (inner, began.as_ref()) {
                                    (Some(c), Some(b)) => b.overlap(c, pose.tip, pose.axis, |q| q == part).is_some(),
                                    _ => false,
                                };
                            // Asked only where it can count: within, with the setup's first stock known.
                            let skin = match own_cuts.as_mut() {
                                Some(o) if within && ask_skin => o.in_skin(strip, k, &cutter, pose.tip, pose.axis, |q| q == part),
                                _ => Skin::default(),
                            };
                            let aside = if within || so_far == f64::INFINITY {
                                so_far
                            } else if let Some(reach) = reach {
                                if reach < radii.get(p).copied().unwrap_or(0.0) - least_radius(cell) { so_far.max(reach) } else { f64::INFINITY }
                            } else if !straight.get(p).copied().unwrap_or(false) {
                                // A ball that leans has no side to be made less at.
                                f64::INFINITY
                            } else {
                                let mut stands_in =
                                    |c: Option<Cutter>| c.is_some_and(|c| strip.overlap(&c, pose.tip, pose.axis, |_| true, None, None).is_some());
                                // A point or a neck may have its own middle in the stock.
                                let center = stands_in(cutter.part_center(part, least_radius(cell)));
                                let mut meets = |by: f64| stands_in(cutter.part_narrowed(part, by));
                                if center {
                                    f64::INFINITY
                                } else if so_far > 0.0 && !meets(so_far) {
                                    so_far
                                } else {
                                    aside(cell, radii.get(p).copied().unwrap_or(0.0), so_far, asked.is_some(), meets)
                                }
                            };
                            found
                                .entry(key)
                                .and_modify(|h| {
                                    h.depth = h.depth.max(depth);
                                    h.within &= within;
                                    h.own |= own;
                                    h.skin.and(skin);
                                    h.aside = h.aside.max(aside);
                                })
                                .or_insert(Hit { first: (k, i), depth, within, own, skin, aside });
                        }
                    }
                }
            }
        }
        (removed * strip.cell() * strip.cell(), found, plunged, rung)
    });
    if stop.load(Ordering::Relaxed) {
        return Err(SimError::Stopped);
    }
    // The strips' answers put together: a move's event is as deep as its deepest strip's, within
    // the erosion only if every strip's is, and stands where the first pose that found it was.
    let mut removed = 0.0;
    let mut found: BTreeMap<(usize, bool, usize), Hit> = BTreeMap::new();
    let mut plunged: BTreeMap<usize, f64> = BTreeMap::new();
    let mut rung = 0;
    for (volume, hits, down, needed) in walked {
        removed += volume;
        rung = rung.max(needed);
        for (k, met) in down {
            plunged.entry(k).and_modify(|m| *m = m.max(met)).or_insert(met);
        }
        for (key, hit) in hits {
            found
                .entry(key)
                .and_modify(|h| {
                    h.first = h.first.min(hit.first);
                    h.depth = h.depth.max(hit.depth);
                    h.within &= hit.within;
                    h.own |= hit.own;
                    h.skin.and(hit.skin);
                    h.aside = h.aside.max(hit.aside);
                })
                .or_insert(hit);
        }
    }
    // With no holder on the tool where its spindle starts is a guess, too low: that it meets the
    // stock there is said once, at its deepest, or a thousand such guesses fill the list and hide
    // that nothing else was found.
    if tool.holder.as_ref().is_none_or(|h| h.segments.is_empty()) {
        let deepest = found.iter().filter(|((_, _, p), _)| *p == SPINDLE).reduce(|a, b| if b.1.depth > a.1.depth { b } else { a });
        let deepest = deepest.map(|(key, _)| *key);
        found.retain(|key, _| key.2 != SPINDLE || Some(*key) == deepest);
    }
    let mut hits: Vec<((usize, bool, usize), Hit)> = found.into_iter().collect();
    hits.sort_by_key(|((_, _, p), h)| (h.first, *p));
    let mut events = Events::default();
    let mut skin_brushes = Vec::new();
    for ((_, rapid, p), hit) in hits {
        let part = if p == SPINDLE { Some(&ToolPart::Spindle) } else { PARTS.get(p) };
        let (Some(span), Some(&n), Some(&part)) = (spans.get(hit.first.0), samples.get(hit.first.0), part) else { continue };
        let pose = span.at(hit.first.1 as f64 / n as f64);
        let kind = if rapid { EventKind::RapidIntoStock { part } } else { EventKind::StockCollision { part } };
        if !rapid && hit.within && hit.own && hit.depth <= 2.0 * erode {
            let at = [pose.tip.x, pose.tip.y, pose.tip.z];
            skin_brushes.push(SimEvent {
                move_index: pose.move_index,
                kind,
                depth: hit.depth,
                at,
                within_erosion: true,
                in_cut_skin: hit.skin.own,
                in_earlier_cut_skin: hit.skin.earlier,
                went_in: false,
                aside: None,
            });
            continue;
        }
        let aside = Some(hit.aside).filter(|a| a.is_finite() && !hit.within);
        let aside = aside.map(|by| Aside { by: by + asked.map_or(0.0, |a| a.inside), at_least: asked.is_some() }).filter(|a| a.by < hit.depth);
        events.add_within(&pose, kind, hit.depth, hit.within, hit.skin, aside);
    }
    let (events, unlisted) = events.listed(options.max_events, &|m| on_rapid(toolpath, m));
    // A skin kept all round lies over an earlier cut's floor too.
    let cone = crate::plunge::cone(stock.cell());
    let plunges = plunged.iter().filter_map(|(k, met)| crate::plunge::found(spans.get(*k)?, *met, floor_skin, cone)).collect();
    let stick_out = reach_out.and_then(|_| crate::reach::Reach::length(rung));
    Ok(SimReport { removed_volume: removed, events, truncated: !unlisted.is_none(), unlisted, left_out, skin_brushes, plunges, stick_out })
}

/// Whether what a tool met is the skin of a cut this setup made, and of one made since the first
/// stock of the setups its own comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Skin {
    own: bool,
    earlier: bool,
}

impl Skin {
    fn and(&mut self, o: Skin) {
        self.own &= o.own;
        self.earlier &= o.earlier;
    }
}

/// Whether what a tool met in a strip is the skin of a cut ([`Strip::in_cut_skin`]), the cuts just
/// past the strip's edges seen too: a wall there belongs to this strip and the cut beside it to
/// the next, and the wall read as stock no cut has reached (Verify Vera, 2026-12-24).
struct OwnCuts<'a> {
    spans: &'a [Span],
    reach_y: &'a [(f64, f64)],
    /// The flutes the run cuts with.
    shrunk: Option<&'a Cutter>,
    band: f64,
    origin: First<'a>,
    at_start: &'a DexelStock,
    /// The rows past the edges, and how many spans have cut them: another strip's own columns
    /// change at once with this one's, so these are this strip's. Made only once a hit asks.
    beside: Option<(Vec<Beside>, usize)>,
}

impl OwnCuts<'_> {
    /// Asked of the pieces `part` accepts at a pose of span `k`, which has been cut.
    fn in_skin(&mut self, strip: &Strip<'_>, k: usize, cutter: &Cutter, tip: Vec3, axis: Vec3, part: impl Fn(ToolPart) -> bool + Copy) -> Skin {
        let own = self.in_skin_since(self.origin, strip, k, cutter, tip, axis, part);
        // What this setup cut was certainly there only where the first stock was: asked apart.
        let earlier = match self.origin.certain {
            Some(_) if own => true,
            Some(stock) => self.in_skin_since(First { stock, padded: 0.0, certain: Some(stock), shaped: true }, strip, k, cutter, tip, axis, part),
            None => false,
        };
        Skin { own, earlier }
    }

    #[allow(clippy::too_many_arguments)]
    fn in_skin_since(
        &mut self,
        origin: First<'_>,
        strip: &Strip<'_>,
        k: usize,
        cutter: &Cutter,
        tip: Vec3,
        axis: Vec3,
        part: impl Fn(ToolPart) -> bool + Copy,
    ) -> bool {
        // Rows cut less than they are only ever say no.
        let known = self.beside.as_ref().map_or(&[][..], |(rows, _)| rows);
        if strip.in_cut_skin(cutter, tip, axis, part, self.band, origin, self.at_start, known) {
            return true;
        }
        let (rows, done) = self.beside.get_or_insert_with(|| (strip.beside(self.at_start, self.band), 0));
        if rows.is_empty() || *done > k {
            return false;
        }
        if let Some(c) = self.shrunk {
            for b in rows.iter_mut() {
                b.follow(|strip| {
                    let (y0, y1) = strip.y_extent();
                    for (span, &(lo, hi)) in self.spans.iter().zip(self.reach_y).take(k + 1).skip(*done) {
                        if !span.rapid && hi >= y0 && lo <= y1 {
                            strip.cut_span(c, span);
                        }
                    }
                });
            }
        }
        *done = k + 1;
        strip.in_cut_skin(cutter, tip, axis, part, self.band, origin, self.at_start, rows)
    }
}

/// Whether the machine's spindle meets the strip's material on `span`, of `n` steps: the pose it was
/// found at and how deep there. Its ends are looked at first, the deepest of a move down or up;
/// between them the first pose that meets material ends the look, as at a spindle's size each one
/// asks a great many columns.
pub(crate) fn spindle_in(strip: &mut Strip<'_>, spindle: &Cutter, span: &Span, n: usize) -> Option<(usize, f64)> {
    let at = |i: usize| span.at(i as f64 / n.max(1) as f64);
    let mut look = |i: usize| {
        let pose = at(i);
        strip.overlap(spindle, pose.tip, pose.axis, |_| true, None, None).map(|(depth, _)| (i, depth))
    };
    let ends = [look(n), look(0)].into_iter().flatten().max_by(|a, b| a.1.total_cmp(&b.1));
    if ends.is_some() {
        return ends;
    }
    let upright = span.fixed_axis() && span.axis_from.x == 0.0 && span.axis_from.y == 0.0 && span.axis_from.z > 0.0;
    let mut stretches = vec![(1, n.saturating_sub(1))];
    while let Some((from, to)) = stretches.pop() {
        if from > to || (upright && strip.clear_along(spindle, at(from).tip, at(to).tip, |_| true)) {
            continue;
        }
        let mid = from + (to - from) / 2;
        let pose = at(mid);
        if let Some((depth, _)) = strip.overlap(spindle, pose.tip, pose.axis, |_| true, None, None) {
            return Some((mid, depth));
        }
        stretches.push((mid + 1, to));
        if mid > from {
            stretches.push((from, mid - 1));
        }
    }
    None
}

/// A stretch of fewer poses than this is looked at pose by pose.
const STRETCH: usize = 4;

/// How far a retract may move across, mm, and still be straight up.
const RETRACT_ACROSS: f64 = 1e-6;
/// How far the tool axis may turn over a retract, radians, and still be unchanged.
const RETRACT_TURN: f64 = 1e-9;

/// How far span `k` climbs when it is a rapid straight up the tool's own axis (an axis that does not
/// turn, no move across it, rising along it) that starts where the feed move just before it ended
/// (not a rapid; only section names between, or the same move's own feed span, as an engraving's
/// strokes are): only what its shoulders and its top pass above where they stood is looked at then
/// ([`Cutter::columns_above`]). So is one that goes on up from such a climb (`after_climb`: the
/// span before it is one): it starts in the room the cut left and the climb before it went
/// through and was checked in. `None` for any other span, which is checked whole.
fn retract_climb(spans: &[Span], moves: &[Move], k: usize, after_climb: bool) -> Option<f64> {
    let span = spans.get(k)?;
    let before = spans.get(k.checked_sub(1)?)?;
    // Only section names may stand between the cut and the climb: they name a part of the
    // program and the tool does not move (2D Contour names its next depth before it lifts:
    // Theo, 2026-12-19, its straight-up retracts flagged against the thin layer).
    // A move's own spans count too: an engraving's stroke rapids up out of the line it cut
    // (Paul's look-alike of a shop part, 2026-12-19: Trace1's G47 "takes the flutes through material").
    let next = before.move_index == span.move_index
        || before.move_index + 1 == span.move_index
        || (before.move_index < span.move_index
            && moves.get(before.move_index + 1..span.move_index).is_some_and(|between| between.iter().all(|m| m.kind.is_marker())));
    // Up its own axis: a drill cycle's way back out of the hole in a tilted work plane runs
    // along the plane's axis, not world Z (Finn's UMC-750 3+2 run, 2026-12-19: the side drills'
    // retracts read "rapid into stock").
    let axis = span.axis_from;
    let climb = span.to - span.from;
    let rise = climb.dot(axis);
    let straight_up = span.rapid
        && (!before.rapid || after_climb)
        && next
        && span.fixed_axis()
        && (axis.len() - 1.0).abs() <= RETRACT_TURN
        && (before.axis_to - axis).len() <= RETRACT_TURN
        && (before.to - span.from).len() <= RETRACT_ACROSS
        && (climb - axis * rise).len() <= RETRACT_ACROSS
        && rise > 0.0;
    straight_up.then_some(rise)
}

/// Whether `span` is a rapid straight up world Z (same XY, a vertical axis that does not turn, Z
/// rising) that starts where `before`, the feed move just before it (or the same move's own feed
/// span, as an engraving's strokes are), ended. Narrower than [`retract_climb`]'s test (no
/// tilted axis, no section names between): the part check skips a climb only on this one. One that
/// goes on up from such a climb (`after_climb`) is one too.
fn straight_up(before: &Span, span: &Span, after_climb: bool) -> bool {
    let across = |a: Vec3, b: Vec3| (a.x - b.x).hypot(a.y - b.y);
    span.rapid
        && (!before.rapid || after_climb)
        // A shop part (2026-12-22): an engraving's stroke lifts out of the line it
        // cut inside its one move, and read "the flutes hits the part".
        && (before.move_index + 1 == span.move_index || before.move_index == span.move_index)
        && span.fixed_axis()
        && (span.axis_from - Vec3::Z).len() <= RETRACT_TURN
        && (before.axis_to - span.axis_from).len() <= RETRACT_TURN
        && (before.to - span.from).len() <= RETRACT_ACROSS
        && across(span.from, span.to) <= RETRACT_ACROSS
        && span.to.z > span.from.z
}

/// Each span with its number of samples; a move with any span that cannot be sampled is dropped
/// whole and added to `left_out` (in move order).
fn sampled(spans: Vec<Span>, step: f64, reach: f64, left_out: &mut Vec<MoveLeftOut>) -> Vec<(Span, usize)> {
    let mut bad: BTreeMap<usize, String> = BTreeMap::new();
    let mut out = Vec::with_capacity(spans.len());
    for span in spans {
        match span_samples(&span, step, reach) {
            Ok(n) => out.push((span, n)),
            Err(e) => {
                bad.entry(span.move_index).or_insert_with(|| match e {
                    SimError::TooMuchWork(why) => why,
                    other => other.to_string(),
                });
            }
        }
    }
    if bad.is_empty() {
        return out;
    }
    out.retain(|(s, _)| !bad.contains_key(&s.move_index));
    left_out.extend(bad.into_iter().map(|(move_index, why)| MoveLeftOut { move_index, why }));
    left_out.sort_by_key(|l| l.move_index);
    out
}

/// What one kind of event of one move came to: the first pose that found it (span, sample), how
/// deep, and whether every pose's overlap was within the erosion.
struct Hit {
    first: (usize, usize),
    depth: f64,
    within: bool,
    /// Some pose's eroded part met the stock as it was when the run began: the move rides in a
    /// cut this run made (see [`SimReport::skin_brushes`]).
    own: bool,
    /// At every pose, every column the part met lay within the skin band of a column a cut had
    /// lowered (see [`SimEvent::in_cut_skin`]).
    skin: Skin,
    /// How far in from its side the stock reaches into the part ([`SimEvent::aside`]); infinite
    /// where that isn't known.
    aside: f64,
}

/// How [`check_part`] samples and what it allows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartCheckOptions {
    /// Depth into a solid that is reported, mm: a shallower one never is.
    pub tolerance: f64,
    /// How finely the tool's surface is searched, mm: a depth deeper than `tolerance +
    /// resolution` is always found at a checked pose, and a clearance is found to within this.
    /// The work grows with the length of contact over this. A flat of the tool lying on a flat of
    /// the part is measured whole when the solid answers [`Obstacle::min_over_disc`] (every solid
    /// here does, for discs square to Z); one that does not is searched all over, and the work
    /// grows with its area over the square of this.
    pub resolution: f64,
    /// How far apart poses are checked, mm of travel of any point of the tool. A gouge shorter
    /// along the path than this can fall between two poses.
    pub pose_step: f64,
    /// The largest gap between an arc and its chords, mm.
    pub chord_tol: f64,
    /// Stock to leave on the part: the flutes are grown by these (radially and along the axis)
    /// before they are checked against it on feed moves.
    pub radial_stock_to_leave: f64,
    pub axial_stock_to_leave: f64,
    /// Clearances above this are reported as this, mm (it bounds the work far from the part).
    pub clearance_limit: f64,
    /// Where the tool is before the first move; `None` takes the first move's end.
    pub start: Option<[f64; 3]>,
    pub max_events: usize,
    /// Whether the flutes are checked against the part on feed moves. Off for a toolpath its
    /// strategy made against the part itself (3D finishing and roughing drop the tool on the
    /// part, so its flutes cannot go in deeper than the strategy's own tolerance): checking it
    /// again was most of Simulate's time (George, 2026-12-10: "We don't have to gouge check if we
    /// never gouge"). Only on cuts (and moves not tagged): links, leads, ramps, plunges and
    /// retracts are routed between cuts, so their flutes are checked. A shank no wider than the
    /// flutes is left out with them. The holder, a wider shank, rapids and the fixtures are
    /// checked all the same (unless [`PartCheckOptions::whole_tool_on_cuts`]).
    #[serde(default = "checked")]
    pub flutes_on_feeds: bool,
    /// With `flutes_on_feeds` off: the strategy proved every move with the whole tool (flutes,
    /// shank where wider, holder) against every face of the part bodies as it made the toolpath
    /// (`cam_surface::verify`, a failing move never handed on), so on its cuts the shank and
    /// holder are left out too. Only for a tool that proof draws whole: no shaft sections, a neck
    /// no wider than the shank, no taper. Only the caller knows which strategies run that proof
    /// (Vera, 2026-12-20: keyed per strategy); off by default.
    #[serde(default)]
    pub whole_tool_on_cuts: bool,
    /// The most work the check does for one toolpath ([`work`]), after which the moves it has not
    /// looked at are left out and said to be: a tool held against a face the solid is slow to
    /// answer for would otherwise be checked for hours. Counted, never timed, so that it stops at
    /// the same move on every computer.
    #[serde(default = "most_work")]
    pub most_work: u64,
    /// Only how near each move comes is asked ([`PartReport::min_clearance`]) and whether it hits:
    /// after a pose the next ones are searched for something nearer alone. Where a hit is told, and
    /// how deep, can then be off by the resolution from what a whole check tells (a 3 in face mill
    /// along the top of a 30 in block: 20 s, as every pose was searched all over).
    #[serde(default)]
    pub least_alone: bool,
}

/// Some minutes of work on any computer: three times the most a toolpath of a shop part is known
/// to need.
fn most_work() -> u64 {
    30_000_000
}

fn checked() -> bool {
    true
}

impl Default for PartCheckOptions {
    fn default() -> Self {
        PartCheckOptions {
            tolerance: 0.01,
            resolution: 0.05,
            pose_step: 0.25,
            chord_tol: 0.005,
            radial_stock_to_leave: 0.0,
            axial_stock_to_leave: 0.0,
            clearance_limit: 5.0,
            start: None,
            max_events: 1000,
            flutes_on_feeds: true,
            whole_tool_on_cuts: false,
            most_work: most_work(),
            least_alone: false,
        }
    }
}

/// What [`check_part`] found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartReport {
    pub events: Vec<SimEvent>,
    pub truncated: bool,
    /// Per move (indexed like the toolpath's moves): the least signed distance from the flutes,
    /// grown by the stock to leave on feed moves, to the part (never below the true value, at most
    /// `resolution` above it), capped at
    /// `clearance_limit`; `None` for a move that does not move the tool or with no part given, and
    /// for a retract out of its own cut whose column the part misses (`PartPlan::climbs`).
    /// A finishing pass that reaches its wall shows about 0 here: where the tool touches, a
    /// least distance between `-tolerance` and `resolution` (no gouge) is given only as some value
    /// between it and `resolution`.
    pub min_clearance: Vec<Option<f64>>,
    /// How many surface cells (and whole flat discs) were measured: the work the check took.
    pub cells_searched: u64,
    /// At how many poses the look for a gouge just past the tolerance was ended by its share of the
    /// work: nothing deeper than the tolerance was found there, and the tool as a whole is only
    /// shown to be no more than `resolution` deeper than what was.
    #[serde(default)]
    pub looks_ended: u64,
    /// The check was stopped by its `cancel` ([`check_part_cancellable`]) before the end: the
    /// events found so far are listed, but the moves after them were not checked, so a cancelled
    /// report must be shown as not checked, never as clear.
    #[serde(default)]
    pub cancelled: bool,
    /// Moves not checked in full, in move order: moves that could not be followed, and moves at
    /// some pose of which the part or a fixture could not be measured. Each must be shown as a
    /// problem (not checked), never as clear. The check went on past them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<MoveLeftOut>,
    /// Where the part or a fixture could not surely say whether the tool is in it ([`crate::doubt`]):
    /// must be shown as not checked closer than that, never as clear and never as a gouge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsure: Option<Unsure>,
}

/// The places of a [`PartReport`] where the part or a fixture could not surely say on which side
/// of it the tool is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Unsure {
    /// How many, one per move and kind of hit it would be.
    pub places: usize,
    /// The one where the tool would be deepest, and how deep it would be there at most: a hit
    /// the events do not hold.
    pub deepest: SimEvent,
}

impl PartReport {
    /// The first gouge (lowest move index).
    #[must_use]
    pub fn first_gouge(&self) -> Option<&SimEvent> {
        self.events.iter().find(|e| e.kind == EventKind::Gouge)
    }
}

/// One surface of the tool, parametrised by `s` in 0..1 and the angle around the axis.
#[derive(Clone, Copy, Debug)]
enum Surface {
    Side(Piece),
    /// A flat ring at height `h` from `r_in` to `r_out`, facing down or up. `corner` is the radial
    /// part of the normal of the straight side its outer edge meets at a sharp corner (a flat end
    /// mill's bottom and its side), 0 where none does: grown by stock to leave, the ring's outer
    /// edge then moves out with that side, so the grown flat never reaches past the grown side.
    Ring {
        h: f64,
        r_in: f64,
        r_out: f64,
        down: bool,
        corner: f64,
    },
    /// Grown by stock to leave, the band that closes a sharp corner between a downward ring at `h`
    /// (moved down by the axial stock) and the side above it (moved along its normal `(nh, nr)`):
    /// at radius `r` plus the side's radial growth, from the ring's height to the side's start. With
    /// no stock it is the corner's circle.
    Skirt {
        h: f64,
        r: f64,
        nh: f64,
        nr: f64,
    },
}

impl Surface {
    /// A ring's outer radius once grown by `radial` (never inside its inner radius).
    fn ring_out(r_in: f64, r_out: f64, corner: f64, radial: f64) -> f64 {
        if corner > 0.0 { (r_out + corner * radial).max(r_in).max(0.0) } else { r_out }
    }
    /// The widest any of `surfaces`, grown by `radial` and `axial` as [`surface_point`] grows
    /// them, is at or below height `h`: 0 with none of them that low. For surfaces that never
    /// narrow going up ([`Cutter::flutes_widen`]): a ball's zone then ends at or below its center.
    fn widest_below(surfaces: &[Surface], h: f64, radial: f64, axial: f64) -> f64 {
        let h = h + 1e-9;
        let mut widest = 0.0_f64;
        for surface in surfaces {
            let (low, r) = match *surface {
                Surface::Side(Piece::Frustum { h0, h1, r0, r1 }) => {
                    let (dh, dr) = (h1 - h0, r1 - r0);
                    let len = dh.hypot(dr).max(1e-300);
                    let low = h0 - dr / len * axial;
                    let s = if dh > 0.0 { ((h - low) / dh).clamp(0.0, 1.0) } else { 1.0 };
                    let start = r0 + dh / len * radial;
                    (low, start.abs().max((start + dr * s).abs()))
                }
                Surface::Side(Piece::Sphere { hc, radius, h0, h1 }) => {
                    // Its height is hc + (radius + axial) sin φ, no wider than at the cosine there.
                    let (lo, hi) = (((h0 - hc) / radius).clamp(-1.0, 1.0), ((h1 - hc) / radius).clamp(-1.0, 1.0));
                    let (low, tall) = (hc + lo * (radius + axial), radius + axial);
                    let sin = if tall > 1e-9 { ((h - hc) / tall).clamp(lo, hi) } else { hi };
                    (low.min(hc + hi * tall), (1.0 - sin * sin).max(0.0).sqrt() * (radius + radial))
                }
                Surface::Ring { h, r_in, r_out, down, corner } => {
                    (if down { h - axial } else { h + axial }, Surface::ring_out(r_in, r_out, corner, radial))
                }
                Surface::Skirt { h, r, nh, nr } => ((h - axial).min(h + nh * axial), r + nr * radial),
            };
            if low <= h {
                widest = widest.max(r.abs());
            }
        }
        widest
    }

    /// A skirt's height at `s`, and its radius.
    fn skirt_at(h: f64, r: f64, nh: f64, nr: f64, s: f64, radial: f64, axial: f64) -> (f64, f64) {
        let (start, end) = (h - axial, h + nh * axial);
        (start + (end - start) * s, r + nr * radial)
    }
}

/// The surfaces of the pieces `part` accepts (their sides and the flat rings where the radius
/// steps, the tip's flat and the top included).
fn surfaces(cutter: &Cutter, part: ToolPart) -> Vec<Surface> {
    let pieces: Vec<Piece> = cutter.pieces().iter().filter(|(k, _)| *k == part).map(|(_, p)| *p).collect();
    let mut out = Vec::new();
    let mut below = 0.0;
    for (i, p) in pieces.iter().enumerate() {
        let (h0, h1) = p.h_range();
        let r_start = p.radius_at(h0);
        // The ring between this piece and the one below (or the tip's flat).
        let r_below = if i == 0 { 0.0 } else { below };
        if (r_start - r_below).abs() > 1e-9 {
            let down = r_start > r_below;
            // A downward ring's outer edge meets this piece's side: a sharp corner when the side
            // is straight (a sphere zone there is tangent to the flat, as on a bull nose).
            let side_normal = match *p {
                Piece::Frustum { h0: a, h1: b, r0, r1 } if down && b > a => {
                    let len = (b - a).hypot(r1 - r0);
                    Some((-(r1 - r0) / len, (b - a) / len))
                }
                _ => None,
            };
            let corner = side_normal.map_or(0.0, |(_, nr)| nr);
            out.push(Surface::Ring { h: h0, r_in: r_start.min(r_below), r_out: r_start.max(r_below), down, corner });
            if let Some((nh, nr)) = side_normal {
                out.push(Surface::Skirt { h: h0, r: r_start, nh, nr });
            }
        }
        out.push(Surface::Side(*p));
        below = p.radius_at(h1);
        if i + 1 == pieces.len() && below > 1e-9 {
            out.push(Surface::Ring { h: h1, r_in: 0.0, r_out: below, down: false, corner: 0.0 });
        }
    }
    out
}

/// A frame around the tool axis.
struct Frame {
    tip: Vec3,
    axis: Vec3,
    e1: Vec3,
    e2: Vec3,
}

impl Frame {
    fn new(tip: Vec3, axis: Vec3) -> Frame {
        let e1 = axis.any_perp();
        Frame { tip, axis, e1, e2: axis.cross(e1) }
    }
    fn at(&self, h: f64, rho: f64, theta: f64) -> Vec3 {
        self.tip + self.axis * h + (self.e1 * theta.cos() + self.e2 * theta.sin()) * rho
    }
}

/// A surface's point at `(s, θ)`, grown by `radial` and `axial` along its normal, and bounds for
/// how far points move per unit of `s` and of `θ`.
fn surface_point(surface: &Surface, s: f64, theta: f64, radial: f64, axial: f64, frame: &Frame) -> Vec3 {
    match *surface {
        Surface::Side(Piece::Frustum { h0, h1, r0, r1 }) => {
            let (dh, dr) = (h1 - h0, r1 - r0);
            let len = dh.hypot(dr).max(1e-300);
            let (nh, nr) = (-dr / len, dh / len);
            frame.at(h0 + dh * s + nh * axial, r0 + dr * s + nr * radial, theta)
        }
        Surface::Side(Piece::Sphere { hc, radius, h0, h1 }) => {
            let (p0, p1) = (((h0 - hc) / radius).clamp(-1.0, 1.0).asin(), ((h1 - hc) / radius).clamp(-1.0, 1.0).asin());
            let phi = p0 + (p1 - p0) * s;
            frame.at(hc + radius * phi.sin() + phi.sin() * axial, radius * phi.cos() + phi.cos() * radial, theta)
        }
        Surface::Ring { h, r_in, r_out, down, corner } => {
            let r_out = Surface::ring_out(r_in, r_out, corner, radial);
            frame.at(if down { h - axial } else { h + axial }, r_in + (r_out - r_in) * s, theta)
        }
        Surface::Skirt { h, r, nh, nr } => {
            let (hh, rr) = Surface::skirt_at(h, r, nh, nr, s, radial, axial);
            frame.at(hh, rr, theta)
        }
    }
}

/// Bounds on how far a point moves per unit `s` and per radian of `θ`.
fn surface_rates(surface: &Surface, radial: f64, axial: f64) -> (f64, f64) {
    let grow = radial.abs() + axial.abs();
    match *surface {
        Surface::Side(Piece::Frustum { h0, h1, r0, r1 }) => ((h1 - h0).hypot(r1 - r0), r0.max(r1) + grow),
        Surface::Side(Piece::Sphere { hc, radius, h0, h1 }) => {
            let (p0, p1) = (((h0 - hc) / radius).clamp(-1.0, 1.0).asin(), ((h1 - hc) / radius).clamp(-1.0, 1.0).asin());
            ((radius + grow) * (p1 - p0).abs(), radius + grow)
        }
        Surface::Ring { r_in, r_out, corner, .. } => {
            let r_out = Surface::ring_out(r_in, r_out, corner, radial);
            (r_out - r_in, r_out + grow)
        }
        Surface::Skirt { r, nh, .. } => (axial.abs() * (1.0 + nh.abs()), r + grow),
    }
}

/// How far from a cell it is probed from, mm.
const PROBE_MAX: f64 = 25.0;

/// Points to measure the solid from, each with the furthest any point of the cell (centred at
/// `centre`, `ls` long in `s` and `lt` round in `θ`) lies from it. The solid's signed distance is
/// 1-Lipschitz, so a solid at distance `d` from such a point is nowhere nearer than `d − far` to
/// the cell. Only points that could bound the cell to within `slack` of its nearest are given:
/// - a flat ring: a point square off it, inside the tool (a floor the flat lies on or over is
///   as much further from that point as the point is from the flat);
/// - a straight side: the point of the tool's axis level with the cell (a wall the side runs
///   along), and a point up the side from the cell (a floor the side's foot stands on).
fn probes(surface: &Surface, centre: Vec3, frame: &Frame, ls: f64, lt: f64, slack: f64) -> [Option<(Vec3, f64)>; 2] {
    match *surface {
        Surface::Ring { down, .. } => {
            // √(h² + reach²) − h ≤ slack from h = (reach² − slack²) / 2·slack on; twice that.
            let reach = ls.hypot(lt) / 2.0;
            let h = ((reach * reach - slack * slack) / slack).max(slack);
            [(h <= PROBE_MAX).then(|| (centre + frame.axis * if down { h } else { -h }, h.hypot(reach))), None]
        }
        Surface::Side(Piece::Frustum { r0, r1, .. }) if r0 == r1 => {
            // Every point of the cell is as far from the axis as its centre, and within half the
            // cell's length of the centre's height.
            let on_axis = frame.tip + frame.axis * (centre - frame.tip).dot(frame.axis);
            let rho = (centre - on_axis).len();
            let far = rho.hypot(ls / 2.0);
            let level = (rho > 0.0 && far - rho <= slack).then_some((on_axis, far));
            // From `h` up the side past the cell's centre, its foot is h + ls/2 away along the
            // side and at most lt/2 round it.
            let far = (PROBE_MAX + ls / 2.0).hypot(lt / 2.0);
            let up = (far - (PROBE_MAX + ls / 2.0) <= slack).then(|| (centre + frame.axis * PROBE_MAX, far));
            [level, up]
        }
        _ => [None, None],
    }
}

/// The most axis points [`PartPlan::cleared_whole`] asks at one pose before it leaves the pose
/// to the surface search.
const WHOLE_POSE_POINTS: usize = 256;

/// The shortest run of heights [`PartPlan::cleared_whole`] splits down to, mm.
const WHOLE_POSE_STEP: f64 = 0.02;

/// The shrinks (up from the tip, in from the side, as shares of the tolerance, each pair within
/// it: 0.4² + 0.9² < 1) [`PartPlan::cleared_whole`] tries cylinders with, in order. The last is
/// for a tool a little into a floor: a depth typed 0.394 in for 10 mm goes 0.0076 mm in, inside a
/// 0.01 tolerance.
const WHOLE_POSE_SHRINKS: [(f64, f64); 3] = [(0.4, 0.9), (std::f64::consts::FRAC_1_SQRT_2, std::f64::consts::FRAC_1_SQRT_2), (0.9, 0.43)];

/// How far past the deepest of a move's gouges so far another must go to be measured, as a share of
/// the tolerance (0.0001 in at 0.01 mm): the depth told of a move is within this of its deepest.
const DEEPER_BY: f64 = 0.25;

/// How deep a pose may be in a solid without a search of the tool's surface, and the ways a tool is
/// shrunk by that to show it is no deeper.
#[derive(Clone, Copy)]
struct Allowed {
    /// How deep, mm.
    deep: f64,
    /// How far in from a ball end's surface, mm: no more than `deep`.
    ball: f64,
    /// How far up from the tip and in from the side, mm: up² + in² ≤ `deep`².
    shrinks: [(f64, f64); 3],
    /// What [`WHOLE_FLUTES_BAND`] is a share of, mm.
    thin: f64,
}

impl Allowed {
    /// A pose no deeper than the tolerance `tol`: no gouge.
    fn within(tol: f64) -> Allowed {
        Allowed {
            deep: tol,
            ball: WHOLE_POSE_SHRINKS[0].1 * tol,
            shrinks: WHOLE_POSE_SHRINKS.map(|(up, inward)| (up * tol, inward * tol)),
            thin: tol,
        }
    }

    /// A pose no deeper, to [`DEEPER_BY`], than the `found` its move was already found to be. An
    /// event is one a move, the deepest: such a pose adds nothing to it. Most of the way straight
    /// up (along a floor cut too deep), most of it straight in (along a wall), or both alike.
    fn past(found: f64, tol: f64) -> Allowed {
        let deep = found + DEEPER_BY * tol;
        let most = found + DEEPER_BY / 2.0 * tol;
        // Under the whole by a hair, so that rounding never makes the two more than `deep`.
        let rest = 0.999 * ((deep - most) * (deep + most)).max(0.0).sqrt();
        let even = std::f64::consts::FRAC_1_SQRT_2 * deep;
        Allowed { deep, ball: most, shrinks: [(most, rest), (rest, most), (even, even)], thin: tol }
    }
}

/// How many times [`PartPlan::part_misses_shrunk`] halves a band of the shank or holder a
/// cylinder test did not clear, and [`PartPlan::cleared_whole`] a band of the flutes no wider at
/// its top than at its foot (up to 16 bands).
const WHOLE_POSE_BANDS: u32 = 4;

/// How thin [`PartPlan::cleared_whole`] halves a band of the flutes a cylinder test did not
/// clear, as a share of the tolerance. A corner radius on a slope touches the part at one height,
/// and a band is as wide all through as at its top: on a slope near flat only one thinner than
/// what the flutes are shrunk by clears it. A band the flutes are as wide all through is halved
/// [`WHOLE_POSE_BANDS`] times at most: thinner gains nothing.
const WHOLE_FLUTES_BAND: f64 = 0.25;

/// The most bands [`PartPlan::cleared_whole`] asks at one pose for one shrink before the pose is
/// searched instead. A corner on a slope takes some dozens. A tool that widens all the way up,
/// lying flush on a face as steep as its side, takes a thousand or so, still a ninth of what the
/// search costs (a 90° chamfer mill on a 7 mm chamfer); this only ends a very long one.
const WHOLE_FLUTES_MOST: u32 = 4096;

/// The most bands [`PartPlan::part_misses_shrunk`] asks for one shrink before the pose is searched
/// instead: a cone passing over an edge takes a dozen or two.
const WHOLE_CONE_MOST: u32 = 256;

/// The most cells one pose's search may open.
const MAX_CELLS: usize = 400_000;

/// How many cells one pose's search opens before it asks how deep the pose can be at all
/// ([`PartPlan::no_deeper`]): most searches are over by then.
const CELLS_FIRST: usize = 64;

/// How many cells a search opens before it asks that again, where it was of no help on the move.
const CELLS_LONG: usize = 8192;

/// How many cells more the poses of a piece open, together, where a pose can be no deeper than its
/// search would leave open anyway, but by what is found can't be said to gouge: so a hit just past
/// the tolerance is found without every pose of a long pass being searched all over for one.
const CELLS_TO_FIND: usize = 2048;

/// And how many more with every pose of it.
const CELLS_A_POSE: usize = 64;

/// How many times [`PartPlan::no_deeper`] doubles the depth it tries, up from the tolerance.
const DEEPER_TRIES: u32 = 12;

/// How many poses [`PartPlan::deepest_ahead`] looks at.
const POSES_AHEAD: usize = 5;

/// The most work one piece of a long toolpath takes ([`work`]): the rest of its poses are then not
/// checked, and their moves said to be. A piece with the tool a hair into the part at every pose
/// takes some 100,000. A toolpath of few pieces has an even share of [`PartCheckOptions::most_work`] for each.
const PIECE_WORK: u64 = 500_000;

/// How few pieces [`PartCheckOptions::most_work`] is shared over: one short move by itself stops in good time.
const FEWEST_SHARES: u64 = 8;

/// What share of [`PartCheckOptions::most_work`] the solid may take over one pose.
const POSE_SHARE: u64 = 75;

/// How many pieces go together where what they took is held against [`PartCheckOptions::most_work`].
const PIECES_COUNTED: usize = 32;

/// Why a move past either is not checked.
const TOO_LONG: &str = "checking it would take too long";

/// How many cells' centres are asked of the solid at once.
const BATCH: usize = 32;

/// And once only the deepest place is looked for.
const BATCH_DOWN: usize = 4;

/// What a piece may still spend on looking for something deep enough to tell of.
#[derive(Clone, Copy, Default)]
struct Hunt {
    /// How many cells more ([`CELLS_TO_FIND`]).
    more: usize,
    /// How many poses it ran out on ([`PartReport::looks_ended`]).
    ended: u64,
}

/// The least signed distance from the surfaces to `obstacle`, found to within `tol` (never below
/// the true least distance, at most `tol` above it; `tol` is the search's resolution) by branch and
/// bound (a cell is opened only while it could hold a point nearer than the best so far), and
/// capped at `limit`. Once something within `tol` of touching is found, the answer only has to
/// say whether the surfaces go deeper than `touch`: a true least distance between `-touch` and
/// `tol` is then answered by any value from it up to `tol`.
///
/// `floor` says, asked once the search has grown long, a value the least distance is surely not
/// below, and may leave it unsaid until it is asked again (`true`) by a search far longer. A tool
/// a hair past a floor or into a wall is as deep all along it, so no part of it says that the
/// rest is no deeper until the parts are as small as the resolution; the whole tool, shrunk by a
/// little more than that depth, says it at once.
///
/// The cells searched are counted in `cells`. Those that only go on looking for something deep
/// enough to tell of are taken from `hunt`. Past `most` work asked of the obstacle the search
/// gives up. `floor` is asked once `first` cells are opened.
fn least_distance(
    obstacle: &dyn Obstacle,
    surfaces: &[Surface],
    frame: &Frame,
    radial: f64,
    axial: f64,
    tol: f64,
    touch: f64,
    limit: f64,
    floor: &dyn Fn(bool, &mut u64) -> Option<f64>,
    (cells, hunt, most, first): (&mut u64, &mut Hunt, u64, usize),
    cancel: &dyn Fn() -> bool,
) -> Result<Option<f64>, SimError> {
    let mut best = limit;
    let mut least = f64::NEG_INFINITY;
    // How much deeper than what is found a cell must go to be opened. Where no point can be deeper
    // than what is found but by `tol`, only something deep enough to tell of is still looked for.
    let near_enough = |best: f64, least: f64| least >= best - tol;
    let enough = |best: f64, least: f64| if near_enough(best, least) && best >= -touch { -touch } else { best - tol };
    // (surface, s0, s1, θ0, θ1, the least the cell can hold as far as known)
    let mut stack: Vec<(usize, f64, f64, f64, f64, f64)> = Vec::new();
    for (k, surface) in surfaces.iter().enumerate() {
        // A flat disc is answered whole when the solid can (a flat of the tool lying on a flat of
        // the part leaves branch and bound nothing to prune).
        if let Surface::Ring { h, r_in, r_out, down, corner } = *surface
            && r_in <= 0.0
        {
            let r_out = Surface::ring_out(r_in, r_out, corner, radial);
            let centre = frame.tip + frame.axis * if down { h - axial } else { h + axial };
            if let Some(answer) = obstacle.min_over_disc(centre, frame.axis, r_out) {
                let d = answer?;
                if !d.is_finite() {
                    return Err(SimError::Obstacle(crate::ObstacleError::Failed(format!("signed distance {d}"))));
                }
                *cells += 1;
                best = best.min(d);
                continue;
            }
        }
        for q in 0..8 {
            let t0 = std::f64::consts::TAU * q as f64 / 8.0;
            stack.push((k, 0.0, 1.0, t0, t0 + std::f64::consts::TAU / 8.0, f64::NEG_INFINITY));
        }
    }
    let mut opened = 0usize;
    let mut asks = [first, CELLS_LONG].into_iter().peekable();
    // Where on the tool the least was found.
    let mut deepest: Option<Place> = None;
    // How far it is from there, also where that is further than `limit`.
    let mut nearest = f64::INFINITY;
    let point = |k: usize, at: [f64; 2]| {
        let surface = surfaces.get(k)?;
        Some((surface_point(surface, at[0], at[1], radial, axial, frame), surface_rates(surface, radial, axial)))
    };
    // What was left of `hunt`, given back by a search that came to its end: only those cut short use it up.
    let had = hunt.more;
    // And the least once followed down from there.
    let mut followed = f64::INFINITY;
    let before = work::done();
    // Cells are measured in batches (their centres asked of the solid together, which a
    // kernel-backed solid answers with one classification), then handled one by one as before.
    let mut batch: Vec<(usize, f64, f64, f64, f64, f64)> = Vec::with_capacity(BATCH);
    // Each cell with its centre's distance and its probes' (distance, reach), all asked together.
    type Probed = [Option<(f64, f64)>; 2];
    let mut ready: Vec<((usize, f64, f64, f64, f64, f64), f64, Probed)> = Vec::new();
    loop {
        if ready.is_empty() {
            if let Some(at) = asks.next_if(|&at| opened >= at && !near_enough(best, least))
                && let Some(deep) = floor(at > first, cells)
            {
                least = deep.max(f64::MIN);
                // Now it is the deepest place that is looked for, and nothing else: down from the
                // cells that can hold it, one way at a time.
                stack.sort_by(|a, b| b.5.total_cmp(&a.5));
            }
            // No deeper than what is found, to the resolution: looked for a while longer where
            // nothing found is deep enough to tell of.
            if near_enough(best, least) {
                // Down from the deepest place found first: what is deep enough is mostly beside it.
                if best >= -touch
                    && (followed.is_infinite() || hunt.more == 0)
                    && let Some(from) = deepest.filter(|_| nearest < followed - tol / 8.0)
                {
                    followed = downhill(obstacle, surfaces.len(), &point, from, nearest, tol / 4.0, cells)?;
                    if followed < -touch {
                        best = best.min(followed);
                    }
                }
                if best < -touch {
                    break;
                }
                if hunt.more == 0 {
                    hunt.ended += u64::from(least < -touch);
                    break;
                }
                hunt.more = hunt.more.saturating_sub(BATCH);
            }
            batch.clear();
            while batch.len() < if least > f64::MIN && !near_enough(best, least) { BATCH_DOWN } else { BATCH } {
                let Some(cell) = stack.pop() else { break };
                // Bounded when it was split off, and nothing nearer than that can be found in it.
                if cell.5 >= enough(best, least) {
                    continue;
                }
                batch.push(cell);
            }
            if batch.is_empty() {
                hunt.more = had;
                break;
            }
            // One pose can open many cells (a tool lying along a wall of a kernel-backed part):
            // a stop is heard inside it, not only between poses. Asked before every batch: beside a
            // face without facets one batch alone can take a good part of a second.
            if cancel() {
                return Ok(None);
            }
            // The points asked: each cell's centre, then its probes (a flat of the tool on a flat
            // of the part is bounded far closer from a point off the cell), all in one batch.
            let mut points: Vec<Vec3> = Vec::with_capacity(batch.len() * 3);
            let mut reaches: Vec<[Option<f64>; 2]> = Vec::with_capacity(batch.len());
            for &(k, s0, s1, t0, t1, _) in &batch {
                let Some(surface) = surfaces.get(k) else {
                    points.push(frame.tip);
                    reaches.push([None, None]);
                    continue;
                };
                let centre = surface_point(surface, (s0 + s1) / 2.0, (t0 + t1) / 2.0, radial, axial, frame);
                points.push(centre);
                let (rs, rt) = surface_rates(surface, radial, axial);
                let mut far = [None, None];
                for (slot, probe) in far.iter_mut().zip(probes(surface, centre, frame, rs * (s1 - s0), rt * (t1 - t0), tol)) {
                    if let Some((at, reach)) = probe {
                        points.push(at);
                        *slot = Some(reach);
                    }
                }
                reaches.push(far);
            }
            let ds = obstacle.signed_distances(&points)?;
            if ds.len() != points.len() {
                return Err(SimError::Obstacle(crate::ObstacleError::Failed(format!("{} distances for {} points", ds.len(), points.len()))));
            }
            *cells += (points.len() - batch.len()) as u64;
            let mut ds = ds.into_iter();
            let mut answered = Vec::with_capacity(batch.len());
            for (&cell, far) in batch.iter().zip(&reaches) {
                let d = ds.next().unwrap_or(f64::NAN);
                let mut probed: Probed = [None, None];
                for (slot, reach) in probed.iter_mut().zip(far) {
                    if let Some(reach) = reach {
                        *slot = ds.next().map(|dp| (dp, *reach));
                    }
                }
                answered.push((cell, d, probed));
            }
            // Handled in the order they came off the stack.
            ready.extend(answered.into_iter().rev());
        }
        let Some(((k, s0, s1, t0, t1, known), d, probed)) = ready.pop() else { break };
        if known >= enough(best, least) {
            continue;
        }
        opened += 1;
        *cells += 1;
        if opened > MAX_CELLS || work::done().wrapping_sub(before) > most {
            return Err(SimError::TooMuchWork(format!("over {MAX_CELLS} surface cells at one pose: raise the tolerance")));
        }
        let Some(surface) = surfaces.get(k) else { continue };
        let (sm, tm) = ((s0 + s1) / 2.0, (t0 + t1) / 2.0);
        if !d.is_finite() {
            return Err(SimError::Obstacle(crate::ObstacleError::Failed(format!("signed distance {d}"))));
        }
        best = best.min(d);
        if d < nearest {
            nearest = d;
            deepest = Some((k, [sm, tm], [(s1 - s0) / 2.0, (t1 - t0) / 2.0]));
        }
        let (rs, rt) = surface_rates(surface, radial, axial);
        let (ls, lt) = (rs * (s1 - s0), rt * (t1 - t0));
        // No point of the cell is further from its centre than this.
        // (The parameters are orthogonal, so the straight line in (s, θ) from the centre to a
        // corner is no longer on the surface than this.)
        let reach = ls.hypot(lt) / 2.0;
        let low = known.max(d - reach);
        // Once the tool touches (within the resolution), a cell that cannot go deeper than
        // `touch` changes nothing that is reported.
        if low >= enough(best, least) || reach < if near_enough(best, least) { touch.min(tol) } else { tol } || (best <= tol && low >= -touch) {
            continue;
        }
        // A flat of the tool lying on or over a flat of the part, its side along a wall, its foot
        // on a floor: the distance is the same all over the cell (or all along it), and the
        // distance at its centre less its reach clears it only once it is as small as the
        // resolution. The solid's distance from a point well off the cell bounds it far closer.
        let mut low = low;
        for (dp, far) in probed.into_iter().flatten() {
            if dp.is_finite() {
                low = low.max(dp - far);
            }
        }
        if low >= enough(best, least) || (best <= tol && low >= -touch) {
            continue;
        }
        // The halves either way. Where the solid bounds a box, split the way that clears the
        // most (a flank cell lying along a wall is split across the wall, not along it; one
        // whose foot rests on a floor is split along the axis), and give each half its bound.
        let halves = [((s0, sm), (t0, t1)), ((sm, s1), (t0, t1)), ((s0, s1), (t0, tm)), ((s0, s1), (tm, t1))];
        let mut lows = [f64::NEG_INFINITY; 4];
        for (l, (hs, ht)) in lows.iter_mut().zip(halves) {
            let (bmin, bmax) = cell_box(surface, hs, ht, radial, axial, frame);
            match obstacle.box_bounds(bmin, bmax) {
                Some(b) => *l = b?.0.max(low),
                None => break,
            }
        }
        let (by_s, by_t) = (lows[0].max(lows[1]), lows[2].max(lows[3]));
        let split_s = if lt < tol / 2.0 {
            true
        } else if ls < tol / 2.0 || by_t > by_s {
            false
        } else {
            by_s > by_t || ls >= lt
        };
        let pick = if split_s { 0 } else { 2 };
        // In a long search the half that can go deeper is opened first: the sooner the deepest is
        // found, the more of the rest is left closed.
        let deeper_last = least > f64::MIN && lows.get(pick) < lows.get(pick + 1);
        for i in if deeper_last { [pick + 1, pick] } else { [pick, pick + 1] } {
            if let (Some(((a, b), (c, e))), Some(&l)) = (halves.get(i), lows.get(i)) {
                stack.push((k, *a, *b, *c, *e, l.max(low)));
            }
        }
    }
    // What is told is as deep as the tool goes there, not as deep as the middle of a cell is.
    if let Some(from) = deepest.filter(|_| best < -touch && least < best - tol / 8.0) {
        best = best.min(downhill(obstacle, surfaces.len(), &point, from, best, tol / 8.0, cells)?);
    }
    Ok(Some(best))
}

/// The most rounds [`downhill`] goes on for.
const DOWNHILL: usize = 64;

/// A place on the tool: the surface, its two parameters there and half as far as to step each way.
type Place = (usize, [f64; 2], [f64; 2]);

/// The least distance near the place `from` on the tool, no more than `best`, which it has:
/// from there to whichever side is nearer, in longer steps while one is and shorter where none is,
/// down to steps of `fine` mm, and over the edge of a surface onto the one that goes on from it (a
/// corner radius is several bands). A place in doubt ([`doubt`]) is taken as clear of the solid,
/// however deep it is said to be: the search itself tells of those. `point` is the point at a
/// place and `rates` how far a step of one goes along each of its two ways, for each of the
/// `count` surfaces.
fn downhill(
    obstacle: &dyn Obstacle,
    count: usize,
    point: &dyn Fn(usize, [f64; 2]) -> Option<(Vec3, (f64, f64))>,
    from: Place,
    mut best: f64,
    fine: f64,
    cells: &mut u64,
) -> Result<f64, SimError> {
    // Only where it is sure to be nearer: from a place in doubt to the next, all along a line the
    // part can't tell its sides on, it would go as far as they go, past where the tool is in it.
    let _clear = doubt::taken_as_clear(f64::INFINITY);
    let (mut k, mut at, mut half) = from;
    // The surfaces it has been over the edge of.
    let mut left: Vec<usize> = Vec::new();
    for _ in 0..DOWNHILL {
        let Some((here, rates)) = point(k, at) else { break };
        if (rates.0 * half[0]).max(rates.1 * half[1]) < fine {
            left.push(k);
            // One that begins or ends where this one does.
            let next = (0..count).filter(|n| !left.contains(n)).find_map(|n| {
                let ends = [0.0, 1.0].into_iter().filter(|&s| point(n, [s, at[1]]).is_some_and(|(p, _)| p.dist(here) <= SAME_PLACE));
                ends.map(|s| (n, s)).next()
            });
            let Some((n, s)) = next.filter(|_| at[0] <= 0.0 || at[0] >= 1.0) else { break };
            // In small steps at first: it mostly goes no further down there.
            let along = point(n, [s, at[1]]).map_or(1.0, |(_, rates)| rates.0);
            (k, at, half) = (n, [s, at[1]], [(4.0 * fine / along.max(fine)).min(0.5), half[1]]);
            continue;
        }
        // Along the surface only as far as it goes; round it there is no end.
        let s = |s: f64| s.clamp(0.0, 1.0);
        let [a, b] = half;
        let sides = [[s(at[0] - a), at[1]], [s(at[0] + a), at[1]], [at[0], at[1] - b], [at[0], at[1] + b]];
        *cells += sides.len() as u64;
        let points: Vec<Vec3> = sides.iter().filter_map(|&at| Some(point(k, at)?.0)).collect();
        let ds = obstacle.signed_distances(&points)?;
        match sides.into_iter().zip(ds).filter(|(_, d)| d.is_finite() && *d < best).min_by(|a, b| a.1.total_cmp(&b.1)) {
            // Longer steps while it goes on down: the cell it starts from can be far smaller than the way there.
            Some((side, d)) => (at, best, half) = (side, d, [(2.0 * half[0]).min(0.5), (2.0 * half[1]).min(1.0)]),
            None => half = half.map(|h| h / 2.0),
        }
    }
    Ok(best)
}

/// Two points of the tool's outline nearer than this are the same, mm.
const SAME_PLACE: f64 = 1e-6;

/// The range of `cos` over `[a, b]`.
fn cos_range(a: f64, b: f64) -> (f64, f64) {
    let (ca, cb) = (a.cos(), b.cos());
    let (mut lo, mut hi) = (ca.min(cb), ca.max(cb));
    // A multiple of 2π inside gives the top, an odd multiple of π the bottom.
    if (b - a) >= std::f64::consts::TAU || (a / std::f64::consts::TAU).ceil() * std::f64::consts::TAU <= b {
        hi = 1.0;
    }
    let k = ((a - std::f64::consts::PI) / std::f64::consts::TAU).ceil();
    if (b - a) >= std::f64::consts::TAU || std::f64::consts::PI + k * std::f64::consts::TAU <= b {
        lo = -1.0;
    }
    (lo, hi)
}

/// The range of `x·y` for `x` in `a` and `y` in `b`.
fn mul_range(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    let p = [a.0 * b.0, a.0 * b.1, a.1 * b.0, a.1 * b.1];
    (p.iter().copied().fold(f64::INFINITY, f64::min), p.iter().copied().fold(f64::NEG_INFINITY, f64::max))
}

/// A box holding every point of a surface cell (`s` in `s`, `θ` in `t`): the cell's height and
/// radius ranges about the axis, taken apart (a slightly larger box, never a smaller one).
fn cell_box(surface: &Surface, s: (f64, f64), t: (f64, f64), radial: f64, axial: f64, frame: &Frame) -> (Vec3, Vec3) {
    let span = |a: f64, b: f64| (a.min(b), a.max(b));
    let (h, rho) = match *surface {
        Surface::Side(Piece::Frustum { h0, h1, r0, r1 }) => {
            let (dh, dr) = (h1 - h0, r1 - r0);
            let len = dh.hypot(dr).max(1e-300);
            let (nh, nr) = (-dr / len, dh / len);
            (span(h0 + dh * s.0 + nh * axial, h0 + dh * s.1 + nh * axial), span(r0 + dr * s.0 + nr * radial, r0 + dr * s.1 + nr * radial))
        }
        Surface::Side(Piece::Sphere { hc, radius, h0, h1 }) => {
            let (p0, p1) = (((h0 - hc) / radius).clamp(-1.0, 1.0).asin(), ((h1 - hc) / radius).clamp(-1.0, 1.0).asin());
            let (a, b) = span(p0 + (p1 - p0) * s.0, p0 + (p1 - p0) * s.1);
            // φ stays within ±π/2, where sin rises and cos peaks at 0.
            let sin = (a.sin(), b.sin());
            let cos = (a.cos().min(b.cos()), if a <= 0.0 && b >= 0.0 { 1.0 } else { a.cos().max(b.cos()) });
            let hh = mul_range(sin, (radius + axial, radius + axial));
            let rr = mul_range(cos, (radius + radial, radius + radial));
            ((hc + hh.0, hc + hh.1), rr)
        }
        Surface::Ring { h, r_in, r_out, down, corner } => {
            let r_out = Surface::ring_out(r_in, r_out, corner, radial);
            let hh = if down { h - axial } else { h + axial };
            ((hh, hh), span(r_in + (r_out - r_in) * s.0, r_in + (r_out - r_in) * s.1))
        }
        Surface::Skirt { h, r, nh, nr } => {
            let (a, rr) = Surface::skirt_at(h, r, nh, nr, s.0, radial, axial);
            let (b, _) = Surface::skirt_at(h, r, nh, nr, s.1, radial, axial);
            (span(a, b), (rr, rr))
        }
    };
    let coord = |i: usize| -> (f64, f64) {
        let pick = |v: Vec3| [v.x, v.y, v.z].get(i).copied().unwrap_or(0.0);
        let (a, e1, e2, o) = (pick(frame.axis), pick(frame.e1), pick(frame.e2), pick(frame.tip));
        let amp = e1.hypot(e2);
        let phase = e2.atan2(e1);
        let c = cos_range(t.0 - phase, t.1 - phase);
        let round = mul_range(rho, (amp * c.0, amp * c.1));
        let up = mul_range(h, (a, a));
        (o + up.0 + round.0 - 1e-9, o + up.1 + round.1 + 1e-9)
    };
    let (x, y, z) = (coord(0), coord(1), coord(2));
    (Vec3::new(x.0, y.0, z.0), Vec3::new(x.1, y.1, z.1))
}

fn overlaps(a: (Vec3, Vec3), b: (Vec3, Vec3), margin: f64) -> bool {
    a.0.x <= b.1.x + margin
        && b.0.x <= a.1.x + margin
        && a.0.y <= b.1.y + margin
        && b.0.y <= a.1.y + margin
        && a.0.z <= b.1.z + margin
        && b.0.z <= a.1.z + margin
}

/// Checks `toolpath` with `tool` against the part and the fixtures (either may be absent): flutes
/// in the part on a feed move are a gouge (the flutes grown by the stock to leave), anything else
/// in the part or any part of the tool in a fixture is a collision. Also measures each move's
/// least clearance from the flutes to the part.
///
/// Every pose is searched to the resolution (the obstacle's distance is exact in sign and
/// 1-Lipschitz, so a surface cell is cleared only when it cannot hold a point nearer than what was
/// found); between poses the check samples at `pose_step`.
///
/// # Errors
/// [`SimError`] for a tool or option that cannot be checked, or past the work caps. A move that
/// cannot be followed, or where the part or a fixture fails to answer, is not an error: it is
/// listed in [`PartReport::left_out`] and the check goes on.
pub fn check_part(
    toolpath: &Toolpath,
    tool: &Tool,
    part: Option<&dyn Obstacle>,
    fixtures: Option<&dyn Obstacle>,
    options: &PartCheckOptions,
) -> Result<PartReport, SimError> {
    check_part_cancellable(toolpath, tool, part, fixtures, options, &|| false)
}

/// The place on the flutes of `tool`, its tip at `tip` along unit `axis` and grown by the stock to
/// leave in `options`, that is deepest in `part`, and the part's signed distance there: for the log
/// beside a gouge. Looked for on a grid and then closer round the best of it, so another place may
/// be a hair deeper. `None` for a tool or a part that cannot be measured.
#[must_use]
pub fn deepest_place(tool: &Tool, options: &PartCheckOptions, tip: [f64; 3], axis: [f64; 3], part: &dyn Obstacle) -> Option<(Vec3, f64)> {
    const ALONG: u32 = 12;
    const ROUND: u32 = 96;
    let cutter = Cutter::from_tool(tool).ok()?;
    let frame = Frame::new(Vec3::new(tip[0], tip[1], tip[2]), Vec3::new(axis[0], axis[1], axis[2]).normalized()?);
    let mut best: Option<(Vec3, f64)> = None;
    for surface in surfaces(&cutter, ToolPart::Flutes) {
        let at =
            |(s, t): (f64, f64)| surface_point(&surface, s.clamp(0.0, 1.0), t, options.radial_stock_to_leave, options.axial_stock_to_leave, &frame);
        let (mut step_s, mut step_t) = (1.0 / f64::from(ALONG), std::f64::consts::TAU / f64::from(ROUND));
        let mut grid: Vec<(f64, f64)> = (0..=ALONG).flat_map(|i| (0..ROUND).map(move |k| (f64::from(i) * step_s, f64::from(k) * step_t))).collect();
        for _ in 0..4 {
            let points: Vec<Vec3> = grid.iter().map(|&c| at(c)).collect();
            let found = part.signed_distances(&points).ok()?;
            let (i, d) = found.into_iter().enumerate().filter(|(_, d)| d.is_finite()).min_by(|a, b| a.1.total_cmp(&b.1))?;
            let (&(s, t), &p) = (grid.get(i)?, points.get(i)?);
            if best.is_none_or(|(_, b)| d < b) {
                best = Some((p, d));
            }
            (step_s, step_t) = (step_s / 4.0, step_t / 4.0);
            grid = (-4..=4).flat_map(|i| (-4..=4).map(move |k| (s + f64::from(i) * step_s, t + f64::from(k) * step_t))).collect();
        }
    }
    best
}

/// How many poses [`check_part_cancellable`] checks between asking its `cancel`.
pub const CANCEL_EVERY_POSES: usize = 16;

/// [`check_part`], asking `cancel` before the first pose, every [`CANCEL_EVERY_POSES`] poses
/// after it and every few batches of cells inside one pose's search (a pose along a wall can
/// open many); once it answers true the check stops and the report says
/// [`PartReport::cancelled`].
///
/// # Errors
/// As [`check_part`].
pub fn check_part_cancellable(
    toolpath: &Toolpath,
    tool: &Tool,
    part: Option<&dyn Obstacle>,
    fixtures: Option<&dyn Obstacle>,
    options: &PartCheckOptions,
    cancel: &dyn Fn() -> bool,
) -> Result<PartReport, SimError> {
    let mut plan = PartPlan::new(toolpath, tool, options)?;
    // Cut where [`check_part_on_cores`] cuts them, so both give one report (what is known of a
    // move's depth starts afresh with each piece).
    let mut runs = Vec::new();
    let pieces = plan.pieces(POSES_PER_PIECE);
    plan.look_first(pieces.len(), (part, None), fixtures, cancel);
    for piece in pieces {
        let found = plan.check(&piece, (part, None), fixtures, cancel);
        let cancelled = found.cancelled;
        runs.push(found);
        if cancelled {
            break;
        }
    }
    runs.insert(0, std::mem::take(&mut plan.looked));
    let mut report = plan.report(toolpath, runs);
    plan.measure_down(&mut report, toolpath, (part, fixtures), cancel);
    Ok(report)
}

/// How many poses one piece of [`check_part_on_cores`] holds at most: small enough that every core
/// gets several (a long pass where the tool touches the part costs far more per pose than a
/// rapid above it, so pieces of equal length are not of equal work), large enough that handing
/// one out costs nothing next to it.
const POSES_PER_PIECE: usize = 256;
/// A toolpath with poses enough is cut in at least this many pieces ([`PartPlan::pieces`]).
const MIN_PIECES: usize = 64;
/// Where along a long move [`PartPlan::look_first`] looks, in quarters of it and in this order.
const LOOKED_FIRST: [usize; 3] = [2, 1, 3];
/// No piece is cut smaller than this many poses to make [`MIN_PIECES`].
const MIN_PIECE_POSES: usize = 16;

/// [`check_part_cancellable`] spread over the machine's cores (`solidcraft_cam_par`): the poses are
/// cut into pieces in path order, each piece is checked on its own, and what they found is put
/// together in path order, so the report is the one a single core gives, whatever the number of
/// cores. `cancel` is asked on the calling thread between the pieces it takes itself; once it
/// answers true no piece starts and the pieces running stop within a few batches of cells.
///
/// # Errors
/// As [`check_part`].
pub fn check_part_on_cores(
    toolpath: &Toolpath,
    tool: &Tool,
    part: Option<&(dyn Obstacle + Sync)>,
    fixtures: Option<&(dyn Obstacle + Sync)>,
    options: &PartCheckOptions,
    cancel: &dyn Fn() -> bool,
) -> Result<PartReport, SimError> {
    check_part_in_pieces(toolpath, tool, PartSeen { part, to_flutes: None }, fixtures, options, cancel, POSES_PER_PIECE)
}

/// The part as [`check_part_in_pieces`] measures it: the flutes may see it with the material they
/// are asked to take gone (a tap's own thread), everything above them sees it as modelled.
#[derive(Clone, Copy, Default)]
pub(crate) struct PartSeen<'a> {
    pub part: Option<&'a (dyn Obstacle + Sync)>,
    /// What the flutes see instead of `part`.
    pub to_flutes: Option<&'a (dyn Obstacle + Sync)>,
}

/// [`check_part_on_cores`] for an operation asked to take material off the part (`cuts`: a tap's
/// thread, a hole chamfer): only the flutes may be in it. The shank, a neck and the holder are
/// checked against the part as modelled, so a tap's shank wider than its drilled hole is a hit
/// however wide the thread is (Verify Vera, 2026-12-23).
///
/// # Errors
/// As [`check_part`].
pub fn check_part_with_cuts(
    toolpath: &Toolpath,
    tool: &Tool,
    part: &(dyn Obstacle + Sync),
    cuts: &crate::HoleCuts,
    fixtures: Option<&(dyn Obstacle + Sync)>,
    options: &PartCheckOptions,
    cancel: &dyn Fn() -> bool,
) -> Result<PartReport, SimError> {
    let less = crate::Less { solid: part, cut: cuts };
    check_part_in_pieces(toolpath, tool, PartSeen { part: Some(part), to_flutes: Some(&less) }, fixtures, options, cancel, POSES_PER_PIECE)
}

/// [`check_part_on_cores`] with pieces of about `per_piece` poses.
pub(crate) fn check_part_in_pieces(
    toolpath: &Toolpath,
    tool: &Tool,
    part: PartSeen<'_>,
    fixtures: Option<&(dyn Obstacle + Sync)>,
    options: &PartCheckOptions,
    cancel: &dyn Fn() -> bool,
    per_piece: usize,
) -> Result<PartReport, SimError> {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    let mut plan = PartPlan::new(toolpath, tool, options)?;
    let pieces = plan.pieces(per_piece.max(1));
    plan.piece_work = (options.most_work / (pieces.len() as u64).max(FEWEST_SHARES)).max(PIECE_WORK).min(options.most_work);
    let seen_first = (part.part.map(|p| p as &dyn Obstacle), part.to_flutes.map(|p| p as &dyn Obstacle));
    plan.look_first(pieces.len(), seen_first, fixtures.map(|f| f as &dyn Obstacle), cancel);
    let stop = AtomicBool::new(cancel());
    let stopped = || stop.load(Ordering::Relaxed);
    // The calling thread only keeps watch: `cancel` can be asked on it alone, and a piece can run
    // for minutes, so a stop asked while every piece is out must still reach them (George,
    // 2026-12-09: the check went on for minutes after Stop).
    let lots: Vec<_> = pieces.chunks(PIECES_COUNTED).collect();
    // What the pieces done of each lot took. A lot is left out once those before it took all there
    // is: seen while they run, never waited for, and settled by the whole sums when all are done.
    let taken: Vec<AtomicU64> = lots.iter().map(|_| AtomicU64::new(0)).collect();
    let used_up = |lot: usize| {
        let before = taken.iter().take(lot).fold(plan.looked.work, |sum, t| sum.saturating_add(t.load(Ordering::Relaxed)));
        before >= options.most_work
    };
    let run = solidcraft_cam_par::try_map_polled(
        pieces.len(),
        |k| {
            let lot = k / PIECES_COUNTED;
            if used_up(lot) {
                return Ok::<Found, std::convert::Infallible>(Found::default());
            }
            let poses = pieces.get(k).map_or(&[][..], Vec::as_slice);
            let seen = (part.part.map(|p| p as &dyn Obstacle), part.to_flutes.map(|p| p as &dyn Obstacle));
            let found = plan.check(poses, seen, fixtures.map(|f| f as &dyn Obstacle), &stopped);
            if let Some(t) = taken.get(lot) {
                t.fetch_add(found.work, Ordering::Relaxed);
            }
            Ok(found)
        },
        &mut || {
            if !stopped() && cancel() {
                stop.store(true, Ordering::Relaxed);
            }
        },
    );
    let mut found = match run {
        Ok(found) => found,
        Err(e) => match e {},
    };
    // A piece of a lot left out may have been begun before that was known: its answer is not told,
    // so that the same moves are checked on any number of cores.
    if let Some(first) = (0..lots.len()).find(|&lot| used_up(lot)) {
        found.truncate(first * PIECES_COUNTED);
        found.extend(lots.iter().skip(first).map(|lot| plan.not_checked(lot.iter().flatten())));
    }
    found.insert(0, std::mem::take(&mut plan.looked));
    let mut report = plan.report(toolpath, found);
    let flutes = part.to_flutes.or(part.part);
    plan.measure_down(&mut report, toolpath, (flutes.map(|p| p as &dyn Obstacle), fixtures.map(|f| f as &dyn Obstacle)), cancel);
    Ok(report)
}

/// The most a move goes sideways, to its way down the tool's axis, to count as going down.
const DOWN_SIDEWAYS: f64 = 0.1;

/// How many times [`went_in`] asks the solid along one move, at most: a center that grazes a wall
/// all the way is not in it by any length worth telling.
const DOWN_ASKS: usize = 4000;

/// How many of those may ask for a face's true place, which can cost the exact part.
const DOWN_EXACT: usize = 16;

/// How far a point going from `from` to `to` travels inside `solid`, mm, to within `tol`. `None`
/// when that can't be told, or `cancel` says so.
fn went_in(solid: &dyn Obstacle, from: Vec3, to: Vec3, tol: f64, cancel: &dyn Fn() -> bool) -> Option<f64> {
    let length = from.dist(to);
    // The point crosses no face nearer than the solid says one is; each crossing is stepped over
    // in half the tolerance.
    let least = tol * 0.5;
    let (mut at, mut inside) = (0.0, 0.0);
    // The step before: how long, and how deep the solid was where it began.
    let (mut last, mut before) = (0.0_f64, f64::INFINITY);
    for asked in 0..DOWN_ASKS {
        if at >= length || cancel() {
            break;
        }
        let p = from.lerp(to, at / length);
        // A solid on facets says a face is nearer than it is by up to its own margin, which would
        // count as depth: which side of the face the point is on is asked for.
        let d = if asked < DOWN_EXACT { solid.signed_distance_over(p, 0.0) } else { solid.signed_distance(p) };
        let d = d.ok().filter(|d| d.is_finite())?;
        // The step before went over a face: only the part of it inside counts, no more of it
        // than the face is away.
        if d < 0.0 && before >= 0.0 {
            inside += last.min(-d);
        } else if d >= 0.0 && before < 0.0 {
            inside -= last.min(d);
        }
        let step = d.abs().max(least).min(length - at);
        if d < 0.0 {
            inside += step;
        }
        at += step;
        (last, before) = (step, d);
    }
    (at >= length).then_some(inside)
}

/// How many poses of a move the part check asks to clear at once at first, at least and at most.
const STRETCH_FIRST: usize = 32;
const STRETCH_LEAST: usize = 4;
const STRETCH_MOST: usize = 1024;

/// How many poses the part check looks at by themselves, at most, before it asks a stretch again:
/// along a wall at no distance none is ever clear, and asking costs as much as a pose.
const STRETCH_WAIT: usize = 64;

/// Where one part of the tool has got to along a move ([`PartPlan::clear_ahead`]).
#[derive(Clone, Copy, Debug)]
struct Ahead {
    /// The first pose the last answer does not cover.
    next: usize,
    /// How many poses to ask at once next; 0 when the last stretch could not be shown clear, and
    /// the poses before `next` are looked at by themselves.
    ask: usize,
    /// How many to look at by themselves after the next stretch that is not clear.
    wait: usize,
}

/// How far a tool goes to either side of a pose without turning, along its axis and square to it.
#[derive(Clone, Copy, Debug, Default)]
struct Travel {
    along: f64,
    across: f64,
}

impl Travel {
    fn none(self) -> bool {
        self.along == 0.0 && self.across == 0.0
    }
}

/// A part check worked out before any pose is checked: the tool, the options and the poses.
pub(crate) struct PartPlan {
    cutter: Cutter,
    by_part: Vec<(ToolPart, Vec<Surface>)>,
    tol: f64,
    resolution: f64,
    limit: f64,
    radial: f64,
    axial: f64,
    cap: usize,
    /// The most work one piece takes, and one pose.
    piece_work: u64,
    pose_work: u64,
    /// [`PartCheckOptions::least_alone`].
    least_alone: bool,
    flutes_on_feeds: bool,
    /// Per move: whether it removes material as the strategy made it against the part (a cut,
    /// or a move not tagged), so `flutes_on_feeds` off may leave its flutes out. Links, leads,
    /// ramps, plunges and retracts are never left out: they are routed, not cut against the part.
    cut_moves: Vec<bool>,
    /// The shank is no wider than the flutes: on a move made against the part it stays inside
    /// the column over the flutes, which the 3D strategies keep clear of the part (their cutter
    /// is open upward, `cam_surface::stack`), so it is left out with them.
    shank_in_flutes: bool,
    /// The tool is the one the 3D strategies prove whole: on a move made against the part,
    /// every piece of it (flutes, shank and holder) was proved clear of every face of the part
    /// bodies as the toolpath was made (`cam_surface::verify`), so none is searched again.
    whole_tool_proved: bool,
    /// Per span, for a retract straight up out of the feed move before it by a tool that widens
    /// up its whole length ([`Cutter::widens_whole`]): the column its top sweeps (foot, length,
    /// radius). Below its top at the start, the climbing tool stays inside the pose it starts
    /// from, which the feed move checked (or which was cut against the part): only the column is
    /// new, and where the part misses it the climb is not checked again (Sam, 2026-12-20: on the
    /// sample plate, Steep and Shallow's and 3D Contour's retracts, each starting on the part,
    /// took most of their checks).
    climbs: Vec<Option<(Vec3, f64, f64)>>,
    /// Whether each span is a retract straight up out of its own cut, whatever the tool's shape.
    lifts: Vec<bool>,
    /// Per span, for one of `lifts` by flutes that never narrow going up, whatever is over them,
    /// out of a cut whose flutes were looked at: the column the flutes' top sweeps (foot, length,
    /// radius). Below it the flutes go nowhere they did not stand as the cut ended.
    flutes_up: Vec<Option<(Vec3, f64, f64)>>,
    /// The moves of the cuts each lift of `flutes_up` leaves, by the lift's own move.
    cuts_under: BTreeMap<usize, BTreeSet<usize>>,
    /// Each span with how many steps it is checked in (its poses are one more).
    pub(crate) spans: Vec<(Span, usize)>,
    left_out: Vec<MoveLeftOut>,
    /// What a few poses along each long move told before the rest ([`PartPlan::look_first`]).
    looked: Found,
}

/// What a run of poses found.
#[derive(Default)]
struct Found {
    events: Events,
    clearance: BTreeMap<usize, f64>,
    cells: u64,
    /// Moves where the part or a fixture could not answer at some pose (the first reason).
    unanswered: BTreeMap<usize, String>,
    cancelled: bool,
    /// The poses (span and step) looked at with a place in doubt taken as clear of the solid.
    doubted: BTreeSet<(usize, usize)>,
    /// What those hit with every such place taken as in it.
    unsure: Events,
    /// Hits on the way up that are the cut's under the lift, sure and in doubt: told only where
    /// that cut was not answered for.
    cuts_own: Events,
    cuts_own_unsure: Events,
    /// What it took ([`work`]).
    work: u64,
    /// For a move and a kind of event, the most a pose looked at for it can be in, where that is all
    /// its search was left to find out.
    settled: BTreeMap<(usize, (u8, u8)), Allowed>,
    /// Per move and kind of hit, that asking how deep a pose can be at the most told nothing of use.
    no_help: BTreeSet<(usize, (u8, u8))>,
    hunt: Hunt,
}

impl PartPlan {
    pub(crate) fn new(toolpath: &Toolpath, tool: &Tool, options: &PartCheckOptions) -> Result<PartPlan, SimError> {
        let cutter = Cutter::from_tool(tool)?;
        let tol = crate::positive("tolerance", options.tolerance)?;
        let resolution = crate::positive("resolution", options.resolution)?;
        let step = crate::positive("pose_step", options.pose_step)?;
        let limit = crate::positive("clearance_limit", options.clearance_limit)?;
        let radial = crate::finite("radial_stock_to_leave", options.radial_stock_to_leave)?;
        let axial = crate::finite("axial_stock_to_leave", options.axial_stock_to_leave)?;
        if radial < -cutter.max_radius(|k| k == ToolPart::Flutes) {
            return Err(SimError::Option { name: "radial_stock_to_leave", why: "a negative stock to leave larger than the tool's radius".into() });
        }
        let (spans, mut left_out) = spans_through(toolpath, options.start, options.chord_tol)?;
        let reach = cutter.length();
        let spans = sampled(spans, step, reach, &mut left_out);
        let by_part: Vec<(ToolPart, Vec<Surface>)> = PARTS.iter().map(|&p| (p, surfaces(&cutter, p))).filter(|(_, s)| !s.is_empty()).collect();
        let cut_moves: Vec<bool> = toolpath.moves.iter().map(|m| matches!(m.role, MoveRole::Cut | MoveRole::Auto)).collect();
        let shank_in_flutes = cutter.max_radius(|k| k == ToolPart::Shank) <= cutter.max_radius(|k| k == ToolPart::Flutes) + 1e-9;
        // The strategies that prove their moves do so with this tool's flutes, its shank where
        // wider and its holder (`cam_surface::stack`), not with a neck wider than the shank,
        // shaft sections or a tapered side, which they do not draw.
        let whole_tool_proved = options.whole_tool_on_cuts
            && tool.shaft.is_empty()
            && tool.neck_diameter.is_none_or(|n| n <= tool.shaft_diameter)
            && tool.taper_angle.is_none_or(|a| a == 0.0);
        let widens = cutter.widens_whole();
        let (length, wide) = (cutter.length(), cutter.max_radius(|_| true));
        let mut lifts: Vec<bool> = Vec::with_capacity(spans.len());
        for (k, (span, _)) in spans.iter().enumerate() {
            let after_climb = lifts.last().copied().unwrap_or(false);
            let before = k.checked_sub(1).and_then(|b| spans.get(b));
            lifts.push(before.is_some_and(|(before, _)| straight_up(before, span, after_climb)));
        }
        let climbs = spans
            .iter()
            .zip(&lifts)
            .map(|((span, _), lift)| (widens && *lift).then(|| (span.from + Vec3::Z * length, span.to.z - span.from.z, wide)))
            .collect();
        let flutes = cutter.pieces().iter().filter(|(k, _)| *k == ToolPart::Flutes).map(|(_, p)| p.h_range().1).fold(0.0, f64::max);
        let flutes_wide = cutter.max_radius(|k| k == ToolPart::Flutes);
        let mut flutes_up: Vec<Option<(Vec3, f64, f64)>> = Vec::with_capacity(spans.len());
        let mut cuts_under: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        let mut cut_seen = None;
        for ((span, _), lift) in spans.iter().zip(&lifts) {
            if !*lift {
                let seen = !span.rapid && (options.flutes_on_feeds || !cut_moves.get(span.move_index).copied().unwrap_or(false));
                cut_seen = seen.then_some(span.move_index);
            }
            let under = cut_seen.filter(|_| *lift && cutter.flutes_widen());
            if let Some(cut) = under {
                cuts_under.entry(span.move_index).or_default().insert(cut);
            }
            flutes_up.push(under.map(|_| (span.from + Vec3::Z * flutes, span.to.z - span.from.z, flutes_wide)));
        }
        Ok(PartPlan {
            cutter,
            by_part,
            tol,
            resolution,
            limit,
            radial,
            axial,
            cap: options.max_events,
            piece_work: options.most_work,
            // (One move asked about by itself can be all one pose.)
            pose_work: if options.least_alone { options.most_work } else { options.most_work / POSE_SHARE },
            least_alone: options.least_alone,
            flutes_on_feeds: options.flutes_on_feeds,
            cut_moves,
            shank_in_flutes,
            whole_tool_proved,
            climbs,
            lifts,
            flutes_up,
            cuts_under,
            spans,
            left_out,
            looked: Found::default(),
        })
    }

    /// Where a move's least clearance is all that is asked, a few poses along each long move before
    /// any of the `pieces` are begun. The tool is on the part somewhere in the middle of a pass and
    /// off it at the ends, so each piece then only has something nearer than that to look for:
    /// begun afresh, every one of them measured its own first pose all over (a 3 in face mill
    /// along a long part: 64 pieces, 25 s).
    fn look_first(
        &mut self,
        pieces: usize,
        seen: (Option<&dyn Obstacle>, Option<&dyn Obstacle>),
        fixtures: Option<&dyn Obstacle>,
        cancel: &dyn Fn() -> bool,
    ) {
        if !self.least_alone || pieces < 2 {
            return;
        }
        let long = self.spans.iter().enumerate().filter(|(_, (_, n))| *n >= MIN_PIECE_POSES);
        let poses: Vec<_> = long.flat_map(|(k, (_, n))| LOOKED_FIRST.map(|quarters| (k, n * quarters / 4, n * quarters / 4))).collect();
        self.looked = self.check(&poses, seen, fixtures, cancel);
    }

    /// Whether the flutes at `frame`, grown by `radial` and `axial`, are shown to go no deeper
    /// than the tolerance into `obstacle` from its distances at points on the tool's axis alone.
    ///
    /// The solid is no nearer to an axis point `q` than its distance `d` (it may be less, never
    /// more), so no point of it lies in the ball of that radius. If those balls cover the grown
    /// flutes shrunk by `e` = tolerance / √2 (every height `h` out to its radius less `e`), a
    /// point `p` of the flutes' surface cannot lie deeper than the tolerance in the solid: the
    /// ball of that depth round `p` lies in the solid, and the flutes being convex (they never
    /// narrow going up), it holds a point at least `e` inside them (at a sharp corner, depth / √2
    /// from both faces), which is in a ball and so not in the solid. Heights are split in two
    /// until each is covered by the ball at its middle; one that will not be (the solid within
    /// the flutes' reach on the axis, a floor under the tool) gives up, and the surface is
    /// searched as before. Along a wall at the stock to leave this clears a pose in a few dozen
    /// distances instead of thousands of surface cells. Each distance asked is counted in `cells`.
    ///
    /// A solid that can say it misses a cylinder is asked that instead, and there no convexity is
    /// needed: a point of the grown flutes at height `h`, moved up by `up` and in by `inward` (as
    /// far as the axis where it is nearer that), is no further than the tolerance from where it
    /// was. Were it deeper than the tolerance in the solid, the moved point would be in the solid
    /// too, and it is in the band that holds `h + up`, whose radius is at least its own.
    ///
    /// All of it holds for any depth in the tolerance's place: `allowed` says which.
    ///
    /// With `travel` not nought it is every pose within that of `frame` that is cleared at once:
    /// each cylinder (and the ball) is made longer and wider by it, so it holds the same one of
    /// every such pose.
    fn cleared_whole(
        &self,
        obstacle: &dyn Obstacle,
        frame: &Frame,
        travel: Travel,
        (radial, axial): (f64, f64),
        allowed: &Allowed,
        cells: &mut u64,
    ) -> bool {
        // Only for flutes that never narrow going up (not a lollipop's ball or a dovetail).
        if !self.cutter.flutes_widen() {
            return false;
        }
        let g = radial.abs().max(axial.abs());
        let length = self.cutter.flute_length();
        let top = length + g;
        // The grown flutes' radius at heights up to `hi`, less `inward`: a grown point at height
        // `h` came from a point of the flutes within `g` of it, at most `radial` further out.
        // (The flutes widen going up, so the most is at the top of the reach.)
        let reach = |inward: f64| move |hi: f64| self.cutter.flute_radius_at((hi + g).clamp(0.0, length)) + radial.max(0.0) - inward;
        // A ball end grown alike all round stays a ball about the same centre: one distance there
        // clears all of it shrunk by `inward` (a point deeper than the tolerance has that
        // point inward of it in reach), and the flutes above the centre are cleared as below
        // from there up. A ball on a slope touches the part below its centre, which no ball up
        // the axis can clear (each one's reach is the widest of the flutes up to its top).
        if let Some(hc) = self.ball_end()
            && (radial - axial).abs() <= 1e-12
        {
            let inward = allowed.ball;
            let rim = hc + radial;
            *cells += 1;
            let need = rim - inward + travel.along.hypot(travel.across);
            let clear = rim > inward && matches!(obstacle.signed_distance_over(frame.tip + frame.axis * hc, need), Ok(d) if d > need);
            // (A stretch along a slope the ball is on: the cylinders would only say no as well.)
            if !clear && !travel.none() {
                return false;
            }
            if clear && hc < top {
                let above = reach(inward);
                match self.cylinders_miss(obstacle, frame, travel, hc, top, &above, allowed.thin, cells) {
                    Some(true) => return true,
                    Some(false) => {}
                    None => {
                        if travel.none() && self.balls_cover(obstacle, frame, hc, top, &above, cells) {
                            return true;
                        }
                    }
                }
            }
        }
        // A solid that can say a cylinder misses it clears the flutes in a few bands, each as
        // wide as their reach at its top: a tool standing on a floor beside a wall, which no ball
        // about its axis can clear (the floor is under its tip, the wall at its side). The
        // argument above holds for any shrink of `up` from the tip and `inward` from the side
        // with up² + inward² ≤ tolerance²: first the one that leaves most room at the side (a
        // finishing pass whose arcs are walked as chords cuts their sag into a wall at no stock
        // to leave), then the even one (a tip a little below a floor).
        let grown = self.by_part.iter().find(|(k, _)| *k == ToolPart::Flutes).map_or(&[][..], |(_, s)| s.as_slice());
        for (up, inward) in allowed.shrinks {
            let h0 = up - axial.abs();
            if !(top > h0) {
                continue;
            }
            // What is in the band is the grown flutes' surface moved `up`, so a band is as wide as
            // that surface is `up` lower. Taken as wide as the flutes are the stock to leave
            // higher, a corner radius reached into every slope it runs along (a 2 in face mill
            // with .060 corners linking over a hump: 3.98 M cells searched in 1500 moves, 20 s).
            let within = |hi: f64| Surface::widest_below(grown, hi - up, radial, axial) - inward;
            match self.cylinders_miss(obstacle, frame, travel, h0, top + up, &within, allowed.thin, cells) {
                Some(true) => return true,
                Some(false) => {}
                // The solid cannot say: ask points up the axis.
                None => break,
            }
        }
        // From `e` above the lowest the grown tip can be to the top of the grown flutes (the
        // shank goes on above, so a point of the side there is `e` inside at its own height).
        let e = allowed.deep / std::f64::consts::SQRT_2;
        let h0 = e - axial.abs();
        travel.none() && top > h0 && self.balls_cover(obstacle, frame, h0, top, &reach(e), cells)
    }

    /// How deep the tool's `part_kind` can be in the solid at `frame` at the most: the least of the
    /// depths tried, from `from` up, by which the tool shrunk misses the solid
    /// ([`PartPlan::cleared_whole`] for the flutes `grown` by the stock to leave,
    /// [`PartPlan::part_misses_shrunk`] else), to about a quarter of the resolution. `None`
    /// where it misses it by none of them.
    fn no_deeper(
        &self,
        obstacle: &dyn Obstacle,
        frame: &Frame,
        part_kind: ToolPart,
        grown: Option<(f64, f64)>,
        from: f64,
        cells: &mut u64,
    ) -> Option<Allowed> {
        // No deeper whichever side a place in doubt is on: the search itself asks of those.
        let _in = doubt::taken_as_in();
        let still = Travel::default();
        let mut misses = |deep: f64| {
            // Shrunk nearly all straight in or straight up, as along a wall or a floor, or both ways
            // well, as with one wall touched and another gone into.
            [Allowed::past(deep - DEEPER_BY * self.tol, self.tol), Allowed::within(deep)].into_iter().find(|allowed| match grown {
                Some(grown) => self.cleared_whole(obstacle, frame, still, grown, allowed, cells),
                None => self.part_misses_shrunk(obstacle, frame, still, part_kind, allowed, cells),
            })
        };
        let (mut not, mut deep) = (from, from);
        for _ in 0..DEEPER_TRIES {
            deep *= 2.0;
            if let Some(mut by) = misses(deep) {
                while deep - not > (0.25 * self.resolution).min(0.5 * self.tol) {
                    let mid = (not + deep) / 2.0;
                    if let Some(closer) = misses(mid) {
                        (deep, by) = (mid, closer);
                    } else {
                        not = mid;
                    }
                }
                return Some(by);
            }
            not = deep;
        }
        None
    }

    /// The height of a ball end's centre above the tip: the flutes start with a half sphere
    /// whose radius is that height.
    fn ball_end(&self) -> Option<f64> {
        let (_, first) = self.cutter.pieces().iter().find(|(k, _)| *k == ToolPart::Flutes)?;
        match *first {
            Piece::Sphere { hc, radius, h0, h1 } if h0.abs() <= 1e-9 && (h1 - hc).abs() <= 1e-9 && (radius - hc).abs() <= 1e-9 && hc > 0.0 => {
                Some(hc)
            }
            _ => None,
        }
    }

    /// Whether balls about points of the axis at `frame`, each as big as the distance there,
    /// cover heights `h0..h1` out to `reach` at the top of each ball. Each point asked is counted
    /// in `cells`.
    fn balls_cover(&self, obstacle: &dyn Obstacle, frame: &Frame, h0: f64, h1: f64, reach: &dyn Fn(f64) -> f64, cells: &mut u64) -> bool {
        // Up the axis: each point's ball covers the heights within `c` of it; the next point is
        // placed as far up as the last one covered, closer when it leaves a gap.
        let (mut low, mut step) = (h0, (h1 - h0) / 2.0);
        let mut asked = 0usize;
        while low < h1 {
            if step < WHOLE_POSE_STEP || asked >= WHOLE_POSE_POINTS {
                return false;
            }
            let m = low + step;
            asked += 1;
            // Each point asked counted as a cell searched.
            *cells += 1;
            // Asked plainly: up a wall each point would be in a facet part's thin band, and an
            // exact distance for each of a hundred points a pose costs more than the search.
            let Ok(d) = obstacle.signed_distance(frame.tip + frame.axis * m) else { return false };
            if !(d.is_finite() && d > 0.0) {
                return false;
            }
            // A ball reaches no higher than `d` above its centre.
            let r = reach(m + d).max(0.0);
            let c = if d > r { (d * d - r * r).sqrt() } else { 0.0 };
            if m - c > low {
                step = c.min(step / 2.0);
                continue;
            }
            low = m + c;
            step = c;
        }
        true
    }

    /// Whether `obstacle` misses the cylinders about the axis at `frame` that cover heights
    /// `h0..h1` in bands, each as wide as `reach` at its top: a band not missed is halved, down to
    /// [`WHOLE_FLUTES_BAND`] where it widens. False past [`WHOLE_FLUTES_MOST`] bands, `None` when the solid cannot say. Each band asked is counted
    /// in `cells`. Each is asked longer and wider by `travel`.
    #[allow(clippy::too_many_arguments)]
    fn cylinders_miss(
        &self,
        obstacle: &dyn Obstacle,
        frame: &Frame,
        travel: Travel,
        h0: f64,
        h1: f64,
        reach: &dyn Fn(f64) -> f64,
        thin: f64,
        cells: &mut u64,
    ) -> Option<bool> {
        let mut bands = vec![(h0, h1, 0u32)];
        let mut asked = 0u32;
        while let Some((a, b, depth)) = bands.pop() {
            *cells += 1;
            asked += 1;
            if asked > WHOLE_FLUTES_MOST {
                return Some(false);
            }
            match obstacle.misses_cylinder(frame.tip, frame.axis, a - travel.along, b + travel.along, reach(b).max(0.0) + travel.across)? {
                Ok(true) => {}
                Ok(false) if depth < WHOLE_POSE_BANDS || (b - a > WHOLE_FLUTES_BAND * thin && reach(a) < reach(b)) => {
                    let m = (a + b) / 2.0;
                    bands.push((a, m, depth + 1));
                    bands.push((m, b, depth + 1));
                }
                _ => return Some(false),
            }
        }
        Some(true)
    }

    /// Whether `obstacle` misses the tool's `part_kind` at `frame` shrunk by the tolerance's
    /// share `inward` from the side and `up` along the axis, `up² + inward² = 1` (each pair of
    /// [`WHOLE_POSE_SHRINKS`] in turn), so that no point of the tool's surface is deeper than
    /// the tolerance in the solid: the part's heights in bands, each a cylinder as wide as the
    /// widest piece within `up` of the band, less `inward`. A surface point `q` deeper than the
    /// tolerance has the ball of that radius about it in the solid, and that ball holds `q`
    /// moved `inward` toward the axis and `up` toward the middle of the part's heights (the
    /// tolerance away), which is in the shrunk band that takes the widest piece near `q`, even
    /// at a sharp corner of a shank or holder (Verify Vera on #547: shrunk by the whole
    /// tolerance both ways, a corner touching up to √2 times it deep went unseen). A band not
    /// missed is halved up to [`WHOLE_POSE_BANDS`] times, and further where the tool is a cone in it. False when the solid cannot say, or
    /// the part is too slim or short for the argument (a point near the axis). `allowed` says how
    /// deep, in the tolerance's place. With `travel` not nought, every pose within that of `frame`
    /// at once, as [`PartPlan::cleared_whole`] does it.
    fn part_misses_shrunk(
        &self,
        obstacle: &dyn Obstacle,
        frame: &Frame,
        travel: Travel,
        part_kind: ToolPart,
        allowed: &Allowed,
        cells: &mut u64,
    ) -> bool {
        let pieces: Vec<(f64, f64, &Piece)> = self
            .cutter
            .pieces()
            .iter()
            .filter(|(k, _)| *k == part_kind)
            .map(|(_, p)| {
                let (h0, h1) = p.h_range();
                (h0, h1, p)
            })
            .collect();
        let (Some(lo), Some(hi)) = (pieces.iter().map(|p| p.0).reduce(f64::min), pieces.iter().map(|p| p.1).reduce(f64::max)) else {
            return false;
        };
        allowed.shrinks.iter().any(|&(up, inward)| {
            // (A cone only as wide as it is within reach of the band. Taken as wide as at its top,
            // the holder's nose running along George's part was searched at 1.16 million poses.)
            let widest = |a: f64, b: f64| {
                let near = pieces.iter().filter(|p| p.0 <= b + up && p.1 >= a - up);
                (near.map(|p| p.2.max_radius_in(a - up, b + up)).fold(0.0, f64::max) - inward).max(0.0)
            };
            // Cut first where the widest piece in reach changes, so the narrow length under a step
            // out is not taken as wide as the step: a holder's flange passing .037 in over the
            // part's top was measured point by point along a whole level.
            // (A hair past each, so rounding does not take the wide one in again.)
            if hi - up <= lo + up {
                return false;
            }
            let mut ends: Vec<f64> = pieces.iter().flat_map(|p| [p.0 - up - 1e-7, p.1 + up + 1e-7]).filter(|&h| h > lo + up && h < hi - up).collect();
            ends.extend([lo + up, hi - up]);
            ends.sort_by(f64::total_cmp);
            let mut bands: Vec<(f64, f64, u32)> = ends.windows(2).filter_map(|w| Some((*w.first()?, *w.last()?, 0))).filter(|w| w.0 < w.1).collect();
            let mut asked = 0u32;
            while let Some((a, b, depth)) = bands.pop() {
                let r = widest(a, b);
                // (A point within `inward` of the axis is moved no further than onto it.)
                if b <= a {
                    return false;
                }
                *cells += 1;
                asked += 1;
                if asked > WHOLE_CONE_MOST {
                    return false;
                }
                let m = (a + b) / 2.0;
                // A cone passing close over an edge is cleared only in bands thin beside the gap.
                let thinner = || b - a > WHOLE_FLUTES_BAND * allowed.thin && widest(a, m).min(widest(m, b)) < r;
                match obstacle.misses_cylinder(frame.tip, frame.axis, a - travel.along, b + travel.along, r + travel.across) {
                    Some(Ok(true)) => {}
                    Some(Ok(false)) if depth < WHOLE_POSE_BANDS || thinner() => {
                        bands.push((a, m, depth + 1));
                        bands.push((m, b, depth + 1));
                    }
                    _ => return false,
                }
            }
            true
        })
    }

    /// Whether pose `i` of `span` (of `n` steps) lies in a stretch of it over which `obstacle`
    /// surely misses the tool's `part_kind` by the check's rules, the flutes grown by `grown` on
    /// a feed move. Twice as many poses are asked at once after a stretch that was clear, half as
    /// many when one was not, down to [`STRETCH_LEAST`]. `allowed` is how deep the check's rules let
    /// a pose be: one only grows along a move, and a stretch ends with it, so what a stretch was
    /// cleared by holds to its end.
    #[allow(clippy::too_many_arguments)]
    fn clear_ahead(
        &self,
        obstacle: &dyn Obstacle,
        span: &Span,
        n: usize,
        i: usize,
        last: usize,
        ahead: &mut Ahead,
        part_kind: ToolPart,
        grown: (f64, f64),
        allowed: &Allowed,
        cells: &mut u64,
    ) -> bool {
        if i < ahead.next {
            return ahead.ask > 0;
        }
        // Only a tool that keeps its direction: every pose is then the middle one moved.
        if span.axis_from != span.axis_to {
            return false;
        }
        let mut most = ahead.ask.max(STRETCH_LEAST);
        while most >= STRETCH_LEAST {
            let to = last.min(i + most - 1);
            let asked = to + 1 - i;
            if asked < STRETCH_LEAST {
                break;
            }
            let (a, b) = (span.at(i as f64 / n as f64), span.at(to as f64 / n as f64));
            let half = (b.tip - a.tip) * 0.5;
            let frame = Frame::new(a.tip + half, a.axis);
            // (A little more, for the rounding of each pose's own place.)
            let up = half.dot(frame.axis);
            let travel = Travel { along: up.abs() + 1e-6, across: (half - frame.axis * up).len() + 1e-6 };
            // (A rapid's flutes are grown only by how near the move has come.)
            let clear = if part_kind == ToolPart::Flutes && (!span.rapid || grown.0 > 0.0) {
                self.cleared_whole(obstacle, &frame, travel, grown, allowed, cells)
            } else {
                self.part_misses_shrunk(obstacle, &frame, travel, part_kind, allowed, cells)
            };
            if clear {
                *ahead = Ahead { next: to + 1, ask: (2 * most).min(STRETCH_MOST), wait: STRETCH_LEAST };
                return true;
            }
            most = asked / 2;
        }
        *ahead = Ahead { next: i + ahead.wait, ask: 0, wait: (2 * ahead.wait).min(STRETCH_WAIT) };
        false
    }

    /// The spans cut into runs of about `poses` poses each, in order (a span is never split).
    pub(crate) fn pieces(&self, poses: usize) -> Vec<Vec<(usize, usize, usize)>> {
        // A few long moves (a trace or a slot: ten moves, a thousand poses) are cut inside the
        // moves, so every core has some of them: at least [`MIN_PIECES`] pieces where there are
        // poses enough. The pieces depend on the poses alone, never on the machine.
        let total: usize = self.spans.iter().map(|(_, n)| n.saturating_add(1)).fold(0, usize::saturating_add);
        let poses = total.div_ceil(MIN_PIECES).max(MIN_PIECE_POSES).min(poses.max(1));
        let mut out = Vec::new();
        let mut piece: Vec<(usize, usize, usize)> = Vec::new();
        let mut held = 0usize;
        for (k, (_, n)) in self.spans.iter().enumerate() {
            let mut i = 0usize;
            while i <= *n {
                let take = (poses - held).min(n - i + 1);
                piece.push((k, i, i + take - 1));
                held += take;
                i += take;
                if held >= poses {
                    out.push(std::mem::take(&mut piece));
                    held = 0;
                }
            }
        }
        if !piece.is_empty() {
            out.push(piece);
        }
        out
    }

    /// Checks every pose of `poses`, asking `cancel` before the first and every
    /// [`CANCEL_EVERY_POSES`] after it. The part comes as modelled and as the flutes see it when
    /// that is something else ([`PartSeen`]). A place whose side is in doubt ([`doubt`]) is first
    /// taken as clear, so every hit is a sure one; the poses that asked one are then looked at
    /// again with it taken as in the solid, and what they hit is [`Found::unsure`].
    fn check(
        &self,
        poses: &[(usize, usize, usize)],
        seen: (Option<&dyn Obstacle>, Option<&dyn Obstacle>),
        fixtures: Option<&dyn Obstacle>,
        cancel: &dyn Fn() -> bool,
    ) -> Found {
        let mut found = {
            let _clear = doubt::taken_as_clear(self.tol);
            self.check_as_read(poses, seen, fixtures, cancel, Some(&self.looked))
        };
        if !found.cancelled && !found.doubted.is_empty() {
            let mut again: Vec<(usize, usize, usize)> = Vec::new();
            for &(k, i) in &found.doubted {
                match again.last_mut() {
                    Some((span, _, last)) if *span == k && *last + 1 == i => *last = i,
                    _ => again.push((k, i, i)),
                }
            }
            let _in = doubt::taken_as_in();
            let more = self.check_as_read(&again, seen, fixtures, cancel, None);
            found.cells = found.cells.saturating_add(more.cells);
            found.hunt.ended = found.hunt.ended.saturating_add(more.hunt.ended);
            found.cancelled = more.cancelled;
            found.unsure = more.events;
            found.cuts_own_unsure = more.cuts_own;
            found.work = found.work.saturating_add(more.work);
            for (m, why) in more.unanswered {
                found.unanswered.entry(m).or_insert(why);
            }
        }
        found
    }

    /// Every move of `poses` said not to be checked, for the work it would take.
    fn not_checked<'a>(&self, poses: impl Iterator<Item = &'a (usize, usize, usize)>) -> Found {
        let moves = poses.filter_map(|&(k, _, _)| self.spans.get(k)).map(|(span, _)| span.at(1.0).move_index);
        Found { unanswered: moves.map(|m| (m, TOO_LONG.to_string())).collect(), ..Found::default() }
    }

    /// [`PartPlan::check`] with a place in doubt taken as the thread's reading has it. What was
    /// `looked` at of the same moves before counts as known of them.
    fn check_as_read(
        &self,
        poses: &[(usize, usize, usize)],
        (part, to_flutes): (Option<&dyn Obstacle>, Option<&dyn Obstacle>),
        fixtures: Option<&dyn Obstacle>,
        cancel: &dyn Fn() -> bool,
        looked: Option<&Found>,
    ) -> Found {
        let (tol, resolution, limit, radial, axial) = (self.tol, self.resolution, self.limit, self.radial, self.axial);
        let grown = radial.abs().max(axial.abs());
        let mut found = Found { hunt: Hunt { more: CELLS_TO_FIND, ended: 0 }, ..Found::default() };
        let mut posed = 0usize;
        let mut ahead = [Ahead { next: 0, ask: STRETCH_FIRST, wait: STRETCH_LEAST }; PARTS.len()];
        // The same past the fixtures.
        let mut past_fixtures = ahead;
        let mut done = 0usize;
        let before = work::done();
        for (at, &(k, first, last)) in poses.iter().enumerate() {
            let Some((span, n)) = self.spans.get(k) else { continue };
            let n = *n;
            let doubts = doubt::read_as_clear();
            // A retract out of its own cut whose column the part misses: the part is not asked
            // along it (the fixtures still are).
            let climb_clear = matches!(
                (part, self.climbs.get(k).copied().flatten()),
                (Some(o), Some((foot, length, radius))) if matches!(o.misses_cylinder(foot, Vec3::Z, 0.0, length, radius), Some(Ok(true)))
            );
            let last = last.min(n);
            if doubt::read_as_clear() != doubts {
                found.doubted.extend((first..=last).map(|i| (k, i)));
            }
            // What was looked at by itself goes on being so into the next move: a finishing pass is
            // all short moves with the tool on the part.
            for a in ahead.iter_mut().chain(&mut past_fixtures) {
                a.next = first + if a.ask == 0 { a.next.saturating_sub(done) } else { 0 };
            }
            done = last + 1;
            // The flutes on this way up are in the part only where the cut under it left them.
            let mut as_the_cut_ended = false;
            for i in first..=last {
                if posed.is_multiple_of(CANCEL_EVERY_POSES) && cancel() {
                    found.cancelled = true;
                    return found;
                }
                found.work = found.cells.saturating_add(work::done().wrapping_sub(before));
                if found.work > self.piece_work {
                    for (m, why) in self.not_checked(poses.get(at..).unwrap_or(&[]).iter()).unanswered {
                        found.unanswered.entry(m).or_insert(why);
                    }
                    return found;
                }
                posed += 1;
                found.hunt.more = found.hunt.more.saturating_add(CELLS_A_POSE);
                let pose = span.at(i as f64 / n as f64);
                let frame = Frame::new(pose.tip, pose.axis);
                let doubts = doubt::read_as_clear();
                for (((part_kind, surf), ahead), past_fixtures) in self.by_part.iter().zip(&mut ahead).zip(&mut past_fixtures) {
                    let Some(bounds) = self.cutter.bounds(pose.tip, pose.axis, |k| k == *part_kind) else { continue };
                    let grow = !span.rapid && *part_kind == ToolPart::Flutes;
                    let flutes_left_out = !self.flutes_on_feeds && self.cut_moves.get(pose.move_index).copied().unwrap_or(false);
                    // The big plate's Steep and Shallow: a shank as wide as the flutes, searched along
                    // every deep wall it runs beside at no distance, took most of the check.
                    // The holder too, and a wider shank, where the strategy proved the whole tool
                    // (Iggy 2026-12-20: what of our own cutting moves is still searched).
                    let proved =
                        flutes_left_out && !span.rapid && (self.whole_tool_proved || (*part_kind == ToolPart::Shank && self.shank_in_flutes));
                    let told = as_the_cut_ended && *part_kind == ToolPart::Flutes;
                    let seen = if *part_kind == ToolPart::Flutes { to_flutes.or(part) } else { part };
                    if let Some(obstacle) = seen.filter(|_| !(flutes_left_out && grow) && !proved && !climb_clear && !told) {
                        // Up out of its own cut the flutes start as deep in the part as that cut
                        // was asked to go (stock below nothing), and are no deeper there: an
                        // engraving with a tool narrower somewhere up its holder, which no one
                        // look clears, read "RAPID into the part" (a shop part, 2026-12-25).
                        let lifts = *part_kind == ToolPart::Flutes && self.lifts.get(k).copied().unwrap_or(false);
                        let (r, a) = match (grow, lifts) {
                            (true, _) => (radial, axial),
                            (false, true) => (radial.min(0.0), axial.min(0.0)),
                            (false, false) => (0.0, 0.0),
                        };
                        // Only the flutes' clearance is measured; for the shank and holder all
                        // that is reported is whether they meet the part, so their search stops
                        // at the tolerance instead of the clearance limit (the big plate's Steep and
                        // Shallow: the shank along deep walls, searched to the limit at every
                        // pose, took 68 of the check's 69 s).
                        // Where a move's least clearance is all that is asked, only something nearer
                        // than it has been is still searched for, and at the part only a hit.
                        let before = looked.and_then(|l| l.clearance.get(&pose.move_index)).copied();
                        let nearest = found.clearance.get(&pose.move_index).copied().into_iter().chain(before).reduce(f64::min);
                        let nearest = nearest.filter(|_| self.least_alone);
                        let limit = if *part_kind == ToolPart::Flutes { nearest.map_or(limit, |c| limit.min(c.max(tol))) } else { limit.min(tol) };
                        let kind = if grow { EventKind::Gouge } else { EventKind::PartCollision { part: *part_kind } };
                        // Once its move has a hit of this kind, only a deeper one changes what is
                        // told (a floor cut 0.0109 mm too deep under 7000 in of path: each pose's
                        // depth measured afresh, the check had no answer in half an hour).
                        let before = looked.and_then(|l| l.events.deepest(pose.move_index, &kind));
                        let known = found.events.deepest(pose.move_index, &kind).into_iter().chain(before).reduce(f64::max);
                        // Nor does one no deeper than a pose of the move was shown to be at the most: what
                        // was found there is all there is to tell of it, to the resolution.
                        let at = (pose.move_index, kind.key());
                        let settled = found.settled.get(&at).or_else(|| looked.and_then(|l| l.settled.get(&at))).copied();
                        let allowed = self.allowed_past(known, settled);
                        let shrunk = known.is_some() || limit <= tol;
                        let touch = known.map_or(tol, |d| d.max(tol));
                        // The whole tool's box (grown by the stock to leave) held at least
                        // `limit` off the solid: the search could only answer `limit`.
                        let g = Vec3::new(grown, grown, grown);
                        let clear = || matches!(obstacle.box_bounds(bounds.0 - g, bounds.1 + g), Some(Ok((low, _))) if low >= limit);
                        let close = overlaps(bounds, obstacle.bounds(), limit + grown);
                        // Beside a wall it does not touch, a whole stretch of poses is cleared by
                        // one look (George's 3D Adaptive: a pose every .010 in of 16,000 in). The
                        // flutes' box is asked first, as their clearance is `limit` where it is off.
                        let far = close && *part_kind == ToolPart::Flutes && i >= ahead.next && clear();
                        let before = doubt::read_as_clear();
                        // By how much more the flutes can be grown for a look that clears them then to
                        // come no nearer than the move has, to the resolution.
                        let wider = nearest.filter(|_| !shrunk && *part_kind == ToolPart::Flutes).map(|c| c - resolution);
                        let more = if shrunk { Some(0.0) } else { wider.filter(|&g| g > 0.0) };
                        let along = close
                            && !far
                            && more.is_some_and(|g| {
                                self.clear_ahead(obstacle, span, n, i, last, ahead, *part_kind, (r + g, a + g), &allowed, &mut found.cells)
                            });
                        if along && doubt::read_as_clear() != before {
                            found.doubted.extend((i..ahead.next).map(|i| (k, i)));
                        }
                        let near = close && !far && !along && (*part_kind == ToolPart::Flutes || !clear());
                        // Gouges only (Simulate's check): a pose whose flutes are cleared whole
                        // from a few points on the axis (along a wall at the stock to leave) needs
                        // no search of the tool's surface.
                        let still = Travel::default();
                        let whole = near
                            && (grow || !shrunk)
                            && more.is_some_and(|g| self.cleared_whole(obstacle, &frame, still, (r + g, a + g), &allowed, &mut found.cells));
                        // The shank, the holder and a rapid's flutes are not grown, and here only
                        // whether they reach past the tolerance into the part is asked: none of
                        // them does where the part misses them shrunk by the tolerance (the big plate
                        // read from STEP: the shank along deep walls fell to the facets' slack band
                        // at every pose and took minutes per operation).
                        let apart =
                            near && !grow && shrunk && self.part_misses_shrunk(obstacle, &frame, still, *part_kind, &allowed, &mut found.cells);
                        let d = if along || whole || apart {
                            -tol
                        } else if near {
                            let grown = grow.then_some((r, a));
                            let shown = Cell::new(None);
                            let asked = Cell::new(false);
                            let at = (pose.move_index, kind.key());
                            // Not again on a move where it was of no help, but in a long search.
                            let no_help = found.no_help.contains(&at);
                            let floor = |again: bool, cells: &mut u64| {
                                if no_help && !again {
                                    return None;
                                }
                                asked.set(true);
                                shown.set(self.no_deeper(obstacle, &frame, *part_kind, grown, touch, cells));
                                Some(shown.get().map_or(f64::NEG_INFINITY, |a| -a.deep))
                            };
                            // Once the move has a hit, one deeper by less than is measured to says no more.
                            let mut none = Hunt::default();
                            let hunt = if known.is_none() { &mut found.hunt } else { &mut none };
                            match least_distance(
                                obstacle,
                                surf,
                                &frame,
                                r,
                                a,
                                resolution,
                                touch,
                                limit,
                                &floor,
                                (&mut found.cells, hunt, self.pose_work, CELLS_FIRST),
                                cancel,
                            ) {
                                Ok(Some(d)) => {
                                    if asked.get() && shown.get().is_none_or(|most| -most.deep < d.min(-touch) - resolution) {
                                        found.no_help.insert(at);
                                    }
                                    // As deep as it can be, near enough.
                                    if let Some(most) = shown.get().filter(|most| d < -tol && -most.deep >= d - tol)
                                        && found.settled.get(&at).is_none_or(|before| most.deep > before.deep)
                                    {
                                        found.settled.insert(at, most);
                                    }
                                    d
                                }
                                Ok(None) => {
                                    found.cancelled = true;
                                    return found;
                                }
                                Err(e) => {
                                    found.unanswered.entry(pose.move_index).or_insert_with(|| not_measured("the part", &e));
                                    continue;
                                }
                            }
                        } else {
                            limit
                        };
                        // Shown whole to come no nearer, or to be no deeper than the tolerance: not measured.
                        let shown_only = (along || whole || apart) && nearest.is_some();
                        if *part_kind == ToolPart::Flutes && !shown_only {
                            let c = found.clearance.entry(pose.move_index).or_insert(d);
                            *c = c.min(d);
                        }
                        // A lift with the flutes in the part where the cut under it left them is that
                        // cut's hit, said once, and further up they are no deeper.
                        if d < -tol && lifts && self.only_as_the_cut_ended(obstacle, k) {
                            as_the_cut_ended = true;
                            found.cuts_own.add(&pose, kind, -d);
                        } else if d < -tol {
                            found.events.add(&pose, kind, -d);
                            // The poses after a move's first hit need only be no deeper: looked at
                            // together again, however long none before it was clear.
                            if known.is_none() {
                                *ahead = Ahead { next: i + 1, ask: STRETCH_FIRST, wait: STRETCH_LEAST };
                            }
                        }
                    }
                    if let Some(obstacle) = fixtures
                        && overlaps(bounds, obstacle.bounds(), tol)
                    {
                        let kind = EventKind::FixtureCollision { part: *part_kind };
                        // As with the part: a tool the fixtures miss, shrunk by the tolerance or by
                        // what the move is known to go in, says nothing more, so a look at the whole of it
                        // comes before its surface is searched (a shop part's roughing with the jaws of a
                        // vise of 2.5 million triangles beside it: 187 s).
                        let known = found.events.deepest(pose.move_index, &kind);
                        let at = (pose.move_index, kind.key());
                        let allowed = self.allowed_past(known, found.settled.get(&at).copied());
                        let before = doubt::read_as_clear();
                        let along = self.clear_ahead(obstacle, span, n, i, last, past_fixtures, *part_kind, (0.0, 0.0), &allowed, &mut found.cells);
                        if along {
                            if doubt::read_as_clear() != before {
                                found.doubted.extend((i..past_fixtures.next).map(|i| (k, i)));
                            }
                            continue;
                        }
                        if self.part_misses_shrunk(obstacle, &frame, Travel::default(), *part_kind, &allowed, &mut found.cells) {
                            continue;
                        }
                        // Where the move can be deepest first: the poses on the way there are then
                        // no deeper at one look each.
                        let first = known.is_none().then(|| self.deepest_ahead(obstacle, span, n, (i, last), *part_kind, &mut found.cells)).flatten();
                        for at in first.into_iter().chain([i]) {
                            if self.meets_fixtures(obstacle, (span, k, n, at), (*part_kind, surf), &mut found, cancel) {
                                return found;
                            }
                        }
                        if known.is_none() && found.events.deepest(pose.move_index, &kind).is_some() {
                            *past_fixtures = Ahead { next: i + 1, ask: STRETCH_FIRST, wait: STRETCH_LEAST };
                        }
                    }
                }
                if doubt::read_as_clear() != doubts {
                    found.doubted.insert((k, i));
                }
            }
        }
        found.work = found.cells.saturating_add(work::done().wrapping_sub(before));
        found
    }

    /// How deep a pose may be and add nothing to what is told of its move, which is `known` to go in
    /// that deep, and was shown at one pose to go no deeper than `settled`.
    fn allowed_past(&self, known: Option<f64>, settled: Option<Allowed>) -> Allowed {
        match (known, settled) {
            (known, Some(most)) if most.deep > known.unwrap_or(self.tol) + DEEPER_BY * self.tol => most,
            (Some(d), _) => Allowed::past(d, self.tol),
            (None, _) => Allowed::within(self.tol),
        }
    }

    /// The pose after `i` up to `last` of `span` (of `n` steps) where the tool's `part_kind` can be
    /// deepest in `obstacle`, of [`POSES_AHEAD`] evenly over them ([`PartPlan::no_deeper`]). `None`
    /// where none can be deeper than at `i`, or it can't be said how deep one can be.
    fn deepest_ahead(
        &self,
        obstacle: &dyn Obstacle,
        span: &Span,
        n: usize,
        (i, last): (usize, usize),
        part_kind: ToolPart,
        cells: &mut u64,
    ) -> Option<usize> {
        let mut deep = |at: usize| {
            let pose = span.at(at as f64 / n as f64);
            Some(self.no_deeper(obstacle, &Frame::new(pose.tip, pose.axis), part_kind, None, self.tol, cells)?.deep)
        };
        let mut most = (deep(i)?, None);
        for at in (i + 1..=last).rev().step_by((last - i).div_ceil(POSES_AHEAD).max(1)) {
            let d = deep(at)?;
            if d > most.0 + DEEPER_BY * self.tol {
                most = (d, Some(at));
            }
        }
        most.1
    }

    /// Looks at pose `i` of the `k`th span (of `n` steps) with the tool's `part_kind` against the
    /// `fixtures`, and adds what it finds to `found`. True when stopped.
    fn meets_fixtures(
        &self,
        fixtures: &dyn Obstacle,
        (span, k, n, i): (&Span, usize, usize, usize),
        (part_kind, surfaces): (ToolPart, &[Surface]),
        found: &mut Found,
        cancel: &dyn Fn() -> bool,
    ) -> bool {
        let tol = self.tol;
        let pose = span.at(i as f64 / n as f64);
        let frame = Frame::new(pose.tip, pose.axis);
        let kind = EventKind::FixtureCollision { part: part_kind };
        let at = (pose.move_index, kind.key());
        let known = found.events.deepest(pose.move_index, &kind);
        let doubts = doubt::read_as_clear();
        let allowed = self.allowed_past(known, found.settled.get(&at).copied());
        if !self.part_misses_shrunk(fixtures, &frame, Travel::default(), part_kind, &allowed, &mut found.cells) {
            let touch = known.map_or(tol, |d| d.max(tol));
            let shown = Cell::new(None);
            let floor = |_: bool, cells: &mut u64| {
                shown.set(self.no_deeper(fixtures, &frame, part_kind, None, touch, cells));
                Some(shown.get().map_or(f64::NEG_INFINITY, |a| -a.deep))
            };
            let mut none = Hunt::default();
            let hunt = if known.is_none() { &mut found.hunt } else { &mut none };
            let limit = self.limit.min(tol);
            // How deep it can be at all is asked at once: a look at the whole of it found it may well be in.
            let counted = (&mut found.cells, hunt, self.pose_work, 0);
            match least_distance(fixtures, surfaces, &frame, 0.0, 0.0, self.resolution, touch, limit, &floor, counted, cancel) {
                Ok(Some(d)) => {
                    // As deep as it can be, near enough.
                    if let Some(most) = shown.get().filter(|most| d < -tol && -most.deep >= d - tol)
                        && found.settled.get(&at).is_none_or(|before| most.deep > before.deep)
                    {
                        found.settled.insert(at, most);
                    }
                    if d < -tol {
                        found.events.add(&pose, kind, -d);
                    }
                }
                Ok(None) => {
                    found.cancelled = true;
                    return true;
                }
                Err(e) => {
                    found.unanswered.entry(pose.move_index).or_insert_with(|| not_measured("the fixtures", &e));
                }
            }
        }
        if doubt::read_as_clear() != doubts {
            found.doubted.insert((k, i));
        }
        false
    }

    /// Whether the flutes on their way up span `k`, a retract out of a cut that was looked at, meet
    /// the part only where they stood as it ended: they never narrow going up, and the part misses
    /// the column over them, to the tolerance (as [`PartPlan::part_misses_shrunk`] shrinks it). Not
    /// where the part can't tell a side in the column.
    fn only_as_the_cut_ended(&self, obstacle: &dyn Obstacle, k: usize) -> bool {
        let Some((foot, length, radius)) = self.flutes_up.get(k).copied().flatten() else { return false };
        let doubts = doubt::read_as_clear();
        let misses = Allowed::within(self.tol).shrinks.iter().any(|&(up, inward)| {
            length > 2.0 * up
                && radius > 2.0 * inward
                && matches!(obstacle.misses_cylinder(foot, Vec3::Z, up, length - up, radius - inward), Some(Ok(true)))
        });
        misses && doubt::read_as_clear() == doubts
    }

    /// The line move `m` goes down the tool's axis, from its highest to its lowest: a straight
    /// move by itself, or a drilling cycle whole, however many pecks it takes.
    fn way_down(&self, toolpath: &Toolpath, m: usize) -> Option<(Vec3, Vec3)> {
        let first = self.spans.partition_point(|(s, _)| s.move_index < m);
        let mut own = self.spans.get(first..)?.iter().map(|(s, _)| s).take_while(|s| s.move_index == m).peekable();
        let axis = own.peek()?.axis_from;
        let cycle = matches!(toolpath.moves.get(m)?.kind, MoveKind::Cycle { .. });
        let mut way: Option<(Vec3, Vec3)> = None;
        let mut straight = 0usize;
        for s in own {
            straight += 1;
            if !s.fixed_axis() || straight > 1 && !cycle {
                return None;
            }
            let drop = (s.from - s.to).dot(axis);
            let aside = (s.from - s.to + axis * -drop).len();
            if !(drop > 0.0 && aside <= DOWN_SIDEWAYS * drop) {
                continue;
            }
            way = Some(match way {
                None => (s.from, s.to),
                Some((from, to)) => {
                    (if (s.from - from).dot(axis) > 0.0 { s.from } else { from }, if (s.to - to).dot(axis) < 0.0 { s.to } else { to })
                }
            });
        }
        way
    }

    /// Gives each hit of the flutes on a move down the tool's axis the depth it went in by: the
    /// nearest face of a floor drilled through is the one below, and .750 in down was said as .250
    /// deep (SurfCAM row 215). Only where the tool's center goes into the solid: a side that
    /// scrapes a wall all the way down is as deep as the wall is near (Verify Vera, 2026-12-24).
    /// Measured over the whole move once every piece is in, so the pieces it was cut in don't show.
    fn measure_down(
        &self,
        report: &mut PartReport,
        toolpath: &Toolpath,
        (flutes, fixtures): (Option<&dyn Obstacle>, Option<&dyn Obstacle>),
        cancel: &dyn Fn() -> bool,
    ) {
        for e in &mut report.events {
            if report.cancelled {
                return;
            }
            let (solid, gouge) = match e.kind {
                EventKind::Gouge => (flutes, true),
                EventKind::PartCollision { part: ToolPart::Flutes } => (flutes, false),
                EventKind::FixtureCollision { part: ToolPart::Flutes } => (fixtures, false),
                _ => continue,
            };
            let (Some(solid), Some((from, to))) = (solid, self.way_down(toolpath, e.move_index)) else { continue };
            let inside = went_in(solid, from, to, self.tol, cancel);
            report.cancelled = inside.is_none() && cancel();
            let Some(inside) = inside.filter(|l| *l > self.tol) else { continue };
            // A gouge is measured with the stock to leave on, down the axis as every way.
            let depth = inside + if gouge { self.axial } else { 0.0 };
            if depth > e.depth {
                (e.depth, e.went_in) = (depth, true);
            }
        }
    }

    /// What the runs found, given in path order, put together as one run over all the poses
    /// would have found it. A cancelled run ends the report there: what runs after it found is
    /// left out, as one run would never have got to it.
    fn report(&self, toolpath: &Toolpath, runs: Vec<Found>) -> PartReport {
        let mut events = Events::default();
        let mut clearance: Vec<Option<f64>> = vec![None; toolpath.moves.len()];
        let mut unanswered: BTreeMap<usize, String> = BTreeMap::new();
        let mut unsure = Events::default();
        let (mut cuts_own, mut cuts_own_unsure) = (Events::default(), Events::default());
        let (mut cells, mut looks_ended) = (0u64, 0u64);
        let mut cancelled = false;
        for run in runs {
            cells = cells.saturating_add(run.cells);
            looks_ended = looks_ended.saturating_add(run.hunt.ended);
            events.take(run.events);
            unsure.take(run.unsure);
            cuts_own.take(run.cuts_own);
            cuts_own_unsure.take(run.cuts_own_unsure);
            for (m, d) in run.clearance {
                if let Some(c) = clearance.get_mut(m) {
                    *c = Some(c.map_or(d, |v: f64| v.min(d)));
                }
            }
            for (m, why) in run.unanswered {
                unanswered.entry(m).or_insert(why);
            }
            if run.cancelled {
                cancelled = true;
                break;
            }
        }
        // Where the cut under a lift has no answer, its hit is told on the lift: nothing else tells it.
        let untold = |e: &SimEvent| self.cuts_under.get(&e.move_index).is_some_and(|cuts| cuts.iter().any(|m| unanswered.contains_key(m)));
        for (all, own) in [(&mut events, cuts_own), (&mut unsure, cuts_own_unsure)] {
            for e in own.found.into_values().filter(untold) {
                all.put(e);
            }
        }
        // A sure hit of the same kind on the move that is as deep, to what a depth is measured to,
        // says all there is to say.
        let as_deep = self.tol.max(self.resolution);
        let mut places = 0usize;
        let mut deepest: Option<SimEvent> = None;
        for e in unsure.found.into_values().filter(|e| events.deepest(e.move_index, &e.kind).is_none_or(|sure| e.depth > sure + as_deep)) {
            places += 1;
            if deepest.as_ref().is_none_or(|d| e.depth > d.depth) {
                deepest = Some(e);
            }
        }
        let unsure = deepest.map(|deepest| Unsure { places, deepest });
        let (events, unlisted) = events.listed(self.cap, &|m| on_rapid(toolpath, m));
        let left_out = merged(self.left_out.clone(), unanswered);
        PartReport {
            events,
            truncated: !unlisted.is_none(),
            min_clearance: clearance,
            cells_searched: cells,
            looks_ended,
            cancelled,
            left_out,
            unsure,
        }
    }
}

/// Why a move some pose of which `what` could not be measured at is not checked.
fn not_measured(what: &str, e: &SimError) -> String {
    match e {
        SimError::TooMuchWork(_) => TOO_LONG.to_string(),
        e => format!("{what} could not be measured here: {e}"),
    }
}

/// The moves left out and the moves some pose of which could not be measured, one entry per move
/// (the first reason kept), in move order.
fn merged(left_out: Vec<MoveLeftOut>, unanswered: BTreeMap<usize, String>) -> Vec<MoveLeftOut> {
    let mut all: BTreeMap<usize, String> = unanswered;
    for l in left_out {
        all.insert(l.move_index, l.why);
    }
    all.into_iter().map(|(move_index, why)| MoveLeftOut { move_index, why }).collect()
}
