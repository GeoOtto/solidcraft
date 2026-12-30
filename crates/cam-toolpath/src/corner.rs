//! A radius left at the foot of the walls a 2D adaptive clears up to, bigger than the tool's own corner:
//! the floor is cut short of the walls by what is more, then the tool steps up from the floor and in to
//! the wall, as a ball of that radius rolled along it would leave the metal.

use solidcraft_cam_model::{Finding, FindingKind, Move, MoveKind, Passes, Tool};
use solidcraft_cam_surface::foot_radius::steps;
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::prelude::*;

use crate::fixtures::{Fixtures, KeepOut};
use crate::offset::offset_regions_until;
use crate::remaining::{Remaining, combine, grown, meet};
use crate::{Cutter, Region2, Stop, ToolpathError, depth_levels, face, remaining, rest};

/// A radius bigger than the tool's own by less than this (mm) is the tool's own.
pub(crate) const LEAST: f64 = 0.01;

/// How high the ridges may stand on the radius left (mm): .004 in, as in 3D Adaptive.
const RIDGE: f64 = 0.1016;

/// How far past the stock's edge (mm) what is left is still read as stock: well clear of that edge, so the
/// kernel never sees two lines a hair apart.
const PAST_STOCK: f64 = 0.05;

/// How far into an inside corner the tool goes back in, as times what the radius takes off a wall: past
/// a square corner's 1.42.
const AROUND_CORNER: f64 = 2.0;

/// How the walls were left by the cut before a step up.
#[derive(Clone, Debug)]
pub(crate) struct Before {
    /// The area it cleared, the walls' own lines and not the tool's. A step up can have a bigger one: what
    /// the part has low at the foot of a wall no longer stands in its way.
    area: Vec<Region2>,
    /// How far the cutter's side stayed off the wall (mm).
    off: f64,
    /// The height it was cut at.
    z: f64,
    /// How far off the walls it goes over the radius, while no step up is made: the first says where
    /// the radii leave the tool no way down to the floor.
    leave: Option<f64>,
    /// The places it couldn't clear, each at a point of it.
    full: Vec<[f64; 3]>,
}

/// The material [`Before`] leaves, the walls themselves included: all but what the cutter swept there.
pub(crate) struct Left {
    section: Vec<Region2>,
    top: f64,
    /// Where the tool has room up at the wall, and none between the radii down on the floor.
    pub(crate) narrow: Option<Finding>,
}

impl Remaining for Left {
    fn section(&self, _low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        Ok(self.section.clone())
    }
    fn top(&self) -> Option<f64> {
        Some(self.top)
    }
}

impl Before {
    /// What is left of `floor`, the area of the step up with `passes`, and round it. `outline`: the stock's,
    /// where it is known; past it is air. `rest`: what the operations before left, where only that is cut.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn left<K: Regions>(
        &self,
        kernel: &K,
        floor: &[Region2],
        outline: Option<face::Rect>,
        cutter: Cutter,
        rest: Option<&dyn Remaining>,
        fixtures: Option<(&dyn Fixtures, &Tool)>,
        passes: &Passes,
        stop: Stop,
    ) -> Result<Left, ToolpathError> {
        let mut centres = offset_regions_until(kernel, &self.area, -(cutter.radius + self.off), stop)?;
        let narrow = match self.leave {
            Some(leave) => self.narrow(kernel, &centres, cutter.radius, leave, stop)?,
            None => None,
        };
        // Nor the pieces it couldn't clear.
        let full: Vec<usize> =
            self.full.iter().filter_map(|at| crate::rough3d::piece_at(&centres, solidcraft_math::Vec2::new(at[0], at[1]))).collect();
        let mut piece = 0..;
        centres.retain(|_| piece.next().is_none_or(|i| !full.contains(&i)));
        // Where a fixture kept the tool off, nothing was cut.
        if let Some((fx, tool)) = fixtures {
            centres = KeepOut::new(fx, tool, &KeepOut::lift(fx, passes)).clear_of(kernel, centres, self.z)?;
        }
        let all = match outline {
            Some(o) => offset_regions_until(kernel, &[crate::rect_region(o)], PAST_STOCK, stop)?,
            None => {
                let round: Vec<Region2> = floor.iter().map(|r| Region2 { outer: r.outer.clone(), holes: Vec::new() }).collect();
                offset_regions_until(kernel, &round, 4.0 * cutter.radius, stop)?
            }
        };
        let mut section = match centres.is_empty() {
            true => all,
            false => combine(kernel, &all, &grown(kernel, &centres, cutter.radius)?, BoolOp::Cut)?,
        };
        if let Some(rem) = rest {
            let floor = passes.bottom + passes.axial_stock_to_leave;
            section =
                meet(kernel, &section, &remaining::section_of(rem, floor, rem.top().unwrap_or(passes.top).max(passes.top), rest::SECTION_TOL)?)?;
        }
        Ok(Left { section, top: passes.top, narrow })
    }

    /// A place of the area the tool reaches over the radius and not down on the floor, where its middle
    /// kept to `centres`. The inside corners don't count: the radius turns there.
    fn narrow<K: Regions>(
        &self,
        kernel: &K,
        centres: &[Region2],
        radius: f64,
        leave: f64,
        stop: Stop,
    ) -> Result<Option<Finding>, ToolpathError> {
        let reached = offset_regions_until(kernel, &self.area, -(radius + leave), stop)?;
        let missed = match centres.is_empty() {
            true => reached,
            false => combine(kernel, &reached, &grown(kernel, centres, AROUND_CORNER * (self.off - leave))?, BoolOp::Cut)?,
        };
        let at = missed.first().and_then(|m| m.outer.segs.first()).map(|s| s.start());
        let why = "The place is too narrow for the tool between the corner radii to leave, so the floor isn't reached here. Leave a smaller radius or use a smaller tool";
        Ok(at.map(|p| Finding { at: [p.x, p.y, self.z], kind: FindingKind::LeftUncut { why: why.to_string(), lengths: Vec::new() } }))
    }
}

