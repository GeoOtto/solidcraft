//! The tool as a solid of revolution: flutes, shank and holder as a stack of pieces along the tool
//! axis, measured from the tip (`h`, mm) with a radius at each height.
//!
//! Tip shapes follow general practice: flat, ball and bull-nose end mills; a cone of the tool's
//! included tip angle for drills, spot drills, centre drills, countersinks and chamfer mills, cut
//! off at the flat of its `tip_diameter` when it has one; a
//! lollipop's ball; a dovetail mill's cone, widest at its tip and narrowing at its `taper_angle`
//! from the axis up the flute length, then its neck (`neck_diameter` up to `shoulder_length`)
//! and shank. A bull nose's corner (and a dovetail's tip corner) is a torus, kept here as frustums
//! inscribed in it with a sag of at most [`CORNER_SAG`]; every other piece is exact. Kinds with a
//! shape this module does not draw yet (thread mills, taps, boring bars) are cylinders of the
//! cutting diameter over the flute length, which is what they sweep in a 2.5D cut. Above the
//! flutes the body follows the tool's `shaft` sections (from `shoulder_length` up, a flare wider
//! than the shank drawn as it is), then the shank up to the stick-out. Whatever of the body lies
//! below `flute_length` cuts, as flutes (a dovetail's flare that breaks the tenon's edge); a
//! dovetail's cone ends at its neck or shoulder when either comes before the flute length. A dovetail
//! mill with no side angle, and any other kind with a side taper, is refused, so its operation
//! reads as not checked rather than checked with the wrong shape. A reduced neck is drawn on every
//! kind when the tool gives both its diameter (under the shank's) and a shoulder above the flutes;
//! with either missing the shank's diameter goes on from the top of the flutes, which is never
//! smaller, so a collision is found, never missed.

use serde::{Deserialize, Serialize};
use solidcraft_cam_model::{Tool, ToolKind};
use solidcraft_math::{Vec3, Vec3Geom};

use crate::SimError;

/// The largest gap between a bull nose's torus corner and the frustums that stand for it, mm.
pub const CORNER_SAG: f64 = 1.0e-3;

/// Which part of the tool a piece belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolPart {
    /// The cutting part, from the tip up the flute length.
    Flutes,
    /// The shank between the flutes and the holder.
    Shank,
    /// The holder, from the holder face up.
    Holder,
    /// The machine's spindle, from its face up ([`Cutter::spindle_over`]): no part of the tool.
    Spindle,
}

/// A piece of the machine's spindle and head as rings round its axis: `radius` from `from` to `to`
/// above the spindle's face, mm.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpindleRing {
    pub from: f64,
    pub to: f64,
    pub radius: f64,
}

/// One piece of the tool's profile, `h` measured along the axis from the tip.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Piece {
    /// Radius changing linearly from `r0` at `h0` to `r1` at `h1` (a cylinder when equal, a cone
    /// when one is 0).
    Frustum { h0: f64, h1: f64, r0: f64, r1: f64 },
    /// The zone `h0..h1` of a sphere centred on the axis at height `hc`.
    Sphere { hc: f64, radius: f64, h0: f64, h1: f64 },
}

impl Piece {
    /// The heights the piece spans.
    #[must_use]
    pub fn h_range(&self) -> (f64, f64) {
        match *self {
            Piece::Frustum { h0, h1, .. } | Piece::Sphere { h0, h1, .. } => (h0, h1),
        }
    }

    /// The radius at height `h`, clamped into the piece.
    #[must_use]
    pub fn radius_at(&self, h: f64) -> f64 {
        match *self {
            Piece::Frustum { h0, h1, r0, r1 } => {
                if h1 - h0 <= 0.0 {
                    return r0.max(r1);
                }
                let t = ((h - h0) / (h1 - h0)).clamp(0.0, 1.0);
                r0 + (r1 - r0) * t
            }
            Piece::Sphere { hc, radius, h0, h1 } => {
                let d = h.clamp(h0, h1) - hc;
                (radius * radius - d * d).max(0.0).sqrt()
            }
        }
    }

    /// The largest radius over the piece.
    #[must_use]
    pub fn max_radius(&self) -> f64 {
        match *self {
            Piece::Frustum { r0, r1, .. } => r0.max(r1),
            Piece::Sphere { hc, radius, h0, h1 } => {
                if h0 <= hc && hc <= h1 {
                    radius
                } else {
                    self.radius_at(h0).max(self.radius_at(h1))
                }
            }
        }
    }

    /// The highest height at which the piece is as wide as it gets.
    fn widest_at(&self) -> f64 {
        let (h0, h1) = self.h_range();
        match *self {
            Piece::Sphere { hc, .. } if h0 <= hc && hc <= h1 => hc,
            _ if self.radius_at(h1) >= self.radius_at(h0) => h1,
            _ => h0,
        }
    }

    /// The height from which the piece is taken to be `radius` wide: its bottom where it starts so,
    /// else where it is widest. `None` when it never gets there.
    fn as_wide_from(&self, radius: f64) -> Option<f64> {
        let (h0, _) = self.h_range();
        if self.radius_at(h0) >= radius - 1e-9 {
            return Some(h0);
        }
        (self.max_radius() >= radius - 1e-9).then(|| self.widest_at())
    }

    /// The largest radius of the piece from height `a` up to `b`, each clamped into it.
    pub(crate) fn max_radius_in(&self, a: f64, b: f64) -> f64 {
        match *self {
            Piece::Sphere { hc, radius, h0, h1 } if a.max(h0) <= hc && hc <= b.min(h1) => radius,
            _ => self.radius_at(a).max(self.radius_at(b)),
        }
    }

    /// Whether the radius never shrinks going up the piece.
    fn widens(&self) -> bool {
        match *self {
            Piece::Frustum { r0, r1, .. } => r1 >= r0,
            Piece::Sphere { hc, h1, .. } => h1 <= hc + 1e-12,
        }
    }

    /// The lowest height in the piece whose radius reaches `d`, when the piece widens.
    fn height_for_radius(&self, d: f64) -> Option<f64> {
        match *self {
            Piece::Frustum { h0, h1, r0, r1 } => {
                if d <= r0 {
                    Some(h0)
                } else if d > r1 || r1 - r0 <= 0.0 {
                    None
                } else {
                    Some(h0 + (h1 - h0) * (d - r0) / (r1 - r0))
                }
            }
            Piece::Sphere { hc, radius, h0, h1 } => {
                if d > radius {
                    return None;
                }
                let h = (hc - (radius * radius - d * d).max(0.0).sqrt()).max(h0);
                (h <= h1 + 1e-12).then_some(h)
            }
        }
    }

    /// The parameters `t` along the line `p + t·u` (u unit) inside this piece of a tool whose tip
    /// is `tip` and axis `axis` (unit). Pushes up to two intervals.
    fn line_intervals(&self, tip: Vec3, axis: Vec3, p: Vec3, u: Vec3, out: &mut Vec<(f64, f64)>) {
        let (h0, h1) = self.h_range();
        let w = p - tip;
        let hw = w.dot(axis);
        let ua = u.dot(axis);
        // The heights h0..h1 along the line.
        let (ta, tb) = if ua.abs() < 1e-12 {
            if hw < h0 || hw > h1 {
                return;
            }
            (f64::NEG_INFINITY, f64::INFINITY)
        } else {
            let (a, b) = ((h0 - hw) / ua, (h1 - hw) / ua);
            (a.min(b), a.max(b))
        };
        let (qa, qb, qc) = match *self {
            Piece::Frustum { h0, h1, r0, r1 } => {
                // ρ² ≤ r(h)², with ρ² = |w + t u|² − h(t)² and r(h) = c0 + c1 t.
                let k = if h1 - h0 > 0.0 { (r1 - r0) / (h1 - h0) } else { 0.0 };
                let c0 = r0 + k * (hw - h0);
                let c1 = k * ua;
                (u.dot(u) - ua * ua - c1 * c1, 2.0 * (w.dot(u) - hw * ua - c0 * c1), w.dot(w) - hw * hw - c0 * c0)
            }
            Piece::Sphere { hc, radius, .. } => {
                let wc = p - (tip + axis * hc);
                (u.dot(u), 2.0 * wc.dot(u), wc.dot(wc) - radius * radius)
            }
        };
        let mut sets = [(0.0, 0.0); 2];
        let n = quadratic_nonpositive(qa, qb, qc, &mut sets);
        for &(s0, s1) in sets.iter().take(n) {
            let (lo, hi) = (s0.max(ta), s1.min(tb));
            if lo <= hi && lo.is_finite() && hi.is_finite() {
                out.push((lo, hi));
            }
        }
    }
}

