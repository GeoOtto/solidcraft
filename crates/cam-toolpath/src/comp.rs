//! Cutter compensation at the control on 2D finishing (cam-plan "Plan - Cutter compensation";
//! the leads contract's rule that the straight run is never dropped under compensation).
//!
//! The toolpath stays the tool centre at nominal size. Each loop at each depth is entered on a
//! straight lead and, when one fits and its radius is more than the tool's, an arc onto the wall;
//! a compensation marker (`Left`: the tool is on the left of the part's edge along climb motion
//! with M03, G41) comes just before the straight lead-in, and the cancel marker just before the
//! straight lead-out after the arc off. The post writes `G41 D`/`G42 D` on the lead-in and `G40`
//! on the lead-out (Wear and Inverse wear), and for Control it posts the part's edge instead:
//! [`control_profile`] makes that profile, the tool-centre path moved the tool radius back across
//! to the part.
//!
//! - The arc is used only when its radius is at least the tool radius plus [`ARC_MARGIN`]: a
//!   smaller arc with the tool on its inside cannot be offset by the control (Verify Vera,
//!   condition 2 on the leads plan). Without one the straight run meets the wall square.
//! - The straight is [`LEAD_MIN`] long at least (the post's shortest), the tool radius more for
//!   Control (the control moves the tool a radius across on it), or the leads' own straight run
//!   when that is longer.
//! - A loop with no room for its leads anywhere, or one Control can't offset by the tool radius,
//!   is cut without compensation (as Computer would) and named, never dropped (George's rule).

use cad_values::{Region2, Seg2, Vec2};
use solidcraft_cam_model::{CompSide, Compensation, Finding, FindingKind, Leads as LeadsSetting, Move, MoveKind, Passes, comp_notes};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::ToolpathError;
use crate::build::Path;
use crate::geom2::{TOL, seg_meets_seg};

/// The shortest straight compensation lead (mm): the Haas post's minimum, 0.1 in.
pub const LEAD_MIN: f64 = 2.54;

/// How much bigger than the tool radius a lead arc must be under compensation (mm).
pub const ARC_MARGIN: f64 = 0.1;

/// The most back-and-forth legs a zigzag down a compensation lead may take.
pub const MAX_ZIGZAG_LEGS: usize = 2000;

/// How near the loop's start a lead may meet the kept-out region (they touch there).
const TOUCH: f64 = 1e-3;

/// How far (mm) a Control profile point may be from where the tool radius puts it: the post's
/// own check reads to 1e-3 mm.
const PROFILE_TOL: f64 = 1e-4;

/// How an operation's loops are compensated.
#[derive(Clone, Copy, Debug)]
pub struct Comp {
    /// Control: the post writes the part's edge ([`control_profile`]).
    pub control: bool,
    /// The straight run's length (mm).
    pub straight: f64,
    /// The largest arc asked for (mm); 0 for none.
    pub radius: f64,
    /// How far the arc turns (radians).
    pub sweep: f64,
    /// An arc off the wall as well as on.
    pub lead_out_arc: bool,
    /// The cutting tool's radius (mm).
    pub tool_radius: f64,
}

impl Comp {
    /// The compensation `comp` asks for with these passes, or `None` for Computer. The arc is the
    /// passes' leads (else their lead radius, a quarter turn, off as well as on).
    pub fn of(comp: Compensation, passes: &Passes, tool_radius: f64) -> Option<Comp> {
        Comp::with_leads(comp, passes.leads, passes.lead_radius, tool_radius)
    }

