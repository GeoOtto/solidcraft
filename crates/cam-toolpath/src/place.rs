//! Where a point lies against a region, asked thousands of times of the same region.
//!
//! [`Regions::region_place`] reads the whole region at each asking. Measuring a front's load asks
//! some places round the tool at every step along it, and what is left of a stepped stock is a
//! region of thousands of sides: a 40 in bar's rest roughing took minutes on that alone. Here the
//! sides are laid out once in bands of height, so a place asks only the sides level with it.

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::ToolpathError;
use crate::geom2::{angle_on_arc, seg_meets_seg};

/// A place this near (mm) a side is not sure here: the kernel is asked. Its own margin is some
/// thousands of times less.
const NEAR: f64 = 1e-8;

/// A place level with a side's end or an arc's top this closely (mm) is not sure here either: a
/// loop's corners may stand up to [`crate::offset::BOOLEAN_TOLERANCE`] apart, and a line through
/// such a gap crosses neither side.
const LEVEL: f64 = 2e-6;

/// Most bands a region's height is cut into.
const MAX_BANDS: usize = 4096;

/// Where `p` lies against `region`: as [`Regions::region_place`] says, which reads the region
/// into the kernel's own shapes at each asking. The places a region is asked about once or twice;
/// for many, [`Places`].
///
/// # Errors
/// The kernel, asked where this is not sure, refused.
pub(crate) fn place_of<K: Regions>(kernel: &K, region: &Region2, p: Vec2) -> Result<RegionPlace, ToolpathError> {
    let odd = |l: &Loop2| l.segs.iter().try_fold(0, |n, s| Some(n + crossings(s, p)?)).map(|n| n % 2 == 1);
    let surely = || {
        if !(p.x.is_finite() && p.y.is_finite()) || region.outer.segs.is_empty() {
            return None;
        }
        // Every loop is asked, so a place on any side is the kernel's to tell.
        let outer = odd(&region.outer)?;
        let mut hole = false;
        for h in &region.holes {
            hole |= odd(h)?;
        }
        Some(if outer && !hole { RegionPlace::Inside } else { RegionPlace::Outside })
    };
    match surely() {
        Some(place) => Ok(place),
        None => kernel.region_place(region, p).map_err(ToolpathError::kernel),
    }
}

/// How many times a line to the right from `p` crosses `s`. `None` where `p` is near `s`, where
/// that line runs through an end of `s` or touches it, and for a side that is no line or arc.
fn crossings(s: &Seg2, p: Vec2) -> Option<usize> {
    match *s {
        Seg2::Line { a, b } => {
            if p.y > a.y.max(b.y) + LEVEL || p.y < a.y.min(b.y) - LEVEL || p.x > a.x.max(b.x) + NEAR {
                return Some(0);
            }
            if p.x >= a.x.min(b.x) - NEAR && s.distance_to(p) <= NEAR {
                return None;
            }
            let (y0, y1) = (a.y - p.y, b.y - p.y);
            if y0.abs() <= LEVEL || y1.abs() <= LEVEL {
                return None;
            }
            Some(usize::from((y0 > 0.0) != (y1 > 0.0) && a.x + (b.x - a.x) * (y0 / (y0 - y1)) > p.x))
        }
        Seg2::Arc { center, radius, start, sweep } => {
            let up = p.y - center.y;
            if up.abs() > radius + LEVEL || p.x > center.x + radius + NEAR {
                return Some(0);
            }
            if (up.abs() - radius).abs() <= LEVEL
                || (s.start().y - p.y).abs() <= LEVEL
                || (s.end().y - p.y).abs() <= LEVEL
                || (((p - center).len() - radius).abs() <= NEAR && s.distance_to(p) <= NEAR)
            {
                return None;
            }
            if up.abs() > radius {
                return Some(0);
            }
            let half = (radius * radius - up * up).sqrt();
            Some([-half, half].into_iter().filter(|x| center.x + x > p.x && angle_on_arc(Vec2::new(*x, up).angle(), start, sweep)).count())
        }
        _ => None,
    }
}

