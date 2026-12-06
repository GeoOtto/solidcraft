//! The tool as 3D milling sees it: a stack of convex solids of revolution about the tool axis, each
//! open upward ([`Piece`]). The flutes are a flat, ball or bull-nose cutter; the shank, where it is
//! wider than the flutes, and each holder segment are cylinders or cones above them.
//!
//! Each piece is the set `{ (ρ, z) : ρ <= radius, z >= tip + h(ρ) }`, where `ρ` is the distance
//! from the tool axis and `h` is the piece's profile: flat out to `flat`, then either a circular
//! corner of radius `corner` or a straight cone rising `slope` per mm, out to `radius`. `h` is
//! convex and never decreasing, so the piece is convex. Treating every piece as open upward only
//! makes the tool bigger, never smaller: a drop or a sweep against it is never below the real
//! tool's.

use solidcraft_cam_model::{Tool, ToolKind};

use crate::SurfaceError;

/// One convex solid of the tool stack (see the module docs). Lengths in mm, heights above the
/// tool tip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    /// Height of the flat bottom above the tip (negative for a cutter widened by stock to leave).
    pub lift: f64,
    /// Radius of the flat bottom.
    pub flat: f64,
    /// Radius of the circular corner beyond the flat (0 for none). A piece has a corner or a
    /// slope, not both.
    pub corner: f64,
    /// Rise per mm of radius of the cone beyond the flat (0 for none).
    pub slope: f64,
    /// Outer radius: `flat + corner` with a corner, else at least `flat`.
    pub radius: f64,
    /// Which part of the tool it is.
    pub part: Part,
}

/// Which part of the tool a [`Piece`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Flutes,
    Shank,
    Holder,
}

impl Piece {
    /// A flat, ball or bull cutter of radius `radius` and corner radius `corner`, its tip at
    /// height `lift`.
    pub fn cutter(radius: f64, corner: f64, lift: f64, part: Part) -> Piece {
        Piece { lift, flat: radius - corner, corner, slope: 0.0, radius, part }
    }

    /// A cylinder of `radius` whose bottom is `lift` above the tip.
    pub fn cylinder(radius: f64, lift: f64, part: Part) -> Piece {
        Piece { lift, flat: radius, corner: 0.0, slope: 0.0, radius, part }
    }

    /// A cone from radius `lower` at height `lift` to radius `upper` (`>= lower`) at
    /// `lift + height`.
    pub fn cone(lower: f64, upper: f64, lift: f64, height: f64, part: Part) -> Piece {
        let slope = if upper > lower { height / (upper - lower) } else { 0.0 };
        Piece { lift, flat: lower, corner: 0.0, slope, radius: upper.max(lower), part }
    }

    /// The profile's height above the tip at distance `d` from the axis, or `None` beyond the
    /// piece's radius.
    pub fn height(&self, d: f64) -> Option<f64> {
        if !(d <= self.radius) {
            return None;
        }
        if d <= self.flat {
            return Some(self.lift);
        }
        let e = d - self.flat;
        if self.corner > 0.0 {
            let inside = (self.corner * self.corner - e * e).max(0.0);
            Some(self.lift + self.corner - inside.sqrt())
        } else {
            Some(self.lift + self.slope * e)
        }
    }

    /// The profile's slope at `d` (finite inside a corner, infinite at its rim).
    pub fn rate(&self, d: f64) -> f64 {
        if d <= self.flat {
            return 0.0;
        }
        let e = d - self.flat;
        if self.corner > 0.0 {
            let inside = self.corner * self.corner - e * e;
            if inside <= 0.0 { f64::INFINITY } else { e / inside.sqrt() }
        } else {
            self.slope
        }
    }
}

/// The whole tool for 3D milling: its pieces, the flutes first.
#[derive(Clone, Debug, PartialEq)]
pub struct Stack {
    pub pieces: Vec<Piece>,
}

