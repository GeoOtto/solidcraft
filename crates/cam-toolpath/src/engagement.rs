//! Tool engagement, measured exactly: how much of a round tool's edge is in material.
//!
//! For a tool of radius `r` centred at `p`, the engagement is the total angle of the arcs of the
//! tool's circle that lie inside the uncut material. The circle is cut where it crosses the
//! material's lines and arcs (exact circle-line and circle-circle maths), and each piece between
//! two crossings is placed by its middle point with the kernel's exact
//! [`Regions::region_place`]. Given a direction of travel, only the front half of the circle
//! counts (the half a cutting edge meets material on); this is the engagement angle of machining
//! texts, `acos(1 - ae / r)` for a straight side cut of radial width `ae`.
//!
//! The result is exact for whatever material it is given. The half-circle rule is the
//! engagement of a cut that has removed everything behind the tool's perpendicular, which is
//! true for a straight cut; at a turn of a path, pass the material as it is at that moment (the
//! material before the path minus the sweep so far along it), as the adaptive strategy does.
//!
//! This is the measure the adaptive clearing strategy holds steady
//! (`cam-plan/Plan - 2D adaptive clearing (2026-12-05).md`, step 1).

use std::cell::Cell;
use std::f64::consts::{FRAC_PI_2, PI, TAU};

use cad_values::{Region2, Seg2, Vec2};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::ToolpathError;
use crate::adaptive::split_at_points;
use crate::geom2::{arc_meets_seg, check_regions, seg_meets_seg, split_full_circles};
use crate::place::Places;

/// The engagement angle (radians, 0 to 2 pi; 0 to pi with a direction) of a tool of `radius` at
/// `centre` against `material`. With `direction`, only the half of the circle ahead of the
/// travel counts.
pub fn engagement<K: Regions>(kernel: &K, material: &[Region2], centre: Vec2, radius: f64, direction: Option<Vec2>) -> Result<f64, ToolpathError> {
    if !(radius.is_finite() && radius > 0.0) {
        return Err(ToolpathError::Parameter { name: "tool radius", value: radius });
    }
    if !(centre.x.is_finite() && centre.y.is_finite()) {
        return Err(ToolpathError::Parameter { name: "tool centre", value: f64::NAN });
    }
    check_regions(material)?;
    let front = match direction {
        Some(d) => match d.normalized() {
            Some(u) => Some(u.angle()),
            None => return Err(ToolpathError::Parameter { name: "direction of travel", value: 0.0 }),
        },
        None => None,
    };
    let circle = Seg2::Arc { center: centre, radius, start: 0.0, sweep: TAU };
    // Every angle where the circle crosses the material's boundary, and the ends of the front
    // half: the circle is uniform in between.
    let mut cuts: Vec<f64> = Vec::new();
    for region in material {
        for lp in region.loops() {
            for s in &lp.segs {
                for q in arc_meets_seg(&circle, s) {
                    cuts.push((q - centre).angle().rem_euclid(TAU));
                }
            }
        }
    }
    if let Some(a) = front {
        cuts.push((a - FRAC_PI_2).rem_euclid(TAU));
        cuts.push((a + FRAC_PI_2).rem_euclid(TAU));
    }
    cuts.push(0.0);
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-12);
    let mut total = 0.0;
    for (i, &a0) in cuts.iter().enumerate() {
        let a1 = cuts.get(i + 1).copied().unwrap_or(cuts[0] + TAU);
        let span = a1 - a0;
        if span <= 1e-12 {
            continue;
        }
        let mid = a0 + span / 2.0;
        if let Some(a) = front
            && angle_gap(mid, a) > FRAC_PI_2
        {
            continue;
        }
        let q = centre + Vec2::from_angle(mid) * radius;
        let mut inside = false;
        for region in material {
            inside |= crate::place::place_of(kernel, region, q)? == RegionPlace::Inside;
        }
        if inside {
            total += span;
        }
    }
    Ok(total)
}