/// How far (mm) the cutter's side stays off a wall `h` over the floor, where the radius left is `more`
/// bigger than the cutter's own corner.
fn off_at(h: f64, more: f64) -> f64 {
    let down = (more - h).max(0.0);
    more - (more * more - down * down).max(0.0).sqrt()
}

/// The moves of `clear`, which cuts the area with the passes it is given, so that `radius` (mm) is left
/// where the walls meet the floor. `corner`: the tool's own; `across`: its diameter. `clear` takes the
/// passes, those that stay the farthest off the walls, for a step up how they were left before it, and
/// where to put the area it clears, also when the tool doesn't fit in it.
///
/// Depths that end over the radius go right up to the wall. Those below stay off it by what the radius is
/// more than the tool's corner, and are then stepped up from the floor.
pub(crate) fn stepped_up(
    passes: &Passes,
    radius: f64,
    corner: f64,
    across: f64,
    clear: impl Fn(&Passes, &Passes, Option<&Before>, &mut Vec<Region2>) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError>,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    let heights = steps(radius, corner, RIDGE);
    let more = radius - corner.max(0.0);
    let floor = passes.bottom + passes.axial_stock_to_leave;
    let leave = passes.radial_stock_to_leave;
    let over = depth_levels(passes)?.into_iter().rfind(|z| *z >= floor + more);
    let mut low = Passes { top: over.unwrap_or(passes.top), radial_stock_to_leave: leave + more, ..passes.clone() };
    if heights.is_empty() || low.top <= floor {
        return clear(passes, passes, None, &mut Vec::new());
    }
    let mut cut = Cut { across, ..Cut::default() };
    if let Some(z) = over {
        cut.add(clear(&Passes { bottom: z - passes.axial_stock_to_leave, ..passes.clone() }, &low, None, &mut Vec::new())?);
        // What it couldn't clear still stands over the lower depths.
        if !cut.full.is_empty() {
            low.top = passes.top;
        }
    }
    let (mut fits, mut area) = (true, Vec::new());
    match clear(&low, &low, None, &mut area) {
        // Too narrow all over between the radii: higher up there can be room.
        Err(ToolpathError::ToolDoesNotFit) => fits = false,
        made => cut.add(made?),
    }
    let mut before = Before { area, off: leave + more, z: floor, leave: Some(leave), full: cut.full.clone() };
    for h in heights {
        if floor + h >= low.top {
            break;
        }
        let up = Passes { bottom: passes.bottom + h, radial_stock_to_leave: leave + off_at(h, more), ..low.clone() };
        let mut area = Vec::new();
        match clear(&up, &low, Some(&before), &mut area) {
            Ok(made) => cut.add(made),
            Err(ToolpathError::ToolDoesNotFit) => continue,
            Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled),
            // The one above goes from what the one before left.
            Err(e) => {
                let why = format!("A step up to the corner radius to leave could not be worked out, so more is left there: {e}");
                let at = cut.moves.last().map_or([0.0, 0.0, floor + h], |m| [m.to[0], m.to[1], floor + h]);
                cut.findings.push(Finding { at, kind: FindingKind::LeftUncut { why, lengths: Vec::new() } });
                continue;
            }
        }
        fits = true;
        before = Before { area, off: up.radial_stock_to_leave, z: floor + h, leave: None, full: cut.full.clone() };
    }
    match fits || !cut.moves.is_empty() {
        true => Ok((cut.moves, cut.findings)),
        false => Err(ToolpathError::ToolDoesNotFit),
    }
}

/// The cuts of [`stepped_up`], one after the other.
#[derive(Default)]
struct Cut {
    moves: Vec<Move>,
    findings: Vec<Finding>,
    /// The depths so far, for the name of the next.
    depths: usize,
    /// The tool's diameter: findings nearer each other are about one place.
    across: f64,
    /// The places the last cut couldn't clear.
    full: Vec<[f64; 3]>,
}

impl Cut {
    /// Adds what one cut made.
    fn add(&mut self, (moves, findings): (Vec<Move>, Vec<Finding>)) {
        let mut most = 0;
        self.moves.extend(moves.into_iter().map(|mut m| {
            if let MoveKind::Section { name, .. } = &mut m.kind
                && let Some(n) = name.strip_prefix("depth ").and_then(|n| n.parse::<usize>().ok())
            {
                most = most.max(n);
                *name = format!("depth {}", self.depths + n);
            }
            m
        }));
        self.depths += most;
        let standing = |f: &Finding| matches!(f.kind, FindingKind::NoEntry { .. } | FindingKind::Unreached);
        self.full = findings.iter().filter(|f| standing(f)).map(|f| f.at).collect();
        // Each step up meets the same fixtures and narrow places, and says the same.
        let near = |a: &Finding, b: &Finding| (a.at[0] - b.at[0]).det_hypot(a.at[1] - b.at[1]) < self.across;
        let same = |a: &Finding, b: &Finding| match a.kind {
            FindingKind::FixtureBlocked { .. } | FindingKind::Note { .. } => a.kind == b.kind,
            FindingKind::NoEntry { .. } | FindingKind::Unreached => a.kind == b.kind && near(a, b),
            _ => false,
        };
        let new: Vec<Finding> = findings.into_iter().filter(|f| !self.findings.iter().any(|g| same(f, g))).collect();
        self.findings.extend(new);
    }
}
