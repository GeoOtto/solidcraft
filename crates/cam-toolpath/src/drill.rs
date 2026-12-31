//! Drilling: one canned cycle per hole, holes visited nearest-first. The post expands or emits
//! each cycle (G81, G83, G84, ...).

use cad_values::Vec2;
use solidcraft_cam_model::{DrillCycle, Finding, FindingKind, HoleChamfer, Move, MoveKind, Tool, ToolKind};
use solidcraft_math::prelude::*;

use crate::ToolpathError;

/// A hole to drill: its axis position in the frame's XY plane, the Z of its top and how deep it
/// goes below that (mm, positive), and its diameter where known (mm; read by a hole chamfer
/// given as a width). `open_depth` (mm): how deep the part's air runs on under the hole's floor
/// across the hole (a countersink or counterbore from below, a bigger bore), 0 for a blind hole.
/// A cycle that goes deeper than the floor by no more than this cuts only air there (Verify
/// Vera, 2026-12-21, after the trial part's check). `standing`: the material over the hole when the
/// operation starts, where it was read; `None` counts the hole's top as open.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hole {
    pub at: Vec2,
    pub top: f64,
    pub depth: f64,
    pub diameter: Option<f64>,
    pub open_depth: f64,
    pub standing: Option<Standing>,
}

/// The material still over a hole, over the drill's whole diameter: a counterbore not cut yet, or
/// a face not faced. The hole's top is where the finished part ends, so a rapid to it can run
/// into this (SurfCAM comparison, 2026-12-22: 0.296 in of solid).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Standing {
    /// No material there is higher than this (absolute Z).
    pub top: f64,
    /// How far above a floor really cut the reader may still show material (mm, not negative).
    pub skin: f64,
}

impl Hole {
    /// The level the drill's feed starts over: the hole's top, or the material standing over it.
    /// Material no higher than the reader's own skin is a floor already cut: the hole's top.
    #[must_use]
    pub fn starts_over(&self) -> f64 {
        match self.standing {
            Some(s) if s.top.is_finite() && s.top > self.top + s.skin.max(0.0) => s.top,
            _ => self.top,
        }
    }

    /// The absolute Z of the R plane `above` the level the feed starts over, and never inside
    /// material that may be there: within the reader's skin the plane itself still clears it.
    #[must_use]
    pub fn r_plane(&self, above: f64) -> f64 {
        let r = self.starts_over() + above;
        self.standing.map(|s| s.top).filter(|t| t.is_finite()).map_or(r, |t| r.max(t))
    }
}

pub use solidcraft_cam_model::DRILL_USUAL_POINT as USUAL_POINT;

/// How much bigger than a hole a drill may be before it is taken for the wrong one: a hole drawn at a
/// thread's inside diameter is opened up for an insert, or a hole is drilled out on purpose.
const DRILL_OVER: f64 = 1.25;

/// How much bigger than its hole a drill may be with nothing said, mm (.010 in) or as a share of the
/// hole, whichever is more: a hole drawn at a thread's inside diameter is a little under its tap drill,
/// and a drill named in the other unit is off by its rounding.
const DRILL_FITS_WITHIN: f64 = 0.254;
const DRILL_FITS_SHARE: f64 = 0.05;

/// How a drill of `drill` across suits a hole of `hole`, both mm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrillFit {
    /// No bigger than the hole, or by no more than a tap drill is.
    Fits,
    /// It opens the hole up.
    Opens,
    /// Far too big: the toolpath says it in red ([`FindingKind::WiderThanHole`]).
    FarTooBig,
}

/// How a drill suits a hole ([`DrillFit`]). A size that is no size fits.
#[must_use]
pub fn drill_fit(drill: f64, hole: f64) -> DrillFit {
    if !(drill.is_finite() && hole.is_finite() && hole > 0.0) {
        DrillFit::Fits
    } else if drill > hole * DRILL_OVER {
        DrillFit::FarTooBig
    } else if drill > hole + DRILL_FITS_WITHIN.max(hole * DRILL_FITS_SHARE) {
        DrillFit::Opens
    } else {
        DrillFit::Fits
    }
}