/// The engagement angle (radians, 0 to pi) of a tool of `radius` at `centre`, travelling along
/// `direction`, against the material that is inside `floor`, outside `removed` and farther than
/// `radius` from every segment of `swept` (tool-centre paths already run): the same exact measure
/// as [`engagement`] on that material, without building it by region booleans. The tool circle is
/// cut wherever it meets a loop of `floor` or `removed` or a curve that can carry the boundary of
/// a segment's sweep (its two offsets at `radius` and the circles round its ends: a superset of
/// the sweep's boundary, so some cuts are spare and only split a piece in two); each piece is
/// then placed by its middle point, exactly as [`engagement`] places it.
///
/// A region grown by `radius` (what a tool centred anywhere in it clears) is passed as the region
/// in `removed` and its boundary's segments in `swept`.
pub fn engagement_after<K: Regions>(
    kernel: &K,
    floor: &[Region2],
    removed: &[Region2],
    swept: &[Seg2],
    centre: Vec2,
    radius: f64,
    direction: Vec2,
) -> Result<f64, ToolpathError> {
    let material = Material::new(kernel, floor, removed, swept, centre, radius)?;
    let Some(front) = direction.normalized().map(|u| u.angle()) else {
        return Err(ToolpathError::Parameter { name: "direction of travel", value: 0.0 });
    };
    let circle = Seg2::Arc { center: centre, radius, start: 0.0, sweep: TAU };
    let mut cuts: Vec<f64> = Vec::new();
    // A curve further than the radius from the centre never meets the tool's circle.
    for s in material.curves(material.sides()).into_iter().filter(|s| s.distance_to(centre) <= radius + 1e-6) {
        for q in arc_meets_seg(&circle, &s) {
            cuts.push((q - centre).angle().rem_euclid(TAU));
        }
    }
    cuts.push((front - FRAC_PI_2).rem_euclid(TAU));
    cuts.push((front + FRAC_PI_2).rem_euclid(TAU));
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-12);
    let mut total = 0.0;
    for (i, &a0) in cuts.iter().enumerate() {
        let a1 = cuts.get(i + 1).copied().unwrap_or(cuts[0] + TAU);
        let span = a1 - a0;
        if span <= 1e-12 {
            continue;
        }
        let mid = a0 + span / 2.0;
        if angle_gap(mid, front) > FRAC_PI_2 {
            continue;
        }
        if material.holds(centre + Vec2::from_angle(mid) * radius)? {
            total += span;
        }
    }
    Ok(total)
}

/// Segments in square buckets, for finding those near a point quickly.
pub(crate) struct SegGrid {
    size: f64,
    buckets: std::collections::HashMap<(i64, i64), Vec<usize>>,
    pub(crate) segs: Vec<Seg2>,
    /// The corners of the box round each.
    boxes: Vec<[Vec2; 2]>,
}

impl SegGrid {
    pub(crate) fn new(size: f64) -> SegGrid {
        SegGrid { size: size.max(1e-6), buckets: Default::default(), segs: Vec::new(), boxes: Vec::new() }
    }

    fn key(&self, p: Vec2) -> (i64, i64) {
        ((p.x / self.size).floor() as i64, (p.y / self.size).floor() as i64)
    }

    pub(crate) fn push(&mut self, sg: Seg2) {
        let i = self.segs.len();
        let b = sg.bounds();
        let (i0, j0) = self.key(b.min);
        let (i1, j1) = self.key(b.max);
        self.segs.push(sg);
        self.boxes.push([b.min, b.max]);
        if (i1 - i0 + 1).saturating_mul(j1 - j0 + 1) > 1_000_000 {
            self.buckets.entry((i64::MIN, i64::MIN)).or_default().push(i);
            return;
        }
        for x in i0..=i1 {
            for y in j0..=j1 {
                self.buckets.entry((x, y)).or_default().push(i);
            }
        }
    }

    pub(crate) fn pop(&mut self) {
        let Some(sg) = self.segs.pop() else { return };
        self.boxes.pop();
        let i = self.segs.len();
        let b = sg.bounds();
        let (i0, j0) = self.key(b.min);
        let (i1, j1) = self.key(b.max);
        let mut keys: Vec<(i64, i64)> = vec![(i64::MIN, i64::MIN)];
        if (i1 - i0 + 1).saturating_mul(j1 - j0 + 1) <= 1_000_000 {
            for x in i0..=i1 {
                for y in j0..=j1 {
                    keys.push((x, y));
                }
            }
        }
        for k in keys {
            if let Some(v) = self.buckets.get_mut(&k)
                && v.last() == Some(&i)
            {
                v.pop();
            }
        }
    }

    /// Every segment within `d` of `p` (`d` no more than the bucket size), each once.
    pub(crate) fn near(&self, p: Vec2, d: f64) -> Vec<Seg2> {
        self.about(p, d, usize::MAX).into_iter().filter_map(|i| self.segs.get(i).copied()).filter(|sg| sg.distance_to(p) <= d).collect()
    }

