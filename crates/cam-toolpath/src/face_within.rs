//! Facing inside a picked outline: the rows of [`crate::face`], each cut only from where the cutter
//! first touches the outline to where it last does, and over an opening in it at rapid. Where the
//! stock before the operation is known, an opening is wherever that holds nothing.

use cad_values::{Loop2, Region2, Vec2};
use solidcraft_cam_model::{FaceEnds, Finding, FindingKind, Move, MoveKind, Passes, Tool};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::Seg2Geom;

use crate::build::Path;
use crate::fixtures::{OwnSection, PART_TOUCH, widest};
use crate::grow::seg_gap;
use crate::open_chain::stands_in;
use crate::remaining::Remaining;
use crate::{Cutter, Feeds, Stop, ToolpathError};

/// How finely the stock before a face is read (mm).
const STOCK_TOL: f64 = 0.25;
/// How far a chord may leave a curve of the outline (mm): the rows run well past it.
const CHORD: f64 = 0.02;

/// Said where a pass comes down over stock beside the picked outline.
pub(crate) const DOWN_BESIDE: &str = "Stock stands beside the picked outline here, so the tool comes down on it. A face mill can't do that: pick a wider outline, or cut that stock away first";

/// Said in red where a pass running on past the picked outline cuts into the part beside it.
pub(crate) const INTO_WALL: &str =
    "stands higher than the picked face here, and the passes run past the outline into it. Use 2D Pocket or 2D Adaptive for a floor beside a wall";

/// Said in red where a contour round picked faces goes down into the part beside them.
pub(crate) const INTO_BELOW: &str =
    "reaches out past the picked faces here, over the Bottom, and the passes cut into it. Set Bottom to where the walls under those faces end";

/// The same for a contour along picked edges.
pub(crate) const INTO_BELOW_EDGES: &str =
    "reaches out past the picked edges here, over the Bottom, and the passes cut into it. Set Bottom to where the wall under those edges ends";

/// Where `moves` cut deepest into `walls`, what of the picked bodies stands over the cut, and `said` of it.
/// `asked`: how far into them (mm) is asked for, as stock to leave under zero.
pub(crate) fn into_walls(
    moves: &[Move],
    walls: &[OwnSection],
    (said, asked): (&str, f64),
    tool: &Tool,
    stop: Stop,
) -> Result<Option<Finding>, ToolpathError> {
    let mut deepest: Option<(f64, Finding)> = None;
    for s in walls {
        stop.check()?;
        let sides: Vec<_> = s.regions.iter().flat_map(|r| r.loops().flat_map(|l| &l.segs)).map(|g| (g, g.bounds())).collect();
        for w in moves.windows(2) {
            let [from, to] = w else { continue };
            let z = from.to[2].min(to.to[2]);
            if to.kind == MoveKind::Rapid || s.top <= z + PART_TOUCH {
                continue;
            }
            let Some(reach) = widest(tool, (s.bottom - z).max(0.0), s.top - z) else { continue };
            let Some(cut) = crate::uncut::from_above(from.to, to) else { continue };
            let over = cut.bounds();
            let apart = |b: &solidcraft_math::Aabb2| {
                b.min.x > over.max.x + reach || b.max.x < over.min.x - reach || b.min.y > over.max.y + reach || b.max.y < over.min.y - reach
            };
            let near = sides.iter().filter(|(_, b)| !apart(b)).map(|(g, _)| (seg_gap(&cut, g), *g)).min_by(|a, b| a.0.total_cmp(&b.0));
            let mid = cut.mid();
            let (into, at) = match near {
                _ if s.regions.iter().any(|r| stands_in(r, mid)) => (reach, mid),
                Some((gap, g)) => (reach - gap, g.point_at(g.closest_param(mid))),
                None => continue,
            };
            if into > PART_TOUCH + asked && deepest.as_ref().is_none_or(|(had, _)| into > *had) {
                let kind = FindingKind::PartNotKept { body: s.name.clone(), why: format!("{} {said}", s.name) };
                deepest = Some((into, Finding { at: [at.x, at.y, z], kind }));
            }
        }
    }
    Ok(deepest.map(|(_, said)| said))
}

