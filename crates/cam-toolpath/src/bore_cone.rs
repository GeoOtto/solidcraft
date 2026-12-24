//! Boring a hole's cone face (a countersink, a chamfer round a hole's edge) with a ball or bull
//! nose end mill: down the wall on one spiral, by the point where the tool touches it. Part of
//! [`crate::bore`]; contract with Verify Vera, 2026-12-23.
//!
//! **The touching point.** At height `z` the wall stands at radius `rho(z)`, and its normal into
//! the air is `(-cos a, sin a)` (out from the axis, up) for a wall leaning `a` from upright. The
//! tool's corner, of radius `c`, touches there when its centre is `c` along that normal, and the
//! tool's middle is the flat's half width further in. A layer `t` off the wall stands `t` further
//! along the normal.
//!
//! **One layer.** In beside the wall above the stock, down on a helix at the cone's top radius to
//! where the tool touches its top edge (it makes no wall, so at the straight bore's pitch), down the wall on a spiral, once round flat at the bottom,
//! off the wall by at most [`CORE_LEAD`](crate::bore::CORE_LEAD) and up at feed. The spiral is
//! short lines: a chord of a circle inside a hole leaves metal, it never takes the wall.
//!
//! **From solid.** A layer further off the wall stops higher than the next one (its tip would be in
//! the metal under the cone), so low down the next layer takes more than its stepover.

use cad_geom::det::DetMath;
use cad_values::{Seg2, Vec2};
use solidcraft_cam_model::{Finding, FindingKind, MoveRole, Passes, Tool, ToolKind};
use std::f64::consts::PI;

use crate::bore::{BoreHole, BoreSpec, CORE_LEAD, CORE_LEAD_SHARE, MAX_RINGS, MIN_ORBIT, default_pitch, orbit_ccw, ring_engagement};
use crate::build::Path;
use crate::{Stop, ToolpathError};

/// A cone face round a hole's axis, opening upward, in the frame's coordinates (mm).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cone {
    pub top_diameter: f64,
    pub bottom_diameter: f64,
    pub top: f64,
    pub bottom: f64,
    /// The lowest and highest the tool may touch the wall with the rest of it clear of the part
    /// (a floor just under the bottom edge, a wall standing over the top one).
    pub reach: Option<(f64, f64)>,
}

/// The height of the ridges the default pitch leaves on the wall (mm; .001 in): what a ball nose
/// chamfer leaves too, so the two look the same.
pub const DEFAULT_CUSP: f64 = 0.0254;
/// How far a line of the spiral may stand off the true one (mm; .0002 in).
pub const SPIRAL_TOLERANCE: f64 = 0.005;
/// Most lines one cone's spirals may have.
const MAX_LINES: f64 = 2_000_000.0;

/// The corner radius a tool bores a cone with: a ball's whole radius (some library balls carry
/// none), a bull nose's corner. `None` for a tool with no round corner.
pub fn corner_of(tool: &Tool) -> Option<f64> {
    let r = tool.diameter / 2.0;
    let c = match tool.kind {
        ToolKind::BallEndMill => r,
        ToolKind::BullNoseEndMill | ToolKind::FlatEndMill => tool.corner_radius.min(r),
        _ => return None,
    };
    (c.is_finite() && c > 1e-3).then_some(c)
}

/// How far from the hole's middle `tool` sweeps while it touches the top edge of `cone`: a round
/// corner sticks out past the edge it touches (.037 in for a 1/4 ball on a 45 degree countersink).
/// The edge itself for a tool with no round corner, which cuts nothing here.
#[must_use]
pub fn swept_radius(cone: &Cone, tool: &Tool) -> f64 {
    let (r, edge) = (tool.diameter / 2.0, cone.top_diameter / 2.0);
    let touch = corner_of(tool).and_then(|corner| Touch::new(cone, r, corner));
    touch.map_or(edge, |t| edge.max(t.tool(cone.top, 0.0).0 + r))
}

/// The depth down Z a turn that leaves ridges `cusp` high on a wall leaning so that its cosine
/// is `cos`, cut by a corner of radius `corner`.
pub fn cusp_pitch(corner: f64, cusp: f64, cos: f64) -> f64 {
    let h = cusp.clamp(0.0, corner);
    2.0 * (h * (2.0 * corner - h)).max(0.0).sqrt() * cos
}