/// The red finding of `hole` where `tool` is far too big for it: a mill any bigger than the hole, a
/// drill more than [`DRILL_OVER`] times. Not for what belongs in a smaller hole: a tap, a spot drill, a
/// countersink, a hole's chamfer (`chamfers`), or a mill that opens its top down to a picked face
/// (`to_face`).
pub(crate) fn too_wide(hole: &Hole, tool: &Tool, cycle: DrillCycle, chamfers: bool, to_face: bool) -> Option<FindingKind> {
    use ToolKind::{BallEndMill, BullNoseEndMill, DovetailMill, Drill, FaceMill, FlatEndMill, LollipopMill, SlotMill, TaperedMill};
    let across = hole.diameter.filter(|d| d.is_finite() && *d > 0.0)?;
    let most = match tool.kind {
        Drill => across * DRILL_OVER,
        FlatEndMill | BallEndMill | BullNoseEndMill | FaceMill | SlotMill | LollipopMill | TaperedMill | DovetailMill if !to_face => across + 0.01,
        _ => return None,
    };
    let wide = tool.diameter.is_finite() && tool.diameter > most && !chamfers && !matches!(cycle, DrillCycle::Tap { .. });
    wide.then_some(FindingKind::WiderThanHole { tool: tool.diameter, hole: across, drill: tool.kind == Drill, cut: true })
}

/// `kind` for a hole that is not cut.
pub(crate) fn not_cut(kind: FindingKind) -> FindingKind {
    match kind {
        FindingKind::WiderThanHole { tool, hole, drill, .. } => FindingKind::WiderThanHole { tool, hole, drill, cut: false },
        kind => kind,
    }
}

/// How much deeper than each hole the cycle goes (mm): the tool's point length
/// `(diameter / 2) / tan(tip_angle / 2)` when `tip_through` (not for a tap, whose depth is the
/// thread's), plus `break_through`. A tool that gives no tip angle is flat, and has no point to
/// add; a twist drill that gives none has the usual one ([`USUAL_POINT`]).
///
/// # Errors
/// A `break_through` that is negative or not finite, or `tip_through` with a tool whose tip angle
/// can't be one (`Parameter`, as a chamfer names it).
pub fn extra_depth(cycle: DrillCycle, tip_through: bool, break_through: f64, tool: &Tool) -> Result<f64, ToolpathError> {
    if !(break_through.is_finite() && break_through >= 0.0) {
        return Err(ToolpathError::Parameter { name: "break through", value: break_through });
    }
    let point = if tip_through && !matches!(cycle, DrillCycle::Tap { .. }) {
        let usual = if tool.kind == ToolKind::Drill { USUAL_POINT.to_radians() } else { std::f64::consts::PI };
        let tip = tool.tip_angle.unwrap_or(usual);
        if !(tip.is_finite() && tip > 1e-3 && tip <= std::f64::consts::PI) {
            return Err(ToolpathError::Parameter { name: "tool tip angle", value: tip });
        }
        (tool.diameter / 2.0) / (tip / 2.0).tan()
    } else {
        0.0
    };
    if !point.is_finite() {
        return Err(ToolpathError::Parameter { name: "tool diameter", value: tool.diameter });
    }
    Ok(point + break_through)
}

/// How much deeper than `hole` its cycle goes, mm, of the `extra` asked for: all of it, or with
/// `through_only` only on a hole open below for the whole of the drill's `point` (or ending at the
/// stock's bottom), and there no farther than it is open. A blind hole keeps its own depth.
pub fn extra_of(hole: &Hole, extra: f64, point: f64, through_only: bool, stock_bottom: f64) -> f64 {
    if !through_only || hole.top - hole.depth <= stock_bottom + THROUGH_TOL {
        return extra;
    }
    let open = if hole.open_depth.is_finite() { hole.open_depth.max(0.0) } else { 0.0 };
    if open > THROUGH_TOL && open >= point { extra.min(open) } else { 0.0 }
}

