//! Which toolpath finishes what another one leaves, for the stock-to-leave boxes of a contour or
//! pocket (George, 2026-12-23: as much as possible follows from the job). A wall counts as
//! finished only where a later toolpath of the same setup runs along it on the same side, over
//! its whole height, and leaves less; a floor only where a later pocket clears it as deep. Its tool
//! must get everywhere the earlier one did: a wider one leaves the corners. Matched
//! by the shapes the picks read as, never by their names: a pocket picks a floor and the contour
//! after it that floor's edges (Verify Vera, 2026-12-23).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use solidcraft_cam_toolpath::fit::{ToolFit, tool_fit};
use solidcraft_cam_toolpath::{FloorSides, Region2, Seg2, Stop, Vec2};
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{Operation, OperationKind, Setup, Side, Strategy, Tool, ToolKind, rough_leaves};
use solidcraft_geom::{Loop2Geom as _, Seg2Geom as _, Vec2Geom as _};
use solidcraft_kernel::Solidcore;
use solidcraft_kernel_api::regions::Regions as _;

use super::manufacture_heights::{NO_FIXTURES, resolved_operation};
use super::manufacture_toolpath::{Frame, contour_by_side, edge_loops, floor_picks, open_sides, unsaved, wider_than_a_sliver};
use crate::Session;

/// How far off a later cut's wall a point of this one's may lie and still be the same wall (mm).
const SAME_WALL: f64 = 1e-3;
/// How far apart (mm) the points of a wall are looked at.
const LOOK: f64 = 1.0;
/// Two amounts of stock, or heights, closer than this (mm) are the same.
const SAME: f64 = 1e-6;

/// What becomes of the stock a toolpath leaves on its walls, or its floors.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum After {
    /// Every bit of it is cut again, closer, by these toolpaths after it.
    Finished(Vec<String>),
    /// No toolpath after it in this setup comes near it.
    Nothing,
    /// Some of it is cut again, or a toolpath after it is of a kind this can't tell about.
    #[default]
    Unsure,
}

/// A toolpath before the open one that cuts to size what the open one finishes.
#[derive(Clone, Debug, PartialEq)]
pub struct CutToSize {
    pub operation: String,
    pub name: String,
    /// It could leave stock on its walls, on its floors: all of them are finished after it.
    pub wall: bool,
    pub floor: bool,
    /// How much its tool usually leaves (mm).
    pub leaves: f64,
}

/// The answer for the toolpath a form has open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FinishAfter {
    pub wall: After,
    pub floor: After,
    pub before: Vec<CutToSize>,
}

/// What [`FinishAfter`] is read from, taken off the design so it can be worked out away from the
/// window's thread.
pub struct FinishAfterJob {
    st: Arc<ModelState>,
    setup: Setup,
    tools: Vec<Tool>,
    /// The open toolpath's place in `setup`, as the form has it now.
    open: usize,
}

/// The read for the contour or pocket `kind` a form has open in `setup`, as `editing` or as a new
/// last one. `None` for any other toolpath, and for one alone in its setup.
pub fn begin_finish_after(s: &Session, setup: &str, editing: Option<&str>, tool: &str, kind: &OperationKind) -> Option<FinishAfterJob> {
    if !matches!(strategy_of(kind), Some(Strategy::Contour2d { .. } | Strategy::Pocket2d { .. })) {
        return None;
    }
    let program = &s.doc.manufacture;
    let tool = program.tool(tool)?;
    let mut setup = match editing {
        Some(op) => program.setups.iter().find(|x| x.operations.iter().any(|o| o.id == op)),
        None => program.setups.iter().find(|x| x.id == setup),
    }?
    .clone();
    let mut op = unsaved(editing, tool, kind);
    let open = editing.and_then(|id| setup.operations.iter().position(|o| o.id == id)).unwrap_or(setup.operations.len());
    match setup.operations.get_mut(open) {
        // Off, or edited by hand, as it is saved.
        Some(o) => {
            (op.suppressed, op.edits) = (o.suppressed, o.edits.clone());
            *o = op;
        }
        None => setup.operations.push(op),
    }
    if setup.operations.len() < 2 {
        return None;
    }
    let tools = setup.operations.iter().filter_map(|o| program.tool(&o.tool)).cloned().collect();
    Some(FinishAfterJob { st: s.world_state().ok()?, setup, tools, open })
}