/// The sets where `a t² + b t + c ≤ 0`, written into `out`; returns how many (0, 1 or 2). An
/// unbounded end is ±∞.
fn quadratic_nonpositive(a: f64, b: f64, c: f64, out: &mut [(f64, f64); 2]) -> usize {
    let scale = a.abs().max(b.abs()).max(c.abs()).max(1e-300);
    if a.abs() <= 1e-12 * scale {
        if b.abs() <= 1e-15 * scale {
            if c <= 0.0 {
                out[0] = (f64::NEG_INFINITY, f64::INFINITY);
                return 1;
            }
            return 0;
        }
        let root = -c / b;
        out[0] = if b > 0.0 { (f64::NEG_INFINITY, root) } else { (root, f64::INFINITY) };
        return 1;
    }
    let disc = b * b - 4.0 * a * c;
    if a > 0.0 {
        if disc < 0.0 {
            return 0;
        }
        let s = disc.sqrt();
        // The stable pair of roots.
        let q = -0.5 * (b + b.signum() * s);
        let (r1, r2) = if q != 0.0 { (q / a, c / q) } else { (0.0, 0.0) };
        out[0] = (r1.min(r2), r1.max(r2));
        1
    } else {
        if disc <= 0.0 {
            out[0] = (f64::NEG_INFINITY, f64::INFINITY);
            return 1;
        }
        let s = disc.sqrt();
        let q = -0.5 * (b + b.signum() * s);
        let (r1, r2) = if q != 0.0 { (q / a, c / q) } else { (0.0, 0.0) };
        out[0] = (f64::NEG_INFINITY, r1.min(r2));
        out[1] = (r1.max(r2), f64::INFINITY);
        2
    }
}

/// A tool as a solid of revolution.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cutter {
    /// The model tool's id.
    pub tool: String,
    pieces: Vec<(ToolPart, Piece)>,
    flute_length: f64,
    #[serde(skip)]
    bottom: BottomOnce,
}

impl Cutter {
    /// What climbing `rise` straight up takes this tool through beyond the room it stood in: over
    /// each shoulder (a piece wider than what is right above it, and the tool's top), a cylinder as
    /// wide as the shoulder, with the height on the tool it stands on. It ends at the next piece up
    /// that is as wide, which stood in the room from there on. Topmost first.
    ///
    /// One cylinder on the tool's top as wide as the whole tool, counted as the topmost part, said
    /// a holder thinner than its flutes went through the wall those had just cut (Bill's deep
    /// pocket, 2026-12-24), and saw nothing of a T-slot cutter pulled up into the lip over it.
    pub(crate) fn columns_above(&self, rise: f64) -> Vec<(ToolPart, f64, Cutter)> {
        let mut from_top: Vec<(ToolPart, Piece)> = self.pieces.clone();
        from_top.sort_by(|a, b| b.1.h_range().1.total_cmp(&a.1.h_range().1));
        let mut columns = Vec::new();
        for (k, &(part, piece)) in from_top.iter().enumerate() {
            let (radius, stands) = (piece.max_radius(), piece.widest_at());
            let next = from_top.iter().take(k).filter_map(|(_, above)| above.as_wide_from(radius)).fold(f64::INFINITY, f64::min);
            let length = rise.min(next - stands);
            if radius <= 0.0 || length <= 1e-9 {
                continue;
            }
            let pieces = vec![(part, Piece::Frustum { h0: 0.0, h1: length, r0: radius, r1: radius })];
            let column = Cutter { tool: self.tool.clone(), pieces, bottom: BottomOnce::default(), flute_length: 0.0 };
            columns.push((part, stands, column));
        }
        columns
    }

    /// A column of [`Cutter::columns_above`] `by` less all round and as long as it was; `None` when
    /// nothing is left of it.
    pub(crate) fn narrowed(&self, by: f64) -> Option<Cutter> {
        let less = |&(part, piece): &(ToolPart, Piece)| match piece {
            Piece::Frustum { h0, h1, r0, r1 } if r0 > by && r1 > by => Some((part, Piece::Frustum { h0, h1, r0: r0 - by, r1: r1 - by })),
            _ => None,
        };
        let pieces = self.pieces.iter().map(less).collect::<Option<Vec<_>>>()?;
        Some(Cutter { tool: self.tool.clone(), pieces, bottom: BottomOnce::default(), flute_length: self.flute_length })
    }

    /// Whether its `part` is made of cylinders and cones only, so that [`Cutter::part_narrowed`] can
    /// make it less.
    pub(crate) fn straight_sided(&self, part: ToolPart) -> bool {
        self.pieces.iter().all(|(p, piece)| *p != part || matches!(piece, Piece::Frustum { .. }))
    }

    /// How far in from the side of its pieces `part` accepts the material `col` (heights) of a line
    /// comes that stands `away` from the axis of the tool upright at the height `tip`: the most the
    /// pieces can be made less all round and still meet some of it; 0 where it meets none. Infinite
    /// where the line stands within `center` of the axis at a height a piece has: a point is no wider
    /// there than it is deep, so its own width would say it is hardly in.
    pub(crate) fn reach_in(&self, away: f64, center: f64, tip: f64, col: &[(f64, f64)], part: impl Fn(ToolPart) -> bool) -> f64 {
        let mut most = 0.0_f64;
        for (_, piece) in self.pieces.iter().filter(|(p, _)| part(*p)) {
            let (h0, h1) = piece.h_range();
            // Where it is widest: a round piece may be so between its ends.
            let widest = if let Piece::Sphere { hc, .. } = *piece { hc.clamp(h0, h1) } else { h0 };
            if piece.radius_at(widest).max(piece.radius_at(h1)) - away <= most {
                continue;
            }
            for &(from, to) in col {
                let (a, b) = ((from - tip).max(h0), (to - tip).min(h1));
                // As the overlap counts it: a touch is none.
                if b - a > 1e-9 {
                    if away <= center {
                        return f64::INFINITY;
                    }
                    most = most.max(piece.radius_at(a).max(piece.radius_at(b)).max(piece.radius_at(widest.clamp(a, b))) - away);
                }
            }
        }
        most
    }

    /// Its `part` alone, `by` less all round and as long as it was; `None` when nothing is left of
    /// it, and for a round piece, which has no side to be less at.
    pub(crate) fn part_narrowed(&self, part: ToolPart, by: f64) -> Option<Cutter> {
        let mut pieces = Vec::new();
        for (_, piece) in self.pieces.iter().filter(|(p, _)| *p == part) {
            let Piece::Frustum { h0, h1, r0, r1 } = *piece else { return None };
            if r0.max(r1) > by {
                pieces.push((part, Piece::Frustum { h0, h1, r0: (r0 - by).max(0.0), r1: (r1 - by).max(0.0) }));
            }
        }
        (!pieces.is_empty()).then(|| Cutter { tool: self.tool.clone(), pieces, bottom: BottomOnce::default(), flute_length: self.flute_length })
    }

    /// The middle of its `part` alone, `radius` wide and as long as it was, where the part is not as
    /// wide all along: [`Cutter::part_narrowed`] loses a point or a neck before its widest place.
    /// `None` for a part as wide all along, which has no such place, and for a round piece.
    pub(crate) fn part_center(&self, part: ToolPart, radius: f64) -> Option<Cutter> {
        let (mut pieces, mut least, mut most) = (Vec::new(), f64::INFINITY, 0.0_f64);
        for (_, piece) in self.pieces.iter().filter(|(p, _)| *p == part) {
            let Piece::Frustum { h0, h1, r0, r1 } = *piece else { return None };
            (least, most) = (least.min(r0).min(r1), most.max(r0).max(r1));
            pieces.push((part, Piece::Frustum { h0, h1, r0: radius, r1: radius }));
        }
        (most > least).then(|| Cutter { tool: self.tool.clone(), pieces, bottom: BottomOnce::default(), flute_length: self.flute_length })
    }

    /// The machine's spindle `rings` alone, where they stand over `tool`: their face on the top of
    /// its holder.
    ///
    /// # Errors
    /// What [`Cutter::from_tool`] refuses, and a ring whose sizes are not lengths.
    pub fn spindle_over(tool: &Tool, rings: &[SpindleRing]) -> Result<Cutter, SimError> {
        let face = Cutter::from_tool(tool)?.length();
        let mut pieces = Vec::with_capacity(rings.len());
        for r in rings {
            if !(r.from.is_finite() && r.to.is_finite() && r.from >= 0.0 && r.to > r.from && r.radius.is_finite() && r.radius > 0.0) {
                return Err(SimError::Tool { tool: tool.id.clone(), why: "the machine's spindle has a size that is not a length".into() });
            }
            pieces.push((ToolPart::Spindle, Piece::Frustum { h0: face + r.from, h1: face + r.to, r0: r.radius, r1: r.radius }));
        }
        Ok(Cutter { tool: tool.id.clone(), pieces, flute_length: 0.0, bottom: BottomOnce::default() })
    }

    /// `piece` alone, of `tool`, as its `part`.
    pub(crate) fn of_piece(tool: &Tool, part: ToolPart, piece: Piece) -> Cutter {
        Cutter { tool: tool.id.clone(), pieces: vec![(part, piece)], flute_length: piece.h_range().1, bottom: BottomOnce::default() }
    }