/// The tool on a cone's wall.
#[derive(Clone, Copy, Debug)]
pub struct Touch {
    /// Radius of the wall at height 0, and how much it grows a mm up.
    base: f64,
    lean: f64,
    pub cos: f64,
    pub sin: f64,
    corner: f64,
    flat: f64,
}

impl Touch {
    /// `None` for a face that is no cone opening upward, or numbers that can't be used.
    pub fn new(cone: &Cone, tool_radius: f64, corner: f64) -> Option<Touch> {
        let (rt, rb) = (cone.top_diameter / 2.0, cone.bottom_diameter / 2.0);
        let lean = (rt - rb) / (cone.top - cone.bottom);
        let all = [rt, rb, cone.top, cone.bottom, lean, tool_radius, corner];
        if all.iter().any(|v| !v.is_finite()) || cone.top <= cone.bottom || rb < -1e-9 || lean <= 1e-9 || lean > 1e6 || corner > tool_radius + 1e-9 {
            return None;
        }
        let cos = 1.0 / (1.0 + lean * lean).sqrt();
        Some(Touch { base: rb - lean * cone.bottom, lean, cos, sin: lean * cos, corner, flat: (tool_radius - corner).max(0.0) })
    }

    pub fn wall(&self, z: f64) -> f64 {
        self.base + self.lean * z
    }

    /// The tool's middle from the axis, and its tip's height, touching a layer `off` the wall
    /// (along the normal) at the wall's height `z`.
    pub fn tool(&self, z: f64, off: f64) -> (f64, f64) {
        let along = off + self.corner;
        (self.wall(z) - along * self.cos - self.flat, z + along * self.sin - self.corner)
    }

    /// The wall's height where the tool's middle, `off` the wall, is `rc` from the axis.
    fn height_at(&self, rc: f64, off: f64) -> f64 {
        (rc + self.flat + (off + self.corner) * self.cos - self.base) / self.lean
    }
}

/// How far off the wall each layer stands, in cutting order: from metal `deep` thick (along the
/// normal) down to the wall, at most `step` apart; only the last `count` of them when set; the
/// last span split into `finishing` equal steps.
fn layers(deep: f64, step: f64, count: Option<u32>, finishing: u32) -> Option<Vec<f64>> {
    let need = (deep.max(0.0) / step - 1e-9).ceil().max(1.0);
    let n = count.map_or(need, |c| need.min(f64::from(c)));
    if !(n + f64::from(finishing) <= MAX_RINGS as f64) {
        return None;
    }
    // All of them share the metal evenly; a number asked for stands the stepover apart.
    let apart = if count.is_none() { deep.max(0.0) / n } else { step.min(deep.max(0.0)) };
    let mut out: Vec<f64> = (1..n as usize).rev().map(|k| apart * k as f64).collect();
    let f = finishing.max(1);
    out.extend((1..=f).map(|k| apart * (1.0 - f64::from(k) / f64::from(f))));
    Some(out)
}

/// The tool, heights and steps [`crate::bore::bore`] has worked out for the whole operation.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Setting {
    pub step: f64,
    pub ae_limit: f64,
    pub retract: f64,
    pub clearance: f64,
}