impl FinishAfterJob {
    /// The answer; `None` once `stop` is set.
    pub fn run(&self, stop: &AtomicBool) -> Option<FinishAfter> {
        let ops = &self.setup.operations;
        let cuts: Vec<Later> = ops
            .iter()
            .enumerate()
            .map(|(i, op)| {
                if stop.load(Ordering::Relaxed) || (op.suppressed && i != self.open) {
                    return Later::No;
                }
                self.cut(op).map_or_else(|| if never_finishes(&op.kind) { Later::No } else { Later::Unknown }, |c| Later::Cut(Box::new(c)))
            })
            .collect();
        let of = |i: usize| match cuts.get(i) {
            Some(Later::Cut(c)) => Some(c.as_ref()),
            _ => None,
        };
        let mut out = FinishAfter::default();
        let Some(open) = of(self.open) else { return (!stop.load(Ordering::Relaxed)).then_some(out) };
        // The cuts after place `i`.
        let later = |i: usize| -> Vec<(usize, &Cut)> { (i + 1..ops.len()).filter_map(|k| Some((k, of(k)?))).collect() };
        let unknown = cuts.iter().skip(self.open + 1).any(|c| matches!(c, Later::Unknown));
        let answer = |done: Done| match (done.by.is_empty(), done.whole) {
            (false, true) => After::Finished(done.by.iter().filter_map(|&k| ops.get(k)).map(|o| o.name.clone()).collect()),
            (true, _) if !unknown && !done.partly => After::Nothing,
            _ => After::Unsure,
        };
        out.wall = answer(open.walls_done(&later(self.open), open.wall_left, stop)?);
        out.floor = answer(open.floors_done(&later(self.open), open.floor_left, stop)?);
        // One that is off finishes nothing.
        let on = ops.get(self.open).is_some_and(|o| !o.suppressed);
        for (i, op) in ops.iter().enumerate().take(if on { self.open } else { 0 }) {
            let Some(c) = of(i) else { continue };
            // A hand-edited one, or a contour that finishes itself, is left as it is.
            let itself = matches!(strategy_of(&op.kind), Some(Strategy::Contour2d { finish_passes: 1.., .. }));
            let Some(tool) = self.tools.iter().find(|t| t.id == op.tool) else { continue };
            if !op.edits.is_empty() || itself {
                continue;
            }
            let leaves = rough_leaves(tool.diameter);
            let done = |done: Done| done.whole && done.by.contains(&self.open);
            let wall = c.wall_left.abs() <= SAME && done(c.walls_done(&later(i), leaves, stop)?);
            let floor = c.floor_left.abs() <= SAME && done(c.floors_done(&later(i), leaves, stop)?);
            if wall || floor {
                out.before.push(CutToSize { operation: op.id.clone(), name: op.name.clone(), wall, floor, leaves });
            }
        }
        (!stop.load(Ordering::Relaxed)).then_some(out)
    }