    /// What runs into the stock where nothing should cut, as one thing that cuts it, for a picture:
    /// the tool above its flutes, and on a rapid (`whole`) the flutes too. `None` when there is
    /// nothing there.
    pub(crate) fn as_struck(&self, whole: bool) -> Option<Cutter> {
        let own = self.pieces.iter().filter(|(part, _)| whole || *part != ToolPart::Flutes);
        let pieces: Vec<_> = own.map(|&(_, piece)| (ToolPart::Flutes, piece)).collect();
        let length = pieces.iter().map(|(_, p)| p.h_range().1).fold(0.0, f64::max);
        (!pieces.is_empty()).then(|| Cutter { tool: self.tool.clone(), pieces, flute_length: length, bottom: BottomOnce::default() })
    }
}

/// The radius of the tool's reduced neck, when it gives one narrower than its shank (`shank_r`).
fn reduced_neck(tool: &Tool, shank_r: f64) -> Option<f64> {
    tool.neck_diameter.map(|d| d / 2.0).filter(|n| n.is_finite() && *n > 0.0 && *n < shank_r)
}

/// Included tip angles used when a tool of a pointed kind carries none (general practice).
fn default_tip_angle(kind: ToolKind) -> f64 {
    let degrees: f64 = match kind {
        ToolKind::Drill => 118.0,
        ToolKind::CenterDrill => 60.0,
        _ => 90.0,
    };
    degrees.to_radians()
}

/// The radius of the flat at a pointed tool's tip, never past its flutes: 0 for a sharp one. On a
/// center drill the tip diameter is the pilot's, no flat: a cone as wide as that at the very tip
/// would take away stock the tool leaves.
fn point_flat(tool: &Tool) -> f64 {
    if tool.kind == ToolKind::CenterDrill {
        return 0.0;
    }
    tool.tip_diameter.filter(|d| d.is_finite() && *d > 0.0).map_or(0.0, |d| d.min(tool.diameter) / 2.0)
}

impl Cutter {
    /// The solid of a model tool: its tip shape and flutes, its shank up to the stick-out, and its
    /// holder's segments stacked up from the holder face (bottom segment first).
    ///
    /// # Errors
    /// [`SimError::Tool`] for a probe, for a size that is not finite or not above zero, for a side
    /// taper on any kind but a dovetail mill, and for a dovetail mill whose side angle is missing,
    /// not between 0 and a quarter turn, or closes its cone to a point below its flute length.
    pub fn from_tool(tool: &Tool) -> Result<Cutter, SimError> {
        let bad = |why: String| SimError::Tool { tool: tool.id.clone(), why };
        if tool.kind == ToolKind::Probe {
            return Err(bad("a probe does not cut; it is not simulated".into()));
        }
        // A dovetail mill's side taper is drawn (below); any other kind's is not yet, and simulating
        // it straight would hide what the taper cuts.
        if tool.kind != ToolKind::DovetailMill
            && let Some(a) = tool.taper_angle
            && a != 0.0
        {
            return Err(bad(format!("a side taper ({a} rad) is not supported yet")));
        }
        let size = |name: &str, v: f64| if v.is_finite() && v > 0.0 { Ok(v) } else { Err(bad(format!("{name} {v} is not a length above zero"))) };
        let r = size("diameter", tool.diameter)? / 2.0;
        let flute = size("flute length", tool.flute_length)?;
        let stick = if tool.body_length.is_finite() && tool.body_length > flute { tool.body_length } else { flute };
        let shank_r = if tool.shaft_diameter.is_finite() && tool.shaft_diameter > 0.0 { tool.shaft_diameter / 2.0 } else { r };
        let corner = if tool.corner_radius.is_finite() { tool.corner_radius.clamp(0.0, r) } else { 0.0 };
        if r > 1.0e4 || stick > 1.0e5 {
            return Err(bad("the tool is larger than any machine".into()));
        }

        if tool.kind == ToolKind::DovetailMill {
            return Cutter::dovetail(tool, r, flute, stick, shank_r);
        }

        let mut flutes: Vec<Piece> = Vec::new();
        let pointed =
            matches!(tool.kind, ToolKind::Drill | ToolKind::SpotDrill | ToolKind::CenterDrill | ToolKind::CounterSink | ToolKind::ChamferMill);
        if pointed {
            let angle =
                tool.tip_angle.filter(|a| a.is_finite() && *a > 0.0 && *a < std::f64::consts::PI).unwrap_or_else(|| default_tip_angle(tool.kind));
            let flat = point_flat(tool);
            let cone = (r - flat) / (angle / 2.0).tan();
            if cone >= flute {
                flutes.push(Piece::Frustum { h0: 0.0, h1: flute, r0: flat, r1: flat + flute * (angle / 2.0).tan() });
            } else if cone > 0.0 {
                flutes.push(Piece::Frustum { h0: 0.0, h1: cone, r0: flat, r1: r });
            }
        } else if tool.kind == ToolKind::LollipopMill {
            let neck = shank_r.min(r);
            let top = r + (r * r - neck * neck).max(0.0).sqrt();
            flutes.push(Piece::Sphere { hc: r, radius: r, h0: 0.0, h1: top.min(flute.max(top)) });
        } else if tool.kind == ToolKind::BallEndMill || corner >= r - 1e-9 {
            flutes.push(Piece::Sphere { hc: r, radius: r, h0: 0.0, h1: r.min(flute) });
        } else if corner > 0.0 {
            // The torus corner as inscribed frustums.
            let step = 2.0 * (1.0 - CORNER_SAG / corner).clamp(-1.0, 1.0).acos();
            let n = ((std::f64::consts::FRAC_PI_2 / step.max(1e-6)).ceil() as usize).clamp(2, 64);
            let at = |i: usize| {
                let phi = -std::f64::consts::FRAC_PI_2 + std::f64::consts::FRAC_PI_2 * i as f64 / n as f64;
                (corner + corner * phi.sin(), (r - corner) + corner * phi.cos())
            };
            for i in 0..n {
                let ((h0, r0), (h1, r1)) = (at(i), at(i + 1));
                if h1 > flute {
                    break;
                }
                flutes.push(Piece::Frustum { h0, h1, r0, r1 });
            }
        }
        let tip_top = flutes.last().map_or(0.0, |p| p.h_range().1);
        if tool.kind != ToolKind::LollipopMill && tip_top < flute {
            let r_top = flutes.last().map_or(r, |p| p.radius_at(tip_top));
            flutes.push(Piece::Frustum { h0: tip_top, h1: flute, r0: r_top, r1: r_top });
        }
        let flute_top = flutes.last().map_or(flute, |p| p.h_range().1);

        let mut pieces: Vec<(ToolPart, Piece)> = flutes.into_iter().map(|p| (ToolPart::Flutes, p)).collect();
        let cut_top = Cutter::body(tool, &mut pieces, flute_top, stick, shank_r, reduced_neck(tool, shank_r))?;
        Cutter::with_holder(tool, pieces, stick.max(flute_top), cut_top)
    }

    /// A dovetail mill (`r` the tip's radius, its widest; `flute` the cone's height): a flat tip,
    /// its outer corner rounded by `corner_radius` (frustums inscribed in the arc, as a bull
    /// nose's), the side narrowing at `taper_angle` from the axis up to `flute`, then the neck
    /// (`neck_diameter`, up to `shoulder_length`) and the shank. With no neck given the shank's
    /// diameter is drawn from the cone's top: a neck is never wider than the shank, so collisions
    /// with it are found, never missed.
    fn dovetail(tool: &Tool, r: f64, flute: f64, stick: f64, shank_r: f64) -> Result<Cutter, SimError> {
        let bad = |why: String| SimError::Tool { tool: tool.id.clone(), why };
        let a = match tool.taper_angle {
            Some(a) if a.is_finite() && a > 0.0 && a < std::f64::consts::FRAC_PI_2 => a,
            Some(a) => return Err(bad(format!("a dovetail mill's side angle ({a} rad) is not between 0 and a quarter turn"))),
            None => return Err(bad("a dovetail mill without its side angle can't be drawn".into())),
        };
        let (tan, cos) = (a.tan(), a.cos());
        let neck = reduced_neck(tool, shank_r);
        let flute = Cutter::dovetail_cone(tool, r, flute, tan, neck);
        let top_r = r - flute * tan;
        if top_r <= 0.0 {
            return Err(bad(format!("a dovetail mill's side at {:.1}° closes to a point before its flute length", a.to_degrees())));
        }
        // The corner arc is tangent to the tip's flat and to the side: its centre is c up and
        // r − c·tan a − c / cos a out; it turns from straight down (−90°) to the side's normal (a).
        // A radius too large for the tip, or reaching above the flutes, is cut back to fit.
        let fits = (r / (tan + 1.0 / cos)).min(flute / (1.0 + a.sin()));
        let corner = if tool.corner_radius.is_finite() { tool.corner_radius.clamp(0.0, fits) } else { 0.0 };
        let mut flutes: Vec<Piece> = Vec::new();
        let mut h_side = 0.0;
        if corner > 0.0 {
            let rc = r - corner * tan - corner / cos;
            let turn = std::f64::consts::FRAC_PI_2 + a;
            let step = 2.0 * (1.0 - CORNER_SAG / corner).clamp(-1.0, 1.0).acos();
            let n = ((turn / step.max(1e-6)).ceil() as usize).clamp(2, 64);
            let at = |i: usize| {
                let phi = -std::f64::consts::FRAC_PI_2 + turn * i as f64 / n as f64;
                (corner + corner * phi.sin(), rc + corner * phi.cos())
            };
            for i in 0..n {
                let ((h0, r0), (h1, r1)) = (at(i), at(i + 1));
                flutes.push(Piece::Frustum { h0, h1, r0, r1 });
            }
            h_side = corner * (1.0 + a.sin());
        }
        if h_side < flute {
            flutes.push(Piece::Frustum { h0: h_side, h1: flute, r0: r - h_side * tan, r1: top_r });
        }
        let mut pieces: Vec<(ToolPart, Piece)> = flutes.into_iter().map(|p| (ToolPart::Flutes, p)).collect();
        let cut_top = Cutter::body(tool, &mut pieces, flute, stick, shank_r, neck)?;
        Cutter::with_holder(tool, pieces, stick.max(flute), cut_top)
    }