/// Straight sides, however they join.
#[derive(Clone, Debug, Default)]
struct Sides(Vec<[Vec2; 2]>);

impl Sides {
    fn of(regions: &[Region2]) -> Sides {
        let mut out = Vec::new();
        let mut add = |l: &Loop2| {
            for s in &l.segs {
                let n = match s {
                    cad_values::Seg2::Line { .. } => 1,
                    // The middle of a chord over an angle `a` leaves the arc by r·a²/8.
                    cad_values::Seg2::Arc { radius, sweep, .. } => {
                        let most = (8.0 * CHORD / radius.max(CHORD)).sqrt().min(1.0);
                        ((sweep.abs() / most).ceil() as usize).clamp(1, 1000)
                    }
                    _ => 32,
                };
                let at = |i: usize| {
                    if i == 0 {
                        s.start()
                    } else if i == n {
                        s.end()
                    } else {
                        s.point_at(i as f64 / n as f64)
                    }
                };
                out.extend((0..n).map(|i| [at(i), at(i + 1)]));
            }
        };
        for r in regions {
            add(&r.outer);
            r.holes.iter().for_each(&mut add);
        }
        Sides(out)
    }

    /// Where the line at `y` runs inside, as X from and to.
    fn across(&self, y: f64) -> Vec<(f64, f64)> {
        let mut xs: Vec<f64> =
            self.0.iter().filter(|[a, b]| (a.y <= y) != (b.y <= y)).map(|[a, b]| a.x + (b.x - a.x) * (y - a.y) / (b.y - a.y)).collect();
        xs.sort_by(f64::total_cmp);
        xs.chunks_exact(2).filter_map(|w| if let [a, b] = w { Some((*a, *b)) } else { None }).collect()
    }

    /// The X the area takes up between `y0` and `y1`, from left to right and apart.
    fn between(&self, y0: f64, y1: f64) -> Vec<(f64, f64)> {
        // What bounds any piece of the area in the band is a side of it, or the band's own edge.
        let mut runs: Vec<(f64, f64)> = [y0, y1].into_iter().flat_map(|y| self.across(y)).collect();
        for [a, b] in &self.0 {
            let (lo, hi) = if a.y <= b.y { (a, b) } else { (b, a) };
            if hi.y < y0 || lo.y > y1 {
                continue;
            }
            let x = |y: f64| if hi.y - lo.y > 0.0 { lo.x + (hi.x - lo.x) * ((y - lo.y) / (hi.y - lo.y)).clamp(0.0, 1.0) } else { lo.x };
            let (p, q) = if hi.y - lo.y > 0.0 { (x(y0), x(y1)) } else { (lo.x, hi.x) };
            runs.push((p.min(q), p.max(q)));
        }
        runs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut out: Vec<(f64, f64)> = Vec::new();
        for (a, b) in runs {
            match out.last_mut() {
                Some(last) if a <= last.1 + crate::geom2::TOL => last.1 = last.1.max(b),
                _ => out.push((a, b)),
            }
        }
        out
    }

    /// Whether a disc of `radius` about `p` touches the area.
    fn touches(&self, p: Vec2, radius: f64) -> bool {
        let near = |[a, b]: &[Vec2; 2]| {
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let l = dx * dx + dy * dy;
            let t = if l > 0.0 { (((p.x - a.x) * dx + (p.y - a.y) * dy) / l).clamp(0.0, 1.0) } else { 0.0 };
            let (ex, ey) = (a.x + t * dx - p.x, a.y + t * dy - p.y);
            ex * ex + ey * ey < radius * radius
        };
        self.0.iter().any(near) || self.across(p.y).iter().any(|(a, b)| *a <= p.x && p.x <= *b)
    }

    fn turned(&self) -> Sides {
        Sides(self.0.iter().map(|s| s.map(crate::turned::quarter)).collect())
    }
}

