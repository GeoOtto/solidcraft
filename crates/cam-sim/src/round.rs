//! The round walls a setup's toolpaths leave, for drawing them round.
//!
//! DISPLAY ONLY. A stock of square columns holds a drilled hole as a ring of steps, a few columns
//! across on a big part, whatever is done with the columns alone. Where the wall is known: a tool
//! fed straight down leaves a circle of its own size, one run round an arc leaves the arc's circle
//! as much bigger or smaller, and one that turns or stops leaves its own circle there. The picture
//! ([`crate::picture`]) puts the corners of the steps on that circle where the columns on both
//! sides of them agree with it, so a circle nothing is left of changes nothing.

use std::collections::HashMap;
use std::f64::consts::{PI, TAU};

use solidcraft_math::{Rigid3, Vec3, Vec3Geom};

use crate::motion::Span;
use crate::process::into_stock;
use crate::{Cutter, SetupRun, spans_through};

/// A tool that turns by less than this leaves no round of its own worth drawing (20°).
const TURN: f64 = 0.35;
/// The most walls kept that are not a whole circle, for a job with very many short arcs.
const MOST_PARTS: usize = 20_000;
/// How finely two walls are told apart, mm.
const SAME: f64 = 1e-3;

/// An upright round wall in a stock's own frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoundWall {
    pub center: [f64; 2],
    pub radius: f64,
    /// The heights it was cut between.
    pub z: (f64, f64),
    /// The angle it starts at, 0 to a full turn, and how far it goes counter-clockwise.
    pub from: f64,
    pub sweep: f64,
    /// Whether the material is outside it, as round a hole, and not inside, as in a boss.
    pub hole: bool,
}

impl RoundWall {
    /// Whether it runs past the direction (`x`, `y`) from its centre.
    pub(crate) fn runs_past(&self, x: f64, y: f64) -> bool {
        self.sweep >= TAU - 1e-6 || (y.atan2(x) - self.from).rem_euclid(TAU) <= self.sweep
    }
}

/// The walls found so far, each circle once.
#[derive(Clone, Debug, Default)]
pub(crate) struct RoundWalls {
    walls: Vec<RoundWall>,
    known: HashMap<[i64; 6], usize>,
    parts: usize,
}

impl RoundWalls {
    pub(crate) fn of(walls: Vec<RoundWall>) -> RoundWalls {
        let mut out = RoundWalls::default();
        walls.into_iter().for_each(|w| out.add(w));
        out
    }

    pub(crate) fn walls(self) -> Vec<RoundWall> {
        self.walls
    }

    fn add(&mut self, wall: RoundWall) {
        let numbers = [wall.center[0], wall.center[1], wall.radius, wall.z.0, wall.z.1, wall.from, wall.sweep];
        if numbers.iter().any(|v| !v.is_finite()) || wall.radius <= SAME {
            return;
        }
        let whole = wall.sweep >= TAU - 1e-6;
        let step = |v: f64| (v / SAME).round() as i64;
        let turn = if whole { [0, 0] } else { [step(wall.from), step(wall.sweep)] };
        let key = [step(wall.center[0]), step(wall.center[1]), step(wall.radius), turn[0], turn[1], i64::from(wall.hole)];
        if let Some(w) = self.known.get(&key).and_then(|&k| self.walls.get_mut(k)) {
            w.z = (w.z.0.min(wall.z.0), w.z.1.max(wall.z.1));
            return;
        }
        if !whole {
            if self.parts >= MOST_PARTS {
                return;
            }
            self.parts += 1;
        }
        self.known.insert(key, self.walls.len());
        self.walls.push(wall);
    }