    /// A dovetail's cone height: the flute length, unless the shoulder or the neck (radius
    /// `neck`) comes first; the flute length can reach on up the body, over a flare that cuts
    /// (Verify Vera 2026-12-09).
    fn dovetail_cone(tool: &Tool, r: f64, flute: f64, tan: f64, neck: Option<f64>) -> f64 {
        let mut cone = flute;
        if tool.shoulder_length.is_finite() && tool.shoulder_length > 0.0 {
            cone = cone.min(tool.shoulder_length);
        }
        if let Some(n) = neck
            && n < r
        {
            cone = cone.min((r - n) / tan);
        }
        cone
    }

    /// The body between the flutes' top (`flute_top`) and the stick-out, as shank pieces: the
    /// `neck` radius (when given) up to `shoulder_length`, else the shank's; then the tool's
    /// `shaft` segments stacked from there (bottom first, each cut off at the stick-out); then
    /// the shank at `shank_r` up to the stick-out. Every segment is drawn as given, a flare wider
    /// than the shank included. Whatever of it lies below the tool's `flute_length` cuts (a neck
    /// or a flare with cutting edges; Verify Vera 2026-12-09, every kind): those pieces are flutes,
    /// split at the flute length. Returns the top of the flutes.
    fn body(tool: &Tool, pieces: &mut Vec<(ToolPart, Piece)>, flute_top: f64, stick: f64, shank_r: f64, neck: Option<f64>) -> Result<f64, SimError> {
        let first = pieces.len();
        let shoulder = if tool.shoulder_length.is_finite() { tool.shoulder_length.clamp(flute_top, stick.max(flute_top)) } else { flute_top };
        let mut h = flute_top;
        // With neither a neck nor shaft sections the body is one shank piece.
        if shoulder > h && (neck.is_some() || !tool.shaft.is_empty()) {
            let r = neck.unwrap_or(shank_r);
            pieces.push((ToolPart::Shank, Piece::Frustum { h0: h, h1: shoulder, r0: r, r1: r }));
            h = shoulder;
        }
        for (i, s) in tool.shaft.iter().enumerate() {
            let ok = |v: f64| (0.0..1.0e5).contains(&v);
            if !(ok(s.height) && ok(s.lower_diameter) && ok(s.upper_diameter)) {
                return Err(SimError::Tool { tool: tool.id.clone(), why: format!("shaft section {i} has a size that is not a length") });
            }
            if s.height <= 0.0 {
                continue;
            }
            if h >= stick {
                break;
            }
            let (r0, r1) = (s.lower_diameter / 2.0, s.upper_diameter / 2.0);
            let top = (h + s.height).min(stick);
            let r_top = r0 + (r1 - r0) * (top - h) / s.height;
            pieces.push((ToolPart::Shank, Piece::Frustum { h0: h, h1: top, r0, r1: r_top }));
            h = top;
        }
        if stick > h {
            pieces.push((ToolPart::Shank, Piece::Frustum { h0: h, h1: stick, r0: shank_r, r1: shank_r }));
        }
        let cut = if tool.flute_length.is_finite() { tool.flute_length.min(stick) } else { flute_top };
        if cut <= flute_top {
            return Ok(flute_top);
        }
        let body: Vec<(ToolPart, Piece)> = pieces.drain(first..).collect();
        for (k, p) in body {
            let Piece::Frustum { h0, h1, r0, r1 } = p else {
                pieces.push((k, p));
                continue;
            };
            if h1 <= cut {
                pieces.push((ToolPart::Flutes, p));
            } else if h0 >= cut {
                pieces.push((k, p));
            } else {
                let rc = r0 + (r1 - r0) * (cut - h0) / (h1 - h0);
                pieces.push((ToolPart::Flutes, Piece::Frustum { h0, h1: cut, r0, r1: rc }));
                pieces.push((k, Piece::Frustum { h0: cut, h1, r0: rc, r1 }));
            }
        }
        Ok(cut)
    }

    /// `pieces` with the tool's holder segments stacked on from `from` (bottom segment first).
    fn with_holder(tool: &Tool, mut pieces: Vec<(ToolPart, Piece)>, from: f64, flute_top: f64) -> Result<Cutter, SimError> {
        if let Some(holder) = &tool.holder {
            let mut h = from;
            for (i, s) in holder.segments.iter().enumerate() {
                let ok = |v: f64| (0.0..1.0e5).contains(&v);
                if !(ok(s.height) && ok(s.lower_diameter) && ok(s.upper_diameter)) {
                    return Err(SimError::Tool { tool: tool.id.clone(), why: format!("holder segment {i} has a size that is not a length") });
                }
                if s.height > 0.0 {
                    pieces
                        .push((ToolPart::Holder, Piece::Frustum { h0: h, h1: h + s.height, r0: s.lower_diameter / 2.0, r1: s.upper_diameter / 2.0 }));
                    h += s.height;
                }
            }
        }
        Ok(Cutter { tool: tool.id.clone(), pieces, flute_length: flute_top, bottom: BottomOnce::default() })
    }

    /// The flutes shrunk by `delta` all round: every point of the result lies at least `delta`
    /// inside the tool's flutes (their exact inward offset, the shank and holder left off). A flat
    /// or bull nose end mill of radius R and corner r becomes R − δ and r − δ (r clamped at 0), a
    /// ball R − δ about the same centre, a point the same cone moved up the axis by δ / sin(half
    /// the tip angle); the top comes down by δ. `None` when nothing is left.
    ///
    /// # Errors
    /// What [`Cutter::from_tool`] refuses, and a `delta` that is not finite or is below zero.
    pub fn eroded_flutes(tool: &Tool, delta: f64) -> Result<Option<Cutter>, SimError> {
        let full = Cutter::from_tool(tool)?;
        if !(delta.is_finite() && delta >= 0.0) {
            return Err(SimError::Tool { tool: tool.id.clone(), why: format!("an erosion of {delta} mm is not a length") });
        }
        if tool.kind == ToolKind::DovetailMill {
            return Ok(Cutter::eroded_dovetail(tool, &full, delta));
        }
        let r = tool.diameter / 2.0 - delta;
        if r <= 0.0 {
            return Ok(None);
        }
        let pointed =
            matches!(tool.kind, ToolKind::Drill | ToolKind::SpotDrill | ToolKind::CenterDrill | ToolKind::CounterSink | ToolKind::ChamferMill);
        // A point goes up the axis by δ / sin a. A flat one goes up by δ and narrows as its side comes
        // in, until its two sides meet and it goes up as a point again.
        let (shift, flat) = if pointed {
            let angle =
                tool.tip_angle.filter(|a| a.is_finite() && *a > 0.0 && *a < std::f64::consts::PI).unwrap_or_else(|| default_tip_angle(tool.kind));
            let (sin, cos) = ((angle / 2.0).sin(), (angle / 2.0).cos());
            let flat = point_flat(tool);
            let left = flat - delta * (1.0 - sin) / cos;
            if left > 0.0 { (delta, left) } else { (delta / sin - flat * cos / sin, 0.0) }
        } else {
            (delta, 0.0)
        };
        let length = full.flute_length - delta - shift;
        if length <= 0.0 {
            return Ok(None);
        }
        let shank = if tool.shaft_diameter.is_finite() && tool.shaft_diameter > 0.0 { tool.shaft_diameter / 2.0 } else { tool.diameter / 2.0 };
        let corner = if tool.corner_radius.is_finite() { (tool.corner_radius - delta).max(0.0) } else { 0.0 };
        let shrunk = Tool {
            diameter: 2.0 * r,
            corner_radius: corner,
            flute_length: length,
            body_length: length,
            shaft_diameter: 2.0 * (shank - delta).max(1e-9),
            tip_diameter: pointed.then_some(2.0 * flat),
            holder: None,
            ..tool.clone()
        };
        let mut eroded = Cutter::from_tool(&shrunk)?;
        eroded.pieces.retain(|(k, _)| *k == ToolPart::Flutes);
        for (_, p) in &mut eroded.pieces {
            match p {
                Piece::Frustum { h0, h1, .. } => {
                    *h0 += shift;
                    *h1 += shift;
                }
                Piece::Sphere { hc, h0, h1, .. } => {
                    *hc += shift;
                    *h0 += shift;
                    *h1 += shift;
                }
            }
        }
        eroded.flute_length += shift;
        Ok(Some(eroded))
    }

