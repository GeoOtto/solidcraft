//! How much stock stands beside a contour's edges before anything is cut, and how many roughing
//! passes take it.
//!
//! The form fills its number of roughing passes from this. It is measured square to the edges, on
//! the plain shape of the raw stock, so it is only worth asking for a contour that nothing cuts
//! beside first.

use cad_values::{Loop2, Seg2, Vec2};
use solidcraft_cam_model::Stock;
use solidcraft_math::prelude::*;

use crate::contour::MAX_PASSES;
use crate::face::{Rect, WorkPlane, stock_extent};

/// Places measured along each segment of an edge.
const PLACES: u32 = 16;

/// The raw stock seen from above.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StockShape {
    Box(Rect),
    Round { center: Vec2, radius: f64 },
}

impl StockShape {
    /// The shape of `stock` in the toolpath's frame: the WCS, or `plane` for a 3+2 toolpath, where a
    /// bar counts as the box round it. `None`: stock given as a body or carried from a setup.
    pub fn of(stock: &Stock, plane: Option<&WorkPlane>) -> Option<StockShape> {
        match (stock, plane) {
            (Stock::Body { .. } | Stock::FromSetup { .. }, _) => None,
            (Stock::Cylinder { center, radius, .. } | Stock::Tube { center, outer_radius: radius, .. }, None) => {
                Some(StockShape::Round { center: Vec2::new(center[0], center[1]), radius: *radius })
            }
            _ => {
                let (lo, hi) = stock_extent(stock, plane).ok()?;
                Some(StockShape::Box(([lo[0], lo[1]], [hi[0], hi[1]])))
            }
        }
    }

    /// How far it is from `p` along the unit direction `d` to where the stock ends: 0 for a `p`
    /// outside the stock.
    fn ahead(&self, p: Vec2, d: Vec2) -> f64 {
        let far = match *self {
            StockShape::Box((lo, hi)) => {
                let out = [(p.x, d.x, lo[0], hi[0]), (p.y, d.y, lo[1], hi[1])].map(|(at, way, lo, hi)| {
                    if at < lo || at > hi {
                        0.0
                    } else if way.abs() < 1e-12 {
                        f64::INFINITY
                    } else {
                        ((if way > 0.0 { hi } else { lo }) - at) / way
                    }
                });
                out[0].min(out[1])
            }
            StockShape::Round { center, radius } => {
                let c = p - center;
                let (along, inside) = (c.dot(d), radius * radius - c.dot(c));
                if inside <= 0.0 { 0.0 } else { (along * along + inside).sqrt() - along }
            }
        };
        if far.is_finite() { far.max(0.0) } else { 0.0 }
    }

    /// The most stock beside `edges` (mm), square to them on their right side: the tool's, for
    /// edges with the part on their left.
    pub fn beside(&self, edges: &[Seg2]) -> f64 {
        let places = |s: &Seg2| {
            (0..=PLACES)
                .filter_map(|k| {
                    let t = f64::from(k) / f64::from(PLACES);
                    let out = -s.derivative(t).normalized()?.perp();
                    Some(self.ahead(s.point_at(t), out))
                })
                .fold(0.0, f64::max)
        };
        edges.iter().map(places).fold(0.0, f64::max)
    }

    /// The most stock round the outside of `outline` (mm).
    pub fn round(&self, outline: &Loop2) -> f64 {
        if outline.is_ccw() { self.beside(&outline.segs) } else { self.beside(&outline.reversed().segs) }
    }
}

/// How many roughing passes `stepover` apart take `beside` mm of stock down to the `left` mm that
/// the finishing passes and the stock to leave have. `None` where a contour isn't what clears it:
/// more than [`MAX_PASSES`], or stock wider than two tools of `radius`.
pub fn rough_passes(beside: f64, left: f64, stepover: f64, radius: f64) -> Option<u32> {
    if !(stepover.is_finite() && stepover > 0.0 && beside.is_finite() && left.is_finite()) || beside > 4.0 * radius {
        return None;
    }
    // A hair of rounding is no pass of its own.
    let passes = ((beside - left) / stepover - 1e-6).ceil().max(1.0);
    (passes <= f64::from(MAX_PASSES)).then_some(passes as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rectangle(lo: (f64, f64), hi: (f64, f64)) -> Loop2 {
        Loop2::polygon(&[Vec2::new(lo.0, lo.1), Vec2::new(hi.0, lo.1), Vec2::new(hi.0, hi.1), Vec2::new(lo.0, hi.1)])
    }

    #[test]
    fn the_stock_beside_an_outline_gives_its_roughing_passes() {
        let part = rectangle((0.0, 0.0), (80.0, 50.0));
        let stock = StockShape::Box(([-3.0, -2.0], [87.0, 52.0]));
        assert!((stock.round(&part) - 7.0).abs() < 1e-9, "the widest side");
        assert!((stock.round(&part.reversed()) - 7.0).abs() < 1e-9, "whichever way it runs");
        // Of its edges alone: the bottom one, its part on the left.
        assert!((stock.beside(&part.segs[..1]) - 2.0).abs() < 1e-9);
        for (left, stepover, passes) in [(0.0, 7.0, 1), (0.0, 3.5, 2), (0.0, 3.0, 3), (0.5, 3.0, 3), (1.0, 3.0, 2), (9.0, 3.0, 1)] {
            assert_eq!(rough_passes(7.0, left, stepover, 6.0), Some(passes), "{left} {stepover}");
        }
        // Not a contour's work, or no stepover to go by.
        for (stepover, radius) in [(3.0, 1.5), (0.1, 6.0), (0.0, 6.0), (f64::NAN, 6.0)] {
            assert_eq!(rough_passes(7.0, 0.0, stepover, radius), None, "{stepover} {radius}");
        }
    }

    #[test]
    fn a_bar_is_measured_to_its_round() {
        let stock = StockShape::Round { center: Vec2::new(10.0, 0.0), radius: 40.0 };
        let square = rectangle((-10.0, -20.0), (30.0, 20.0));
        // From the middle of a side.
        assert!((stock.round(&square) - 20.0).abs() < 1e-9);
        assert_eq!(stock.beside(&[Seg2::Line { a: Vec2::new(60.0, 0.0), b: Vec2::new(60.0, 5.0) }]), 0.0, "off the stock");
    }
}