    /// Adds what `cutter` leaves on `spans`, one toolpath's in the stock's frame.
    pub(crate) fn add_spans(&mut self, cutter: &Cutter, spans: &[Span]) {
        // Only a tool whose flutes are upright over most of their length leaves an upright wall.
        let radius = cutter.max_radius(|k| k == crate::ToolPart::Flutes);
        let upright = [0.6, 0.95].iter().all(|h| (cutter.flute_radius_at(cutter.flute_length() * h) - radius).abs() < 1e-9);
        if radius <= SAME || !upright || !cutter.flutes_widen() {
            return;
        }
        let low = cutter.flute_bottom(radius * (1.0 - 1e-9)).unwrap_or(0.0);
        // A tool from the other side, in a stock turned over since, hangs the other way.
        let over = spans.first().is_some_and(|s| s.axis_from.z < 0.0);
        let heights = |a: f64, b: f64| {
            if over { (a.min(b) - cutter.length(), a.max(b) - low) } else { (a.min(b) + low, a.max(b) + cutter.length()) }
        };
        let mut level: Option<(Span, [f64; 2])> = None;
        let ends = |s: &Span, at: Vec3, from: f64| RoundWall {
            center: [at.x, at.y],
            radius,
            z: heights(s.from.z, s.to.z),
            from: from.rem_euclid(TAU),
            sweep: PI,
            hole: true,
        };
        let angle = |d: [f64; 2]| d[1].atan2(d[0]);
        for of_move in spans.chunk_by(|a, b| a.move_index == b.move_index) {
            self.add_arc(of_move, radius, &heights);
            for s in of_move {
                let up = upright_tool(s);
                let (dx, dy, dz) = (s.to.x - s.from.x, s.to.y - s.from.y, s.to.z - s.from.z);
                let across = dx.hypot(dy);
                let cuts = up && !s.rapid;
                if cuts && across < 1e-9 && dz != 0.0 {
                    let whole = RoundWall { sweep: TAU, from: 0.0, ..ends(s, s.to, 0.0) };
                    self.add(whole);
                }
                let now = (cuts && across >= 1e-9 && dz.abs() < 1e-6).then(|| (*s, [dx / across, dy / across]));
                match (level, now) {
                    (Some((_, a)), Some((_, b))) => {
                        let turned = (a[0] * b[1] - a[1] * b[0]).atan2(a[0] * b[0] + a[1] * b[1]);
                        if turned.abs() > TURN {
                            // Round the outside of the turn: right of the tool for a turn to the left.
                            let from = if turned > 0.0 { angle(a) - PI / 2.0 } else { angle(b) + PI / 2.0 };
                            self.add(RoundWall { sweep: turned.abs(), ..ends(s, s.from, from) });
                        }
                    }
                    (None, Some((_, b))) => self.add(ends(s, s.from, angle(b) + PI / 2.0)),
                    (Some((last, a)), None) => self.add(ends(&last, last.to, angle(a) - PI / 2.0)),
                    (None, None) => {}
                }
                level = now;
            }
        }
        if let Some((last, a)) = level {
            self.add(ends(&last, last.to, angle(a) - PI / 2.0));
        }
    }

    /// The walls either side of one move, where its pieces run round a circle.
    fn add_arc(&mut self, of_move: &[Span], radius: f64, heights: &impl Fn(f64, f64) -> (f64, f64)) {
        let up = |s: &Span| upright_tool(s) && !s.rapid;
        let (Some(first), Some(last)) = (of_move.first(), of_move.last()) else { return };
        if of_move.len() < 3 || !of_move.iter().all(up) {
            return;
        }
        let (a, b, c) = (first.from, first.to, of_move.get(of_move.len() / 2).map_or(last.to, |s| s.to));
        // The circle through three of its points.
        let (bx, by, cx, cy) = (b.x - a.x, b.y - a.y, c.x - a.x, c.y - a.y);
        let twice = 2.0 * (bx * cy - by * cx);
        if twice.abs() < 1e-12 {
            return;
        }
        let (b2, c2) = (bx * bx + by * by, cx * cx + cy * cy);
        let (x, y) = (a.x + (cy * b2 - by * c2) / twice, a.y + (bx * c2 - cx * b2) / twice);
        let run = (a.x - x).hypot(a.y - y);
        let off = |p: Vec3| ((p.x - x).hypot(p.y - y) - run).abs();
        if !run.is_finite() || of_move.iter().any(|s| off(s.to) > 1e-4) {
            return;
        }
        let turn = |s: &Span| {
            let (p, q) = ([s.from.x - x, s.from.y - y], [s.to.x - x, s.to.y - y]);
            (p[0] * q[1] - p[1] * q[0]).atan2(p[0] * q[0] + p[1] * q[1])
        };
        let swept: f64 = of_move.iter().map(turn).sum();
        let start = if swept > 0.0 { first.from } else { last.to };
        let z = of_move.iter().fold((a.z, a.z), |(lo, hi), s| (lo.min(s.to.z), hi.max(s.to.z)));
        let wall = RoundWall {
            center: [x, y],
            radius: run + radius,
            z: heights(z.0, z.1),
            from: (start.y - y).atan2(start.x - x).rem_euclid(TAU),
            sweep: swept.abs().min(TAU),
            hole: true,
        };
        self.add(wall);
        if run > radius {
            self.add(RoundWall { radius: run - radius, hole: false, ..wall });
        }
    }
}

/// Whether the tool stands upright in the stock, from above or from below.
fn upright_tool(s: &Span) -> bool {
    let off = |to: Vec3| (s.axis_from - to).len2() < 1e-12;
    s.fixed_axis() && (off(Vec3::Z) || off(-Vec3::Z))
}

/// The round walls every toolpath of `setups` leaves, in the stock frame `frame`. A toolpath that
/// can't be followed leaves none.
#[must_use]
pub fn round_walls(setups: &[SetupRun<'_>], frame: &Rigid3, chord_tol: f64) -> Vec<RoundWall> {
    let mut out = RoundWalls::default();
    for (setup, op) in setups.iter().flat_map(|s| s.operations.iter().map(move |o| (s.setup, o))) {
        let spans = into_stock(op.toolpath, &setup.wcs, frame).and_then(|t| spans_through(&t, None, chord_tol));
        if let (Ok(cutter), Ok((spans, _))) = (Cutter::from_tool(op.tool), spans) {
            out.add_spans(&cutter, &spans);
        }
    }
    out.walls()
}