    /// The flutes shrunk by `delta` across only (by a disk at right angles to the axis, not a
    /// ball): every point of the result has the whole disk of radius `delta` about it, square to
    /// the axis, inside the flutes. A flat or bull nose end mill, or a face mill, of radius R and corner r becomes
    /// R − δ with the same corner r, the same bottom and the same top (its profile moved in by δ),
    /// so a cut with it leaves floors where the tool left them. Any other tool, or a corner that
    /// leaves less than δ of flat bottom (R − r < δ), is shrunk all round instead
    /// ([`Cutter::eroded_flutes`]), which holds this. `None` when nothing is left.
    ///
    /// # Errors
    /// As [`Cutter::eroded_flutes`].
    pub fn eroded_across(tool: &Tool, delta: f64) -> Result<Option<Cutter>, SimError> {
        let full = Cutter::from_tool(tool)?;
        if !(delta.is_finite() && delta >= 0.0) {
            return Err(SimError::Tool { tool: tool.id.clone(), why: format!("an erosion of {delta} mm is not a length") });
        }
        let r = tool.diameter / 2.0;
        let corner = if tool.corner_radius.is_finite() { tool.corner_radius.clamp(0.0, r) } else { 0.0 };
        let flat_or_bull =
            matches!(tool.kind, ToolKind::FlatEndMill | ToolKind::BullNoseEndMill | ToolKind::FaceMill) && tool.taper_angle.is_none_or(|a| a == 0.0);
        if !flat_or_bull || r - corner < delta {
            return Cutter::eroded_flutes(tool, delta);
        }
        if r - delta <= 0.0 {
            return Ok(None);
        }
        let flute = full.flute_length;
        let shrunk = Tool {
            diameter: 2.0 * (r - delta),
            corner_radius: corner,
            flute_length: flute,
            shoulder_length: flute,
            body_length: flute,
            shaft_diameter: 2.0 * (r - delta),
            neck_diameter: None,
            shaft: Vec::new(),
            holder: None,
            ..tool.clone()
        };
        let mut eroded = Cutter::from_tool(&shrunk)?;
        eroded.pieces.retain(|(k, _)| *k == ToolPart::Flutes);
        Ok(Some(eroded))
    }

    /// A dovetail mill's flutes shrunk by `delta` (`full` its whole cutter, already checked by
    /// [`Cutter::from_tool`]): the tip's flat moves up by δ, the side in by δ along its normal (so
    /// its radius drops by δ / cos a at every height), the corner radius drops by δ about the same
    /// centre and the top comes down by δ. Measured from the new tip the side starts at
    /// R − δ / cos a − δ·tan a. Where the shrunk side closes to a point below the top, the flutes
    /// stop just under that point (a part of the exact offset, so still at least δ inside).
    fn eroded_dovetail(tool: &Tool, full: &Cutter, delta: f64) -> Option<Cutter> {
        let a = tool.taper_angle?;
        let (tan, cos) = (a.tan(), a.cos());
        let r = tool.diameter / 2.0 - delta / cos - delta * tan;
        if r <= 0.0 {
            return None;
        }
        // Only the cone is eroded: a neck or flare that cuts above it is left out, so less is
        // taken than the exact offset would take (the Conservative stock stays a superset).
        let shank_r = if tool.shaft_diameter.is_finite() && tool.shaft_diameter > 0.0 { tool.shaft_diameter / 2.0 } else { tool.diameter / 2.0 };
        let neck = reduced_neck(tool, shank_r);
        let cone = Cutter::dovetail_cone(tool, tool.diameter / 2.0, full.flute_length, tan, neck);
        let length = (cone - 2.0 * delta).min(r / tan * (1.0 - 1e-6));
        if length <= 0.0 {
            return None;
        }
        let corner = if tool.corner_radius.is_finite() { (tool.corner_radius - delta).max(0.0) } else { 0.0 };
        let shrunk = Tool {
            diameter: 2.0 * r,
            corner_radius: corner,
            flute_length: length,
            shoulder_length: length,
            body_length: length,
            neck_diameter: None,
            shaft: Vec::new(),
            holder: None,
            ..tool.clone()
        };
        let mut eroded = Cutter::from_tool(&shrunk).ok()?;
        eroded.pieces.retain(|(k, _)| *k == ToolPart::Flutes);
        for (_, p) in &mut eroded.pieces {
            if let Piece::Frustum { h0, h1, .. } = p {
                *h0 += delta;
                *h1 += delta;
            }
        }
        eroded.flute_length += delta;
        Some(eroded)
    }

    /// The tool with the pieces `part` accepts shrunk by `delta` all round, for a collision check
    /// against [`crate::StockModel::Conservative`] stock; the other pieces stay full size.
    ///
    /// Each shrunk piece keeps its band of heights and moves its side in along its normal: a
    /// frustum's radius drops by δ / cos(its slant), a sphere's by δ about the same centre; then
    /// everything shrunk is cut to `delta` above the tip and `delta` below the top of the whole
    /// tool, and a piece with nothing left goes. Every point of the tool at least δ inside it is in
    /// the result (a point in a piece's band that far from the boundary is that far from the
    /// piece's side, and nothing of the tool lies below the tip or above the top); the result can
    /// hold a little more than that exact inward offset, only in a δ-thick rim of a step where a
    /// wider piece sits on a narrower one. So a check with it never misses an overlap deeper than δ.
    ///
    /// # Errors
    /// [`SimError::Tool`] for a `delta` that is not finite or is below zero.
    pub fn shrunk(&self, delta: f64, part: impl Fn(ToolPart) -> bool) -> Result<Cutter, SimError> {
        if !(delta.is_finite() && delta >= 0.0) {
            return Err(SimError::Tool { tool: self.tool.clone(), why: format!("a shrink of {delta} mm is not a length") });
        }
        let (lo, hi) = (delta, self.length() - delta);
        let mut pieces = Vec::with_capacity(self.pieces.len());
        for &(k, piece) in &self.pieces {
            if !part(k) {
                pieces.push((k, piece));
                continue;
            }
            match piece {
                Piece::Frustum { h0, h1, r0, r1 } => {
                    let dh = h1 - h0;
                    if dh <= 0.0 {
                        continue;
                    }
                    let shift = delta * dh.hypot(r1 - r0) / dh;
                    let (r0, r1) = (r0 - shift, r1 - shift);
                    let at = |h: f64| r0 + (r1 - r0) * (h - h0) / dh;
                    // Where the side is above zero radius.
                    let (mut a, mut b) = (h0, h1);
                    if r0 < 0.0 && r1 < 0.0 {
                        continue;
                    } else if r0 < 0.0 {
                        a = h0 + dh * (-r0) / (r1 - r0);
                    } else if r1 < 0.0 {
                        b = h0 + dh * r0 / (r0 - r1);
                    }
                    let (a, b) = (a.max(lo), b.min(hi));
                    if b > a {
                        pieces.push((k, Piece::Frustum { h0: a, h1: b, r0: at(a).max(0.0), r1: at(b).max(0.0) }));
                    }
                }
                Piece::Sphere { hc, radius, h0, h1 } => {
                    let radius = radius - delta;
                    let (a, b) = (h0.max(hc - radius).max(lo), h1.min(hc + radius).min(hi));
                    if radius > 0.0 && b > a {
                        pieces.push((k, Piece::Sphere { hc, radius, h0: a, h1: b }));
                    }
                }
            }
        }
        let flute_length = pieces.iter().filter(|(k, _)| *k == ToolPart::Flutes).map(|(_, p)| p.h_range().1).fold(0.0, f64::max);
        Ok(Cutter { tool: self.tool.clone(), pieces, flute_length, bottom: BottomOnce::default() })
    }

    /// The pieces, tip first.
    #[must_use]
    pub fn pieces(&self) -> &[(ToolPart, Piece)] {
        &self.pieces
    }

    /// The height of the top of the flutes.
    #[must_use]
    pub fn flute_length(&self) -> f64 {
        self.flute_length
    }

    /// The height of the top of the whole tool, holder included.
    #[must_use]
    pub fn length(&self) -> f64 {
        self.pieces.iter().map(|(_, p)| p.h_range().1).fold(0.0, f64::max)
    }