/// Cuts the cone of `hole`; what is left or left out is named in `findings`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn bore_cone(
    path: &mut Path,
    hole: &BoreHole,
    cone: &Cone,
    spec: &BoreSpec,
    passes: &Passes,
    tool: &Tool,
    set: Setting,
    findings: &mut Vec<Finding>,
    stop: Stop,
) -> Result<(), ToolpathError> {
    let at3 = [hole.at.x, hole.at.y, cone.top.min(passes.top)];
    let mut leave_out = |kind| findings.push(Finding { at: at3, kind });
    let r = tool.diameter / 2.0;
    let Some(corner) = corner_of(tool) else {
        leave_out(FindingKind::note("A hole's cone needs a ball or bull nose end mill: it is left uncut", &[]));
        return Ok(());
    };
    let Some(touch) = Touch::new(cone, r, corner) else {
        leave_out(FindingKind::Unreached);
        return Ok(());
    };
    // Stock to leave, along the wall's normal.
    let stock = passes.radial_stock_to_leave * touch.cos + passes.axial_stock_to_leave * touch.sin;
    // The wall's heights asked for, then those the tool reaches.
    let (ask_low, ask_high) = (cone.bottom.max(hole.bottom.unwrap_or(passes.bottom)), cone.top.min(passes.top));
    if ask_high <= ask_low {
        leave_out(FindingKind::note("The heights leave none of this cone to cut", &[]));
        return Ok(());
    }
    let (clear_low, clear_high) = cone.reach.unwrap_or((ask_low, ask_high));
    let high = ask_high.min(clear_high);
    let narrow = touch.height_at(MIN_ORBIT, stock);
    if narrow >= high {
        leave_out(FindingKind::TooNarrow { needs: 2.0 * (MIN_ORBIT + (stock + corner) * touch.cos + r - corner) });
        return Ok(());
    }
    let low = ask_low.max(clear_low).max(narrow);
    if low >= high {
        leave_out(FindingKind::Unreached);
        return Ok(());
    }
    if low > ask_low + 1e-6 {
        leave_out(if narrow >= clear_low {
            FindingKind::note("The cone gets too small for this tool: the last {} of its depth is left uncut", &[low - ask_low])
        } else {
            FindingKind::note("The tool would touch the part under this cone: the last {} of its depth is left uncut", &[low - ask_low])
        });
    }
    if high < ask_high - 1e-6 {
        leave_out(FindingKind::note("The tool would touch the part over this cone: the top {} of its depth is left uncut", &[ask_high - high]));
    }
    // The holder must stay above the top.
    if tool.body_length > 0.0 && touch.tool(low, stock).1 + tool.body_length < passes.top {
        leave_out(FindingKind::Unreached);
        return Ok(());
    }
    // What is open already: a drilled hole that goes through the cone's heights.
    let there = hole.start_diameter.map(|s| s / 2.0).filter(|s| {
        s.is_finite() && *s > 0.0 && hole.start_bottom.is_none_or(|z| z <= low + 1e-9) && hole.start_top.is_none_or(|z| z >= high - 1e-9)
    });
    let deep = (touch.wall(high) - there.unwrap_or(0.0)) * touch.cos - stock;
    let step = set.step.min(r);
    let mut offs: Vec<f64> = layers(deep, step, spec.radial_passes, spec.finishing_passes).ok_or(ToolpathError::TooManyPasses)?;
    // A layer with no orbit at the cone's top has nothing to go round.
    offs.retain(|off| *off <= 1e-9 || touch.tool(high, stock + off).0 >= MIN_ORBIT);
    if spec.spring_pass {
        offs.push(0.0);
    }
    let pitch = spec.pitch.unwrap_or_else(|| cusp_pitch(corner, DEFAULT_CUSP, touch.cos)).max(1e-4);

    let inner = offs.first().map_or(0.0, |off| touch.tool(high, stock + off).0 - r);
    let core = inner > there.unwrap_or(0.0) + 1e-9;
    if core {
        leave_out(FindingKind::CoreLeft { diameter: 2.0 * inner, loose: !hole.floor });
    }
    let ccw = orbit_ccw(true, spec.climb);
    path.section("bore", false);
    let mut lines = 0.0;
    let mut before = there.map(|_| deep);
    for off in &offs {
        stop.check()?;
        let t = stock + off;
        let end = low.max(touch.height_at(MIN_ORBIT, t));
        let (rc, tip) = touch.tool(high, t);
        let width = before.map_or(tool.diameter, |b| (b - off).max(0.0));
        before = Some(before.map_or(*off, |b| b.min(*off)));
        let turns = ((high - end) / pitch - 1e-9).ceil().max(1.0);
        if width > set.ae_limit + 1e-9 {
            findings.push(Finding {
                at: [hole.at.x + rc, hole.at.y, passes.top],
                kind: FindingKind::EngagementOverLimit {
                    angle: if width >= tool.diameter { PI } else { ring_engagement(true, rc, r, Some(rc + r - width)) },
                    limit: (1.0 - set.ae_limit / r).clamp(-1.0, 1.0).det_acos(),
                    length: 2.0 * PI * rc * (turns + 1.0),
                    spots: 1,
                    longest: 0.0,
                },
            });
        }
        // Lines a turn, so that each stands within the tolerance of the circle it is a chord of.
        let half = (1.0 - (SPIRAL_TOLERANCE / rc).min(0.5)).det_acos();
        let sides = (PI / half).ceil().max(12.0);
        lines += turns * sides;
        if !(lines <= MAX_LINES) {
            return Err(ToolpathError::TooManyPasses);
        }
        layer(
            path,
            hole.at,
            &touch,
            t,
            (high, end),
            (passes.top.max(tip), pitch.max(default_pitch(tool.diameter))),
            (turns, sides),
            ccw,
            r,
            set,
            stop,
        )?;
    }
    if let Some(q) = path.pos() {
        path.rapid([q[0], q[1], set.retract.max(q[2])]);
    }
    Ok(())
}

