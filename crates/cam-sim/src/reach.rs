//! The shortest a tool can stick out of its holder and still clear what stands round it, found
//! along the way as a toolpath cuts the stock.
//!
//! Stick-outs are tried from the flutes' own length up, [`STEP`] apart. At each move only the
//! shortest one still standing is asked for, with the same sweep the collision check uses; where
//! the holder would meet something there, the next that clears is looked for. So the answer costs
//! about one holder check, and a run at that stick-out finds the holder clear.

use solidcraft_cam_model::{Tool, Toolpath};
use solidcraft_math::{Vec3, Vec3Geom};

use crate::SimError;
use crate::cutter::{Cutter, ToolPart};
use crate::head::Head;
use crate::motion::{Span, spans_through};
use crate::obstacle::Obstacle;
use crate::sim::PartCheckOptions;
use crate::stock::{Strip, TOUCH};

/// How far apart the stick-outs tried are, mm (.010 in).
pub const STEP: f64 = 0.254;

/// The longest tried, in [`STEP`]s (20 in).
const MOST: u32 = 2000;

/// How much wider a tapering holder is at the top of a band than at its bottom, at most, mm.
const BAND: f64 = 0.5;

/// A tool's holder, and the machine's spindle over it, to be set at any stick-out.
pub(crate) struct Reach<'a> {
    /// The tool with its holder wider and lower by the clearance.
    held: Cutter,
    /// How far over the tip that holder's face is.
    face: f64,
    /// The first stick-out tried, in [`STEP`]s.
    least: u32,
    /// The spindle as it stands at `typed`, the tool's own stick-out, and the stock's box.
    spindle: Option<(&'a Head, (Vec3, Vec3))>,
    typed: f64,
    clearance: f64,
    radius: f64,
    /// The holder in bands: how far over the tip each begins, and how wide it is at most.
    bands: Vec<(f64, f64)>,
}

