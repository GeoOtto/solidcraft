//! How wide a contour's roughing passes cut, measured on the stock they find.
//!
//! The programmer picks the number of passes and how far apart they are, and the first one meets
//! whatever stands outside it: round a bar's end, a square corner can be many stepovers wide.
//! Each pass is measured square to the way the tool runs, from its cutting side across to its
//! back, on the stock before the toolpath less what the passes before it took.

use cad_values::{Region2, Seg2, Vec2};
use solidcraft_cam_model::{Finding, FindingKind};
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::prelude::*;

use crate::contour::MAX_PASSES;
use crate::engagement::{SegGrid, width_in_grids};
use crate::geom2::TOL;
use crate::place::Places;
use crate::{Stop, ToolpathError};

/// How many stepovers wide a pass is before it is said.
const HEAVY: f64 = 2.0;
/// The least (mm) a pass is over its stepover before it is said, beside what the stock's reader
/// may add of its own: a small stepover doubled is still a light cut.
const HEAVY_BY: f64 = 0.25;
/// Places measured along a pass, in tool radii.
const EVERY: f64 = 0.25;
/// How many times the place where a pass is widest is looked for closer, each half as far apart.
const CLOSER: usize = 4;

/// Said where a roughing pass cuts a lot wider than its stepover.
pub const HEAVY_PASS_NOTE: &str = "A roughing pass cuts up to {} wide here, against a stepover of {}. It is heavy for {} of its length";
/// The same with a single pass: its stepover was never picked, so it isn't named.
pub const HEAVY_ONLY_PASS_NOTE: &str = "A roughing pass cuts up to {} wide here. It is heavy for {} of its length";

/// The heaviest cut a contour's roughing passes make, and what counts as heavy.
pub(crate) struct Heavy {
    stepover: f64,
    passes: u32,
    slot: f64,
    most: f64,
    widest: Option<(Vec2, f64, f64, f64)>,
}

impl Heavy {
    /// For `passes` roughing passes `stepover` apart with a tool of `radius`; `skin` is how much
    /// wider than the stock its reader may show it.
    pub(crate) fn new(passes: u32, stepover: f64, radius: f64, skin: f64) -> Heavy {
        Heavy { stepover, passes, slot: 2.0 * radius - TOL, most: (HEAVY * stepover).max(stepover + HEAVY_BY) + skin.max(0.0), widest: None }
    }

    /// The one finding, at the widest place, or none.
    pub(crate) fn finding(&self) -> Option<Finding> {
        let (p, z, width, length) = self.widest?;
        // As many more as the stock it met is stepovers wide. In a slot nobody knows how much more there is.
        let more = ((width - self.stepover) / self.stepover - 1e-6).ceil();
        let needed = f64::from(self.passes) + more;
        if self.passes <= 1 {
            let more = if width < self.slot && needed <= f64::from(MAX_PASSES) { ". Give it more roughing passes" } else { "" };
            let kind = FindingKind::note(format!("{HEAVY_ONLY_PASS_NOTE}{more}"), &[width, length]);
            return Some(Finding { at: [p.x, p.y, z], kind });
        }
        let text = if width < self.slot && needed <= f64::from(MAX_PASSES) {
            format!("{HEAVY_PASS_NOTE}. {needed:.0} roughing passes would keep it to its stepover")
        } else {
            HEAVY_PASS_NOTE.to_string()
        };
        Some(Finding { at: [p.x, p.y, z], kind: FindingKind::note(text, &[width, self.stepover, length]) })
    }
}

/// The stock at one depth as the passes there cut it, one after the other.
pub(crate) struct Standing<'a, K> {
    kernel: &'a K,
    stock: &'a [Region2],
    places: [Vec<Places<'a>>; 2],
    walls: SegGrid,
    cut: SegGrid,
    radius: f64,
    z: f64,
}