/// One layer `t` off the wall, from the wall's height `high` to `end`; see the module's words.
#[allow(clippy::too_many_arguments)]
fn layer(
    path: &mut Path,
    c: Vec2,
    touch: &Touch,
    t: f64,
    (high, end): (f64, f64),
    (over, pitch): (f64, f64),
    (turns, sides): (f64, f64),
    ccw: bool,
    r: f64,
    set: Setting,
    stop: Stop,
) -> Result<(), ToolpathError> {
    let s = if ccw { 1.0 } else { -1.0 };
    let feed = path.feeds().cutting;
    let on = |rc: f64, a: f64| (c.x + rc * a.det_cos(), c.y + rc * a.det_sin());
    let (rc, tip) = touch.tool(high, t);
    let lead = |rc: f64| CORE_LEAD.min(CORE_LEAD_SHARE * 2.0 * r).min(rc / 2.0);
    // In beside the wall, above the stock.
    let l = lead(rc);
    let mid = Vec2::new(c.x + rc - l, c.y);
    let start = [mid.x, mid.y - s * l, over];
    match path.pos() {
        Some(q) if q[2] < set.retract - 1e-9 => path.line(start, feed),
        _ => path.retract_and_enter(Vec2::new(start[0], start[1]), over, set.retract, set.clearance),
    }
    path.tagged(MoveRole::LeadIn, |p| p.seg(&Seg2::Arc { center: mid, radius: l, start: -s * PI / 2.0, sweep: s * PI / 2.0 }, over, over, feed));
    // Down to the cone's top edge at its own radius, in whole turns.
    if over - tip > 1e-9 {
        let halves = 2.0 * ((over - tip) / pitch - 1e-9).ceil().max(1.0);
        if !(halves <= 2.0 * MAX_RINGS as f64) {
            return Err(ToolpathError::TooManyPasses);
        }
        let n = halves as usize;
        let at = |i: usize| if i == n { tip } else { over - (over - tip) * i as f64 / halves };
        for i in 0..n {
            let a = if i % 2 == 0 { 0.0 } else { PI };
            path.tagged(MoveRole::Cut, |p| p.seg(&Seg2::Arc { center: c, radius: rc, start: a, sweep: s * PI }, at(i), at(i + 1), feed));
        }
    }
    // Down the wall.
    let n = (turns * sides) as usize;
    for i in 1..=n {
        if i % 4096 == 0 {
            stop.check()?;
        }
        let z = if i == n { end } else { high - (high - end) * i as f64 / n as f64 };
        let (rc, tip) = touch.tool(z, t);
        let k = i % (sides as usize);
        let (x, y) = if k == 0 { (c.x + rc, c.y) } else { on(rc, s * 2.0 * PI * k as f64 / sides) };
        path.tagged(MoveRole::Cut, |p| p.line([x, y, tip], feed));
    }
    // Once round flat, off the wall, and up.
    let (rc, tip) = touch.tool(end, t);
    for a in [0.0, PI] {
        path.tagged(MoveRole::Cut, |p| p.seg(&Seg2::Arc { center: c, radius: rc, start: a, sweep: s * PI }, tip, tip, feed));
    }
    let l = lead(rc);
    path.tagged(MoveRole::LeadOut, |p| {
        p.seg(&Seg2::Arc { center: Vec2::new(c.x + rc - l, c.y), radius: l, start: 0.0, sweep: s * PI / 2.0 }, tip, tip, feed);
        if let Some(q) = p.pos() {
            p.line([q[0], q[1], over], feed);
        }
    });
    Ok(())
}