/// Tools that cut with a flat, ball or bull-nose end and can be lowered onto a surface.
fn kind_ok(kind: ToolKind) -> bool {
    matches!(kind, ToolKind::FlatEndMill | ToolKind::BallEndMill | ToolKind::BullNoseEndMill | ToolKind::FaceMill)
}

fn finite_pos(name: &'static str, v: f64) -> Result<f64, SurfaceError> {
    if v.is_finite() && v > 0.0 { Ok(v) } else { Err(SurfaceError::Parameter { name, value: v }) }
}

impl Stack {
    /// The stack of `tool`, its cutter widened all round by `stock` (mm, at least 0) so that it
    /// stays that far from the part. A tapered tool and a tool that is not a flat, ball or
    /// bull-nose end mill are refused by name (`cam-plan/INTERFACES.md`: a crate that does not
    /// model a taper refuses it). The neck is taken as the full cutting diameter (only larger).
    pub fn of(tool: &Tool, stock: f64) -> Result<Stack, SurfaceError> {
        let refuse = |why| SurfaceError::Tool { tool: tool.id.clone(), number: tool.number, why };
        if !kind_ok(tool.kind) {
            return Err(refuse("only flat, ball and bull-nose end mills are lowered onto surfaces"));
        }
        if let Some(a) = tool.taper_angle
            && a != 0.0
        {
            return Err(refuse("tapered tools are not modelled for 3D milling yet"));
        }
        if !(stock.is_finite() && stock >= 0.0) {
            return Err(SurfaceError::Parameter { name: "stock to leave", value: stock });
        }
        let r = finite_pos("tool diameter", tool.diameter)? / 2.0;
        let corner = match tool.kind {
            ToolKind::BallEndMill => r,
            ToolKind::FlatEndMill | ToolKind::FaceMill => 0.0,
            _ => tool.corner_radius,
        };
        if !(corner.is_finite() && corner >= 0.0 && corner <= r * (1.0 + 1e-9)) {
            return Err(SurfaceError::Parameter { name: "corner radius", value: tool.corner_radius });
        }
        let corner = corner.min(r);
        // The cutter widened by `stock`: a ball of radius `stock` swept over the cutter is the
        // bull (r + stock, corner + stock) whose tip is `stock` lower.
        let mut pieces = vec![Piece::cutter(r + stock, corner + stock, -stock, Part::Flutes)];
        // The shank, where it is wider than the flutes, from the lowest height it could start.
        let shank = tool.shaft_diameter / 2.0;
        if shank.is_finite() && shank > r {
            let start = [tool.flute_length, tool.shoulder_length].into_iter().filter(|v| v.is_finite() && *v > 0.0).fold(f64::INFINITY, f64::min);
            if !start.is_finite() {
                return Err(SurfaceError::Parameter { name: "flute length", value: tool.flute_length });
            }
            pieces.push(Piece::cylinder(shank, start, Part::Shank));
        }
        if let Some(holder) = &tool.holder {
            let mut z = finite_pos("stick-out", tool.body_length)?;
            for seg in &holder.segments {
                let lower = finite_pos("holder diameter", seg.lower_diameter)? / 2.0;
                let upper = finite_pos("holder diameter", seg.upper_diameter)? / 2.0;
                if !(seg.height >= 0.0) {
                    return Err(SurfaceError::Parameter { name: "holder segment height", value: seg.height });
                }
                // A segment narrowing upward is taken as a cylinder of its larger radius.
                if upper >= lower && seg.height.is_finite() && seg.height > 0.0 {
                    pieces.push(Piece::cone(lower, upper, z, seg.height, Part::Holder));
                } else {
                    pieces.push(Piece::cylinder(lower.max(upper), z, Part::Holder));
                }
                if !seg.height.is_finite() {
                    break;
                }
                z += seg.height;
            }
        }
        Ok(Stack { pieces })
    }

    /// The largest radius of any piece.
    pub fn reach(&self) -> f64 {
        self.pieces.iter().map(|p| p.radius).fold(0.0, f64::max)
    }
}