impl<'a> Reach<'a> {
    /// `None` for a tool with no holder: there is nothing to keep clear.
    pub(crate) fn of(tool: &Tool, clearance: f64, spindle: Option<(&'a Head, (Vec3, Vec3))>) -> Option<Reach<'a>> {
        let mut wide = tool.clone();
        for s in &mut wide.holder.as_mut()?.segments {
            s.lower_diameter += 2.0 * clearance;
            s.upper_diameter += 2.0 * clearance;
        }
        let held = Cutter::from_tool(&wide).ok()?;
        let face = held.pieces().iter().filter(|(k, _)| *k == ToolPart::Holder).map(|(_, p)| p.h_range().0).reduce(f64::min)?;
        let least = (tool.flute_length / STEP - 1e-6).ceil();
        let radius = held.max_radius(|k| k == ToolPart::Holder);
        let bands = held.pieces().iter().filter(|(k, _)| *k == ToolPart::Holder).flat_map(|(_, p)| {
            let (h0, h1) = p.h_range();
            let widens = (p.radius_at(h1) - p.radius_at(h0)).abs();
            let n = (widens / BAND).ceil().clamp(1.0, 32.0);
            (0..n as u32).map(move |k| {
                let h = |k: u32| h0 + (h1 - h0) * f64::from(k) / n;
                (h(k), p.max_radius_in(h(k), h(k + 1)))
            })
        });
        let bands = bands.collect();
        (least >= 0.0 && least < f64::from(MOST)).then(|| Reach {
            held,
            face,
            least: least as u32,
            spindle,
            typed: tool.body_length.max(tool.flute_length),
            clearance,
            radius,
            bands,
        })
    }

    /// The first stick-out tried.
    pub(crate) fn least(&self) -> u32 {
        self.least
    }

    /// The stick-out of a rung, mm; `None` past the last: nothing tried clears.
    pub(crate) fn length(rung: u32) -> Option<f64> {
        (rung < MOST).then(|| f64::from(rung) * STEP)
    }

    /// The shortest stick-out from `rung` up at which the holder and the spindle meet none of the
    /// strip's material on `span`, looked at in `n` steps where the tool turns on the way.
    pub(crate) fn climb(&self, strip: &mut Strip<'_>, span: &Span, n: usize, rung: u32) -> u32 {
        if rung >= MOST || self.clears(strip, span, n, rung) {
            return rung;
        }
        // The higher the holder the less it meets: twice as far up each time, then halved back.
        let (mut met, mut up) = (rung, 1);
        let mut clear = loop {
            let next = (rung + up).min(MOST);
            if next == MOST || self.clears(strip, span, n, next) {
                break next;
            }
            met = next;
            up *= 2;
        };
        while clear - met > 1 {
            let mid = met + (clear - met) / 2;
            if self.clears(strip, span, n, mid) {
                clear = mid;
            } else {
                met = mid;
            }
        }
        clear
    }

    fn clears(&self, strip: &mut Strip<'_>, span: &Span, n: usize, rung: u32) -> bool {
        self.holder_clears(strip, span, n, rung) && self.spindle_clears(strip, span, n, rung)
    }

    fn holder_clears(&self, strip: &mut Strip<'_>, span: &Span, n: usize, rung: u32) -> bool {
        let up = f64::from(rung) * STEP - self.clearance - self.face;
        let holder = |k: ToolPart| k == ToolPart::Holder;
        let foot = |tip: Vec3, axis: Vec3| tip + axis * up;
        if !span.fixed_axis() {
            return (0..=n).all(|i| {
                let pose = span.at(i as f64 / n.max(1) as f64);
                strip.overlap(&self.held, foot(pose.tip, pose.axis), pose.axis, holder, None, None).is_none()
            });
        }
        let axis = span.axis_from;
        let (from, to) = (foot(span.from, axis), foot(span.to, axis));
        let upright = axis.x == 0.0 && axis.y == 0.0 && axis.z > 0.0;
        if upright {
            let (y0, y1) = strip.y_extent();
            if from.y.min(to.y) - self.radius > y1 + strip.cell() || from.y.max(to.y) + self.radius < y0 - strip.cell() {
                return true;
            }
        }
        // Band by band first: a holder that widens upward clears a wall its widest is wide of only
        // further up, and its exact sweep costs many times as much.
        let clear_in_bands = |strip: &mut Strip<'_>| {
            let low = from.z.min(to.z) + TOUCH;
            self.bands.iter().all(|&(h, r)| strip.clear_round(from, to, r, low + h))
        };
        (upright && clear_in_bands(strip)) || strip.clear_swept(&self.held, from, to, axis, holder)
    }

    fn spindle_clears(&self, strip: &mut Strip<'_>, span: &Span, n: usize, rung: u32) -> bool {
        let Some((head, stands)) = self.spindle else { return true };
        let up = f64::from(rung) * STEP - self.clearance - self.typed;
        let raised = Span { from: span.from + span.axis_from * up, to: span.to + span.axis_to * up, ..*span };
        if !head.reaches(&raised, stands) {
            return true;
        }
        match head.sweeps(&raised) {
            Some(pieces) => pieces.iter().all(|s| strip.met_by(s, 0.0).is_none()),
            None => crate::sim::spindle_in(strip, &head.round, &raised, n).is_none(),
        }
    }
}

/// How near the holder itself what [`holder_meets`] asks about is, mm: a stretch of a move and a
/// band of a tapering holder are halved until neither is this much wider than the holder is there.
const NEAR_ENOUGH: f64 = 0.125;

/// The most cylinders [`holder_meets`] asks about, some seconds of work: counted, never timed, so that
/// it gives up at the same one on every computer.
const MOST_ASKED: u32 = 1_000_000;

/// Whether `tool`'s holder comes to `solid` anywhere along `toolpath`, to within [`NEAR_ENOUGH`] on
/// the safe side: one that passes nearer than that may be said to meet it. `None` when the solid can't
/// say what a cylinder misses ([`Obstacle::misses_cylinder`]), a move can't be followed, or it takes
/// too much work.
///
/// A check at every pose looks for the deepest place; this only wants a yes or a no. So a whole move
/// is asked about at once, as the cylinder that holds the holder all along it, and only one that
/// isn't missed is looked at in halves.
///
/// # Errors
/// A tool that can't be drawn, a toolpath that can't be followed at all, or the solid's own.
pub fn holder_meets(
    toolpath: &Toolpath,
    tool: &Tool,
    solid: &dyn Obstacle,
    options: &PartCheckOptions,
    cancel: &dyn Fn() -> bool,
) -> Result<Option<bool>, SimError> {
    let cutter = Cutter::from_tool(tool)?;
    let pieces: Vec<_> = cutter.pieces().iter().filter(|(k, _)| *k == ToolPart::Holder).map(|(_, p)| *p).collect();
    let (spans, left_out) = spans_through(toolpath, options.start, options.chord_tol)?;
    if !left_out.is_empty() {
        return Ok(None);
    }
    let mut asked = 0_u32;
    for span in &spans {
        if cancel() {
            return Ok(None);
        }
        // A stretch of the move, and a band of one piece of the holder.
        let mut left: Vec<(f64, f64, usize, f64, f64)> =
            pieces.iter().enumerate().map(|(i, p)| (0.0, 1.0, i, p.h_range().0, p.h_range().1)).collect();
        while let Some((t0, t1, i, low, high)) = left.pop() {
            let Some(piece) = pieces.get(i) else { continue };
            asked += 1;
            if asked > MOST_ASKED {
                return Ok(None);
            }
            let (from, mid, to) = (span.at(t0), span.at(0.5 * (t0 + t1)), span.at(t1));
            let radius = piece.max_radius_in(low, high);
            // Every point of the band anywhere on the stretch is within `along` up or down the middle
            // pose's axis and `across` beside it of that pose's own band.
            let half = (to.tip - from.tip) * 0.5;
            let up = half.dot(mid.axis);
            let turned = (from.axis - mid.axis).len().max((to.axis - mid.axis).len()) * low.abs().max(high.abs()).hypot(radius);
            let (along, across) = (up.abs() + turned, (half - mid.axis * up).len() + turned);
            match solid.misses_cylinder(mid.tip, mid.axis, low - along, high + along, radius + across) {
                None => return Ok(None),
                Some(missed) => {
                    if missed? {
                        continue;
                    }
                }
            }
            let taper = radius - piece.radius_at(low).min(piece.radius_at(high));
            let moved = along.max(across);
            if moved.max(taper) <= NEAR_ENOUGH {
                return Ok(Some(true));
            }
            if moved >= taper {
                let t = 0.5 * (t0 + t1);
                left.extend([(t, t1, i, low, high), (t0, t, i, low, high)]);
            } else {
                let h = 0.5 * (low + high);
                left.extend([(t0, t1, i, h, high), (t0, t1, i, low, h)]);
            }
        }
    }
    Ok(Some(false))
}