    /// The largest radius of the pieces `part` accepts.
    #[must_use]
    pub fn max_radius(&self, part: impl Fn(ToolPart) -> bool) -> f64 {
        self.pieces.iter().filter(|(k, _)| part(*k)).map(|(_, p)| p.max_radius()).fold(0.0, f64::max)
    }

    /// The radius of the flutes at height `h` (0 outside them).
    #[must_use]
    pub fn flute_radius_at(&self, h: f64) -> f64 {
        self.pieces
            .iter()
            .filter(|(k, p)| *k == ToolPart::Flutes && p.h_range().0 <= h && h <= p.h_range().1)
            .map(|(_, p)| p.radius_at(h))
            .fold(0.0, f64::max)
    }

    /// Whether the flutes never narrow going up (every tip shape but a lollipop's ball): then the
    /// lowest point of the flutes at a distance `d` from the axis is [`Cutter::flute_bottom`].
    #[must_use]
    pub fn flutes_widen(&self) -> bool {
        let mut last = 0.0_f64;
        for (_, p) in self.pieces.iter().filter(|(k, _)| *k == ToolPart::Flutes) {
            let (h0, h1) = p.h_range();
            if !p.widens() || p.radius_at(h0) + 1e-9 < last {
                return false;
            }
            last = p.radius_at(h1);
        }
        true
    }

    /// Whether the whole tool (flutes, shank and holder) widens up its length with no gap: every
    /// piece widens, each starts where the one below ends, no narrower than it ends. Then the tool
    /// moved straight up along its axis stays inside where it stood, below its top there.
    #[must_use]
    pub fn widens_whole(&self) -> bool {
        let mut pieces: Vec<&Piece> = self.pieces.iter().map(|(_, p)| p).collect();
        pieces.sort_by(|a, b| a.h_range().0.total_cmp(&b.h_range().0));
        let mut last: Option<(f64, f64)> = None;
        for p in pieces {
            let (h0, h1) = p.h_range();
            if !p.widens() {
                return false;
            }
            if let Some((top, r)) = last
                && ((h0 - top).abs() > 1e-9 || p.radius_at(h0) + 1e-9 < r)
            {
                return false;
            }
            last = Some((h1, p.radius_at(h1)));
        }
        last.is_some()
    }

    /// What a straight-down sweep asks of the flutes for every column, made once per tool.
    pub(crate) fn bottom(&self) -> &Bottom {
        self.bottom.0.get_or_init(|| Box::new(Bottom::new(self)))
    }

    /// The flutes' bottom ([`Cutter::flute_bottom`]) as a function of the distance from the
    /// axis, piece by piece: each stretch of distance with how its height rises. For
    /// [`sweep_low_candidates`], made once per tool.
    pub(crate) fn bottom_profile(&self) -> Vec<BottomStretch> {
        let mut out: Vec<BottomStretch> = Vec::new();
        let mut covered = 0.0_f64;
        let mut push = |lo: f64, hi: f64, rise: Rise, piece: Piece, out: &mut Vec<BottomStretch>| {
            let lo = lo.max(covered);
            if hi > lo || (out.is_empty() && hi >= lo) {
                out.push(BottomStretch { from: lo, to: hi, rise, piece });
                covered = covered.max(hi);
            }
        };
        for (_, piece) in self.pieces.iter().filter(|(k, _)| *k == ToolPart::Flutes) {
            match *piece {
                Piece::Frustum { h0, h1, r0, r1 } => {
                    push(0.0, r0, Rise::Flat, *piece, &mut out);
                    if r1 - r0 > 0.0 {
                        push(r0, r1, Rise::Line((h1 - h0) / (r1 - r0)), *piece, &mut out);
                    }
                }
                Piece::Sphere { radius, h0, h1, .. } => {
                    let (flat, top) = (piece.radius_at(h0), piece.radius_at(h1));
                    push(0.0, flat, Rise::Flat, *piece, &mut out);
                    push(flat, top, Rise::Ball(radius), *piece, &mut out);
                }
            }
        }
        out
    }

    /// The lowest height of the flutes at distance `d` from the axis, when the flutes widen.
    #[must_use]
    pub fn flute_bottom(&self, d: f64) -> Option<f64> {
        self.pieces.iter().filter(|(k, _)| *k == ToolPart::Flutes).find_map(|(_, p)| p.height_for_radius(d))
    }

    /// The parameter intervals of the line `p + t·u` (u unit) inside the pieces `part` accepts, for
    /// the tool at `tip` along `axis` (unit). Intervals may overlap; `out` is cleared first.
    pub fn line_intervals(&self, tip: Vec3, axis: Vec3, p: Vec3, u: Vec3, part: impl Fn(ToolPart) -> bool, out: &mut Vec<(f64, f64)>) {
        out.clear();
        for (_, piece) in self.pieces.iter().filter(|(k, _)| part(*k)) {
            piece.line_intervals(tip, axis, p, u, out);
        }
    }

    /// The lowest Z any piece `part` accepts reaches, for the tool at `tip` along `axis` (unit).
    #[must_use]
    pub fn lowest_z(&self, tip: Vec3, axis: Vec3, part: impl Fn(ToolPart) -> bool) -> Option<f64> {
        // A ring of radius ρ at height h reaches down to its centre's Z less ρ·sin(tilt).
        let tilt = (1.0 - axis.z * axis.z).max(0.0).sqrt();
        let mut low: Option<f64> = None;
        for (_, piece) in self.pieces.iter().filter(|(k, _)| part(*k)) {
            let (h0, h1) = piece.h_range();
            // Its ends, and a sphere's equator within it (no allocation: asked at every pose).
            let equator = if let Piece::Sphere { hc, .. } = *piece { Some(hc.clamp(h0, h1)) } else { None };
            for h in [Some(h0), Some(h1), equator].into_iter().flatten() {
                let z = tip.z + axis.z * h - piece.radius_at(h) * tilt;
                low = Some(low.map_or(z, |l| l.min(z)));
            }
            if let Piece::Sphere { hc, radius, .. } = *piece {
                // The sphere's lowest point, when it lies in the zone.
                let along = -axis.z * radius;
                if (hc + along) >= h0 && (hc + along) <= h1 {
                    let z = tip.z + axis.z * hc - radius;
                    low = Some(low.map_or(z, |l| l.min(z)));
                }
            }
        }
        low
    }