/// Notes for a cycle that goes `extra` mm past each hole's floor (Verify Vera and Bench Ben,
/// #166), whichever setting the extra came from (the point length, the break through, or a
/// tap's break through). The R plane and peck counts follow the new depth; these only name what
/// the deeper cycle may reach, one note per hole at most:
/// - a hole whose floor is above `stock_bottom` and whose `open_depth` is less than `extra`:
///   the cycle goes on into the part under the floor. At the hole's floor; when some air runs
///   on under it, the note says how deep it is.
///
/// Out through the stock's bottom says nothing: whoever made the setup knows what is under the part
/// (George, 2026-12-24). A fixture that is in the setup and is hit there has its own finding.
pub fn through_findings(holes: &[Hole], extra: f64, stock_bottom: f64) -> Vec<Finding> {
    let mut found = Vec::new();
    // A flat-bottom (180°) tool's point length rounds to a hair above 0: not deeper.
    if extra <= THROUGH_TOL {
        return found;
    }
    for h in holes {
        let floor = h.top - h.depth;
        let open = if h.open_depth.is_finite() { h.open_depth.max(0.0) } else { 0.0 };
        if floor > stock_bottom + THROUGH_TOL && extra > open + THROUGH_TOL {
            let kind = if open > THROUGH_TOL {
                FindingKind::note("Drilled {} past the floor; the opening below is only {} deep", &[extra, open])
            } else {
                FindingKind::note("Drilled {} past the floor of a blind hole", &[extra])
            };
            found.push(Finding { at: [h.at.x, h.at.y, floor], kind });
        }
    }
    found
}

/// `hole` drilled on to the stock's bottom when it runs through the part
/// ([`solidcraft_cam_model::Strategy::Drill`]'s `to_stock_bottom`): the part's air under its floor
/// (`open_depth`) reaches the stock's bottom, or nothing of the part is under it at all
/// ([`OPEN_ALL`]). A blind hole, one with the part under it further down (another flange), or one
/// already that deep, is kept as it is.
pub fn to_stock_bottom(hole: &Hole, stock_bottom: f64) -> Hole {
    let floor = hole.top - hole.depth;
    let through = floor - hole.open_depth <= stock_bottom + THROUGH_TOL;
    if through && floor > stock_bottom { Hole { depth: hole.top - stock_bottom, ..*hole } } else { *hole }
}

/// The `open_depth` of a hole with nothing of the part under it, mm: deeper than any stock.
pub const OPEN_ALL: f64 = 1e6;

/// How far a hole's floor may sit from the stock's bottom and still count as through (mm).
pub const THROUGH_TOL: f64 = 1e-3;

/// Clearance plane above the stock top when the operation names none (mm).
pub const DEFAULT_CLEARANCE_ABOVE: f64 = 15.0;
/// Retract (R) plane above each hole's top when the operation names none (mm).
pub const DEFAULT_RETRACT_ABOVE: f64 = solidcraft_cam_model::DEFAULT_DRILL_FEED_HEIGHT;