    /// The walls and floors `op` cuts, or `None` when this can't read them, or it was edited by
    /// hand.
    fn cut(&self, op: &Operation) -> Option<Cut> {
        if op.edits.iter().any(|e| e.on) {
            return None;
        }
        let frame = Frame::of_operation(&self.setup.wcs, op).ok()?;
        let (moved, lost) = resolved_operation(&self.st, &self.setup, op, NO_FIXTURES);
        // One from what holds the part is at its saved number.
        if lost.iter().any(|u| !u.from_fixture) {
            return None;
        }
        let op = moved.as_ref().unwrap_or(op);
        let tool = self.tools.iter().find(|t| t.id == op.tool)?;
        let bodies = &self.setup.part_bodies;
        let (mut walls, mut floors, mut areas) = (Vec::new(), Vec::new(), Vec::new());
        let mut tabs_left = false;
        let passes = match strategy_of(&op.kind)? {
            Strategy::Pocket2d { faces, passes, rest: false } => {
                let read = floor_picks(&self.st, bodies, &frame, tool, faces, false, passes);
                // A floor over the bottom is cut to its own height, not to this one.
                let over =
                    read.heights.iter().flatten().any(|z| solidcraft_cam_toolpath::floor_over(*z, solidcraft_cam_toolpath::lowest_cut(passes)));
                if !read.left_out.is_empty() || over {
                    return None;
                }
                for (r, sides) in read.regions.iter().zip(&read.floors) {
                    let one = std::slice::from_ref(r);
                    let open = if *sides == FloorSides::Open { open_sides(&self.st, bodies, &frame, one, passes.bottom).ok()? } else { Vec::new() };
                    walls.extend(walls_of(r, true, &open)?);
                    areas.push((r.clone(), Side::Inside, open));
                }
                floors = read.regions;
                passes
            }
            whole @ Strategy::Contour2d { passes, open_chain: false, tabs, .. } => {
                let (by_side, _) = contour_by_side(&self.st, bodies, &frame, whole).ok()?;
                for one in if by_side.is_empty() { std::slice::from_ref(whole) } else { &by_side } {
                    let Strategy::Contour2d { edges, side: side @ (Side::Inside | Side::Outside), .. } = one else { return None };
                    let read = edge_loops(&self.st, bodies, &frame, edges, true).ok()?;
                    if !read.findings.is_empty() {
                        return None;
                    }
                    for (r, _, z) in &read.loops {
                        let inside = *side == Side::Inside;
                        let open = if inside { open_sides(&self.st, bodies, &frame, std::slice::from_ref(r), *z).ok()? } else { Vec::new() };
                        walls.extend(walls_of(r, inside, &open)?);
                        areas.push((r.clone(), *side, open));
                    }
                }
                tabs_left = tabs.is_some();
                passes
            }
            _ => return None,
        };
        Some(Cut {
            frame,
            walls,
            floors,
            areas,
            radius: tool.diameter / 2.0,
            corner: square_sided(tool).filter(|_| !tabs_left),
            top: passes.top,
            bottom: passes.bottom,
            wall_left: passes.radial_stock_to_leave,
            floor_left: passes.axial_stock_to_leave,
        })
    }
}

fn strategy_of(kind: &OperationKind) -> Option<&Strategy> {
    match kind {
        OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => Some(s),
        OperationKind::MultiAxis(_) => None,
    }
}

/// A kind of toolpath that never cuts a wall or floor to size.
fn never_finishes(kind: &OperationKind) -> bool {
    matches!(
        strategy_of(kind),
        Some(
            Strategy::Drill { .. }
                | Strategy::Chamfer2d { .. }
                | Strategy::ThreadMill { .. }
                | Strategy::Engrave(_)
                | Strategy::Scribe { .. }
                | Strategy::Probe(_)
                | Strategy::ManualNc(_)
        )
    )
}

/// A toolpath of the setup as another one sees it.
enum Later {
    Cut(Box<Cut>),
    Unknown,
    No,
}

/// A piece of wall, and whether the tool runs on its left as the piece goes.
#[derive(Clone, Copy)]
struct Wall {
    seg: Seg2,
    left: bool,
}

struct Cut {
    frame: Frame,
    walls: Vec<Wall>,
    floors: Vec<Region2>,
    /// The areas the walls stand round, the side cut, and their sides with no wall.
    areas: Vec<(Region2, Side, Vec<Seg2>)>,
    /// The tool's radius.
    radius: f64,
    /// The corner radius of a tool that cuts a wall square down to its foot; `None` for another
    /// shape, and for a contour that leaves tabs: neither is sure to finish a wall.
    corner: Option<f64>,
    top: f64,
    bottom: f64,
    wall_left: f64,
    floor_left: f64,
}