/// A region of lines and arcs, its sides laid out in bands of height.
pub(crate) struct Places<'a> {
    region: &'a Region2,
    /// Each side with its bounds and the loop it is of (0 the outer one).
    sides: Vec<(Seg2, solidcraft_math::Aabb2, usize)>,
    low: f64,
    band: f64,
    bands: Vec<Vec<u32>>,
}

impl<'a> Places<'a> {
    /// `region` as it stands: its sides are finite lines and arcs ([`crate::geom2::check_regions`]).
    pub(crate) fn new(region: &'a Region2) -> Places<'a> {
        let sides: Vec<(Seg2, solidcraft_math::Aabb2, usize)> =
            region.loops().enumerate().flat_map(|(k, l)| l.segs.iter().map(move |s| (*s, s.bounds(), k))).collect();
        let low = sides.iter().map(|(_, b, _)| b.min.y).fold(f64::INFINITY, f64::min) - LEVEL;
        let high = sides.iter().map(|(_, b, _)| b.max.y).fold(f64::NEG_INFINITY, f64::max) + LEVEL;
        let n = sides.len().clamp(1, MAX_BANDS);
        let band = (high - low) / n as f64;
        let mut bands = Vec::new();
        if band.is_finite() && band > 0.0 && u32::try_from(sides.len()).is_ok() {
            bands.resize(n, Vec::new());
            let at = |y: f64| (((y - low) / band).max(0.0) as usize).min(n - 1);
            for (i, (_, b, _)) in sides.iter().enumerate() {
                for held in &mut bands[at(b.min.y - LEVEL)..=at(b.max.y + LEVEL)] {
                    held.push(i as u32);
                }
            }
        }
        Places { region, sides, low, band, bands }
    }

    /// Where `s` meets the region's sides, added to `points`: as [`crate::geom2::seg_meets_seg`]
    /// tells each of them, but only the sides by `s` are asked.
    pub(crate) fn meets(&self, s: &Seg2, points: &mut Vec<Vec2>) {
        let b = s.bounds();
        let off = 2.0 * crate::offset::BOOLEAN_TOLERANCE;
        let by =
            |o: &solidcraft_math::Aabb2| o.min.x <= b.max.x + off && o.max.x >= b.min.x - off && o.min.y <= b.max.y + off && o.max.y >= b.min.y - off;
        let (from, to) = ((b.min.y - off - self.low) / self.band, (b.max.y + off - self.low) / self.band);
        if self.bands.is_empty() || !(from.is_finite() && to.is_finite()) {
            points.extend(self.sides.iter().filter(|(_, o, _)| by(o)).flat_map(|(k, _, _)| seg_meets_seg(s, k)));
            return;
        }
        let last = self.bands.len() - 1;
        if to < 0.0 || from > last as f64 + 1.0 {
            return;
        }
        // A side in several bands is met once more in each: the same places again.
        for held in &self.bands[(from.max(0.0) as usize).min(last)..=(to as usize).min(last)] {
            for (k, o, _) in held.iter().filter_map(|&i| self.sides.get(i as usize)) {
                if by(o) {
                    points.extend(seg_meets_seg(s, k));
                }
            }
        }
    }

    /// Where `p` lies: as [`Regions::region_place`] says.
    ///
    /// # Errors
    /// The kernel, asked where this is not sure, refused.
    pub(crate) fn place<K: Regions>(&self, kernel: &K, p: Vec2) -> Result<RegionPlace, ToolpathError> {
        match self.surely(p) {
            Some(place) => Ok(place),
            None => kernel.region_place(self.region, p).map_err(ToolpathError::kernel),
        }
    }

    /// Whether `p` is on a side of the region, as [`Regions::region_place`] tells a boundary: the
    /// kernel is shown only the sides near `p`, each closed by two lines far from it.
    ///
    /// # Errors
    /// The kernel refused.
    pub(crate) fn on_side<K: Regions>(&self, kernel: &K, p: Vec2) -> Result<bool, ToolpathError> {
        let k = (p.y - self.low) / self.band;
        if !k.is_finite() || self.bands.is_empty() {
            return Ok(kernel.region_place(self.region, p).map_err(ToolpathError::kernel)? == RegionPlace::Boundary);
        }
        if k < 0.0 || k >= self.bands.len() as f64 {
            return Ok(false);
        }
        for &i in self.bands.get(k as usize).map_or(&[][..], Vec::as_slice) {
            let Some((s, b, _)) = self.sides.get(i as usize) else { continue };
            let clear = p.x > b.max.x + NEAR || p.x < b.min.x - NEAR || p.y < b.min.y - NEAR || p.y > b.max.y + NEAR;
            if clear || s.distance_to(p) > NEAR {
                continue;
            }
            // Past the side's own box, off to the side it does not run towards.
            let (w, h) = (b.max.x - b.min.x, b.max.y - b.min.y);
            let apex = if w > h { Vec2::new(p.x, b.max.y + w + 1.0) } else { Vec2::new(b.max.x + h + 1.0, p.y + 0.3 * h + 0.1) };
            let (from, to) = (s.start(), s.end());
            let segs = if from.dist(to) <= NEAR { vec![*s] } else { vec![*s, Seg2::Line { a: to, b: apex }, Seg2::Line { a: apex, b: from }] };
            let alone = Region2 { outer: Loop2 { segs }, holes: Vec::new() };
            if kernel.region_place(&alone, p).map_err(ToolpathError::kernel)? == RegionPlace::Boundary {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// How many times the region's loops wind round `p`: as [`crate::grow::winding`] says, its
    /// loops together (each hole the other way round from the outer loop).
    pub(crate) fn around(&self, p: Vec2) -> i64 {
        match self.surely(p) {
            Some(RegionPlace::Inside) => {
                if self.region.outer.signed_area() < 0.0 {
                    -1
                } else {
                    1
                }
            }
            Some(_) => 0,
            None => self.region.loops().map(|l| crate::grow::winding(l, p)).sum(),
        }
    }

    /// By the sides a line to the right of `p` crosses: an odd count of a loop's is inside it.
    /// `None` near a side, or where that line runs through a side's end or touches an arc.
    fn surely(&self, p: Vec2) -> Option<RegionPlace> {
        if !(p.x.is_finite() && p.y.is_finite()) || self.bands.is_empty() {
            return None;
        }
        let k = (p.y - self.low) / self.band;
        if k < 0.0 || k >= self.bands.len() as f64 {
            // Above or below every side by more than the bands' own margin.
            return (p.y < self.low || p.y > self.low + self.band * self.bands.len() as f64).then_some(RegionPlace::Outside);
        }
        let mut crossed: Vec<usize> = Vec::new();
        for &i in self.bands.get(k as usize)? {
            let (s, b, of) = self.sides.get(i as usize)?;
            if p.x > b.max.x + NEAR || p.y < b.min.y - LEVEL || p.y > b.max.y + LEVEL {
                continue;
            }
            crossed.extend(std::iter::repeat_n(*of, crossings(s, p)?));
        }
        crossed.sort_unstable();
        let (mut outer, mut hole) = (false, false);
        for run in crossed.chunk_by(|a, b| a == b) {
            if run.len() % 2 == 1 {
                if run[0] == 0 { outer = true } else { hole = true }
            }
        }
        Some(if outer && !hole { RegionPlace::Inside } else { RegionPlace::Outside })
    }
}

#[cfg(test)]
mod tests {
    use solidcraft_kernel::backend::Solidcore;
    use solidcraft_kernel_api::regions::Regions;

    use super::*;

    /// Every place on a grid over a plate with a stepped edge, a round hole and a square one, on
    /// their sides and level with their corners too, is told as the kernel tells it.
    #[test]
    fn a_place_is_told_as_the_kernel_tells_it() {
        let v = Vec2::new;
        let mut edge = vec![v(0.0, 0.0), v(30.0, 0.0)];
        for i in 0..10 {
            let y = 2.0 * f64::from(i);
            edge.extend([v(30.0 - f64::from(i % 3), y), v(30.0 - f64::from(i % 3), y + 2.0)]);
        }
        edge.push(v(0.0, 20.0));
        edge.dedup_by(|a, b| a.dist(*b) < 1e-9);
        let square = Loop2::polygon(&[v(18.0, 5.0), v(18.0, 9.0), v(24.0, 9.0), v(24.0, 5.0)]);
        let region = Region2 { outer: Loop2::polygon(&edge), holes: vec![Loop2::circle(v(8.0, 10.0), 4.0).reversed(), square] };
        let places = Places::new(&region);
        let (mut told, mut seen) = (0, std::collections::BTreeMap::new());
        for i in -4..=132 {
            for j in -4..=88 {
                for off in [0.0, 0.0371] {
                    let p = v(0.25 * f64::from(i) + off, 0.25 * f64::from(j) + off);
                    let want = Solidcore.region_place(&region, p).expect("place");
                    assert_eq!(places.place(&Solidcore, p).expect("place"), want, "{p:?}");
                    assert_eq!(place_of(&Solidcore, &region, p).expect("place"), want, "{p:?}");
                    assert_eq!(places.on_side(&Solidcore, p).expect("side"), want == RegionPlace::Boundary, "{p:?}");
                    if want != RegionPlace::Boundary {
                        assert_eq!(places.around(p), i64::from(want == RegionPlace::Inside), "{p:?}");
                    }
                    told += usize::from(places.surely(p).is_some());
                    *seen.entry(format!("{want:?}")).or_insert(0) += 1;
                }
            }
        }
        assert!(seen.len() == 3 && told > 12_741, "{told} told here of {seen:?}");
    }

    /// A line or arc anywhere over the plate meets it where asking every side says, the ones along
    /// a side and past its corners too.
    #[test]
    fn a_line_meets_a_region_where_every_side_says() {
        let v = Vec2::new;
        let mut edge = vec![v(0.0, 0.0), v(30.0, 0.0)];
        edge.extend((1..40).map(|i| v(30.0 - 2.0 * (0.7 * f64::from(i)).sin().abs(), 0.5 * f64::from(i))));
        edge.push(v(0.0, 20.0));
        let region = Region2 { outer: Loop2::polygon(&edge), holes: vec![Loop2::circle(v(8.0, 10.0), 4.0).reversed()] };
        let places = Places::new(&region);
        let sorted = |mut of: Vec<Vec2>| {
            of.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
            of.dedup();
            of
        };
        let mut met = 0;
        for i in -2..=33 {
            for j in -3..=23 {
                let a = v(f64::from(i), f64::from(j));
                for s in [
                    Seg2::Line { a, b: a + v(5.0, 0.0) },
                    Seg2::Line { a, b: a + v(0.0, 7.0) },
                    Seg2::Line { a, b: a + v(-30.0, 11.0) },
                    Seg2::Arc { center: a, radius: 3.5, start: 0.4, sweep: 4.0 },
                ] {
                    let mut had = Vec::new();
                    places.meets(&s, &mut had);
                    let want: Vec<Vec2> = region.loops().flat_map(|l| &l.segs).flat_map(|k| seg_meets_seg(&s, k)).collect();
                    met += want.len();
                    assert_eq!(sorted(had), sorted(want), "{s:?}");
                }
            }
        }
        assert!(met > 1_000, "{met}");
    }
}