/// One depth: what there is to cut inside the outline, and the stock standing anywhere.
#[derive(Clone, Debug)]
struct Depth {
    z: f64,
    cut: Sides,
    /// `None`: not known.
    stands: Option<Sides>,
}

/// What the rows of a face are held to.
#[derive(Clone, Debug)]
pub(crate) struct Within {
    depths: Vec<Depth>,
    /// How far the stock may read past where it really ends.
    skin: f64,
}

/// One pass along a row: its row, its ends in X past the outline, and whether it is cut.
struct Pass {
    row: usize,
    a: f64,
    b: f64,
    done: bool,
}

impl Within {
    /// `outline` at the depths `levels`, over the stock `remaining` where it is known. `beside`: how
    /// wide a strip of stock standing round the outline is faced with it (mm), as roughing leaves
    /// round a boss; stock that goes on farther is stopped at the outline.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new<K: Regions>(
        kernel: &K,
        outline: &[Region2],
        levels: &[f64],
        top: f64,
        remaining: Option<&dyn Remaining>,
        beside: Option<f64>,
        stop: Stop,
    ) -> Result<Within, ToolpathError> {
        // An opening in the outline is stock like any other until the stock says it is air.
        let mut whole: Vec<Region2> = Vec::new();
        for r in outline {
            let one = [Region2 { outer: r.outer.clone(), holes: Vec::new() }];
            // Picks beside or over one another are one area.
            whole = if whole.is_empty() {
                one.to_vec()
            } else {
                kernel.region_boolean(&whole, &one, BoolOp::Union, crate::offset::BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?
            };
        }
        let Some(rem) = remaining else {
            let cut = Sides::of(&whole);
            return Ok(Within { depths: levels.iter().map(|&z| Depth { z, cut: cut.clone(), stands: None }).collect(), skin: 0.0 });
        };
        let reach = match beside {
            Some(d) => crate::offset::grown_about(kernel, &whole, d).ok(),
            None => None,
        };
        let mut above = rem.top().map_or(top, |t| t.max(top));
        let mut depths = Vec::new();
        for &z in levels {
            stop.check()?;
            let low = (z + rem.floor_skin() + crate::geom2::TOL).min(above);
            let section = crate::remaining::section_of(rem, low, above.max(low), STOCK_TOL)?;
            let inside = |stock: &[Region2]| {
                if stock.is_empty() {
                    return Ok(Vec::new());
                }
                kernel.region_boolean(&whole, stock, BoolOp::Intersect, crate::offset::BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)
            };
            let (mut faced, mut stopped) = (Vec::new(), Vec::new());
            for piece in &section {
                stop.check()?;
                let one = std::slice::from_ref(piece);
                // One that can't be told is stopped at the outline.
                let ends_beside = reach.as_ref().is_some_and(|reach| {
                    kernel.region_boolean(one, reach, BoolOp::Cut, crate::offset::BOOLEAN_TOLERANCE).is_ok_and(|past| past.is_empty())
                        && inside(one).is_ok_and(|over| !over.is_empty())
                });
                if ends_beside { faced.push(piece.clone()) } else { stopped.push(piece.clone()) }
            }
            let cut = match inside(&stopped) {
                // The pieces of the stock are apart, so none is in twice.
                Ok(cut) => faced.into_iter().chain(cut).collect(),
                Err(_) if !faced.is_empty() => inside(&section)?,
                Err(e) => return Err(e),
            };
            depths.push(Depth { z, cut: Sides::of(&cut), stands: Some(Sides::of(&section)) });
            above = z;
        }
        Ok(Within { depths, skin: rem.wall_skin() + rem.section_spread(STOCK_TOL) })
    }

    /// The rectangle round everything there is to cut, at any depth.
    pub(crate) fn bounds(&self) -> Option<crate::face::Rect> {
        let mut b = solidcraft_math::Aabb2::EMPTY;
        self.depths.iter().flat_map(|d| &d.cut.0).flatten().for_each(|p| b.add(*p));
        (!b.is_empty()).then_some(([b.min.x, b.min.y], [b.max.x, b.max.y]))
    }

    /// Whether there is anything to cut at any depth.
    pub(crate) fn is_empty(&self) -> bool {
        self.depths.iter().all(|d| d.cut.0.is_empty())
    }

    /// The same, turned as [`crate::turned`] turns a face's work.
    pub(crate) fn turned(&self) -> Within {
        let depths = self.depths.iter().map(|d| Depth { z: d.z, cut: d.cut.turned(), stands: d.stands.as_ref().map(Sides::turned) }).collect();
        Within { depths, skin: self.skin }
    }

    /// The moves over `rows` (their Y, lowest first) at the depths `levels`, and where one has to
    /// come down on stock.
    pub(crate) fn cut(
        &self,
        rows: &[f64],
        levels: &[f64],
        cutter: Cutter,
        passes: &Passes,
        ends: FaceEnds,
        feeds: &Feeds,
        stop: Stop,
    ) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
        let mut path = Path::new(*feeds);
        let mut found = None;
        let depths: Vec<&Depth> = self.depths.iter().filter(|d| levels.iter().any(|z| (z - d.z).abs() < crate::geom2::TOL)).collect();
        for (i, depth) in depths.iter().enumerate() {
            path.section(&format!("depth {}", i + 1), i + 1 == depths.len());
            // Every other depth goes back over the rows from where the last one ended.
            self.level(&mut path, depth, rows, i % 2 == 1, cutter, passes, ends, &mut found, stop)?;
        }
        Ok((path.finish(passes.clearance_height), found.into_iter().collect()))
    }

    /// The passes along the row at `y`: a gap too short to be worth going over, or with stock
    /// where the tool would come down in it, is cut across.
    fn along(&self, depth: &Depth, y: f64, cutter: Cutter, ends: FaceEnds) -> Vec<(f64, f64)> {
        let mut out: Vec<(f64, f64)> = Vec::new();
        for (a, b) in depth.cut.between(y - cutter.radius, y + cutter.radius) {
            let (a, b) = (a - ends.extension, b + ends.extension);
            match out.last_mut() {
                Some(last)
                    if a - last.1 < 2.0 * (cutter.radius + ends.arc_radius)
                        || !self.open(depth, last.1, 1.0, y, cutter, ends)
                        || !self.open(depth, a, -1.0, y, cutter, ends) =>
                {
                    last.1 = b;
                }
                _ => out.push((a, b)),
            }
        }
        out
    }

    /// Whether nothing stands where the tool comes down or goes up at the end `x` of a row,
    /// `out` of it. Not known: said to be so.
    fn open(&self, depth: &Depth, x: f64, out: f64, y: f64, cutter: Cutter, ends: FaceEnds) -> bool {
        let r = (cutter.radius - self.skin - crate::geom2::TOL).max(0.0);
        let free = |stands: &Sides| [0.0, 0.5, 1.0].iter().all(|k| !stands.touches(Vec2::new(x + out * k * ends.arc_radius, y), r));
        depth.stands.as_ref().is_none_or(free)
    }

    #[allow(clippy::too_many_arguments)]
    fn level(
        &self,
        path: &mut Path,
        depth: &Depth,
        rows: &[f64],
        back: bool,
        cutter: Cutter,
        passes: &Passes,
        ends: FaceEnds,
        found: &mut Option<Finding>,
        stop: Stop,
    ) -> Result<(), ToolpathError> {
        let feeds = path.feeds();
        let z = depth.z;
        let radius = ends.arc_radius.min(passes.retract_height - z).max(0.0);
        let radius = if radius >= crate::MIN_ARC_CHORD { radius } else { 0.0 };
        let order: Vec<f64> = if back { rows.iter().rev().copied().collect() } else { rows.to_vec() };
        let mut all: Vec<Pass> = order
            .iter()
            .enumerate()
            .take_while(|_| stop.check().is_ok())
            .flat_map(|(row, y)| self.along(depth, *y, cutter, ends).into_iter().map(move |(a, b)| Pass { row, a, b, done: false }))
            .collect();
        let y_of = |row: usize| order.get(row).copied().unwrap_or_default();
        // Each time round, one patch of rows next to each other: zigzag without lifting.
        while let Some(first) = all.iter().find(|p| !p.done).map(|p| p.row) {
            stop.check()?;
            // Of the passes on the first row with any left, and their ends, the nearest.
            let y = y_of(first);
            let away = |x: f64| path.pos().map_or(x, |p| (p[0] - x).abs());
            let mut start: Option<(usize, bool, f64)> = None;
            for (i, p) in all.iter().enumerate().filter(|(_, p)| !p.done && p.row == first) {
                for (ahead, x) in [(true, p.a), (false, p.b)] {
                    let far = if path.pos().is_none() { if ahead { p.a } else { f64::INFINITY } } else { away(x) };
                    if start.is_none_or(|(_, _, had)| far < had) {
                        start = Some((i, ahead, far));
                    }
                }
            }
            let Some((mut at, mut ahead, _)) = start else { return Ok(()) };
            let Some(pass) = all.get(at) else { return Ok(()) };
            let (x, out) = if ahead { (pass.a, -1.0) } else { (pass.b, 1.0) };
            let free = self.open(depth, x, out, y, cutter, ends);
            if !free && found.is_none() {
                *found = Some(Finding { at: [x, y, z], kind: FindingKind::note(DOWN_BESIDE, &[]) });
            }
            let here = path.pos().is_some_and(|p| (p[0] - x).abs() < 1e-9 && (p[1] - y).abs() < 1e-9 && p[2] > z);
            if here && free && depth.stands.is_some() {
                path.line([x, y, z], feeds.cutting);
            } else {
                path.retract_and_enter(Vec2::new(x + out * radius, y), z + radius, passes.retract_height, passes.clearance_height);
                if radius > 0.0 {
                    path.upright_arc([x, y, z], out, radius, true, feeds.cutting);
                }
            }
            loop {
                let Some(pass) = all.get_mut(at) else { return Ok(()) };
                pass.done = true;
                let (row, a, b) = (pass.row, pass.a, pass.b);
                let y = y_of(row);
                // The next row's pass starting beside this one's end, with nothing left on this
                // row that it would cut full width.
                let end = if ahead { b } else { a };
                let next = all.iter().enumerate().find(|(_, p)| {
                    let begins = if ahead { p.b } else { p.a };
                    !p.done
                        && p.row == row + 1
                        && (begins - end).abs() <= 2.0 * cutter.radius
                        && !all.iter().any(|q| !q.done && q.row == row && q.a < p.b && q.b > p.a)
                });
                let Some((next, begins)) = next.map(|(i, p)| (i, if ahead { p.b } else { p.a })) else {
                    path.line([end, y, z], feeds.cutting);
                    // Not off the stock at the last depth of all, or anywhere but where the next
                    // depth goes straight down.
                    if radius > 0.0 {
                        let last = all.iter().all(|p| p.done);
                        let goes_on = last && !std::ptr::eq(depth, self.depths.last().unwrap_or(depth));
                        let out = if ahead { 1.0 } else { -1.0 };
                        if !(goes_on && depth.stands.is_some() && self.open(depth, end, out, y, cutter, ends)) {
                            path.upright_arc([end, y, z], out, radius, false, feeds.cutting);
                        }
                    }
                    break;
                };
                // Both rows go out to the farther of the two ends, and the tool rolls round there.
                let x = if ahead { end.max(begins) } else { end.min(begins) };
                path.line([x, y, z], feeds.cutting);
                path.seg(&crate::face::end_turn(x, y, y_of(row + 1), ahead), z, z, feeds.cutting);
                at = next;
                ahead = !ahead;
                stop.check()?;
            }
        }
        Ok(())
    }
}