    /// The compensation `comp` asks for with these leads (else an arc of `lead_radius`, a
    /// quarter turn, off as well as on), or `None` for Computer.
    pub fn with_leads(comp: Compensation, leads: Option<LeadsSetting>, lead_radius: f64, tool_radius: f64) -> Option<Comp> {
        let control = match comp {
            Compensation::Computer => return None,
            Compensation::Control => true,
            Compensation::Wear | Compensation::InverseWear => false,
        };
        let finite = |v: f64| if v.is_finite() && v > 0.0 { v } else { 0.0 };
        let (radius, sweep, straight, lead_out_arc) = match leads {
            Some(l) => (finite(l.radius), l.sweep, finite(l.straight), l.lead_out),
            None => (finite(lead_radius), std::f64::consts::FRAC_PI_2, 0.0, true),
        };
        let sweep = if sweep.is_finite() && sweep > 0.0 { sweep.min(std::f64::consts::PI) } else { std::f64::consts::FRAC_PI_2 };
        let least = if control { tool_radius + LEAD_MIN } else { LEAD_MIN };
        Some(Comp { control, straight: straight.max(least), radius, sweep, lead_out_arc, tool_radius })
    }
}

/// `leads` as typed, for a loop cut with no compensation: the arc may be smaller than the tool and
/// the straight as short as asked. `None` when they come to nothing.
pub(crate) fn plain_leads(leads: LeadsSetting) -> Option<Comp> {
    let finite = |v: f64| if v.is_finite() && v > 0.0 { v } else { 0.0 };
    let (radius, straight) = (finite(leads.radius), finite(leads.straight));
    let asked = Comp::with_leads(Compensation::Wear, Some(leads), 0.0, 0.0)?;
    (radius.max(straight) > TOL).then_some(Comp { straight, radius, ..asked })
}

/// A loop's compensation leads at its start `p`: in from `start` along a straight to the arc
/// (or to `p` with no arc), out along the arc off (if any) and a straight to `end`.
#[derive(Clone, Copy, Debug)]
pub struct Leads {
    pub start: Vec2,
    pub arc_in: Option<Seg2>,
    pub arc_out: Option<Seg2>,
    pub end: Vec2,
}

impl Leads {
    /// The way on to the loop's start `p`: the straight, if any, then the arc.
    pub(crate) fn on(&self, p: Vec2) -> Vec<Seg2> {
        let straight = Seg2::Line { a: self.start, b: self.lead_in_end(p) };
        std::iter::once(straight).filter(|s| s.length() > TOL).chain(self.arc_in).collect()
    }

    /// The way off from `p`: the arc, then the straight, if any.
    pub(crate) fn off(&self, p: Vec2) -> Vec<Seg2> {
        let straight = Seg2::Line { a: self.arc_out.map_or(p, |a| a.end()), b: self.end };
        self.arc_out.into_iter().chain(Some(straight).filter(|s| s.length() > TOL)).collect()
    }

    /// Where the straight lead-in ends.
    fn lead_in_end(&self, p: Vec2) -> Vec2 {
        self.arc_in.map_or(p, |a| a.start())
    }
}

/// The compensation leads at the start of `segs` (a closed loop of tool centres, climb: the part
/// on its right), on the free side, meeting no loop of `keep` but where they touch the loop at
/// its start, their straights on the side `place` keeps the tool. The arc is tried at the asked
/// radius, halved while still above the tool radius by [`ARC_MARGIN`]; then the straight alone,
/// square to the wall. `None`: no room even for that.
pub fn leads_at<K: Regions>(kernel: &K, segs: &[Seg2], keep: &[Region2], place: RegionPlace, comp: &Comp) -> Result<Option<Leads>, ToolpathError> {
    let Some(first) = segs.first() else { return Ok(None) };
    let p = first.start();
    let Some(d) = first.start_tangent().normalized() else { return Ok(None) };
    let free = d.perp();
    for rho in radii(comp) {
        let leads = shape(p, free, rho, comp);
        if fits(kernel, p, &leads, keep, place)? {
            return Ok(Some(leads));
        }
    }
    Ok(None)
}

/// The arc radii to try, largest first: the asked one, halved while it's still above the tool radius by
/// [`ARC_MARGIN`], then 0 (the straight alone).
fn radii(comp: &Comp) -> Vec<f64> {
    let mut radii = Vec::new();
    let mut rho = comp.radius;
    while rho >= comp.tool_radius + ARC_MARGIN && radii.len() < 4 {
        radii.push(rho);
        rho /= 2.0;
    }
    radii.push(0.0);
    radii
}

