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
    /// The spindle's nose and head, over the holder.
    Spindle,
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

    /// A piece that contains this one grown by `radial` across the axis and `axial` along it (every
    /// point within the ellipsoid of those half-axes; mm, not negative). With a corner or a flat
    /// bottom it is exact when the two are equal (a ball of radius `m = min` swept over the piece
    /// is the corner grown by `m`), and otherwise that, widened by `radial - m` and lowered by
    /// `axial - m`, which holds the ellipsoid. A cone is widened by `radial` and lowered by
    /// `axial`, which holds it too.
    pub fn grown(&self, radial: f64, axial: f64) -> Piece {
        if self.slope == 0.0 {
            let m = radial.min(axial);
            let corner = self.corner + m;
            let radius = self.radius + radial;
            Piece { lift: self.lift - axial, flat: radius - corner, corner, slope: 0.0, radius, part: self.part }
        } else {
            Piece { lift: self.lift - axial, flat: self.flat + radial, radius: self.radius + radial, ..*self }
        }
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

/// The whole tool for 3D milling: its pieces, the flutes first, as they meet faces of group 0 (the
/// part as `faces` and `passes` say), and as they meet each other group's faces.
#[derive(Clone, Debug, PartialEq)]
pub struct Stack {
    pub pieces: Vec<Piece>,
    /// The pieces for faces of group `g`, at `groups[g - 1]` (a surface group: its own stock to
    /// leave, clearance or offset). A group with no entry meets the tool as group 0 does.
    pub groups: Vec<Vec<Piece>>,
}

/// How far the tool keeps off one group's faces (mm, not negative): the flutes by `radial` across
/// the axis and `axial` along it, the shank and holder by `holder` every way.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Offset {
    pub radial: f64,
    pub axial: f64,
    pub holder: f64,
}

impl Offset {
    /// The same stock every way on the flutes, none on the holder.
    pub fn stock(stock: f64) -> Offset {
        Offset { radial: stock, axial: stock, holder: 0.0 }
    }

    fn check(&self) -> Result<(), SurfaceError> {
        for (name, v) in [("radial stock to leave", self.radial), ("axial stock to leave", self.axial), ("holder clearance", self.holder)] {
            if !(v.is_finite() && v >= 0.0) {
                return Err(SurfaceError::Parameter { name, value: v });
            }
        }
        Ok(())
    }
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
        if !(stock.is_finite() && stock >= 0.0) {
            return Err(SurfaceError::Parameter { name: "stock to leave", value: stock });
        }
        Stack::grouped(tool, Offset::stock(stock), &[])
    }

    /// The stack for `tool` meeting group 0's faces with `base` and group `g`'s with `groups[g - 1]`
    /// (surface groups, George 2026-12-06).
    pub fn grouped(tool: &Tool, base: Offset, groups: &[Offset]) -> Result<Stack, SurfaceError> {
        let bare = Stack::bare(tool)?;
        let at = |o: &Offset| -> Result<Vec<Piece>, SurfaceError> {
            o.check()?;
            Ok(bare.iter().map(|p| if p.part == Part::Flutes { p.grown(o.radial, o.axial) } else { p.grown(o.holder, o.holder) }).collect())
        };
        Ok(Stack { pieces: at(&base)?, groups: groups.iter().map(at).collect::<Result<_, _>>()? })
    }

    /// The stack with the machine's spindle over it: `rings` as heights over the tip and radii, a
    /// square head's out to its corners, since it does not turn with the tool. `clear` is how far
    /// the holder keeps off each group's faces, the spindle with it.
    pub fn under_spindle(mut self, rings: &[(f64, f64)], clear: &[f64]) -> Stack {
        let ring = |&(lift, radius): &(f64, f64)| Piece::cylinder(radius, lift, Part::Spindle);
        self.pieces.extend(rings.iter().map(ring));
        for (k, group) in self.groups.iter_mut().enumerate() {
            let by = clear.get(k).copied().unwrap_or(0.0);
            group.extend(rings.iter().map(|r| ring(r).grown(by, by)));
        }
        self
    }

    /// Every piece widened by `d` across the axis. Dropped `d` lower, this tool holds the tool
    /// grown by a ball of radius `d` (every piece is open upward), so a place it fits leaves the
    /// tool at least `d` off every face.
    pub fn widened(&self, d: f64) -> Stack {
        crate::path::widened(self, d)
    }

    /// The pieces for faces of group `g`.
    pub fn group(&self, g: usize) -> &[Piece] {
        if g == 0 { &self.pieces } else { self.groups.get(g - 1).map_or(&self.pieces, Vec::as_slice) }
    }

    /// Every group's pieces changed alike.
    pub fn map(&self, f: impl Fn(&Piece) -> Piece) -> Stack {
        Stack { pieces: self.pieces.iter().map(&f).collect(), groups: self.groups.iter().map(|g| g.iter().map(&f).collect()).collect() }
    }

    /// The tool without one part of it, in every group.
    pub fn without(&self, part: Part) -> Stack {
        let keep = |v: &Vec<Piece>| v.iter().filter(|p| p.part != part).copied().collect();
        Stack { pieces: keep(&self.pieces), groups: self.groups.iter().map(keep).collect() }
    }

    /// Only the pieces of one part of the tool, in every group.
    pub fn only(&self, part: Part) -> Stack {
        let keep = |v: &Vec<Piece>| v.iter().filter(|p| p.part == part).copied().collect();
        Stack { pieces: keep(&self.pieces), groups: self.groups.iter().map(keep).collect() }
    }

    /// The tool's pieces as they are, with no stock.
    fn bare(tool: &Tool) -> Result<Vec<Piece>, SurfaceError> {
        let refuse = |why| SurfaceError::Tool { tool: tool.id.clone(), number: tool.number, why };
        if !kind_ok(tool.kind) {
            return Err(refuse("only flat, ball and bull-nose end mills are lowered onto surfaces"));
        }
        if let Some(a) = tool.taper_angle
            && a != 0.0
        {
            return Err(refuse("tapered tools are not modelled for 3D milling yet"));
        }
        let r = finite_pos("tool diameter", tool.diameter)? / 2.0;
        let corner = match tool.kind {
            ToolKind::BallEndMill => r,
            ToolKind::FlatEndMill => 0.0,
            // The stock is cut with a face mill's own corner too.
            ToolKind::FaceMill if tool.corner_radius.is_finite() => tool.corner_radius.clamp(0.0, r),
            ToolKind::FaceMill => 0.0,
            _ => tool.corner_radius,
        };
        if !(corner.is_finite() && corner >= 0.0 && corner <= r * (1.0 + 1e-9)) {
            return Err(SurfaceError::Parameter { name: "corner radius", value: tool.corner_radius });
        }
        let corner = corner.min(r);
        // The stock to leave is added by `grouped` ([`Piece::grown`]): a ball of radius `s` swept
        // over the cutter is the bull (r + s, corner + s) whose tip is `s` lower.
        let mut pieces = vec![Piece::cutter(r, corner, 0.0, Part::Flutes)];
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
        Ok(pieces)
    }

    /// How far below the tip any piece reaches, in any group (0 or more): a stock or clearance
    /// lowers the grown flutes' bottom below the tip.
    pub fn below_tip(&self) -> f64 {
        self.pieces.iter().chain(self.groups.iter().flatten()).map(|p| -p.lift).fold(0.0, f64::max)
    }

    /// The largest radius of any piece, in any group.
    pub fn reach(&self) -> f64 {
        self.pieces.iter().chain(self.groups.iter().flatten()).map(|p| p.radius).fold(0.0, f64::max)
    }
}