impl<'a, K: Regions> Standing<'a, K> {
    pub(crate) fn new(kernel: &'a K, stock: &'a [Region2], radius: f64, z: f64) -> Standing<'a, K> {
        let mut walls = SegGrid::new(2.0 * radius);
        for s in stock.iter().flat_map(|r| r.loops()).flat_map(|lp| &lp.segs) {
            walls.push(*s);
        }
        let places = [stock.iter().map(Places::new).collect(), Vec::new()];
        Standing { kernel, stock, places, walls, cut: SegGrid::new(2.0 * radius), radius, z }
    }

    /// The width cut at `t` of `s`.
    fn width(&self, s: &Seg2, t: f64) -> Result<f64, ToolpathError> {
        let Some(along) = s.derivative(t).normalized() else { return Ok(0.0) };
        width_in_grids(self.kernel, self.stock, &self.walls, &self.cut, &self.places, s.point_at(t), self.radius, along.perp())
    }

    /// The tool cuts one pass now, stretch by stretch: measured, then taken off the stock.
    pub(crate) fn cut(&mut self, stretches: &[Vec<Seg2>], heavy: &mut Heavy, stop: Stop) -> Result<(), ToolpathError> {
        let segs: Vec<Seg2> = stretches.iter().flatten().copied().collect();
        let every = EVERY * self.radius;
        let mut widest: Option<(usize, f64, f64)> = None;
        let mut over = 0.0;
        // Measured in the middle of every stretch `every` long, however many segments draw it.
        let (mut along, mut next) = (0.0, 0.5 * every);
        for (i, s) in segs.iter().enumerate() {
            stop.check()?;
            let len = s.length();
            while next < along + len {
                let t = (next - along) / len;
                let width = self.width(s, t)?;
                if width > heavy.most {
                    over += every;
                }
                if widest.is_none_or(|(_, _, w)| width > w) {
                    widest = Some((i, t, width));
                }
                next += every;
            }
            along += len;
        }
        if let Some((i, mut t, mut width)) = widest.filter(|(_, _, w)| *w > heavy.most)
            && let Some(s) = segs.get(i)
            && s.length() > 0.0
        {
            let mut step = 0.5 * every / s.length();
            for _ in 0..CLOSER {
                for near in [t - step, t + step].map(|t| t.clamp(0.0, 1.0)) {
                    let w = self.width(s, near)?;
                    if w > width {
                        (t, width) = (near, w);
                    }
                }
                step *= 0.5;
            }
            let length = over.min(along);
            if heavy.widest.is_none_or(|(_, _, w, _)| width > w) {
                heavy.widest = Some((s.point_at(t), self.z, width, length));
            }
        }
        for s in segs {
            self.cut.push(s);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_values::Loop2;
    use solidcraft_kernel::backend::Solidcore;

    fn block(pts: &[(f64, f64)]) -> Region2 {
        Region2 { outer: Loop2::polygon(&pts.iter().map(|(x, y)| Vec2::new(*x, *y)).collect::<Vec<_>>()), holes: Vec::new() }
    }

    #[test]
    fn a_pass_is_as_wide_as_the_stock_the_ones_before_it_left() {
        // Along Y0, the tool above it: the stock's top at Y8 up to X50 and at Y3 from there on.
        let stock = [block(&[(-40.0, -20.0), (90.0, -20.0), (90.0, 3.0), (50.0, 3.0), (50.0, 8.0), (-40.0, 8.0)])];
        let pass = |y: f64| Seg2::Line { a: Vec2::new(0.0, y), b: Vec2::new(80.0, y) };
        let mut at = Standing::new(&Solidcore, &stock, 5.0, -1.0);
        for (t, width) in [(0.25, 8.0), (0.75, 3.0)] {
            assert!((at.width(&pass(5.0), t).unwrap() - width).abs() < 1e-9, "{t}");
        }
        // Two passes 1.5 apart: the first takes 6.5, for the 50 the tall stock runs, the second its 1.5.
        let mut heavy = Heavy::new(2, 1.5, 5.0, 0.0);
        at.cut(&[vec![pass(6.5)]], &mut heavy, Stop::NEVER).unwrap();
        let (p, z, width, length) = heavy.widest.unwrap();
        assert!((width - 6.5).abs() < 1e-9 && p.x <= 50.0 && z == -1.0, "{width} at {p:?}");
        assert!((length - 50.0).abs() < 1.3, "{length}");
        assert!((at.width(&pass(5.0), 0.25).unwrap() - 1.5).abs() < 1e-9);
        let mut light = Heavy::new(2, 1.5, 5.0, 0.0);
        at.cut(&[vec![pass(5.0)]], &mut light, Stop::NEVER).unwrap();
        assert!(light.finding().is_none());
    }

    #[test]
    fn an_inside_corner_is_no_heavier_than_its_stepover() {
        // Into a square inside corner and out of it: the metal of the wall ahead isn't width.
        let stock = [block(&[(0.0, 0.0), (60.0, 0.0), (60.0, 60.0), (0.0, 60.0)])];
        let l = |d: f64| {
            let (a, c, b) = (Vec2::new(d + 25.0, d), Vec2::new(d, d), Vec2::new(d, d + 25.0));
            [Seg2::Line { a, b: c }, Seg2::Line { a: c, b }]
        };
        let mut at = Standing::new(&Solidcore, &stock, 5.0, 0.0);
        let mut first = Heavy::new(4, 1.0, 5.0, 0.0);
        at.cut(&[l(8.0).to_vec()], &mut first, Stop::NEVER).unwrap();
        assert!((first.widest.unwrap().2 - 10.0).abs() < 1e-9, "a slot");
        for d in [7.0, 6.0, 5.0] {
            let mut heavy = Heavy::new(4, 1.0, 5.0, 0.0);
            at.cut(&[l(d).to_vec()], &mut heavy, Stop::NEVER).unwrap();
            assert!(heavy.finding().is_none(), "{d}: {:?}", heavy.widest);
        }
    }
}