/// The pieces onto the start of `segs` and off its end, on the free side (the left of travel), for a path
/// that doesn't close: each end's own, the largest arc `clear` lets by (else the straight alone), and
/// none where not even that is. `clear` is given the pieces and the end of the path they touch.
pub(crate) fn open_leads(segs: &[Seg2], comp: &Comp, clear: impl Fn(&[Seg2], Vec2) -> bool) -> (Vec<Seg2>, Vec<Seg2>) {
    let (Some(first), Some(last)) = (segs.first(), segs.last()) else { return Default::default() };
    let at = |p: Vec2, along: Vec2, on: bool| {
        let Some(d) = along.normalized() else { return Vec::new() };
        let tried = radii(comp).into_iter().map(|rho| {
            let leads = shape(p, d.perp(), rho, comp);
            if on { leads.on(p) } else { leads.off(p) }
        });
        tried.into_iter().find(|pieces| clear(pieces, p)).unwrap_or_default()
    };
    (at(first.start(), first.start_tangent(), true), at(last.end(), last.end_tangent(), false))
}

/// The leads at `p` (free side `free`, left of the loop's direction) with an arc of radius `rho`
/// (0: none).
fn shape(p: Vec2, free: Vec2, rho: f64, comp: &Comp) -> Leads {
    let len = comp.straight;
    if rho <= 0.0 {
        // Too tight for the arc and no straight asked: one as long as the arc's radius.
        let len = if len > TOL { len } else { comp.radius };
        let out = p + free * len;
        return Leads { start: out, arc_in: None, arc_out: None, end: out };
    }
    // The arcs turn counter-clockwise about a centre on the free side: on ends at `p` heading
    // `d`, off starts there.
    let c = p + free * rho;
    let at_p = (-free).angle();
    let arc_in = Seg2::Arc { center: c, radius: rho, start: at_p - comp.sweep, sweep: comp.sweep };
    let tangent = |angle: f64| Vec2::new(angle.cos(), angle.sin()).perp();
    let start = arc_in.start() - tangent(at_p - comp.sweep) * len;
    let (arc_out, end) = if comp.lead_out_arc {
        let arc = Seg2::Arc { center: c, radius: rho, start: at_p, sweep: comp.sweep };
        (Some(arc), arc.end() + tangent(at_p + comp.sweep) * len)
    } else {
        (None, p + free * len)
    };
    Leads { start, arc_in: Some(arc_in), arc_out, end }
}

/// The lead pieces of `leads` onto the loop `segs`: the straight in, the arcs, the straight out.
pub fn pieces(segs: &[Seg2], leads: &Leads) -> Vec<Seg2> {
    let p = segs.first().map_or(leads.start, |s| s.start());
    lead_pieces(p, leads)
}

fn lead_pieces(p: Vec2, leads: &Leads) -> Vec<Seg2> {
    let mut pieces = vec![Seg2::Line { a: leads.start, b: leads.lead_in_end(p) }];
    pieces.extend(leads.arc_in);
    pieces.extend(leads.arc_out);
    let off_from = leads.arc_out.map_or(p, |a| a.end());
    if off_from.dist(leads.end) > TOL {
        pieces.push(Seg2::Line { a: off_from, b: leads.end });
    }
    pieces
}

