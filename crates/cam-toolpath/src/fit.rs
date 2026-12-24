//! Whether a tool is too big for what is picked: the inside corners it can't reach into, and the
//! places too narrow for it (George, 2026-12-23: values follow the tool). Said on the form
//! before anything is made; no toolpath reads it.

use cad_geom::det::DetMath;
use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_cam_model::Side;
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::prelude::*;

use crate::geom2::TOL;
use crate::offset::offset_regions_until;
use crate::{Stop, ToolpathError};

/// A joint turning less than this (radians, 5 degrees) is a smooth run of a wall, not a corner.
const CORNER: f64 = 0.0873;

/// A width is measured to this much (mm, .00004 in).
const WIDTH_TOL: f64 = 0.001;

/// How a tool goes with the picked walls. Lengths are mm; a pocket is one picked area.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ToolFit {
    pub pockets: usize,
    /// How many of them it does not go in at all, and how wide the widest place is in the
    /// tightest of those.
    pub shut: Option<(usize, f64)>,
    /// How many it goes in but not everywhere, and how wide the narrowest place is where it
    /// can't pass.
    pub necked: Option<(usize, f64)>,
    /// How many round inside corners are tighter than the tool, and the tightest one's radius.
    pub tight: Option<(usize, f64)>,
    /// How many inside corners are sharp: a round tool always leaves stock in those.
    pub sharp: usize,
    /// How many of the pockets have such a corner.
    pub cornered: usize,
}

impl ToolFit {
    /// This and `other`, of other pockets, as one.
    pub fn with(self, other: ToolFit) -> ToolFit {
        let least = |a: Option<(usize, f64)>, b: Option<(usize, f64)>| match (a, b) {
            (Some((n, v)), Some((m, w))) => Some((n + m, v.min(w))),
            (a, b) => a.or(b),
        };
        ToolFit {
            pockets: self.pockets + other.pockets,
            shut: least(self.shut, other.shut),
            necked: least(self.necked, other.necked),
            tight: least(self.tight, other.tight),
            sharp: self.sharp + other.sharp,
            cornered: self.cornered + other.cornered,
        }
    }
}

/// How long the outline `lp` is, all the way round (mm).
pub fn outline_length(lp: &crate::Loop2) -> f64 {
    crate::geom2::length(&lp.segs)
}

/// How a tool of `radius` goes with the walls of `regions`, cut on `side` with `stock` left on them.
/// `open` are the sides with no wall: the tool runs out past them, and a corner on one is not a
/// corner of a wall. Nothing is found for a contour run on the edge, and only corners round
/// the outside of a part, where the tool comes in from the air.
pub fn tool_fit<K: Regions>(
    kernel: &K,
    regions: &[Region2],
    side: Side,
    radius: f64,
    stock: f64,
    open: &[Seg2],
    stop: Stop,
) -> Result<ToolFit, ToolpathError> {
    let mut fit = ToolFit { pockets: regions.len(), ..ToolFit::default() };
    if side == Side::On || !(radius.is_finite() && radius > 0.0 && stock.is_finite()) {
        return Ok(fit);
    }
    let needs = radius + stock.max(0.0);
    let least = |held: Option<(usize, f64)>, v: f64| Some(held.map_or((1, v), |(n, was)| (n + 1, was.min(v))));
    for r in regions {
        stop.check()?;
        if side == Side::Inside {
            // Run out past its open sides, as the toolpath does.
            let out = if open.is_empty() {
                vec![r.clone()]
            } else {
                crate::opened_ends(kernel, std::slice::from_ref(r), open, None, 4.0 * needs, &[], 0.0)?.regions
            };
            match room(kernel, &out, needs, stop)? {
                Room::Everywhere => {}
                Room::Neck(width) => fit.necked = least(fit.necked, width),
                Room::Nowhere(width) => {
                    fit.shut = least(fit.shut, width);
                    // It cuts nothing there: its corners say nothing more.
                    continue;
                }
            }
        }
        let corners: Vec<f64> = r.loops().flat_map(|lp| inside_corners(lp, side, open)).collect();
        let sharp = corners.iter().filter(|c| **c == 0.0).count();
        let mut cornered = sharp > 0;
        for c in corners.into_iter().filter(|c| *c > 0.0 && *c < needs - TOL) {
            fit.tight = least(fit.tight, c);
            cornered = true;
        }
        fit.sharp += sharp;
        fit.cornered += usize::from(cornered);
    }
    Ok(fit)
}

enum Room {
    Everywhere,
    /// The width it can't pass.
    Neck(f64),
    /// The width of the widest place.
    Nowhere(f64),
}

/// Whether a tool centre can keep `needs` off the walls of `area` everywhere, and where not, the
/// width that stops it. A place it can't pass splits the area, closes a part of it off, or runs an
/// island into the wall or into another one: the offset then has other loops than the area.
fn room<K: Regions>(kernel: &K, area: &[Region2], needs: f64, stop: Stop) -> Result<Room, ToolpathError> {
    let loops = |r: &[Region2]| (r.len(), r.iter().map(|r| r.loops().count()).sum::<usize>());
    let whole = loops(area);
    let at = |d: f64| offset_regions_until(kernel, area, -d, stop).map(|r| loops(&r));
    let there = at(needs)?;
    if there == whole {
        return Ok(Room::Everywhere);
    }
    let passes = |l: (usize, usize)| if there.0 == 0 { l.0 > 0 } else { l == whole };
    let (mut fits, mut stopped) = (0.0, needs);
    while stopped - fits > WIDTH_TOL / 2.0 {
        let d = 0.5 * (fits + stopped);
        if passes(at(d)?) { fits = d } else { stopped = d }
    }
    let width = fits + stopped;
    Ok(if there.0 == 0 { Room::Nowhere(width) } else { Room::Neck(width) })
}

/// The radius of each corner of `lp` a tool on `side` has to go into: 0 where two walls meet
/// sharply, an arc's own where it curves in on the tool. A full circle is a hole, not a corner.
fn inside_corners(lp: &Loop2, side: Side, open: &[Seg2]) -> Vec<f64> {
    // Metal is on a loop's right, so walls that turn left close in on a tool inside it.
    let toward = if side == Side::Inside { 1.0 } else { -1.0 };
    let wall = |s: &Seg2| !open.iter().any(|o| o.distance_to(s.mid()) <= TOL);
    let same_arc = |a: &Seg2, b: &Seg2| match (a, b) {
        (Seg2::Arc { center: c, radius: r, .. }, Seg2::Arc { center: d, radius: q, .. }) => c.dist(*d) <= TOL && (r - q).abs() <= TOL,
        _ => false,
    };
    let n = lp.segs.len();
    let mut out = Vec::new();
    if lp.segs.first().is_some_and(|f| lp.segs.iter().all(|s| same_arc(s, f))) {
        return out;
    }
    for (i, seg) in lp.segs.iter().enumerate() {
        let prev = &lp.segs[(i + n - 1) % n];
        if !(wall(seg) && wall(prev)) {
            continue;
        }
        if let Seg2::Arc { radius, sweep, .. } = seg
            && sweep * toward > 0.0
            && !same_arc(prev, seg)
        {
            out.push(*radius);
        }
        let turn = |a: Vec2, b: Vec2| a.cross(b).det_atan2(a.dot(b));
        if let (Some(a), Some(b)) = (prev.end_tangent().normalized(), seg.start_tangent().normalized())
            && turn(a, b) * toward > CORNER
        {
            out.push(0.0);
        }
    }
    out
}