/// How much of some walls or floors is cut again.
struct Done {
    /// By which toolpaths.
    by: Vec<usize>,
    /// All of it is.
    whole: bool,
    /// One runs along it whose tool can't reach all of it.
    partly: bool,
}

impl Cut {
    /// Whether this one's tool, later, gets everywhere `first`'s did between its walls. One no
    /// wider does; a wider one where nothing is too narrow and no corner tighter than it.
    fn as_far_in(&self, first: &Cut, stop: &AtomicBool) -> bool {
        if self.radius <= first.radius + SAME {
            return true;
        }
        // Between two parts cut round from outside, how wide the gap is isn't looked at.
        if first.areas.iter().filter(|(_, side, _)| *side == Side::Outside).count() > 1 {
            return false;
        }
        first.areas.iter().all(|(r, side, open)| {
            let fit = tool_fit(&Solidcore, std::slice::from_ref(r), *side, self.radius, self.wall_left, open, Stop::on(stop));
            fit.is_ok_and(|f| matches!(f, ToolFit { shut: None, necked: None, tight: None, sharp: 0, .. }))
        })
    }

    /// Whether this one, later, cuts `first`'s walls to size right down to their foot.
    fn finishes_walls(&self, first: &Cut, stop: &AtomicBool) -> bool {
        let straight_to = |c: &Cut| c.corner.map(|r| c.bottom + r);
        let foot = straight_to(self).is_some_and(|z| z + self.floor_left <= straight_to(first).unwrap_or(first.bottom) + SAME);
        foot && self.as_far_in(first, stop)
    }

    /// Whether it cuts `first`'s floors to size right up to the walls.
    fn finishes_floors(&self, first: &Cut, stop: &AtomicBool) -> bool {
        self.corner.is_some_and(|r| r <= first.corner.unwrap_or(0.0) + SAME) && self.as_far_in(first, stop)
    }

    /// Whether this one, later, cuts from as high as `first` to as deep, in the same frame.
    fn over(&self, first: &Cut) -> bool {
        let same = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= SAME);
        same(self.frame.origin, first.frame.origin)
            && same(self.frame.x, first.frame.x)
            && same(self.frame.z, first.frame.z)
            && self.top >= first.top - SAME
            && self.bottom + self.floor_left <= first.bottom + SAME
    }

    /// Which of `later` cut some of these walls again closer than `leaves`, and whether they
    /// cut all of them. `None` once `stop` is set.
    fn walls_done(&self, later: &[(usize, &Cut)], leaves: f64, stop: &AtomicBool) -> Option<Done> {
        let later: Vec<(usize, &Cut, bool)> =
            later.iter().filter(|(_, c)| c.over(self) && c.wall_left < leaves - SAME).map(|(k, c)| (*k, *c, c.finishes_walls(self, stop))).collect();
        let mut done = Done { by: Vec::new(), whole: !self.walls.is_empty(), partly: false };
        for w in &self.walls {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            for (p, t) in looks(&w.seg) {
                let mut met = false;
                for (k, c, sure) in &later {
                    if !c.walls.iter().any(|o| o.is_at(p, t, w.left)) {
                        continue;
                    }
                    if !sure {
                        done.partly = true;
                        continue;
                    }
                    met = true;
                    if !done.by.contains(k) {
                        done.by.push(*k);
                    }
                }
                done.whole &= met;
            }
        }
        done.by.sort_unstable();
        Some(done)
    }

    /// The same of these floors.
    fn floors_done(&self, later: &[(usize, &Cut)], leaves: f64, stop: &AtomicBool) -> Option<Done> {
        let (mut done, mut again) = (Done { by: Vec::new(), whole: false, partly: false }, Vec::new());
        for (k, c) in later {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            // Deeper than what would be left, not only than the floor itself.
            if c.floors.is_empty() || !c.over(self) || c.floor_left >= leaves - SAME {
                continue;
            }
            let both = Solidcore.region_boolean(&self.floors, &c.floors, solidcraft_kernel_api::BoolOp::Intersect, 1e-7).unwrap_or_default();
            if !both.iter().any(wider_than_a_sliver) {
                continue;
            }
            if c.finishes_floors(self, stop) {
                done.by.push(*k);
                again.push(&c.floors);
            } else {
                done.partly = true;
            }
        }
        let mut left = self.floors.clone();
        for floors in again {
            // One that can't be worked out is not said to be finished.
            let Ok(cut) = Solidcore.region_boolean(&left, floors, solidcraft_kernel_api::BoolOp::Cut, 1e-7) else { return Some(done) };
            left = cut;
        }
        done.whole = !self.floors.is_empty() && !left.iter().any(wider_than_a_sliver);
        Some(done)
    }
}