/// Whether every piece of `leads` keeps off `keep` but where it touches the loop at `p`, and its
/// straights lie on the side the tool is kept.
fn fits<K: Regions>(kernel: &K, p: Vec2, leads: &Leads, keep: &[Region2], place: RegionPlace) -> Result<bool, ToolpathError> {
    let pieces = lead_pieces(p, leads);
    for region in keep {
        for lp in region.loops() {
            for seg in &lp.segs {
                for piece in &pieces {
                    if seg_meets_seg(piece, seg).into_iter().any(|q| q.dist(p) > TOUCH) {
                        return Ok(false);
                    }
                }
            }
        }
    }
    for q in [leads.start, leads.end] {
        let mut inside_any = false;
        for region in keep {
            inside_any |= crate::place::place_of(kernel, region, q)? == RegionPlace::Inside;
        }
        let free = match place {
            RegionPlace::Outside => !inside_any,
            _ => inside_any,
        };
        if !free {
            return Ok(false);
        }
    }
    Ok(true)
}

/// One compensated pass round `segs` at `z` on `leads`: down at the straight's start (a zigzag
/// along it from `z_above` when `ramp` is set, else straight down; the caller has the tool there
/// already when `there`), compensation on, the straight and arc on, the loop, the arc off,
/// compensation off, the straight out. `heights` are the retract and clearance heights.
#[allow(clippy::too_many_arguments)]
pub(crate) fn cut(
    path: &mut Path,
    segs: &[Seg2],
    leads: &Leads,
    z_above: f64,
    z: f64,
    ramp: Option<f64>,
    heights: (f64, f64),
    there: bool,
) -> Result<(), ToolpathError> {
    let (retract, clearance) = heights;
    let Some(p) = segs.first().map(|s| s.start()) else { return Ok(()) };
    let lead_in_end = leads.lead_in_end(p);
    if !there {
        match ramp.filter(|_| z_above > z + TOL) {
            Some(angle) => {
                path.retract_and_enter(leads.start, z_above, retract, clearance);
                zigzag_down(path, leads.start, lead_in_end, z_above, z, angle)?;
            }
            None => path.retract_and_enter(leads.start, z, retract, clearance),
        }
    }
    let cutting = path.feeds().cutting;
    path.compensation(Some(CompSide::Left));
    path.tagged(solidcraft_cam_model::MoveRole::LeadIn, |path| {
        path.line([lead_in_end.x, lead_in_end.y, z], cutting);
        if let Some(a) = leads.arc_in {
            path.segs_at(&[a], z);
        }
    });
    path.segs_at(segs, z);
    path.tagged(solidcraft_cam_model::MoveRole::LeadOut, |path| {
        if let Some(a) = leads.arc_out {
            path.segs_at(&[a], z);
        }
        path.compensation(None);
        path.line([leads.end.x, leads.end.y, z], cutting);
    });
    Ok(())
}

/// One pass along `segs` at `z` with no compensation, the tool already at the start of `on`: in on those
/// pieces, the pass, and off on `off`.
pub(crate) fn cut_plain(path: &mut Path, on: &[Seg2], segs: &[Seg2], off: &[Seg2], z: f64) {
    path.tagged(solidcraft_cam_model::MoveRole::LeadIn, |path| path.segs_at(on, z));
    path.segs_at(segs, z);
    path.tagged(solidcraft_cam_model::MoveRole::LeadOut, |path| path.segs_at(off, z));
}

/// Down from `z_from` to `z_to` back and forth along the straight `q`-`p`, starting and ending at
/// `q`, never steeper than `angle`: an even number of legs, each dropping the same height. An
/// angle so shallow that it needs more than [`MAX_ZIGZAG_LEGS`] legs is refused by name.
fn zigzag_down(path: &mut Path, q: Vec2, p: Vec2, z_from: f64, z_to: f64, angle: f64) -> Result<(), ToolpathError> {
    let drop = z_from - z_to;
    if drop <= TOL {
        path.line([q.x, q.y, z_to], path.feeds().plunge);
        return Ok(());
    }
    let legs = drop / (q.dist(p) * angle.tan());
    if !(legs.is_finite() && legs <= MAX_ZIGZAG_LEGS as f64) {
        return Err(ToolpathError::Parameter { name: "ramp angle (too shallow to zigzag down the compensation lead)", value: angle });
    }
    let mut legs = (legs.ceil() as usize).max(1);
    legs += legs % 2;
    let step = drop / legs as f64;
    let ramp = path.feeds().ramp;
    for k in 1..=legs {
        let at = if k % 2 == 1 { p } else { q };
        path.line([at.x, at.y, z_from - step * k as f64], ramp);
    }
    Ok(())
}