/// The moves for `holes` with `cycle`: rapid at the absolute `clearance` Z (above everything the
/// tool passes over, the stock top included; never below the highest hole's R plane) to each
/// hole, then one [`MoveKind::Cycle`] whose `to` is the hole's top, `depth` the depth below it
/// and `retract` the absolute Z of the R plane (`retract_above` the top, or the material still
/// standing over the hole: [`Hole::r_plane`]), fed at `feed` (mm/min,
/// the operation's plunge feed: the cycle's feed into the hole; a post makes a tap's feed from
/// its pitch).
pub fn drill(holes: &[Hole], cycle: DrillCycle, clearance: f64, retract_above: f64, feed: f64) -> Result<Vec<Move>, ToolpathError> {
    if holes.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    if !(feed.is_finite() && feed > 0.0) {
        return Err(ToolpathError::Parameter { name: "drilling feed", value: feed });
    }
    if !(retract_above.is_finite() && retract_above > 0.0) {
        return Err(ToolpathError::Parameter { name: "retract height above the hole", value: retract_above });
    }
    if !clearance.is_finite() {
        return Err(ToolpathError::Parameter { name: "clearance height", value: clearance });
    }
    check_cycle(cycle)?;
    for h in holes {
        if !(h.at.x.is_finite() && h.at.y.is_finite() && h.top.is_finite()) {
            return Err(ToolpathError::Parameter { name: "hole position", value: f64::NAN });
        }
        if !(h.depth.is_finite() && h.depth > 0.0) {
            return Err(ToolpathError::Parameter { name: "hole depth", value: h.depth });
        }
    }
    let highest_r = holes.iter().map(|h| h.r_plane(retract_above)).fold(f64::NEG_INFINITY, f64::max);
    if clearance < highest_r {
        return Err(ToolpathError::Parameter { name: "clearance height (below a hole's retract plane)", value: clearance });
    }
    let axis = [0.0, 0.0, 1.0];
    let mut moves = Vec::with_capacity(holes.len() * 2 + 1);
    for h in nearest_order(holes) {
        moves.push(Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to: [h.at.x, h.at.y, clearance], axis, feed: 0.0 });
        moves.push(Move {
            role: solidcraft_cam_model::MoveRole::Auto,
            kind: MoveKind::Cycle { cycle, depth: h.depth, retract: h.r_plane(retract_above) },
            to: [h.at.x, h.at.y, h.top],
            axis,
            feed,
        });
    }
    Ok(moves)
}

