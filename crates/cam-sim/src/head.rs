//! The machine's spindle and head over the tool, against the stock.
//!
//! The nose is round; the head is a box with its own front, sides and back. Over a tool standing
//! straight up or down in the stock both are swept exactly along each move, the box turned as the
//! machine stands (the toolpath's X across it, its front towards -Y). Over a tilted tool which way
//! the head is turned is not known here, so there only what is under it whichever way it turns is
//! looked at: the round that fits inside the box ([`SpindleLow::square`] says which it was).

use serde::{Deserialize, Serialize};
use solidcraft_cam_model::{Tool, Toolpath};
use solidcraft_math::{Vec3, Vec3Geom};

use crate::SimError;
use crate::cutter::{Cutter, SpindleRing};
use crate::motion::Span;

/// A square piece of a machine's head: `from` to `to` above the spindle's face, `min` to `max`
/// from the spindle's axis across the machine (X, then Y, its front at the least Y), mm.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpindleBox {
    pub from: f64,
    pub to: f64,
    pub min: [f64; 2],
    pub max: [f64; 2],
}

/// A machine's spindle and head: its round pieces and its square ones.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpindleShape {
    pub rings: Vec<SpindleRing>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boxes: Vec<SpindleBox>,
}

impl SpindleShape {
    /// What it stays within whichever way the head is turned: the rings, and round each box the
    /// circle through its farthest corner.
    #[must_use]
    pub fn around(&self) -> Vec<SpindleRing> {
        let outside = |b: &SpindleBox| {
            let far = |k: usize| b.min[k].abs().max(b.max[k].abs());
            SpindleRing { from: b.from, to: b.to, radius: (far(0) * far(0) + far(1) * far(1)).sqrt() }
        };
        self.rings.iter().copied().chain(self.boxes.iter().map(outside)).collect()
    }

    /// What of it is there whichever way the head is turned: the rings, and of each box the round
    /// that fits inside.
    #[must_use]
    pub fn round(&self) -> Vec<SpindleRing> {
        let inside = |b: &SpindleBox| {
            let radius = [-b.min[0], -b.min[1], b.max[0], b.max[1]].into_iter().fold(f64::INFINITY, f64::min);
            (radius > 0.0).then_some(SpindleRing { from: b.from, to: b.to, radius })
        };
        self.rings.iter().copied().chain(self.boxes.iter().filter_map(inside)).collect()
    }
}

/// Whether a spindle can meet the stock on a toolpath ([`crate::spindle_comes_below`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpindleLow {
    /// Along the tool's axis, its face comes below the highest of the stock.
    pub below: bool,
    /// The tool stands straight up or down in the stock all along, so the head is checked as the
    /// box it is, not only as the round that fits inside.
    pub square: bool,
}

/// What a piece covers, seen along the spindle's axis.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Outline {
    Round(f64),
    /// Its least and most along `x` and along `y`, unit vectors across the stock.
    Square {
        x: (f64, f64),
        y: (f64, f64),
        min: [f64; 2],
        max: [f64; 2],
    },
}

/// A piece of the head over the tool's tip, for a tool straight up or down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Block {
    from: f64,
    to: f64,
    outline: Outline,
}

impl Block {
    /// How far it reaches from the spindle's axis, at most.
    fn reach(&self) -> f64 {
        match self.outline {
            Outline::Round(r) => r,
            Outline::Square { min, max, .. } => {
                let far = |k: usize| min[k].abs().max(max[k].abs());
                (far(0) * far(0) + far(1) * far(1)).sqrt()
            }
        }
    }

    /// The part of a move across by `d` in which it stands over a point `e` from the move's start,
    /// as fractions of the move.
    fn over(&self, e: (f64, f64), d: (f64, f64)) -> Option<(f64, f64)> {
        let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
        match self.outline {
            Outline::Round(r) => {
                let (a, b, c) = (d.0 * d.0 + d.1 * d.1, e.0 * d.0 + e.1 * d.1, e.0 * e.0 + e.1 * e.1 - r * r);
                if a <= 1e-24 {
                    return (c <= 0.0).then_some((t0, t1));
                }
                let q = b * b - a * c;
                if q < 0.0 {
                    return None;
                }
                (t0, t1) = (t0.max((b - q.sqrt()) / a), t1.min((b + q.sqrt()) / a));
            }
            Outline::Square { x, y, min, max } => {
                for (u, lo, hi) in [(x, min[0], max[0]), (y, min[1], max[1])] {
                    let (p, v) = (e.0 * u.0 + e.1 * u.1, d.0 * u.0 + d.1 * u.1);
                    if v.abs() <= 1e-12 {
                        if p < lo || p > hi {
                            return None;
                        }
                        continue;
                    }
                    let (a, b) = ((p - lo) / v, (p - hi) / v);
                    (t0, t1) = (t0.max(a.min(b)), t1.min(a.max(b)));
                }
            }
        }
        (t0 <= t1).then_some((t0, t1))
    }
}

/// One [`Block`] along one move of a tool straight up (`up` 1) or down (-1) in the stock. Heights
/// here grow from the tip to the spindle: the stock's own with `up` for their sign.
pub(crate) struct BlockSweep<'a> {
    block: &'a Block,
    from: Vec3,
    d: (f64, f64),
    /// The height of its underside at the start and the end.
    low: (f64, f64),
    pub up: f64,
}