/// The corner radius of an end mill with straight sides; `None` for a tool of another shape.
fn square_sided(tool: &Tool) -> Option<f64> {
    if tool.taper_angle.is_some_and(|a| a != 0.0) {
        return None;
    }
    match tool.kind {
        ToolKind::FlatEndMill | ToolKind::BullNoseEndMill => Some(tool.corner_radius.max(0.0)),
        ToolKind::BallEndMill => Some(tool.diameter / 2.0),
        _ => None,
    }
}

impl Wall {
    /// Whether this wall runs through `p` along `t`, with the tool on the same side of it.
    fn is_at(&self, p: Vec2, t: Vec2, left: bool) -> bool {
        if self.seg.distance_to(p) > SAME_WALL {
            return false;
        }
        let own = match self.seg {
            Seg2::Line { a, b } => (b - a).normalized(),
            Seg2::Arc { center, sweep, .. } => (p - center).normalized().map(|u| u.perp() * sweep.signum()),
            _ => None,
        };
        let Some(own) = own else { return false };
        let along = own.dot(t);
        along.abs() > 0.9 && (along > 0.0) == (self.left == left)
    }
}

/// The walls round `region`, the tool inside it or outside, without its `open` sides. `None` when
/// one is neither a line nor an arc.
fn walls_of(region: &Region2, inside: bool, open: &[Seg2]) -> Option<Vec<Wall>> {
    let mut out = Vec::new();
    for lp in region.loops() {
        // An outline goes round its area with it on the left when it runs counterclockwise; the
        // area lies outside a hole.
        let hole = !std::ptr::eq(lp, &region.outer);
        let left = (lp.signed_area() > 0.0) != hole;
        for s in lp.segs.iter().filter(|s| !open.contains(s)) {
            if !matches!(s, Seg2::Line { .. } | Seg2::Arc { .. }) {
                return None;
            }
            out.push(Wall { seg: *s, left: left == inside });
        }
    }
    Some(out)
}

/// Points along `s`, never its very ends (another wall starts there), each with the way it goes.
fn looks(s: &Seg2) -> Vec<(Vec2, Vec2)> {
    let n = (s.length() / LOOK).ceil().clamp(2.0, 100_000.0) as usize;
    (0..n)
        .filter_map(|i| {
            let k = (i as f64 + 0.5) / n as f64;
            match *s {
                Seg2::Line { a, b } => Some((a + (b - a) * k, (b - a).normalized()?)),
                Seg2::Arc { center, radius, start, sweep } => {
                    let part = Seg2::Arc { center, radius, start, sweep: sweep * k };
                    let u = (part.end() - center).normalized()?;
                    Some((center + u * radius, u.perp() * sweep.signum()))
                }
                _ => None,
            }
        })
        .collect()
}

#[cfg(test)]
#[path = "manufacture_finish_after_tests.rs"]
mod tests;