/// What a strategy says about the loops it could not compensate.
#[derive(Default)]
pub(crate) struct CompLog {
    /// Where a loop had no room for its leads.
    pub no_room: Option<[f64; 3]>,
    /// Where a pass was cut without compensation because it lifts over tabs or round fixtures.
    pub lifted: Option<[f64; 3]>,
    /// Where a contour on the edge (no side) was cut without compensation.
    pub on_edge: Option<[f64; 3]>,
    /// Where edges cut from end to end were cut without compensation.
    pub open: Option<[f64; 3]>,
}

impl CompLog {
    /// Loop `lp` of `paths` at depth `z` is cut without compensation: no room, or no side.
    pub fn missed(&mut self, paths: &crate::contour::CentreLoops, lp: &cad_values::Loop2, z: f64) {
        let p = lp.segs.first().map_or(Vec2::new(0.0, 0.0), |s| s.start());
        let slot = if paths.keep.is_some() { &mut self.no_room } else { &mut self.on_edge };
        slot.get_or_insert([p.x, p.y, z]);
    }

    pub fn findings(&self) -> Vec<Finding> {
        let mut out = Vec::new();
        if let Some(at) = self.no_room {
            out.push(Finding { at, kind: FindingKind::note(comp_notes::NO_ROOM, &[]) });
        }
        if let Some(at) = self.on_edge {
            out.push(Finding { at, kind: FindingKind::note(comp_notes::ON_EDGE, &[]) });
        }
        if let Some(at) = self.open {
            out.push(open_chain(at));
        }
        if let Some(at) = self.lifted {
            out.push(Finding { at, kind: FindingKind::note(comp_notes::LIFTED, &[]) });
        }
        out
    }
}

/// The note for an operation set to compensate at the control whose strategy (or setting) does
/// not place compensation leads yet: cut as Computer.
pub fn not_built(at: [f64; 3]) -> Finding {
    Finding { at, kind: FindingKind::note(comp_notes::NOT_BUILT, &[]) }
}

/// The note for passes cut round a fixture, which have no place for the leads: cut as Computer.
pub fn round_fixtures(at: [f64; 3]) -> Finding {
    Finding { at, kind: FindingKind::note(comp_notes::LIFTED, &[]) }
}

/// The note for edges cut from end to end, which have no compensation leads yet: cut as Computer.
pub fn open_chain(at: [f64; 3]) -> Finding {
    Finding { at, kind: FindingKind::note(comp_notes::OPEN_CHAIN, &[]) }
}