/// `holes` with each depth set so a pointed `tool` (its `tip_angle` the included angle, its
/// `tip_diameter` the flat at the point) plunged to it leaves `chamfer` on the hole's top edge
/// (George, 2026-12-07): the cone is `(D - flat) / 2 / tan(half angle)` deep where it is `D`
/// across, `D` the chamfer's top diameter (the hole's diameter plus twice a width). Findings,
/// never refusals, for what the tool can't make (George's rule): a chamfer wider than the tool
/// is cut as wide as the tool goes (one note counting every hole cut so); a hole with no
/// diameter to measure a width from, a top diameter no bigger than the hole or than the tool's
/// flat, or a hole narrower than the tool's flat (the flat would cut a ledge into the top face
/// round it, Vera on #238) is left out and named. Errs only for a tip angle that is not a usable
/// angle or a chamfer size that is not a positive length.
pub fn chamfer_holes(holes: &[Hole], tool: &Tool, chamfer: HoleChamfer) -> Result<(Vec<Hole>, Vec<Finding>), ToolpathError> {
    // A tool with no point (an end mill) can't size a chamfer by depth: every hole is left
    // out, named once, never plunged to a guessed depth (Vera, #236).
    let Some(angle) = tool.tip_angle else {
        let at = holes.first().map_or([0.0; 3], |h| [h.at.x, h.at.y, h.top]);
        let text = "Holes not chamfered: the tool has no point angle, so the chamfer's depth can't be worked out (pick a spot drill, chamfer mill or countersink)";
        return Ok((Vec::new(), vec![Finding { at, kind: FindingKind::note(text, &[]) }]));
    };
    if !(angle.is_finite() && angle > 0.0 && angle < std::f64::consts::PI) {
        return Err(ToolpathError::Parameter { name: "tool tip angle", value: angle });
    }
    let size = match chamfer {
        HoleChamfer::Width { width } => width,
        HoleChamfer::TopDiameter { diameter } => diameter,
    };
    if !(size.is_finite() && size > 0.0) {
        return Err(ToolpathError::Parameter { name: "chamfer size", value: size });
    }
    let flat = tool.tip_diameter.filter(|t| t.is_finite() && *t > 0.0).unwrap_or(0.0);
    let slope = (angle / 2.0).tan();
    let mut kept = Vec::with_capacity(holes.len());
    let mut findings = Vec::new();
    // Holes cut narrower than asked: where their note goes, how many, the widest asked.
    let mut wide: Option<(usize, [f64; 3], usize, f64)> = None;
    for h in holes {
        let at = |z: f64| [h.at.x, h.at.y, z];
        let bore = h.diameter.filter(|d| d.is_finite() && *d > 0.0);
        let wanted = match (chamfer, bore) {
            (HoleChamfer::Width { width }, Some(d)) => d + 2.0 * width,
            (HoleChamfer::Width { .. }, None) => {
                let text = "Hole left out: its diameter is not known, so a chamfer width can't be measured from it (give the top diameter)";
                findings.push(Finding { at: at(h.top), kind: FindingKind::note(text, &[]) });
                continue;
            }
            (HoleChamfer::TopDiameter { diameter }, _) => diameter,
        };
        if let Some(d) = bore
            && wanted <= d + TOL
        {
            let text = "Hole left out: the chamfer's top diameter {} is no bigger than the hole ({})";
            findings.push(Finding { at: at(h.top), kind: FindingKind::note(text, &[wanted, d]) });
            continue;
        }
        if wanted <= flat + TOL {
            let text = "Hole left out: the chamfer's top diameter {} is no bigger than the tool's flat ({})";
            findings.push(Finding { at: at(h.top), kind: FindingKind::note(text, &[wanted, flat]) });
            continue;
        }
        // A flat wider than the hole sits below the top face all round it at any chamfer
        // depth: it would cut a ledge the model keeps, so the hole is left out.
        if let Some(d) = bore
            && flat > d + TOL
        {
            let text = "The tool's flat {} is wider than the hole {}: hole left out, pick a pointed tool";
            findings.push(Finding { at: at(h.top), kind: FindingKind::note(text, &[flat, d]) });
            continue;
        }
        let across = if wanted > tool.diameter + TOL {
            let w = wide.get_or_insert((findings.len(), at(h.top), 0, wanted));
            w.2 += 1;
            w.3 = w.3.max(wanted);
            tool.diameter
        } else {
            wanted
        };
        let depth = (across - flat) / 2.0 / slope;
        if !(depth.is_finite() && depth > 0.0) {
            continue;
        }
        kept.push(Hole { depth, ..*h });
    }
    if let Some((i, at, n, asked)) = wide {
        let text = match n {
            1 => "Chamfer {} across asked, the tool makes {} at most: cut at {}".to_string(),
            n => format!("Chamfers up to {{}} across asked, the tool makes {{}} at most: {n} holes cut at {{}}"),
        };
        let note = Finding { at, kind: FindingKind::note(text, &[asked, tool.diameter, tool.diameter]) };
        findings.insert(i.min(findings.len()), note);
    }
    Ok((kept, findings))
}

/// Closer than this (mm), two diameters are the same.
const TOL: f64 = 1e-6;

fn check_cycle(cycle: DrillCycle) -> Result<(), ToolpathError> {
    let (name, v, positive) = match cycle {
        DrillCycle::Drill { dwell_s } | DrillCycle::Bore { dwell_s } => ("dwell", dwell_s, false),
        DrillCycle::Peck { peck } | DrillCycle::ChipBreak { peck } => ("peck depth", peck, true),
        DrillCycle::Tap { .. } => return Ok(()),
    };
    if !v.is_finite() || v < 0.0 || (positive && v == 0.0) {
        return Err(ToolpathError::Parameter { name, value: v });
    }
    Ok(())
}

/// `holes` from the first, each next one the nearest not yet visited.
pub fn nearest_order(holes: &[Hole]) -> Vec<Hole> {
    let mut left: Vec<Hole> = holes.to_vec();
    let mut out = Vec::with_capacity(left.len());
    let mut at = match left.first() {
        Some(h) => h.at,
        None => return out,
    };
    while !left.is_empty() {
        let mut best = (0, f64::INFINITY);
        for (i, h) in left.iter().enumerate() {
            let d = h.at.dist(at);
            if d < best.1 {
                best = (i, d);
            }
        }
        let h = left.swap_remove(best.0);
        at = h.at;
        out.push(h);
    }
    out
}
