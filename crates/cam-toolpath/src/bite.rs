//! What the moves between adaptive passes take of the stock.
//!
//! A link back to the next pass's start runs over the floor its front clears, and the front's
//! passes still to cut stand on that floor. Along one of them a link takes the pass's metal the
//! wrong way round and the pass after it cuts air (2026-12-23), so each link is measured where the
//! tool is off the floor cut before it, by the passes in the order they are written.

use std::cell::{OnceCell, RefCell};

use cad_values::{Region2, Seg2, Vec2};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::ToolpathError;
use crate::adaptive::{sample_spacing, slow_factor, slow_tolerance};
use crate::engagement::{SegGrid, engagement_in_grids, side_cut_angle};
use crate::place::Places;

/// A cut this many tool radii wide is a sliver: it doesn't count as a link in the metal.
const SLIVER: f64 = 0.05;

/// A stretch of a move and the most of the tool that is in the stock along it (radians):
/// `(from, to, angle)` in mm along the move.
pub(crate) type Stretch = (f64, f64, f64);

/// The stock as it stands while one front's passes are cut: `material` less the floor swept with
/// the tool's center in `before`, less the passes written since.
pub(crate) struct Standing<'a, K> {
    kernel: &'a K,
    material: &'a [Region2],
    before: &'a [Region2],
    swept: Vec<Places<'a>>,
    cut: SegGrid,
    /// `material` and `before` laid out for measuring, once a move is found off the swept floor.
    laid: OnceCell<(SegGrid, [Vec<Places<'a>>; 2])>,
    r: f64,
}

impl<'a, K: Regions> Standing<'a, K> {
    pub(crate) fn new(kernel: &'a K, material: &'a [Region2], before: &'a [Region2], cut_already: &[Seg2], r: f64) -> Standing<'a, K> {
        let mut cut = SegGrid::new(2.0 * r);
        for s in sides(before).chain(cut_already) {
            cut.push(*s);
        }
        Standing { kernel, material, before, swept: before.iter().map(Places::new).collect(), cut, laid: OnceCell::new(), r }
    }

    /// `segs` are cut now.
    pub(crate) fn cut(&mut self, segs: &[Seg2]) {
        for s in segs {
            self.cut.push(*s);
        }
    }

    /// How much of the tool is in the stock along `segs`, only the stretches off the swept floor.
    pub(crate) fn along(&self, segs: &[Seg2]) -> Result<Vec<Stretch>, ToolpathError> {
        let at = |s: &Seg2, t: f64| -> Result<f64, ToolpathError> {
            let p = s.point_at(t);
            for region in &self.swept {
                if region.place(self.kernel, p)? != RegionPlace::Outside {
                    return Ok(0.0);
                }
            }
            let (walls, places) = self.laid.get_or_init(|| {
                let mut walls = SegGrid::new(2.0 * self.r);
                for s in sides(self.material).chain(sides(self.before)) {
                    walls.push(*s);
                }
                (walls, [self.material, self.before].map(|of| of.iter().map(Places::new).collect()))
            });
            engagement_in_grids(self.kernel, self.material, self.before, &[walls], &self.cut, [&places[0], &places[1]], p, self.r, s.derivative(t))
        };
        let mut out: Vec<Stretch> = Vec::new();
        let mut along = 0.0;
        for s in segs {
            let len = s.length();
            if len <= 1e-6 {
                continue;
            }
            let n = (len / sample_spacing(self.r)).ceil().max(1.0) as usize;
            let mut last = at(s, 0.0)?;
            for k in 1..=n {
                let here = at(s, k as f64 / n as f64)?;
                let worst = last.max(here);
                if worst > 0.0 {
                    out.push((along + len * (k - 1) as f64 / n as f64, along + len * k as f64 / n as f64, worst));
                }
                last = here;
            }
            along += len;
        }
        Ok(out)
    }
}

fn sides(regions: &[Region2]) -> impl Iterator<Item = &Seg2> {
    regions.iter().flat_map(|g| g.loops()).flat_map(|lp| lp.segs.iter())
}

/// A move between passes that took more than the load: where, the most and the mean of the tool in
/// the stock (radians), and how long (mm).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Over {
    pub at: Vec2,
    pub angle: f64,
    pub mean: f64,
    pub length: f64,
}

/// What the moves of one link may take of the stock.
#[derive(Clone, Copy)]
pub(crate) struct Bite<'a> {
    along: &'a dyn Fn(&[Seg2]) -> Result<Vec<Stretch>, ToolpathError>,
    r: f64,
    limit: f64,
    over: &'a RefCell<Vec<Over>>,
}

impl<'a> Bite<'a> {
    /// `along` is [`Standing::along`], `ae` the load asked for.
    pub(crate) fn new(along: &'a dyn Fn(&[Seg2]) -> Result<Vec<Stretch>, ToolpathError>, r: f64, ae: f64, over: &'a RefCell<Vec<Over>>) -> Bite<'a> {
        Bite { along, r, limit: side_cut_angle(ae, r), over }
    }

    /// Whether `way` is a step into its pass at most: no more than the tool's diameter of it in the
    /// stock.
    pub(crate) fn steps_in(&self, way: &[Seg2]) -> Result<bool, ToolpathError> {
        let sliver = side_cut_angle(SLIVER * self.r, self.r);
        Ok((self.along)(way)?.iter().filter(|s| s.2 > sliver).map(|s| s.1 - s.0).sum::<f64>() <= 2.0 * self.r)
    }

    /// The stretches of `way` that take more than the load, slowed as a pass's are
    /// ([`crate::adaptive::slow_stretches`]), and noted where they are longer than a step in.
    pub(crate) fn slowed(&self, way: &[Seg2]) -> Result<Vec<(f64, f64, f64)>, ToolpathError> {
        let mut out: Vec<(f64, f64, f64)> = Vec::new();
        let (mut sum, mut length, mut worst) = (0.0, 0.0, (0.0, 0.0));
        for (from, to, angle) in (self.along)(way)? {
            if angle <= self.limit + slow_tolerance(self.limit) {
                continue;
            }
            (sum, length) = (sum + angle * (to - from), length + to - from);
            if angle > worst.0 {
                worst = (angle, to);
            }
            let factor = slow_factor(self.limit, angle);
            match out.last_mut() {
                Some(last) if (last.1 - from).abs() <= 1e-6 && last.2 == factor => last.1 = to,
                _ => out.push((from, to, factor)),
            }
        }
        // Every pass starts with a step into the stock at its side, and going straight in the tool
        // bites wider than along it: slowed, and over within its own radius, that is no news.
        if let Some(at) = point_along(way, worst.1).filter(|_| length > self.r) {
            self.over.borrow_mut().push(Over { at, angle: worst.0, mean: sum / length, length });
        }
        Ok(out)
    }
}

fn point_along(way: &[Seg2], along: f64) -> Option<Vec2> {
    let mut left = along;
    for s in way {
        let len = s.length();
        if left <= len {
            return Some(s.point_at((left / len.max(1e-9)).clamp(0.0, 1.0)));
        }
        left -= len;
    }
    way.last().map(|s| s.end())
}