/// The part's edge the control offsets under Control compensation: `moves` with every point
/// inside each compensation span moved `radius` back across to the part's side (cam-plan "Plan -
/// Cutter compensation", Post; checked the same way by the Haas post): along a line, the line
/// moved over; an arc concentric, `radius` larger with the tool inside it or smaller outside (an
/// arc of the tool radius about an outside corner becomes that corner, an arc of no radius); at a
/// sharp turn toward the tool, where the two moved pieces meet; the lead-in's end by the move
/// after it, the lead-out's start by the move before it. A span that can't be moved over (an
/// arc tighter than the tool with the tool outside it, a sharp turn away from the tool, a corner
/// next to a lead) is cut without compensation: its markers are taken out of the moves and its
/// start is returned so it is named. Returns the moves, the profile (`None` when no span is
/// left), and those starts.
pub fn control_profile(moves: Vec<Move>, radius: f64) -> (Vec<Move>, Option<Vec<Move>>, Vec<[f64; 3]>) {
    let mut moves = moves;
    let mut left_out = Vec::new();
    loop {
        let spans = match solidcraft_cam_model::compensation_spans(&moves) {
            Ok(s) => s,
            // Not one of ours: no markers survive a bad span list.
            Err(_) => {
                let start = moves.iter().find(|m| matches!(m.kind, MoveKind::Compensation { .. })).map(|m| m.to);
                moves.retain(|m| !matches!(m.kind, MoveKind::Compensation { .. }));
                left_out.extend(start);
                return (moves, None, left_out);
            }
        };
        if spans.is_empty() {
            return (moves, None, left_out);
        }
        let mut profile = moves.clone();
        let mut bad = None;
        for (k, s) in spans.iter().enumerate() {
            match offset_span(&moves, s.lead_in, s.lead_out, radius) {
                Ok(points) => {
                    for (i, to) in points {
                        if let Some(m) = profile.get_mut(i) {
                            m.to = to;
                        }
                    }
                }
                Err(()) => {
                    bad = Some(k);
                    break;
                }
            }
        }
        let Some(k) = bad else {
            return (moves, Some(profile), left_out);
        };
        // Take that span's two markers out and try again.
        let s = &spans[k];
        left_out.extend(moves.get(s.lead_in).map(|m| m.to));
        let markers: Vec<usize> = (s.lead_in.saturating_sub(1)..s.lead_out)
            .filter(|&i| moves.get(i).is_some_and(|m| matches!(m.kind, MoveKind::Compensation { .. })))
            .collect();
        for i in markers.into_iter().rev() {
            moves.remove(i);
        }
    }
}

/// An XY piece the profile moves over: a line through `at` along `dir`, or a circle.
#[derive(Clone, Copy)]
enum Offset {
    Line { at: Vec2, dir: Vec2 },
    Circle { center: Vec2, radius: f64 },
}

/// One compensated move as the profile sees it.
#[derive(Clone, Copy)]
struct Piece {
    from: Vec2,
    to: Vec2,
    /// `Some((center, turns_left))` for an arc.
    arc: Option<(Vec2, bool)>,
}

impl Piece {
    /// The unit direction of travel at the start (`at_end` false) or end.
    fn tangent(&self, at_end: bool) -> Option<Vec2> {
        match self.arc {
            None => (self.to - self.from).normalized(),
            Some((c, left)) => {
                let u = ((if at_end { self.to } else { self.from }) - c).normalized()?;
                Some(if left { u.perp() } else { -u.perp() })
            }
        }
    }

    /// The unit normal toward the tool (on the left of travel, `CompSide::Left`).
    fn normal(&self, at_end: bool) -> Option<Vec2> {
        self.tangent(at_end).map(|t| t.perp())
    }

    /// The piece moved `radius` across to the part, or `None` for an arc the tool is outside of
    /// and tighter than the tool.
    fn offset(&self, radius: f64) -> Option<Offset> {
        match self.arc {
            None => {
                let n = self.normal(false)?;
                Some(Offset::Line { at: self.from - n * radius, dir: self.tangent(false)? })
            }
            Some((c, left)) => {
                let rc = self.to.dist(c);
                // Turning left, the tool (on the left) is inside the arc.
                let rp = if left { rc + radius } else { rc - radius };
                (rp >= -PROFILE_TOL).then_some(Offset::Circle { center: c, radius: rp.max(0.0) })
            }
        }
    }

    /// An arc whose profile is a corner (no radius).
    fn is_corner(&self, radius: f64) -> bool {
        matches!(self.arc, Some((c, false)) if (self.to.dist(c) - radius).abs() <= PROFILE_TOL)
    }
}