    /// The tool's bounding box (min, max) at `tip` along `axis` (unit), over the pieces `part`
    /// accepts.
    #[must_use]
    pub fn bounds(&self, tip: Vec3, axis: Vec3, part: impl Fn(ToolPart) -> bool) -> Option<(Vec3, Vec3)> {
        let mut out: Option<(Vec3, Vec3)> = None;
        for (_, piece) in self.pieces.iter().filter(|(k, _)| part(*k)) {
            let (h0, h1) = piece.h_range();
            let r = piece.max_radius();
            // A disc of radius r normal to the axis spans r·sqrt(1 − a_i²) along each axis i.
            let ext = Vec3::new(
                r * (1.0 - axis.x * axis.x).max(0.0).sqrt(),
                r * (1.0 - axis.y * axis.y).max(0.0).sqrt(),
                r * (1.0 - axis.z * axis.z).max(0.0).sqrt(),
            );
            for h in [h0, h1] {
                let c = tip + axis * h;
                let (lo, hi) = (c - ext, c + ext);
                out = Some(out.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
            }
        }
        out
    }
}

/// A tool moved along a straight line with its axis held still, ready to be asked which part of a
/// line parallel to Z it passes through: exact, at any tilt.
///
/// Each piece is convex, so where it is over the move is convex too: of the points (z, s), z
/// along the line and s how far along the move the tool is, those inside the piece are a convex
/// set, and the line is cut over one interval of z. Its ends are where the piece's side turns back
/// (`∂/∂s = 0`), at an end of the move, or on one of the piece's two end faces: a few quadratics.
/// Every end found is a real point of the tool at a real place on the move, so nothing is ever
/// taken that the tool does not reach.
pub(crate) struct Sweep {
    from: Vec3,
    axis: Vec3,
    /// The move, and how much of it is along the axis.
    v: Vec3,
    vd: f64,
    pieces: Vec<SweptPiece>,
    /// The direction in XY square to the move's own, and the least and most of the tool along it
    /// (`None` for a move with no travel in XY).
    band: Option<([f64; 2], f64, f64)>,
}

/// One piece of a [`Sweep`]: inside is `Q ≤ 0` between the heights `h0..h1`, with
/// `Q = zz z² + 2 zs z s + ss s² + 2 bz z + 2 bs s + c`; the last three depend on the line too.
struct SweptPiece {
    h0: f64,
    h1: f64,
    /// `ρ² = grow·H² + 2·lin·H + free` is the square of the piece's reach from the tip at height
    /// `H` along the axis, measured as `|w|²` (so `grow` holds the 1 of `H²` itself).
    grow: f64,
    lin: f64,
    free: f64,
    zz: f64,
    zs: f64,
    ss: f64,
    /// The lowest and highest the piece reaches on the move, from the tip's first place.
    z_range: (f64, f64),
}

/// Where `a t² + 2 b t + c ≤ 0` within `lo..=hi`, as at most two intervals.
fn within(a: f64, b: f64, c: f64, lo: f64, hi: f64) -> impl Iterator<Item = (f64, f64)> {
    let mut sets = [(0.0, 0.0); 2];
    let n = quadratic_nonpositive(a, 2.0 * b, c, &mut sets);
    sets.into_iter().take(n).map(move |(p, q)| (p.max(lo), q.min(hi))).filter(|(p, q)| p <= q)
}

impl Sweep {
    /// The pieces of `cutter` that `part` accepts, moved from `from` to `to` along `axis` (unit).
    pub(crate) fn new(cutter: &Cutter, from: Vec3, to: Vec3, axis: Vec3, part: impl Fn(ToolPart) -> bool) -> Sweep {
        let v = to - from;
        let vd = v.dot(axis);
        let kept: Vec<Piece> = cutter.pieces.iter().filter(|(k, _)| part(*k)).map(|(_, p)| *p).collect();
        let pieces = kept
            .iter()
            .map(|piece| {
                let (h0, h1) = piece.h_range();
                let (grow, lin, free) = match *piece {
                    // |w|² − H² ≤ (c0 + k H)²
                    Piece::Frustum { h0, h1, r0, r1 } => {
                        let k = if h1 - h0 > 0.0 { (r1 - r0) / (h1 - h0) } else { 0.0 };
                        let c0 = r0 - k * h0;
                        (1.0 + k * k, c0 * k, c0 * c0)
                    }
                    // |w|² − 2 hc H + hc² ≤ R²
                    Piece::Sphere { hc, radius, .. } => (0.0, hc, radius * radius - hc * hc),
                };
                let r = piece.max_radius() * (axis.x * axis.x + axis.y * axis.y).sqrt() + 1e-9;
                let (za, zb) = (axis.z * h0, axis.z * h1);
                SweptPiece {
                    h0,
                    h1,
                    grow,
                    lin,
                    free,
                    zz: 1.0 - grow * axis.z * axis.z,
                    zs: -v.z + grow * axis.z * vd,
                    ss: v.dot(v) - grow * vd * vd,
                    z_range: (za.min(zb) + v.z.min(0.0) - r, za.max(zb) + v.z.max(0.0) + r),
                }
            })
            .collect();
        let l = (v.x * v.x + v.y * v.y).sqrt();
        let band = (l > 1e-9).then(|| {
            let n = [-v.y / l, v.x / l];
            let na = n[0] * axis.x + n[1] * axis.y;
            let across = (1.0 - na * na).max(0.0).sqrt();
            let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
            for piece in &kept {
                let (h0, h1) = piece.h_range();
                let r = piece.max_radius() * across + 1e-9;
                for h in [h0, h1] {
                    lo = lo.min(na * h - r);
                    hi = hi.max(na * h + r);
                }
            }
            (n, lo, hi)
        });
        Sweep { from, axis, v, vd, pieces, band }
    }

    /// The heights of the line through `(x, y)` the pieces pass through on the move, lowest
    /// first and none touching; `out` is cleared first.
    pub(crate) fn column(&self, x: f64, y: f64, out: &mut Vec<(f64, f64)>) {
        out.clear();
        let (dx, dy) = (x - self.from.x, y - self.from.y);
        if let Some((n, lo, hi)) = self.band {
            let off = n[0] * dx + n[1] * dy;
            if off < lo || off > hi {
                return;
            }
        }
        // The line's point level with the tip: heights are measured from there.
        let (az, vd) = (self.axis.z, self.vd);
        let high = dx * self.axis.x + dy * self.axis.y;
        let (flat2, along) = (dx * dx + dy * dy, dx * self.v.x + dy * self.v.y);
        for p in &self.pieces {
            let bz = -(p.grow * high + p.lin) * az;
            let bs = -along + (p.grow * high + p.lin) * vd;
            let c = flat2 - p.grow * high * high - 2.0 * p.lin * high - p.free;
            let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
            let mut take = |z: f64| {
                if z.is_finite() {
                    lo = lo.min(z);
                    hi = hi.max(z);
                }
            };
            // The heights along the axis are high + az·z − vd·s.
            // At one place on the move, the tool's own interval.
            let mut stand = |s: f64| {
                let base = high - vd * s;
                let (z0, z1) = if az.abs() < 1e-12 {
                    if base < p.h0 || base > p.h1 {
                        return;
                    }
                    (f64::NEG_INFINITY, f64::INFINITY)
                } else {
                    let (a, b) = ((p.h0 - base) / az, (p.h1 - base) / az);
                    (a.min(b), a.max(b))
                };
                for (a, b) in within(p.zz, p.zs * s + bz, (p.ss * s + 2.0 * bs) * s + c, z0, z1) {
                    take(a);
                    take(b);
                }
            };
            stand(0.0);
            stand(1.0);
            // On an end face: the straight stretch `az·z − vd·s = h − high` of the heights the
            // piece can reach (z) by the move (s), from one edge of those to another. Only then is
            // the quadratic written, along the stretch: written over all of z or of s, a tool a
            // hair off level put its ends far off the tool (Verify Vera, 2026-12-23).
            let (zl, zh) = p.z_range;
            let q = |(z, s): (f64, f64)| (p.zz * z + 2.0 * (p.zs * s + bz)) * z + (p.ss * s + 2.0 * bs) * s + c;
            for h in [p.h0, p.h1] {
                let over = h - high;
                let edges = [(zl, (az * zl - over) / vd), (zh, (az * zh - over) / vd), (over / az, 0.0), ((over + vd) / az, 1.0)];
                let mut met = edges.into_iter().filter(|&(z, s)| (zl..=zh).contains(&z) && (0.0..=1.0).contains(&s));
                let Some(a) = met.next() else { continue };
                // The other end: the farthest, when the stretch passes through a corner.
                let apart = |b: &(f64, f64)| (b.0 - a.0).abs() / (zh - zl) + (b.1 - a.1).abs();
                let Some(b) = met.max_by(|x, y| apart(x).total_cmp(&apart(y))) else { continue };
                let (dz, ds) = (b.0 - a.0, b.1 - a.1);
                let qa = (p.zz * dz + 2.0 * p.zs * ds) * dz + p.ss * ds * ds;
                let qb = (p.zz * a.0 + p.zs * a.1 + bz) * dz + (p.zs * a.0 + p.ss * a.1 + bs) * ds;
                for (t0, t1) in within(qa, qb, q(a), 0.0, 1.0) {
                    take(a.0 + t0 * dz);
                    take(a.0 + t1 * dz);
                }
            }
            // Where the side turns back within the move: s = −(zs·z + bs) / ss.
            if p.ss.abs() > 1e-18 {
                let (r, q) = (p.zs / p.ss, bs / p.ss);
                let (a, b, c) = (p.zz - p.zs * r, bz - p.zs * q, c - bs * q);
                let disc = b * b - a * c;
                // With one side of the swept piece standing straight up (`a` = 0: a 90° cone at 45°)
                // the first root is endless and falls off the move, and the second is right.
                if disc >= 0.0 {
                    let w = -(b + b.signum() * disc.sqrt());
                    for z in [w / a, c / w] {
                        let s = -(r * z + q);
                        let h = high + az * z - vd * s;
                        if (0.0..=1.0).contains(&s) && h >= p.h0 && h <= p.h1 {
                            take(z);
                        }
                    }
                }
            }
            // Whatever the rounding, never past the heights the piece itself has on the move.
            let (lo, hi) = (lo.max(p.z_range.0), hi.min(p.z_range.1));
            if lo <= hi {
                out.push((lo + self.from.z, hi + self.from.z));
            }
        }
        // Pieces that meet are one cut: no sliver is left where rounding parts them.
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.dedup_by(|next, kept| {
            let joined = next.0 <= kept.1 + 1e-9;
            if joined {
                kept.1 = kept.1.max(next.1);
            }
            joined
        });
    }
}

/// A cutter's [`Bottom`], worked out the first time it is asked for. It follows from the pieces,
/// so it is no part of what two cutters are compared by, and a copy works out its own.
#[derive(Default)]
struct BottomOnce(std::sync::OnceLock<Box<Bottom>>);

impl Clone for BottomOnce {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for BottomOnce {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for BottomOnce {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BottomOnce")
    }
}

/// The flutes of a tool pointing straight down, as its sweep along a straight move asks for them.
pub(crate) struct Bottom {
    /// The flutes' largest radius.
    pub radius: f64,
    /// [`Cutter::flutes_widen`].
    pub widen: bool,
    /// [`Cutter::bottom_profile`].
    pub profile: Vec<BottomStretch>,
    /// The flutes' lowest height.
    pub lowest: f64,
    /// The flutes are one ball out to their full radius.
    ball: bool,
    /// The bottom at distance `radius · √(k / STEPS)`, for `k` in `0..=STEPS`: as it only rises
    /// with distance, none is above the bottom anywhere from there on. By the distance squared,
    /// which needs no root to look up.
    steps: Vec<f64>,
}

/// How finely [`Bottom::steps`] is made.
const STEPS: u32 = 512;

/// What is taken off [`Glide::floor`], mm: far more than its rounding, far less than a cut anyone sees.
const FLOOR_SLACK: f64 = 1e-9;

impl Bottom {
    fn new(cutter: &Cutter) -> Bottom {
        let radius = cutter.max_radius(|k| k == ToolPart::Flutes);
        let profile = cutter.bottom_profile();
        let flute = cutter.flute_length();
        let at = |d: f64| bottom_in(&profile, d).unwrap_or(flute).min(flute);
        let steps = (0..=STEPS).map(|k| at(radius * (f64::from(k) / f64::from(STEPS)).sqrt())).collect();
        let ball = matches!(profile.as_slice(), [flat, st, ..] if flat.to == 0.0
            && matches!(st.piece, Piece::Sphere { hc, radius: r, h0, h1 } if r == radius && hc == r && h0 == 0.0 && h1 >= r));
        Bottom { radius, widen: cutter.flutes_widen(), lowest: at(0.0), ball, steps, profile }
    }