impl BlockSweep<'_> {
    /// The lowest it comes.
    pub(crate) fn lowest(&self) -> f64 {
        self.low.0.min(self.low.1)
    }

    /// What it reaches over across the stock.
    pub(crate) fn bounds(&self) -> (Vec3, Vec3) {
        let r = self.block.reach() + 1e-6;
        let to = Vec3::new(self.from.x + self.d.0, self.from.y + self.d.1, self.from.z);
        (self.from.min(to) - Vec3::new(r, r, 0.0), self.from.max(to) + Vec3::new(r, r, 0.0))
    }

    /// The heights it sweeps over the column at `(x, y)`, and where on the move it is lowest there.
    pub(crate) fn column(&self, x: f64, y: f64) -> Option<(f64, f64, f64)> {
        let (t0, t1) = self.block.over((x - self.from.x, y - self.from.y), self.d)?;
        let low = |t: f64| self.low.0 + (self.low.1 - self.low.0) * t;
        let (a, b) = (low(t0), low(t1));
        Some((a.min(b), a.max(b) + (self.block.to - self.block.from), if b < a { t1 } else { t0 }))
    }
}

/// A machine's spindle and head over one toolpath's tool.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Head {
    /// Whichever way it is turned ([`SpindleShape::round`]).
    pub round: Cutter,
    /// As it stands, over a tool straight up or down; `None` where which way it is turned isn't
    /// known.
    blocks: Option<Vec<Block>>,
    /// How far over the tool's tip the lowest of it is.
    face: f64,
}

/// Straight up (1) or down (-1) in the stock all along.
fn upright(span: &Span) -> Option<f64> {
    let is = |up: f64| span.fixed_axis() && (span.axis_from - Vec3::Z * up).len2() < 1e-18;
    [1.0, -1.0].into_iter().find(|&up| is(up))
}

impl Head {
    /// `shape` over `tool` on `toolpath`, which `placed` is in the stock's frame.
    ///
    /// # Errors
    /// What [`Cutter::spindle_over`] refuses, and a box whose sizes are not lengths.
    pub(crate) fn over(tool: &Tool, shape: &SpindleShape, toolpath: &Toolpath, placed: &Toolpath) -> Result<Head, SimError> {
        let good = |b: &SpindleBox| {
            [b.from, b.to, b.min[0], b.min[1], b.max[0], b.max[1]].iter().all(|v| v.is_finite())
                && b.from >= 0.0
                && b.to > b.from
                && (0..2).all(|k| b.max[k] > b.min[k])
        };
        if !shape.boxes.iter().all(good) {
            return Err(SimError::Tool { tool: tool.id.clone(), why: "the machine's head has a size that is not a length".into() });
        }
        let round = Cutter::spindle_over(tool, &shape.round())?;
        let face = Cutter::from_tool(tool)?.length();
        // On a tilted plane a rotary has turned the part under the head: by how much isn't known here.
        let plain = toolpath.work_plane.is_none_or(|(_, x, z)| x == [1.0, 0.0, 0.0] && z == [0.0, 0.0, 1.0]);
        let across = placed.work_plane.filter(|_| plain).and_then(|(_, x, z)| {
            let len = (x[0] * x[0] + x[1] * x[1]).sqrt();
            (len > 0.5 && z[2].abs() > 0.5).then(|| ((x[0] / len, x[1] / len), z[2].signum()))
        });
        let blocks = across.map(|(x, up)| {
            // The third axis of the toolpath's own frame: its Z across its X.
            let y = (-x.1 * up, x.0 * up);
            let square = |b: &SpindleBox| Block { from: face + b.from, to: face + b.to, outline: Outline::Square { x, y, min: b.min, max: b.max } };
            let ring = |r: &SpindleRing| Block { from: face + r.from, to: face + r.to, outline: Outline::Round(r.radius) };
            shape.rings.iter().map(ring).chain(shape.boxes.iter().map(square)).collect()
        });
        let first = shape.rings.iter().map(|r| r.from).chain(shape.boxes.iter().map(|b| b.from)).fold(f64::INFINITY, f64::min);
        Ok(Head { round, blocks, face: face + first })
    }

    /// Its pieces along `span`, or `None` where only [`Head::round`] can be asked.
    pub(crate) fn sweeps(&self, span: &Span) -> Option<Vec<BlockSweep<'_>>> {
        let up = upright(span)?;
        let d = (span.to.x - span.from.x, span.to.y - span.from.y);
        let along = |b| BlockSweep { block: b, from: span.from, d, low: (span.from.z * up + b.from, span.to.z * up + b.from), up };
        Some(self.blocks.as_ref()?.iter().map(along).collect())
    }

    /// Whether it may come down to a stock within the box `lo` to `hi` on `span`: whether, along the
    /// tool's axis, its face comes below the box's farthest corner. (The lowest Z of a tool in from
    /// the side is under the stock's top however far out its spindle stays.)
    pub(crate) fn reaches(&self, span: &Span, (lo, hi): (Vec3, Vec3)) -> bool {
        if !span.fixed_axis() {
            return true;
        }
        let a = span.axis_from;
        let far = (lo.x * a.x).max(hi.x * a.x) + (lo.y * a.y).max(hi.y * a.y) + (lo.z * a.z).max(hi.z * a.z);
        // A box with no end one way gives no number, or no end: it may come down to that.
        !far.is_finite() || span.from.dot(a).min(span.to.dot(a)) + self.face < far
    }
}