    /// Which of the first `count` segments pushed may be within `d` of the box from `low` to `high`,
    /// by their boxes, in the order pushed: what [`SegGrid::about`] finds near any place in it.
    pub(crate) fn about_box(&self, [low, high]: [Vec2; 2], d: f64, count: usize) -> Vec<usize> {
        let ((i0, j0), (i1, j1)) = (self.key(low - Vec2::new(d, d)), self.key(high + Vec2::new(d, d)));
        let near =
            |i: &usize| self.boxes.get(*i).is_some_and(|[a, b]| a.x <= high.x + d && b.x >= low.x - d && a.y <= high.y + d && b.y >= low.y - d);
        let mut ids: Vec<usize> = Vec::new();
        for key in (i0..=i1).flat_map(|x| (j0..=j1).map(move |y| (x, y))).chain(std::iter::once((i64::MIN, i64::MIN))) {
            if let Some(v) = self.buckets.get(&key) {
                ids.extend(v.iter().copied().take_while(|i| *i < count).filter(near));
            }
        }
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// Which of the first `count` segments pushed may be within `d` of `p`, by their boxes.
    fn about(&self, p: Vec2, d: f64, count: usize) -> Vec<usize> {
        let (kx, ky) = self.key(p);
        let mut ids: Vec<usize> = Vec::new();
        let mut take = |v: &[usize]| ids.extend(v.iter().copied().take_while(|i| *i < count).filter(|i| self.box_within(*i, p, d)));
        for x in kx - 1..=kx + 1 {
            for y in ky - 1..=ky + 1 {
                if let Some(v) = self.buckets.get(&(x, y)) {
                    take(v);
                }
            }
        }
        if let Some(v) = self.buckets.get(&(i64::MIN, i64::MIN)) {
            take(v);
        }
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// Whether the box of segment `i` comes within `d` of `p`: no segment nearer than its box.
    fn box_within(&self, i: usize, p: Vec2, d: f64) -> bool {
        self.boxes.get(i).is_some_and(|[a, b]| {
            let x = (a.x - p.x).max(p.x - b.x).max(0.0);
            let y = (a.y - p.y).max(p.y - b.y).max(0.0);
            x * x + y * y <= d * d * (1.0 + 1e-9)
        })
    }
}

/// [`engagement_after`] with the curves looked up in grids: `walls` holds the loops of `floor`
/// and `removed` (in buckets at least the radius wide) and `swept` the sweep so far (buckets at
/// least twice the radius wide), `places` the regions of `floor` and of `removed` laid out for
/// asking. The same answer, without scanning every segment per sample.
/// `floor` and `removed` are checked by the caller ([`check_regions`]), and `radius` is above 0.
#[allow(clippy::too_many_arguments)]
pub(crate) fn engagement_in_grids<K: Regions>(
    kernel: &K,
    floor: &[Region2],
    removed: &[Region2],
    walls: &[&SegGrid],
    swept: &SegGrid,
    places: [&[Places<'_>]; 2],
    centre: Vec2,
    radius: f64,
    direction: Vec2,
) -> Result<f64, ToolpathError> {
    let near_swept = swept.near(centre, 2.0 * radius);
    let mut material = Material::of_checked(kernel, floor, removed, &near_swept, centre, radius)?;
    material.places = Some(places);
    let Some(ahead) = direction.normalized() else {
        return Err(ToolpathError::Parameter { name: "direction of travel", value: 0.0 });
    };
    let front = ahead.angle();
    let circle = Seg2::Arc { center: centre, radius, start: 0.0, sweep: TAU };
    let mut cuts: Vec<f64> = Vec::new();
    // Only the front half is measured: a crossing surely behind it is left out before its angle is
    // worked out. A rough outline has hundreds of sides round the tool, asked about at every sample.
    let mut cut = |q: Vec2| {
        let d = q - centre;
        if d.dot(ahead) >= -1e-6 * radius {
            cuts.push(d.angle().rem_euclid(TAU));
        }
    };
    for s in walls.iter().flat_map(|w| w.near(centre, radius + 1e-6)) {
        arc_meets_seg(&circle, &s).into_iter().for_each(&mut cut);
    }
    let mut ended: Option<Vec2> = None;
    for sg in &material.near {
        // One segment's end is mostly the next one's start: the circle round it is asked once.
        let twice = ended.is_some_and(|e| e == sg.start());
        for s in sweep_boundary(sg, radius).into_iter().skip(usize::from(twice)) {
            arc_meets_seg(&circle, &s).into_iter().for_each(&mut cut);
        }
        ended = Some(sg.end());
    }
    cuts.push((front - FRAC_PI_2).rem_euclid(TAU));
    cuts.push((front + FRAC_PI_2).rem_euclid(TAU));
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-12);
    let mut total = 0.0;
    for (i, &a0) in cuts.iter().enumerate() {
        let a1 = cuts.get(i + 1).copied().unwrap_or(cuts[0] + TAU);
        let span = a1 - a0;
        if span <= 1e-12 {
            continue;
        }
        let mid = a0 + span / 2.0;
        if angle_gap(mid, front) > FRAC_PI_2 {
            continue;
        }
        if material.holds(centre + Vec2::from_angle(mid) * radius)? {
            total += span;
        }
    }
    Ok(total)
}

/// [`engagement_in_grids`] with nothing removed but the sweep, each swept segment taken by itself:
/// what of the tool's circle it covers, between where its edge crosses the circle, is a few spans,
/// and the bite is what the spans of all of them leave of the stock's. The same answer, and as
/// quick as reading the segments once, where passes lie close. `radius` is the circle asked about,
/// `sweep` how wide to a side the segments cut: the tool's own radius for its bite. Of `swept`
/// the first so many segments count, and the one given with them; those near `centre` are looked
/// for among the ones listed, where a list is given ([`SegGrid::about_box`]).
pub(crate) fn engagement_by_spans<K: Regions>(
    kernel: &K,
    floor: &[Places<'_>],
    walls: &SegGrid,
    (swept, count, last): (&SegGrid, usize, Option<Seg2>),
    among: Option<&[usize]>,
    centre: Vec2,
    [radius, sweep]: [f64; 2],
    direction: Vec2,
) -> Result<f64, ToolpathError> {
    let Some(front) = direction.normalized().map(|u| u.angle()) else {
        return Err(ToolpathError::Parameter { name: "direction of travel", value: 0.0 });
    };
    // Angles from the right end of the front half, 0 to pi inside it.
    let first = front - FRAC_PI_2;
    let turn = |a: f64| (a - first).rem_euclid(TAU);
    let at = |t: f64| centre + Vec2::from_angle(first + t) * radius;
    let mut cuts: Vec<f64> = Vec::new();
    // The stock's spans first: what they leave open, the sweeps close one by one.
    let whole = Seg2::Arc { center: centre, radius, start: 0.0, sweep: TAU };
    for s in walls.near(centre, radius + 1e-6) {
        cuts.extend(arc_meets_seg(&whole, &s).into_iter().map(|q| turn((q - centre).angle())));
    }
    cuts.retain(|t| *t < PI);
    cuts.extend([0.0, PI]);
    cuts.sort_by(f64::total_cmp);
    // Each with its middle on the circle and half its chord.
    let mut open: Vec<(f64, f64, Vec2, f64)> = Vec::new();
    let span = |a: f64, b: f64| (a, b, at(0.5 * (a + b)), 2.0 * radius * (0.25 * (b - a)).det_sin());
    for w in cuts.windows(2) {
        if w[1] - w[0] <= 1e-12 {
            continue;
        }
        let one = span(w[0], w[1]);
        for g in floor {
            if g.place(kernel, one.2)? == RegionPlace::Inside {
                open.push(one);
                break;
            }
        }
    }
    if open.is_empty() {
        return Ok(0.0);
    }
    // The latest first: they lie nearest the tool.
    let near = match among {
        Some(ids) => ids.iter().copied().filter(|i| *i < count && swept.box_within(*i, centre, radius + sweep)).collect(),
        None => swept.about(centre, radius + sweep, count),
    };
    let before = near.into_iter().rev().map(Some);
    for i in last.iter().map(|_| None).chain(before) {
        let s = match i {
            None => last,
            Some(i) if open.iter().any(|o| swept.box_within(i, o.2, sweep + o.3 + SWEEP_SLACK)) => swept.segs.get(i).copied(),
            Some(_) => None,
        };
        let Some(s) = s else { continue };
        if !open.iter().any(|o| s.distance_to(o.2) <= sweep + o.3 + SWEEP_SLACK) {
            continue;
        }
        cuts.clear();
        // Where a circle of `rho` round `c` crosses the tool's.
        let mut circle = |c: Vec2, rho: f64| {
            let d = c - centre;
            let far = d.length();
            if far <= 1e-12 || far >= radius + rho || far <= (radius - rho).abs() {
                return;
            }
            let half = ((far * far + radius * radius - rho * rho) / (2.0 * far * radius)).clamp(-1.0, 1.0).det_acos();
            let mid = d.angle();
            cuts.extend([turn(mid - half), turn(mid + half)]);
        };
        circle(s.start(), sweep);
        circle(s.end(), sweep);
        match s {
            Seg2::Line { a, b } => {
                if let Some(u) = (b - a).normalized() {
                    let n = u.perp();
                    let (off, side) = ((a - centre).dot(n), n.angle());
                    for h in [off - sweep, off + sweep] {
                        if h.abs() < radius {
                            let half = (h / radius).det_acos();
                            cuts.extend([turn(side - half), turn(side + half)]);
                        }
                    }
                }
            }
            Seg2::Arc { center, radius: rho, .. } => {
                circle(center, rho + sweep);
                if rho > sweep {
                    circle(center, rho - sweep);
                }
            }
            _ => return Err(ToolpathError::FreeForm),
        }
        cuts.sort_by(f64::total_cmp);
        let mut left = Vec::with_capacity(open.len() + 1);
        for (from, to, ..) in open {
            let mut a = from;
            for b in cuts.iter().copied().filter(|t| *t > from && *t < to).chain(std::iter::once(to)) {
                if b - a > 1e-12 {
                    let one = span(a, b);
                    if s.distance_to(one.2) > sweep + SWEEP_SLACK {
                        left.push(one);
                    }
                }
                a = b;
            }
        }
        open = left;
        if open.is_empty() {
            return Ok(0.0);
        }
    }
    Ok(open.iter().map(|o| o.1 - o.0).sum())
}

/// How much (mm) of the tool's diameter along `across` (a unit vector) lies in `stock` less the
/// sweeps of `cut`: the width of the cut where the tool runs square to it. Laid out as for
/// [`engagement_in_grids`], with nothing in the second of `places`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn width_in_grids<K: Regions>(
    kernel: &K,
    stock: &[Region2],
    walls: &SegGrid,
    cut: &SegGrid,
    places: &[Vec<Places<'_>>; 2],
    centre: Vec2,
    radius: f64,
    across: Vec2,
) -> Result<f64, ToolpathError> {
    let near = cut.near(centre, 2.0 * radius);
    let mut material = Material::of_checked(kernel, stock, &[], &near, centre, radius)?;
    material.places = Some([&places[0], &places[1]]);
    let line = Seg2::Line { a: centre - across * radius, b: centre + across * radius };
    let mut points: Vec<Vec2> = walls.near(centre, radius + 1e-6).iter().flat_map(|w| seg_meets_seg(&line, w)).collect();
    for s in &near {
        points.extend(sweep_boundary(s, radius).iter().flat_map(|c| seg_meets_seg(&line, c)));
    }
    let mut width = 0.0;
    for piece in split_at_points(&line, &points) {
        if material.holds(piece.mid())? {
            width += piece.length();
        }
    }
    Ok(width)
}

/// The area (mm²) of the material of [`engagement_after`] inside the disc of `radius` round
/// `centre`, exactly, by the shoelace integral round the material's boundary inside the disc:
/// every curve that can carry that boundary (the disc's circle, the loops of `floor` and
/// `removed`, the sweeps' offsets and end circles) is split where it meets any other, and each
/// piece counts, with its sign, when the material lies on just one side of it (judged a
/// micrometre either side of its middle). No region booleans.
pub fn uncut_area<K: Regions>(
    kernel: &K,
    floor: &[Region2],
    removed: &[Region2],
    swept: &[Seg2],
    centre: Vec2,
    radius: f64,
) -> Result<f64, ToolpathError> {
    uncut_area_near(kernel, floor, removed, swept, centre, radius, radius)
}

/// [`uncut_area`] inside the disc of radius `disc` round `centre`, whatever the radius `tool` of the
/// tool that made the sweeps.
pub fn uncut_area_near<K: Regions>(
    kernel: &K,
    floor: &[Region2],
    removed: &[Region2],
    swept: &[Seg2],
    centre: Vec2,
    tool: f64,
    disc: f64,
) -> Result<f64, ToolpathError> {
    if !(disc.is_finite() && disc > 0.0) {
        return Err(ToolpathError::Parameter { name: "radius looked round", value: disc });
    }
    let mut material = Material::new(kernel, floor, removed, swept, centre, tool)?;
    if disc > tool {
        material.near = swept.iter().filter(|s| s.distance_to(centre) < tool + disc + 1e-9).collect();
    }
    let sides = material.sides();
    area_of(&material, sides, centre, disc)
}

/// The area of `floor` the tool's disc at `centre` would cut, with `removed` and all within `radius`
/// of its edge gone: [`uncut_area_near`] with the edges of both read from grids with buckets of
/// at least [`uncut_grid`], so that only those near the tool are looked at. A rough outline has
/// thousands. The regions are checked already ([`check_regions`]).
pub(crate) fn uncut_area_in_grids<K: Regions>(
    kernel: &K,
    [floor, removed]: [&[Region2]; 2],
    [floor_sides, edge]: [&SegGrid; 2],
    places: [&[Places<'_>]; 2],
    centre: Vec2,
    radius: f64,
) -> Result<f64, ToolpathError> {
    let swept = edge.near(centre, uncut_grid(radius));
    let mut material = Material::of_checked(kernel, floor, removed, &swept, centre, radius)?;
    material.places = Some(places);
    let sides = [floor_sides, edge].iter().flat_map(|g| g.near(centre, radius + 1e-9)).collect();
    area_of(&material, sides, centre, radius)
}

/// How far off an edge can matter to [`uncut_area_in_grids`].
pub(crate) fn uncut_grid(radius: f64) -> f64 {
    2.0 * radius + 1e-9
}

/// The area of `material` in the disc round `centre`: `sides` are the edges of its regions that may
/// come into it.
fn area_of<K: Regions>(material: &Material<'_, K>, sides: Vec<Seg2>, centre: Vec2, disc: f64) -> Result<f64, ToolpathError> {
    let reach = disc + 1e-9;
    let mut curves: Vec<Seg2> = vec![Seg2::Arc { center: centre, radius: disc, start: 0.0, sweep: TAU }];
    // The full circles taken, and below the pieces, by where they lie: a rough outline puts
    // thousands of them in one disc.
    let mut circles = Spots::default();
    circles.put(centre, 0);
    for c in material.curves(sides) {
        if c.distance_to(centre) > reach {
            continue;
        }
        // The same full circle twice (two sweeps' end circles at one point, or one on the
        // disc's own circle) would count its pieces twice.
        let twin = |o: &Seg2| match (o, &c) {
            (Seg2::Arc { center: c1, radius: r1, sweep: w1, .. }, Seg2::Arc { center: c2, radius: r2, sweep: w2, .. }) => {
                w1.abs() >= TAU - 1e-12 && w2.abs() >= TAU - 1e-12 && c1.dist(*c2) <= 1e-12 && (r1 - r2).abs() <= 1e-12
            }
            _ => false,
        };
        let full = match c {
            Seg2::Arc { center, sweep, .. } if sweep.abs() >= TAU - 1e-12 => Some(center),
            _ => None,
        };
        let double = full.is_some_and(|at| circles.near(at).any(|i| curves.get(i).is_some_and(twin)));
        if !double {
            if let Some(at) = full {
                circles.put(at, curves.len());
            }
            curves.push(c);
        }
    }
    let curves = split_full_circles(curves);
    let mut pieces: Vec<Seg2> = Vec::new();
    // Each piece's start, end and middle.
    let mut ends: Vec<(Vec2, Vec2, Vec2)> = Vec::new();
    let mut middles = Spots::default();
    let boxes: Vec<[f64; 4]> = curves.iter().map(box_of).collect();
    for (i, (a, abox)) in curves.iter().zip(&boxes).enumerate() {
        let mut points = Vec::new();
        for (j, (b, bbox)) in curves.iter().zip(&boxes).enumerate() {
            if i != j && boxes_meet(abox, bbox) {
                // Where a swept segment's side runs into the circle round its end the two only touch,
                // and rounding can miss that they meet.
                points.extend([b.start(), b.end()]);
                points.extend(seg_meets_seg(a, b));
            }
        }
        for piece in split_at_points(a, &points) {
            let (m0, m1, mid) = (piece.start(), piece.end(), piece.mid());
            let dup = middles.near(mid).filter_map(|i| ends.get(i)).any(|(p0, p1, at)| {
                let same = || p0.dist(m0) <= 1e-9 && p1.dist(m1) <= 1e-9;
                let flipped = || p0.dist(m1) <= 1e-9 && p1.dist(m0) <= 1e-9;
                at.dist(mid) <= 1e-9 && (same() || flipped())
            });
            if !dup && piece.length() > 1e-12 {
                pieces.push(piece);
                middles.put(mid, ends.len());
                ends.push((m0, m1, mid));
            }
        }
    }
    let mut area = 0.0;
    for piece in &pieces {
        let Some(n) = piece.derivative(0.5).normalized().map(|u| u.perp()) else { continue };
        let m = piece.point_at(0.5);
        let side = |q: Vec2| -> Result<bool, ToolpathError> { Ok(q.dist(centre) < disc && material.holds(q)?) };
        let (left, right) = (side(m + n * 1e-6)?, side(m - n * 1e-6)?);
        if left && !right {
            area += piece.area_term();
        } else if right && !left {
            area -= piece.area_term();
        }
    }
    Ok(area.max(0.0))
}

/// Numbers kept by where each lies, to find the ones within 1e-9 of a point.
#[derive(Default)]
struct Spots(std::collections::HashMap<(i64, i64), Vec<usize>>);

impl Spots {
    /// The side of a square of the grid (mm).
    const SQUARE: f64 = 1e-3;

    fn put(&mut self, at: Vec2, number: usize) {
        self.0.entry(Self::square(at)).or_default().push(number);
    }

    fn square(at: Vec2) -> (i64, i64) {
        ((at.x / Self::SQUARE).floor() as i64, (at.y / Self::SQUARE).floor() as i64)
    }

    /// Every number put within 1e-9 of `at`, and others nearby.
    fn near(&self, at: Vec2) -> impl Iterator<Item = usize> + '_ {
        let ((x0, y0), (x1, y1)) = (Self::square(at - Vec2::new(1e-8, 1e-8)), Self::square(at + Vec2::new(1e-8, 1e-8)));
        (x0..=x1).flat_map(move |x| (y0..=y1).map(move |y| (x, y))).filter_map(|k| self.0.get(&k)).flatten().copied()
    }
}

/// How far (mm) past its own box [`seg_meets_seg`] can put a crossing of a curve, and more.
const BOX_SLACK: f64 = 1e-6;

/// The box of `s`, its least x and y first, a little past it; everywhere for a kind whose crossings
/// aren't worked out.
fn box_of(s: &Seg2) -> [f64; 4] {
    if !matches!(s, Seg2::Line { .. } | Seg2::Arc { .. }) {
        return [f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY];
    }
    let b = s.bounds();
    [b.min.x - BOX_SLACK, b.min.y - BOX_SLACK, b.max.x + BOX_SLACK, b.max.y + BOX_SLACK]
}

fn boxes_meet(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// Rounding (mm) in judging a point against a sweep's edge.
const SWEEP_SLACK: f64 = 1e-9;

/// The material [`engagement_after`] and [`uncut_area`] measure near one tool position.
struct Material<'a, K> {
    kernel: &'a K,
    floor: &'a [Region2],
    removed: &'a [Region2],
    /// The swept segments near enough to reach the tool's disc.
    near: Vec<&'a Seg2>,
    radius: f64,
    /// `floor`'s regions and `removed`'s, laid out for asking many times.
    places: Option<[&'a [Places<'a>]; 2]>,
    /// Which of `near` covered the last point asked about: mostly the next one's too.
    covered: Cell<usize>,
}

impl<'a, K: Regions> Material<'a, K> {
    fn new(kernel: &'a K, floor: &'a [Region2], removed: &'a [Region2], swept: &'a [Seg2], centre: Vec2, radius: f64) -> Result<Self, ToolpathError> {
        if !(radius.is_finite() && radius > 0.0) {
            return Err(ToolpathError::Parameter { name: "tool radius", value: radius });
        }
        if !(centre.x.is_finite() && centre.y.is_finite()) {
            return Err(ToolpathError::Parameter { name: "tool centre", value: f64::NAN });
        }
        check_regions(floor)?;
        check_regions(removed)?;
        Self::of_checked(kernel, floor, removed, swept, centre, radius)
    }

    /// [`Material::new`] for a `floor` and `removed` checked already ([`check_regions`]): that
    /// reads every segment, and a front asks at thousands of places.
    fn of_checked(
        kernel: &'a K,
        floor: &'a [Region2],
        removed: &'a [Region2],
        swept: &'a [Seg2],
        centre: Vec2,
        radius: f64,
    ) -> Result<Self, ToolpathError> {
        if swept.iter().any(|s| !matches!(s, Seg2::Line { .. } | Seg2::Arc { .. })) {
            return Err(ToolpathError::FreeForm);
        }
        // Only a segment within two radii of the centre can sweep any of the tool's disc.
        let near = swept.iter().filter(|s| s.distance_to(centre) < 2.0 * radius + 1e-9).collect();
        Ok(Material { kernel, floor, removed, near, radius, places: None, covered: Cell::new(0) })
    }

    /// The edges of its regions.
    fn sides(&self) -> Vec<Seg2> {
        self.floor.iter().chain(self.removed).flat_map(|g| g.loops()).flat_map(|lp| lp.segs.iter().copied()).collect()
    }

    /// Every curve that can carry the material's boundary near the tool: `out`, its regions' edges
    /// there, and the sweep's.
    fn curves(&self, mut out: Vec<Seg2>) -> Vec<Seg2> {
        for s in &self.near {
            out.extend(sweep_boundary(s, self.radius));
        }
        out
    }

    /// Whether `q` is material: inside the floor, outside what is removed, beyond every sweep.
    /// A point on a sweep's boundary, to rounding, is on the material's boundary and not in it,
    /// as a point on a region's loop is (so a tool circle lying along a swept arc meets nothing).
    fn holds(&self, q: Vec2) -> Result<bool, ToolpathError> {
        let covers = |s: &Seg2| s.distance_to(q) <= self.radius + SWEEP_SLACK;
        if self.near.get(self.covered.get()).is_some_and(|s| covers(s)) {
            return Ok(false);
        }
        if let Some(i) = self.near.iter().position(|s| covers(s)) {
            self.covered.set(i);
            return Ok(false);
        }
        if let Some([floor, removed]) = self.places {
            for region in removed {
                if region.place(self.kernel, q)? != RegionPlace::Outside {
                    return Ok(false);
                }
            }
            for region in floor {
                if region.place(self.kernel, q)? == RegionPlace::Inside {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        for region in self.removed {
            if crate::place::place_of(self.kernel, region, q)? != RegionPlace::Outside {
                return Ok(false);
            }
        }
        for region in self.floor {
            if crate::place::place_of(self.kernel, region, q)? == RegionPlace::Inside {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// Curves that hold the boundary of the set of points within `r` of `s` (a line or an arc): its
/// offsets on both sides and the circles round its ends.
fn sweep_boundary(s: &Seg2, r: f64) -> Vec<Seg2> {
    let mut out =
        vec![Seg2::Arc { center: s.start(), radius: r, start: 0.0, sweep: TAU }, Seg2::Arc { center: s.end(), radius: r, start: 0.0, sweep: TAU }];
    match *s {
        Seg2::Line { a, b } => {
            if let Some(u) = (b - a).normalized() {
                let n = u.perp() * r;
                out.push(Seg2::Line { a: a + n, b: b + n });
                out.push(Seg2::Line { a: a - n, b: b - n });
            }
        }
        Seg2::Arc { center, radius, start, sweep } => {
            out.push(Seg2::Arc { center, radius: radius + r, start, sweep });
            if radius > r {
                out.push(Seg2::Arc { center, radius: radius - r, start, sweep });
            }
        }
        _ => {}
    }
    out
}

/// The engagement angle of a straight side cut of radial width `ae` with a tool of radius `r`:
/// `acos(1 - ae / r)`, pi for a full slot and above.
pub fn side_cut_angle(ae: f64, r: f64) -> f64 {
    if ae >= 2.0 * r {
        return PI;
    }
    (1.0 - ae / r).clamp(-1.0, 1.0).acos()
}

/// The angle between two directions, 0 to pi.
fn angle_gap(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(TAU);
    d.min(TAU - d)
}

#[cfg(test)]
mod span_tests {
    use cad_values::Loop2;
    use solidcraft_kernel::backend::Solidcore;
    use solidcraft_kernel_api::BoolOp;

    use super::*;

    /// Beside a rough edge with hundreds of sides under the tool, the bite asked about in grids is the
    /// one of every side asked, and the uncut area is the area the kernel's own cuts leave.
    #[test]
    fn a_rough_edge_measures_the_same_in_grids_and_side_by_side() {
        let kernel = Solidcore;
        let piece = crate::blend::tests::rough_piece();
        let prev = [piece.clone()];
        let floor = [Region2 {
            outer: Loop2::polygon(&[Vec2::new(-40.0, -40.0), Vec2::new(40.0, -40.0), Vec2::new(40.0, 40.0), Vec2::new(-40.0, 40.0)]),
            holes: Vec::new(),
        }];
        let r = 3.0;
        let sides: Vec<Seg2> = prev.iter().flat_map(|g| g.loops()).flat_map(|l| l.segs.iter().copied()).collect();
        let grid = |of: &mut dyn Iterator<Item = Seg2>| {
            let mut g = SegGrid::new(2.0 * r);
            of.for_each(|s| g.push(s));
            g
        };
        let floor_sides = grid(&mut floor.iter().flat_map(|g| g.loops()).flat_map(|l| l.segs.iter().copied()));
        let (walls, swept) = (grid(&mut sides.iter().copied()), grid(&mut sides.iter().copied()));
        let (wide_floor, wide_edge) = (crate::adaptive::sides_near(&floor, r), crate::adaptive::sides_near(&prev, r));
        let places = [&floor, &prev].map(|of| of.iter().map(Places::new).collect::<Vec<_>>());
        let places = [places[0].as_slice(), places[1].as_slice()];
        let mut bites = 0;
        for k in 0..24 {
            let at = Vec2::new(-20.0 + 1.7 * f64::from(k), -20.7 - r * 0.02 * f64::from(k % 5));
            for ahead in [Vec2::new(1.0, 0.1), Vec2::new(-0.3, -1.0)] {
                let quick = engagement_in_grids(&kernel, &floor, &prev, &[&floor_sides, &walls], &swept, places, at, r, ahead).unwrap();
                let whole = engagement_after(&kernel, &floor, &prev, &sides, at, r, ahead).unwrap();
                assert!((quick - whole).abs() < 1e-9, "at {at:?}: {quick} and {whole}");
                bites += usize::from(quick > 0.05);
            }
            if k % 6 == 0 {
                let quick = uncut_area_in_grids(&kernel, [&floor, &prev], [&wide_floor, &wide_edge], places, at, r).unwrap();
                assert_eq!(quick, uncut_area(&kernel, &floor, &prev, &sides, at, r).unwrap(), "at {at:?}");
                let disc = [Region2 { outer: Loop2::circle(at, r), holes: Vec::new() }];
                let left = crate::remaining::combine(&kernel, &floor, &crate::remaining::grown(&kernel, &prev, r).unwrap(), BoolOp::Cut).unwrap();
                let left = crate::remaining::meet(&kernel, &left, &disc).unwrap();
                let exact: f64 = left.iter().map(crate::adaptive::area_of).sum();
                assert!((quick - exact).abs() < 1e-3, "at {at:?}: {quick} and {exact}");
            }
        }
        assert!(bites > 10, "the tool stood in the stock at {bites} places only");
    }

    /// Round a slotted plate with a hole, some of it cut by lines and arcs, both ways of measuring
    /// the bite give the same.
    #[test]
    fn the_bite_by_spans_is_the_bite_of_the_whole_circle() {
        let v = Vec2::new;
        let hole = vec![Seg2::Arc { center: v(28.0, 20.0), radius: 6.0, start: 0.0, sweep: TAU }];
        let outer =
            Loop2::polygon(&[v(0.0, 0.0), v(40.0, 0.0), v(40.0, 30.0), v(18.0, 30.0), v(18.0, 22.0), v(10.0, 22.0), v(10.0, 30.0), v(0.0, 30.0)]);
        let floor = [Region2 { outer, holes: vec![Loop2 { segs: hole }] }];
        let r = 6.35;
        let cut = [
            Seg2::Line { a: v(-8.0, -4.0), b: v(20.0, -3.0) },
            Seg2::Arc { center: v(20.0, 4.0), radius: 7.0, start: -FRAC_PI_2, sweep: 1.9 },
            Seg2::Arc { center: v(6.0, 34.0), radius: 3.0, start: 0.4, sweep: -2.2 },
            Seg2::Line { a: v(44.0, 10.0), b: v(41.0, 16.0) },
        ];
        let mut walls = SegGrid::new(2.0 * r);
        for s in floor.iter().flat_map(|g| g.loops()).flat_map(|l| &l.segs) {
            walls.push(*s);
        }
        let mut swept = SegGrid::new(2.0 * r);
        for s in cut {
            swept.push(s);
        }
        let places = [floor.iter().map(Places::new).collect::<Vec<_>>(), Vec::new()];
        let mut some = 0;
        for i in 0..23 {
            for j in 0..19 {
                let at = v(-7.3 + 2.41 * f64::from(i), -7.1 + 2.37 * f64::from(j));
                let way = Vec2::from_angle(0.7 * f64::from(i) + 1.3 * f64::from(j));
                let one = engagement_in_grids(&Solidcore, &floor, &[], &[&walls], &swept, [&places[0], &places[1]], at, r, way).expect("a bite");
                for last in [None, cut.last().copied()] {
                    let count = if last.is_some() { cut.len() - 1 } else { cut.len() };
                    let by_spans = engagement_by_spans(&Solidcore, &places[0], &walls, (&swept, count, last), None, at, [r, r], way).expect("a bite");
                    assert!((one - by_spans).abs() < 1e-6, "at {at:?} going {way:?}: {one} and {by_spans}");
                }
                some += usize::from(one > 0.05 && one < 3.0);
            }
        }
        assert!(some > 60, "{some} bites part way");
    }
}