    /// A height the bottom is never below, from the distance whose square is `d2` outwards.
    fn least_from(&self, d2: f64) -> f64 {
        let k = d2 / (self.radius * self.radius) * f64::from(STEPS) * (1.0 - 1e-9);
        self.steps.get((k as usize).min(STEPS as usize)).copied().unwrap_or(f64::NEG_INFINITY)
    }
}

/// A move of a tool pointing straight down, from `a` to `b`, for passing quickly over the
/// columns it takes nothing from ([`Glide::floor`]).
pub(crate) struct Glide<'a> {
    bottom: &'a Bottom,
    a: Vec3,
    /// The way the move goes seen from above, unit, and how far.
    u: (f64, f64),
    length: f64,
    /// How much it climbs per unit of that.
    climb: f64,
    /// `climb / √(1 + climb²)`: where along its reach a ball is lowest.
    lean: f64,
    /// The radius squared and a hair, more than the rounding of a squared distance.
    reach2: f64,
}

impl<'a> Glide<'a> {
    /// `None` for a move that is all but straight up or down, or not a number.
    pub fn new(bottom: &'a Bottom, a: Vec3, b: Vec3) -> Option<Glide<'a>> {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let length = (dx * dx + dy * dy).sqrt();
        let climb = (b.z - a.z) / length;
        if !(length > 1e-9 && climb.abs() <= 100.0 && bottom.radius > 0.0) {
            return None;
        }
        let far = bottom.radius + length;
        Some(Glide {
            bottom,
            a,
            u: (dx / length, dy / length),
            length,
            climb,
            lean: climb / (1.0 + climb * climb).sqrt(),
            reach2: bottom.radius * bottom.radius + 1e-12 * far * far,
        })
    }

    /// A height the flutes stay above over the whole move at the point `e` off its start
    /// (point less start, seen from above): never above the true lowest height, and for a ball
    /// that height but for [`FLOOR_SLACK`]. Infinite where they never come.
    ///
    /// With `p` the point's distance from the move's line and `v` the way along it from the
    /// point nearest, a ball's centre is `√(R² - p² - v²)` above its bottom, so the bottom over
    /// the point is `climb · v - √(R² - p² - v²)` and a constant, least at
    /// `v = -climb · √(R² - p²) / √(1 + climb²)` or at the end of the move nearest that. Any
    /// other tool is held to the lowest it stands while in reach plus its bottom at the nearest
    /// it comes.
    pub fn floor(&self, (ex, ey): (f64, f64)) -> f64 {
        let along = ex * self.u.0 + ey * self.u.1;
        let p = ex * self.u.1 - ey * self.u.0;
        let q2 = self.reach2 - p * p;
        if q2 < 0.0 {
            return f64::INFINITY;
        }
        let q = q2.sqrt();
        let (from, to) = ((-along).max(-q), (self.length - along).min(q));
        if from > to {
            return f64::INFINITY;
        }
        let z = |v: f64| self.a.z + self.climb * (along + v);
        let low = if self.bottom.ball {
            let v = (-self.lean * q).max(from).min(to);
            z(v) + self.bottom.radius - (q2 - v * v).max(0.0).sqrt()
        } else {
            let near = 0.0_f64.max(from).min(to);
            z(if self.climb < 0.0 { to } else { from }) + self.bottom.least_from(p * p + near * near)
        };
        low - FLOOR_SLACK
    }
}

/// How the flutes' bottom rises over a stretch of distance from the axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Rise {
    /// Level.
    Flat,
    /// By `k` per unit of distance (a cone).
    Line(f64),
    /// Along a ball of this radius centred on the axis (`h = c - √(R² - r²)`).
    Ball(f64),
}

impl Rise {
    /// How fast the bottom rises with distance at `r`.
    fn slope(self, r: f64) -> f64 {
        match self {
            Rise::Flat => 0.0,
            Rise::Line(k) => k,
            Rise::Ball(radius) => {
                let q = radius * radius - r * r;
                if q > 0.0 { r / q.sqrt() } else { f64::INFINITY }
            }
        }
    }
}

/// One stretch of [`Cutter::bottom_profile`]: distances `from..=to` from the axis, and the
/// piece whose bottom it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BottomStretch {
    pub from: f64,
    pub to: f64,
    pub rise: Rise,
    piece: Piece,
}

/// [`Cutter::flute_bottom`] at distance `d`, found in `profile` (that cutter's
/// [`Cutter::bottom_profile`]) by halving rather than piece by piece: the same height from the
/// same piece (the first one with a bottom at `d`, the stretch before taken first for a
/// distance just past its end that it still answers within its rounding).
pub(crate) fn bottom_in(profile: &[BottomStretch], d: f64) -> Option<f64> {
    let n = profile.partition_point(|st| st.to < d);
    profile.get(n.saturating_sub(1)..).unwrap_or_default().iter().take(2).find_map(|st| st.piece.height_for_radius(d))
}

/// Where along a straight line the flutes' bottom, raised by a slope, can be lowest: the offsets
/// `u` (from the line's point nearest the axis, `p` away) at which `s·u` plus the bottom of
/// `profile` ([`Cutter::bottom_profile`]) at distance `√(p² + u²)` may have its minimum, pushed
/// onto `out`. That function is convex along the line (a widening profile of a convex distance
/// plus a linear rise), so it falls from `u` = 0 towards the side `s` points down to, until the
/// profile's rise there cancels the slope: inside one piece (found in closed form) or at a
/// joint between two. The piece is found by halving (the rise only grows outwards; a bull
/// nose's corner has up to 64 pieces), and its inner joint and stationary point are pushed: at most three points instead of a search, the lowest of them exact
/// (cut_vertical, Sam's 3D speed measure 2026-12-21). The line's own ends are the caller's.
pub(crate) fn sweep_low_candidates(profile: &[BottomStretch], p: f64, s: f64, out: &mut Vec<f64>) {
    let p = p.abs();
    out.push(0.0);
    if s == 0.0 || !s.is_finite() {
        return;
    }
    // Downhill: towards u > 0 when the line falls that way (s < 0).
    let side = if s < 0.0 { 1.0 } else { -1.0 };
    let along = |r: f64| (r * r - p * p).max(0.0).sqrt();
    // How the function changes going outwards on that side, at distance r in stretch `st`:
    // −|s| plus the rise's slope times |u|/r; it only grows with r.
    let change = |st: &BottomStretch, r: f64| if r > 0.0 { st.rise.slope(r) * along(r) / r - s.abs() } else { -s.abs() };
    let start = profile.partition_point(|st| st.to <= p);
    let found = start + profile.get(start..).unwrap_or_default().partition_point(|st| change(st, st.to) < 0.0);
    // Past every piece: it falls all the way to the reach's end.
    let Some(st) = profile.get(found) else {
        if let Some(last) = profile.last() {
            out.push(side * along(last.to));
        }
        return;
    };
    // Its rise already cancels the slope where it starts: the joint; else inside it.
    let lo = st.from.max(p);
    out.push(side * along(lo));
    match st.rise {
        Rise::Flat => {}
        // k·|u|/r = |s| at r = p / √(1 - (s/k)²).
        Rise::Line(k) => {
            let q = s.abs() / k;
            if q < 1.0 {
                let r = p / (1.0 - q * q).sqrt();
                if r >= lo && r <= st.to {
                    out.push(side * along(r));
                }
            }
        }
        // |u| / √(ρ² - u²) = |s| with ρ² = R² - p².
        Rise::Ball(radius) => {
            let rho2 = radius * radius - p * p;
            if rho2 > 0.0 {
                let u = s.abs() * rho2.sqrt() / (1.0 + s * s).sqrt();
                let r = p.hypot(u);
                if r >= lo && r <= st.to {
                    out.push(side * u);
                }
            }
        }
    }
}