/// The profile points of the span from `lead_in` to `lead_out` (move indices; `lead_out` is the
/// straight after the cancel marker), as (move index, new point).
fn offset_span(moves: &[Move], lead_in: usize, lead_out: usize, radius: f64) -> Result<Vec<(usize, [f64; 3])>, ()> {
    let xy = |m: &Move| Vec2::new(m.to[0], m.to[1]);
    let before = moves.iter().take(lead_in).rev().find(|m| !m.kind.is_marker()).ok_or(())?;
    let mut pieces: Vec<(usize, Piece, f64)> = Vec::new();
    let mut from = xy(before);
    for (i, m) in moves.iter().enumerate().take(lead_out + 1).skip(lead_in) {
        let arc = match &m.kind {
            k if k.is_marker() => continue,
            MoveKind::Linear => None,
            MoveKind::Arc { center, normal, ccw } => Some((Vec2::new(center[0], center[1]), *ccw == (normal[2] > 0.0))),
            _ => return Err(()),
        };
        let to = xy(m);
        pieces.push((i, Piece { from, to, arc }, m.to[2]));
        from = to;
    }
    // pieces[0] is the lead-in, the last the lead-out (left as it is).
    let last = pieces.len().checked_sub(1).ok_or(())?;
    let mut out = Vec::new();
    for k in 0..last {
        let (i, a, z) = pieces[k];
        let (_, b, _) = pieces[k + 1];
        let corner_a = k > 0 && a.is_corner(radius);
        let corner_b = k + 1 < last && b.is_corner(radius);
        if (k == 0 && corner_b) || (k + 1 == last && corner_a) || (corner_a && corner_b) {
            return Err(());
        }
        if k > 0 && a.offset(radius).is_none() {
            return Err(());
        }
        let point = if k == 0 {
            a.to - b.normal(false).ok_or(())? * radius
        } else if k + 1 == last {
            a.to - a.normal(true).ok_or(())? * radius
        } else {
            let (Some(t1), Some(t2), Some(n1), Some(n2)) = (a.tangent(true), b.tangent(false), a.normal(true), b.normal(false)) else {
                return Err(());
            };
            if (n1 - n2).len() * radius <= PROFILE_TOL || corner_a || corner_b {
                a.to - n1 * radius
            } else if t1.cross(t2) > 0.0 {
                // A sharp turn toward the tool: where the two moved pieces meet.
                let near = a.to - n1 * radius;
                meet(a.offset(radius).ok_or(())?, b.offset(radius).ok_or(())?, near).ok_or(())?
            } else {
                return Err(());
            }
        };
        out.push((i, [point.x, point.y, z]));
    }
    Ok(out)
}

/// The meeting point of two moved pieces nearest `near`.
fn meet(a: Offset, b: Offset, near: Vec2) -> Option<Vec2> {
    let line_circle = |at: Vec2, dir: Vec2, c: Vec2, r: f64| -> Vec<Vec2> {
        let f = at - c;
        let bq = f.dot(dir);
        let disc = bq * bq - (f.dot(f) - r * r);
        if disc < 0.0 {
            return Vec::new();
        }
        let s = disc.sqrt();
        vec![at + dir * (-bq - s), at + dir * (-bq + s)]
    };
    let found: Vec<Vec2> = match (a, b) {
        (Offset::Line { at: p, dir: d }, Offset::Line { at: q, dir: e }) => {
            let den = d.cross(e);
            if den.abs() <= 1e-12 {
                return None;
            }
            vec![p + d * ((q - p).cross(e) / den)]
        }
        (Offset::Line { at, dir }, Offset::Circle { center, radius }) | (Offset::Circle { center, radius }, Offset::Line { at, dir }) => {
            line_circle(at, dir, center, radius)
        }
        (Offset::Circle { center: c1, radius: r1 }, Offset::Circle { center: c2, radius: r2 }) => {
            let d = c1.dist(c2);
            if d <= TOL || d > r1 + r2 || d < (r1 - r2).abs() {
                return None;
            }
            let a = (r1 * r1 - r2 * r2 + d * d) / (2.0 * d);
            let h = (r1 * r1 - a * a).max(0.0).sqrt();
            let u = (c2 - c1) * (1.0 / d);
            let m = c1 + u * a;
            vec![m + u.perp() * h, m - u.perp() * h]
        }
    };
    found.into_iter().min_by(|x, y| x.dist(near).total_cmp(&y.dist(near)))
}
