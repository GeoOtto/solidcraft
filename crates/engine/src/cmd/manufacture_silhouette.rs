//! The outline of a part, bodies or picked faces seen along the tool, all heights together: what a 2D
//! contour with a `silhouette` goes round. Each face is seen as the area inside its own edges, their
//! lines and arcs exact and its holes covered over, and the areas are joined. Only a face that turns
//! over along the tool (a pin on its side) is read off fine facets, up to where it turns.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::time::Duration;

use solidcraft_cam_surface::region::{area2, check_region, inside};
use solidcraft_cam_surface::{Frame as SurfaceFrame, Stop};
use solidcraft_cam_toolpath::remaining::combine;
use solidcraft_doc::manufacture::model::BoundaryAround;
use solidcraft_doc::{ModelBody, ModelState};
use solidcraft_kernel::query::Query as BodyQuery;
use solidcraft_kernel::{FaceSurface, Solidcore};
use solidcraft_kernel_api::{BoolOp, Loop2, Region2, Seg2, Vec2, Vec3};
use solidcraft_math::prelude::*;
use web_time::Instant;

use super::manufacture_boundary::{areas_of, edge_seen};
use super::manufacture_rebuild::as_lines;
use super::manufacture_toolpath::{Frame, RefKind, STOPPED, kernel_until, locate, stopped};
use super::manufacture_true_shape as true_shape;

/// How far the lines a curved outline is read as may stand off it, mm; twice that for one read off facets.
const FINE: f64 = 0.0025;
/// How far the facets that tell which way a face leans may stand off it, mm.
const LEAN: f64 = 0.02;
/// The least a facet leans (its normal along the tool) to count as seen from there: under this it stands
/// upright, and a round that runs out into an upright wall doesn't turn over.
const SEEN: f64 = 2e-3;

/// The least a facet leans to count at all, where what leans under [`SEEN`] is not covered by the rest.
const LEAST_LEAN: f64 = 1e-6;
/// How far what is picked may stand out of the outline read for it, mm: facets and the arcs along them
/// stand off it by as much.
const OFF: f64 = 4.0 * FINE;

/// How near the ends of an outline's lines have to be to count as one place, mm.
const MEETS: f64 = 1e-9;

/// How long an outline is read for before it is given up: past this, picking the edges is quicker.
const LONGEST: Duration = Duration::from_secs(60);
/// The part of the progress bar for the faces that don't turn over.
const MOST_OF_IT: f64 = 0.8;
/// What is said of one given up.
const TOO_LONG: &str = "The outline takes too long on this part. Pick the edges instead.";

/// What is said of a body whose outline can't be read; `why`, the kernel's words often, goes in the log.
fn unread(b: &ModelBody, why: &str) -> String {
    log::warn!("the outline of a body can't be read: {why}");
    format!("The outline of {} can't be read. Pick the edges instead.", b.name)
}

/// The shortest side an outline keeps where the kernel refused it as it is, mm.
const SHORT: f64 = 1e-4;

/// The fewest sides of facets in a row read as one line or arc: a part's own corners are left alone.
const LEAST_SIDES: usize = 6;

/// The outline seen along the tool.
#[derive(Debug)]
pub(super) struct Seen {
    /// Its outer loops, each a region of its own, no hole in any.
    pub regions: Vec<Region2>,
    /// The lowest and highest Z of what is seen.
    pub z: [f64; 2],
    /// The bodies it is made from.
    pub bodies: Vec<String>,
    /// Faces of a body are picked, not the whole of it.
    pub of_faces: bool,
}

/// The outline of what `around` names, `machined` being the toolpath's own bodies.
///
/// # Errors
/// What can't be read, [`TOO_LONG`] when it isn't read in [`LONGEST`], or [`STOPPED`] once `stop` is set.
pub(super) fn seen(st: &ModelState, machined: &[String], around: &BoundaryAround, frame: &Frame, stop: Stop<'_>) -> Result<Seen, String> {
    seen_within(st, machined, around, frame, stop, LONGEST)
}

/// [`seen`], given up after `longest`.
fn seen_within(
    st: &ModelState,
    machined: &[String],
    around: &BoundaryAround,
    frame: &Frame,
    stop: Stop<'_>,
    longest: Duration,
) -> Result<Seen, String> {
    let until = Until { stop, end: Instant::now() + longest };
    let read = kernel_until(stop, Some(until.end), || read_seen(st, machined, around, frame, until));
    // What the kernel gave once stopped may be cut short.
    until.going().and(read)
}

/// When to leave off: asked to stop, or out of time.
#[derive(Clone, Copy)]
struct Until<'a> {
    stop: Stop<'a>,
    end: Instant,
}

impl Until<'_> {
    /// `at` of `of` steps done, told as the stretch `from` to `to` of the whole bar.
    fn far(&self, [from, to]: [f64; 2], at: usize, of: usize) {
        self.stop.report(from + (to - from) * at as f64 / of.max(1) as f64);
    }

    fn going(&self) -> Result<(), String> {
        if stopped(self.stop) {
            Err(STOPPED.into())
        } else if Instant::now() >= self.end {
            Err(TOO_LONG.into())
        } else {
            Ok(())
        }
    }
}

fn read_seen(st: &ModelState, machined: &[String], around: &BoundaryAround, frame: &Frame, until: Until<'_>) -> Result<Seen, String> {
    let mut on: Vec<(&ModelBody, Option<Vec<usize>>)> = Vec::new();
    match around {
        BoundaryAround::Part | BoundaryAround::Bodies { .. } => {
            let names = if let BoundaryAround::Bodies { bodies } = around { bodies.as_slice() } else { machined };
            for name in names {
                on.push((st.body(name).ok_or_else(|| format!("the contour goes round {name}, which is not in the design any more"))?, None));
            }
        }
        BoundaryAround::Faces { faces } => {
            for reference in faces {
                let (b, face) = locate(st, machined, reference, RefKind::Face)?;
                match on.iter_mut().find(|(had, _)| had.name == b.name) {
                    Some((_, Some(had))) => had.push(face),
                    _ => on.push((b, Some(vec![face]))),
                }
            }
        }
    }
    let mut out = Seen { regions: Vec::new(), z: [f64::INFINITY, f64::NEG_INFINITY], bodies: Vec::new(), of_faces: false };
    let mut all: Vec<Area> = Vec::new();
    let mut reaches: Vec<(&ModelBody, Reach)> = Vec::new();
    let mut fine: BTreeMap<&str, BTreeMap<usize, Vec<Facet>>> = BTreeMap::new();
    let bodies = on.len();
    for (n, (b, faces)) in on.into_iter().enumerate() {
        // Reading a body's faces takes about as long as joining them.
        let share = |k: usize| MOST_OF_IT * (2 * n + k) as f64 / (2 * bodies) as f64;
        if b.body.is_mesh() {
            return Err(format!("{} is a mesh, so its outline can't be followed", b.name));
        }
        out.of_faces |= faces.is_some();
        out.bodies.push(b.name.clone());
        let read = areas(b, faces.as_deref(), frame, &mut out.z, (until, [share(0), share(1)]));
        until.going()?;
        let (found, reached, facets) = read.map_err(|e| unread(b, &e))?;
        fine.extend(facets.map(|f| (b.name.as_str(), f)));
        reaches.extend(reached.into_iter().map(|r| (b, r)));
        let areas = found.len();
        for (i, area) in found.into_iter().enumerate() {
            until.far([share(1), share(2)], i, areas);
            if let Err(why) = join(&mut all, &area) {
                reaches.push((b, Reach { sides: sides(&area.points).collect(), face: None, turns: false, why: Some(why) }));
            }
            until.going()?;
        }
    }
    // The faces that turn over, the widest first: most lie well inside what the rest already cover, and
    // joining one on takes long.
    let mut turning: Vec<&mut (&ModelBody, Reach)> = reaches.iter_mut().filter(|(_, r)| r.turns).collect();
    turning.sort_by_cached_key(|(_, r)| {
        let [x, y] = box_of(&r.sides).map(|[a, b]| b - a);
        std::cmp::Reverse((x * y).to_bits())
    });
    let faces = turning.len();
    for (i, (b, reach)) in turning.into_iter().enumerate() {
        until.going()?;
        until.far([MOST_OF_IT, 1.0], i, faces);
        // In one of them, so that what its sides go round is too.
        if all.iter().any(|a| covered(std::slice::from_ref(a), &reach.sides, FINE)) {
            continue;
        }
        let of_face = reach.face.and_then(|f| fine.get(b.name.as_str())?.get(&f)).map_or(&[][..], Vec::as_slice);
        for up in [true, false] {
            match facet_areas(of_face.iter().filter(|t| if up { lean(t) > SEEN } else { lean(t) < -SEEN }), up) {
                Ok(areas) => {
                    // Its lines can cross by a hair where it turns over, and by more where it winds over
                    // itself: then what is joined has to be seen to hold it.
                    let crossed = areas.iter().find_map(|a| check_region(std::slice::from_ref(&a.points)).err());
                    reach.why = reach.why.take().or(crossed.map(|e| e.to_string()));
                    for area in areas {
                        reach.why = reach.why.take().or(join(&mut all, &area).err());
                    }
                }
                Err(e) => reach.why = Some(e),
            }
        }
    }
    if all.is_empty() {
        return Err("there is nothing to go round: what is picked stands upright, seen along the tool".into());
    }
    // All that is picked has to be covered, however its faces were read: a face not read for sure is no
    // matter where the others cover it, as a thread down a hole. Those that aren't are read off their
    // facets, the ones that hardly lean too, and asked for again once all of those are joined on.
    let mut out_of_it = Vec::new();
    for (b, mut reach) in reaches {
        until.going()?;
        if covered(&all, &reach.sides, OFF) {
            continue;
        }
        if let Some(face) = reach.face {
            let of_body = match fine.entry(b.name.as_str()) {
                Entry::Occupied(had) => had.into_mut(),
                Entry::Vacant(new) => new.insert(facets(b, frame, FINE).map_err(|e| unread(b, &e))?),
            };
            let of_face: &[Facet] = of_body.get(&face).map_or(&[], Vec::as_slice);
            for up in [true, false] {
                let leaning = of_face.iter().filter(|t| if up { lean(t) > LEAST_LEAN } else { lean(t) < -LEAST_LEAN });
                for area in facet_areas(leaning, up).into_iter().flatten() {
                    if let Err(why) = join(&mut all, &area) {
                        reach.why.get_or_insert(why);
                    }
                }
            }
            reach.sides.extend(seen_sides(of_face));
        }
        out_of_it.push((b, reach));
    }
    for (b, reach) in out_of_it {
        until.going()?;
        if !covered(&all, &reach.sides, OFF) {
            let why = reach.why.unwrap_or_else(|| "a face of it stands out past the rest".into());
            return Err(unread(b, &why));
        }
    }
    out.regions = all.into_iter().map(|a| Region2 { outer: on_curves(a.outer), holes: Vec::new() }).collect();
    Ok(out)
}

/// The inside of a loop, any hole in it covered over, with the lines the loop is read as.
struct Area {
    outer: Loop2,
    points: Vec<[f64; 2]>,
}

/// `area` joined onto `all`. One already inside them changes nothing.
fn join(all: &mut Vec<Area>, area: &Area) -> Result<(), String> {
    if all.iter().any(|a| well_inside(&a.points, &area.points)) {
        return Ok(());
    }
    let whole = |outer: &Loop2| Region2 { outer: outer.clone(), holes: Vec::new() };
    let had: Vec<Region2> = all.iter().map(|a| whole(&a.outer)).collect();
    let add = whole(&area.outer);
    let made = combine(&Solidcore, &had, std::slice::from_ref(&add), BoolOp::Union).or_else(|e| {
        // An arc or a hair of a side the kernel can't take: once more by the lines they are read as.
        let lines = |a: &Area| plain(&a.points).map(|outer| Region2 { outer, holes: Vec::new() });
        let had: Vec<Region2> = all.iter().zip(&had).map(|(a, r)| lines(a).unwrap_or_else(|| r.clone())).collect();
        combine(&Solidcore, &had, &[lines(area).unwrap_or(add)], BoolOp::Union).map_err(|_| e.to_string())
    })?;
    let filled = made.iter().any(|r| !r.holes.is_empty());
    let read = |r: Region2| as_lines(&r.outer, FINE).map(|points| Area { outer: r.outer, points });
    *all = made.into_iter().map(read).collect::<Option<_>>().ok_or("a curve of it can't be read")?;
    // What stood in a hole now covered over is inside the rest.
    let mut at = 0;
    while filled && at < all.len() {
        let a = all.remove(at);
        if !all.iter().any(|b| well_inside(&b.points, &a.points)) {
            all.insert(at, a);
            at += 1;
        }
    }
    Ok(())
}

/// The loop of straight lines through `points`, without its shortest sides; `None` where too little is left.
fn plain(points: &[[f64; 2]]) -> Option<Loop2> {
    let mut kept = points.to_vec();
    kept.dedup_by(|a, b| Vec2::new(a[0], a[1]).dist(Vec2::new(b[0], b[1])) < SHORT);
    while kept.len() > 1 && kept.first().zip(kept.last()).is_some_and(|(a, b)| Vec2::new(a[0], a[1]).dist(Vec2::new(b[0], b[1])) < SHORT) {
        kept.pop();
    }
    thin(&mut kept);
    (kept.len() > 2).then(|| Loop2 { segs: sides(&kept).map(|(a, b)| line(a, b)).collect() })
}

fn line(a: [f64; 2], b: [f64; 2]) -> Seg2 {
    Seg2::Line { a: Vec2::new(a[0], a[1]), b: Vec2::new(b[0], b[1]) }
}

fn sides(points: &[[f64; 2]]) -> impl Iterator<Item = Side> {
    points.iter().copied().zip(points.iter().copied().cycle().skip(1))
}

/// `outer` with its runs of short lines, the sides of facets, as the lines and arcs along them, each
/// from a corner of the run to a corner of it. Every other line and arc stays as it is.
fn on_curves(outer: Loop2) -> Loop2 {
    let straight = |s: &Seg2| matches!(s, Seg2::Line { .. });
    let mut segs = outer.segs;
    // No run is cut by the loop's own start.
    let first = segs.iter().position(|s| !straight(s)).unwrap_or(0);
    segs.rotate_left(first);
    let mut out = Vec::with_capacity(segs.len());
    for run in segs.chunk_by(|a, b| straight(a) && straight(b)) {
        let mut at = 0;
        while let Some(rest) = run.get(at..).filter(|r| !r.is_empty()) {
            // As many sides as one line or arc runs along: twice as many each time, then between.
            let (mut most, mut best) = (1, None);
            let mut step = LEAST_SIDES;
            while let Some(s) = rest.get(..step).and_then(along_all) {
                (most, best) = (step, Some(s));
                step *= 2;
            }
            step = most.max(LEAST_SIDES) / 2;
            while best.is_some() && step > 0 {
                if let Some(s) = rest.get(..most + step).and_then(along_all) {
                    (most, best) = (most + step, Some(s));
                }
                step /= 2;
            }
            match best {
                Some(s) => out.push(s),
                None => out.extend(rest.first()),
            }
            at += most;
        }
    }
    Loop2 { segs: out }
}

/// `outer` with the ends of its lines and arcs, that miss each other by a hair on a loosely fitted part,
/// brought together: the kernel joins only areas whose ends meet. A whole circle meets itself.
fn closed_up(outer: Loop2) -> Option<Loop2> {
    let n = outer.segs.len();
    let next = |i: usize| outer.segs.get((i + 1) % n);
    if n < 2 || outer.segs.iter().enumerate().all(|(i, s)| next(i).is_some_and(|t| s.end().dist(t.start()) <= MEETS)) {
        return Some(outer);
    }
    let starts: Vec<Vec2> = outer.segs.iter().map(Seg2::start).collect();
    let mut segs = Vec::new();
    for (i, (s, a)) in outer.segs.iter().zip(&starts).enumerate() {
        let (a, b) = (*a, *starts.get((i + 1) % n)?);
        match s {
            Seg2::Line { .. } => segs.push(Seg2::Line { a, b }),
            // The arc of the same turn through both ends, where they are far enough apart to tell it.
            Seg2::Arc { sweep, .. } if a.dist(b) > OFF && sweep.abs() < 1.5 * std::f64::consts::PI => {
                let (half, to) = (0.5 * sweep, (b - a) * 0.5);
                let center = a + to + Vec2::new(-to.y, to.x) * (half.det_cos() / half.det_sin());
                let from = a - center;
                segs.push(Seg2::Arc { center, radius: from.length(), start: from.y.det_atan2(from.x), sweep: *sweep });
            }
            _ => {
                let mut points = as_lines(&Loop2 { segs: vec![*s] }, FINE)?;
                *points.first_mut()? = [a.x, a.y];
                let points = points.into_iter().map(|p| Vec2::new(p[0], p[1])).chain([b]).collect::<Vec<_>>();
                segs.extend(points.windows(2).filter_map(|w| <[Vec2; 2]>::try_from(w).ok()).map(|[a, b]| Seg2::Line { a, b }));
            }
        }
    }
    segs.retain(|s| s.length() > MEETS);
    Some(Loop2 { segs })
}

/// The line or arc that the lines `run`, end to end, lie within [`FINE`] of, from the first's start to
/// the last's end; an arc of half a turn at most.
fn along_all(run: &[Seg2]) -> Option<Seg2> {
    let (a, b) = (run.first()?.start(), run.last()?.end());
    let at = |s: &Seg2| [s.point_at(0.5), s.end()];
    let one = Seg2::Line { a, b };
    let holds = |one: &Seg2| run.iter().flat_map(at).all(|p| one.distance_to(p) <= FINE);
    if a.dist(b) > FINE && holds(&one) {
        return Some(one);
    }
    let (u, v) = (run.get(run.len() / 2)?.start() - a, b - a);
    let twice = 2.0 * u.cross(v);
    if twice == 0.0 {
        return None;
    }
    let (uu, vv) = (u.dot(u), v.dot(v));
    let to = Vec2::new((v.y * uu - u.y * vv) / twice, (u.x * vv - v.x * uu) / twice);
    let (center, radius) = (a + to, to.length());
    let (from, till) = (a - center, b - center);
    let sweep = from.cross(till).det_atan2(from.dot(till));
    // More than half a turn reads as the turn the other way, which the middle is not on.
    let arc = Seg2::Arc { center, radius, start: from.y.det_atan2(from.x), sweep };
    (radius.is_finite() && holds(&arc)).then_some(arc)
}

type Side = ([f64; 2], [f64; 2]);

/// The box round `sides`, along X and along Y.
fn box_of(sides: &[Side]) -> [[f64; 2]; 2] {
    let wider = |[lo, hi]: [f64; 2], v: f64| [lo.min(v), hi.max(v)];
    std::array::from_fn(|k| sides.iter().flat_map(|(a, b)| [a[k], b[k]]).fold([f64::INFINITY, f64::NEG_INFINITY], wider))
}

/// Whether each of `sides`, all along it, is inside one of `all` or within `off` of its edge.
fn covered(all: &[Area], sides: &[Side], off: f64) -> bool {
    let rounds: Vec<(&Area, Vec<Side>)> = all.iter().map(|a| (a, self::sides(&a.points).collect())).collect();
    covered_near(&rounds, sides, off)
}

/// [`covered`], each area with the sides of it that may be by `sides`. Halved down to one side, but only
/// where the edge of an area comes near: elsewhere all of them are inside it or none.
fn covered_near(all: &[(&Area, Vec<Side>)], sides: &[Side], off: f64) -> bool {
    let Some(first) = sides.first() else { return true };
    let around = box_of(sides);
    let by = |(a, b): &Side| around.iter().enumerate().all(|(k, [lo, hi])| a[k].max(b[k]) + off >= *lo && a[k].min(b[k]) - off <= *hi);
    let mut near = Vec::new();
    for (area, round) in all {
        let round: Vec<Side> = round.iter().copied().filter(by).collect();
        if !round.is_empty() {
            near.push((*area, round));
        } else if inside(&area.points, first.0) {
            return true;
        }
    }
    if sides.len() == 1 {
        return near.iter().any(|(a, round)| covers(&a.points, round.iter().copied(), *first, off));
    }
    let (one, other) = sides.split_at(sides.len() / 2);
    !near.is_empty() && covered_near(&near, one, off) && covered_near(&near, other, off)
}

/// Whether `m` is inside the loop `points` all along it, or as near it as `off`; `near` are the sides of
/// the loop that may be by it.
fn covers(points: &[[f64; 2]], near: impl Iterator<Item = Side>, m: Side, off: f64) -> bool {
    let at = |p: [f64; 2]| Vec2::new(p[0], p[1]);
    let apart = |(a, b): Side| (0..2).any(|k| a[k].max(b[k]) + off < m.0[k].min(m.1[k]) || m.0[k].max(m.1[k]) + off < a[k].min(b[k]));
    let near: Vec<Side> = near.filter(|w| !apart(*w)).collect();
    // How far a point of `m` is from a side is the most at one of its ends.
    if near.iter().any(|(a, b)| [m.0, m.1].iter().all(|p| line(*a, *b).distance_to(at(*p)) <= off)) {
        return true;
    }
    let left = |a: [f64; 2], b: [f64; 2], p: [f64; 2]| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
    let crossed = |w: &Side| left(w.0, w.1, m.0) * left(w.0, w.1, m.1) <= 0.0 && left(m.0, m.1, w.0) * left(m.0, m.1, w.1) <= 0.0;
    if !near.iter().any(crossed) && inside(points, m.0) {
        return true;
    }
    let mid = [f64::midpoint(m.0[0], m.1[0]), f64::midpoint(m.0[1], m.1[1])];
    let holds = inside(points, mid) || near.iter().any(|(a, b)| line(*a, *b).distance_to(at(mid)) <= off);
    // Down to a length that can't be farther out than its middle by more than the lines are read to.
    holds && (at(m.0).dist(at(m.1)) <= FINE || [(m.0, mid), (mid, m.1)].iter().all(|half| covers(points, near.iter().copied(), *half, off)))
}

/// Whether the loop `points` lies inside the loop `round`, clear of it all along.
fn well_inside(round: &[[f64; 2]], points: &[[f64; 2]]) -> bool {
    let side = |a: [f64; 2], b: [f64; 2], p: [f64; 2]| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
    let apart = |(a, b): ([f64; 2], [f64; 2]), (c, d): ([f64; 2], [f64; 2])| {
        (0..2).any(|k| a[k].max(b[k]) + 2.0 * FINE < c[k].min(d[k]) || c[k].max(d[k]) + 2.0 * FINE < a[k].min(b[k]))
    };
    let near = |(a, b): ([f64; 2], [f64; 2]), p: [f64; 2]| line(a, b).distance_to(Vec2::new(p[0], p[1])) <= 2.0 * FINE;
    points.first().is_some_and(|p| inside(round, *p))
        && sides(points).all(|m| {
            sides(round).filter(|w| !apart(*w, m)).all(|w| {
                let crossed = side(w.0, w.1, m.0) * side(w.0, w.1, m.1) <= 0.0 && side(m.0, m.1, w.0) * side(m.0, m.1, w.1) <= 0.0;
                !crossed && !near(w, m.0) && !near(w, m.1) && !near(m, w.0) && !near(m, w.1)
            })
        })
}

/// What a face reaches, seen along the tool.
struct Reach {
    sides: Vec<Side>,
    /// The face, where its facets may tell more of it.
    face: Option<usize>,
    /// It turns over, so its edges don't tell what it covers.
    turns: bool,
    /// Why it couldn't be read for sure.
    why: Option<String>,
}

type Read = (Vec<Area>, Vec<Reach>, Option<BTreeMap<usize, Vec<Facet>>>);

/// The sides of `facets` seen along the tool.
fn seen_sides(facets: &[Facet]) -> Vec<Side> {
    let flat = |p: [f64; 3]| [p[0], p[1]];
    facets.iter().flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])]).map(|(a, b)| (flat(a), flat(b))).collect()
}

/// The areas the faces of `b` (all, or `only` these) cover seen along the tool, the largest first, and
/// `z` widened to their heights, but for the faces that turn over; what every face reaches, for
/// [`covered`]; and the body's fine facets, where they were read.
fn areas(b: &ModelBody, only: Option<&[usize]>, frame: &Frame, z: &mut [f64; 2], (until, bar): (Until<'_>, [f64; 2])) -> Result<Read, String> {
    let q = BodyQuery::of(&b.body);
    let along = |v: &Vec3| (v.x * frame.z[0] + v.y * frame.z[1] + v.z * frame.z[2]).abs();
    // Each edge with the faces it bounds; one on the same face twice is its seam, not its border.
    let mut borders: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for e in 0..q.record().edges.len() {
        let on = q.edge_faces(e);
        for f in &on {
            if on.iter().filter(|o| *o == f).count() == 1 {
                borders.entry(*f).or_default().push(e);
            }
        }
    }
    // One face leaning one way all over is what its longest loop holds: its others are holes in it.
    let by_edges = |f: usize, z: &mut [f64; 2]| -> Option<Area> {
        let mut pieces = Vec::new();
        for e in borders.get(&f).into_iter().flatten() {
            pieces.extend(edge_seen(b, &q, *e, &format!("{}::edge{e}", b.name), frame).ok()?);
        }
        let heights = pieces.iter().fold(*z, |z, p| [z[0].min(p.z[0]), z[1].max(p.z[1])]);
        let loops = areas_of(pieces).ok()?;
        let (outer, _) = loops.into_iter().max_by(|a, b| area2(&a.1).total_cmp(&area2(&b.1)))?;
        let outer = closed_up(outer)?;
        let points = as_lines(&outer, FINE)?;
        *z = heights;
        Some(Area { outer, points })
    };
    // The edges of a face, those seen on end left out; `None` where one can't be read.
    let edges = |f: usize| -> Option<Vec<Side>> {
        let mut out = Vec::new();
        for e in borders.get(&f).into_iter().flatten() {
            for s in edge_seen(b, &q, *e, "", frame).ok()?.into_iter().flat_map(|p| p.segs) {
                let n = pieces_of(&s);
                let at = |k: usize| s.point_at(k as f64 / n as f64);
                out.extend((0..n).map(|k| ([at(k).x, at(k).y], [at(k + 1).x, at(k + 1).y])));
            }
        }
        Some(out)
    };
    let faces: Vec<usize> = only.map_or_else(|| (0..q.face_count()).collect(), <[usize]>::to_vec);
    let (mut found, mut to_ask, mut turned) = (Vec::new(), Vec::new(), Vec::new());
    let (mut by_edge, mut nearly) = (Vec::new(), Vec::new());
    let count = faces.len();
    for (i, f) in faces.into_iter().enumerate() {
        until.going()?;
        until.far(bar, i, count);
        let level = match true_shape::face_surface(&b.body, f) {
            Some(FaceSurface::Plane { normal, .. }) if along(&normal) < 1e-9 => {
                by_edge.push(f);
                continue;
            }
            Some(FaceSurface::Cylinder { axis, .. }) if along(&axis) > 1.0 - 1e-9 => {
                by_edge.push(f);
                continue;
            }
            Some(FaceSurface::Plane { .. }) => true,
            Some(FaceSurface::Cone { axis, .. }) => along(&axis) > 1.0 - 1e-9,
            _ => false,
        };
        match if level { by_edges(f, z) } else { None } {
            Some(area) => {
                found.push(area);
                by_edge.push(f);
            }
            None if level => turned.push(f),
            None => to_ask.push(f),
        }
    }
    if !to_ask.is_empty() {
        let leans = facets(b, frame, LEAN)?;
        for f in to_ask {
            until.going()?;
            let mut each = leans.get(&f).into_iter().flatten().map(lean);
            let (up, down) = (each.clone().any(|n| n > SEEN), each.clone().any(|n| n < -SEEN));
            if !up && !down {
                // Its edges are all of it only where it stands upright all over.
                if each.any(|n| n.abs() > LEAST_LEAN) {
                    nearly.push(f)
                } else {
                    by_edge.push(f)
                }
                continue;
            }
            // Where it winds over itself its edges cross, seen from here.
            let area = if up && down { None } else { by_edges(f, z).filter(|a| check_region(std::slice::from_ref(&a.points)).is_ok()) };
            match area {
                Some(area) => {
                    found.push(area);
                    by_edge.push(f);
                }
                None => turned.push(f),
            }
        }
    }
    let mut reached = Vec::new();
    for f in by_edge {
        match edges(f) {
            Some(sides) => reached.push(Reach { sides, face: Some(f), turns: false, why: None }),
            None => nearly.push(f),
        }
    }
    let fine = if turned.is_empty() && nearly.is_empty() { None } else { Some(facets(b, frame, FINE)?) };
    for (f, turns) in turned.into_iter().map(|f| (f, true)).chain(nearly.into_iter().map(|f| (f, false))) {
        let of_face = fine.as_ref().and_then(|b| b.get(&f)).map_or(&[][..], Vec::as_slice);
        if turns {
            *z = of_face.iter().flatten().fold(*z, |z, p| [z[0].min(p[2]), z[1].max(p[2])]);
        }
        reached.push(Reach { sides: seen_sides(of_face), face: Some(f), turns, why: None });
    }
    found.sort_by(|a, b| area2(&b.points).total_cmp(&area2(&a.points)));
    Ok((found, reached, fine))
}

type Facet = [[f64; 3]; 3];

/// How many straight pieces stand within [`FINE`] of `s`; plenty for a free curve.
fn pieces_of(s: &Seg2) -> usize {
    match s {
        Seg2::Line { .. } => 1,
        // The middle of a chord stands off its arc by the angle across it squared, an eighth of the radius.
        Seg2::Arc { radius, sweep, .. } => (sweep.abs() * (radius / (8.0 * FINE)).sqrt()).ceil().clamp(2.0, 4096.0) as usize,
        _ => 256,
    }
}

/// The facets of `b` in `frame`, face by face, within `bound` of it.
fn facets(b: &ModelBody, frame: &Frame, bound: f64) -> Result<BTreeMap<usize, Vec<Facet>>, String> {
    let seen = SurfaceFrame::new(frame.origin, frame.x, frame.z).map_err(|e| e.to_string())?;
    let groups = (0..b.body.record().faces.len()).collect();
    let (read, bare, _) = super::manufacture_surface::facets_of(&[(&b.body, groups)], &seen, bound, None)?;
    if !bare.is_empty() {
        return Err(format!("{} of its faces could not be read", bare.len()));
    }
    let mut by_face: BTreeMap<usize, Vec<Facet>> = BTreeMap::new();
    for (corners, face) in read.grouped() {
        by_face.entry(face).or_default().push(corners);
    }
    Ok(by_face)
}

/// How far a facet leans toward the tool: its unit normal along Z, below 0 for one seen from under.
fn lean(t: &Facet) -> f64 {
    let (u, v): ([f64; 3], [f64; 3]) = (std::array::from_fn(|k| t[1][k] - t[0][k]), std::array::from_fn(|k| t[2][k] - t[0][k]));
    let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let long = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if long > 0.0 { n[2] / long } else { 0.0 }
}

/// The area `facets`, all of one face and leaning one way, cover: inside the sides no two of them share.
fn facet_areas<'a>(facets: impl Iterator<Item = &'a Facet>, up: bool) -> Result<Vec<Area>, String> {
    let key = |p: [f64; 3]| p.map(f64::to_bits);
    let mut open: BTreeMap<([u64; 3], [u64; 3]), ([f64; 3], [f64; 3])> = BTreeMap::new();
    for t in facets {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            let (a, b) = if up { (a, b) } else { (b, a) };
            if open.remove(&(key(b), key(a))).is_none() {
                open.insert((key(a), key(b)), (a, b));
            }
        }
    }
    let mut loops = Vec::new();
    while let Some((_, (from, mut at))) = open.pop_first() {
        let mut points = vec![[from[0], from[1]]];
        while key(at) != key(from) {
            points.push([at[0], at[1]]);
            let next = open.range((key(at), [0; 3])..=(key(at), [u64::MAX; 3])).next().map(|(k, _)| *k);
            let (_, to) = next.and_then(|k| open.remove(&k)).ok_or("the edge of a rounded face doesn't close")?;
            at = to;
        }
        thin(&mut points);
        if points.len() < 3 || area2(&points).abs() <= FINE * FINE {
            continue;
        }
        if area2(&points) < 0.0 {
            points.reverse();
        }
        loops.push(Area { outer: Loop2 { segs: sides(&points).map(|(a, b)| line(a, b)).collect() }, points });
    }
    Ok(loops)
}

/// `points` of a loop without those on the straight line between their neighbors.
fn thin(points: &mut Vec<[f64; 2]>) {
    let mut kept: Vec<[f64; 2]> = Vec::with_capacity(points.len());
    for (i, p) in points.iter().enumerate() {
        let before = kept.last().or(points.last());
        let (Some(a), Some(b)) = (before, points.get(i + 1).or(points.first())) else { continue };
        let (u, v) = ([p[0] - a[0], p[1] - a[1]], [b[0] - p[0], b[1] - p[1]]);
        let long = ((u[0] * u[0] + u[1] * u[1]) * (v[0] * v[0] + v[1] * v[1])).sqrt();
        let on = long <= 0.0 || ((u[0] * v[1] - u[1] * v[0]).abs() <= 1e-9 * long && u[0] * v[0] + u[1] * v[1] > 0.0);
        if !on {
            kept.push(*p);
        }
    }
    *points = kept;
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use solidcraft_doc::manufacture::model::{Wcs, WorkOffset};

    use super::super::manufacture_toolpath::tests::{add_op, end_mill, face_named, loosened, moves_of, passes, plate, run};
    use super::*;
    use crate::Session;

    fn level() -> Frame {
        let wcs = Wcs { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0], offset: WorkOffset::G54 };
        Frame::of_wcs(&wcs).unwrap()
    }

    fn read(s: &Session, machined: &[&str], around: &BoundaryAround) -> Result<Seen, String> {
        let st = s.world_state().unwrap();
        let machined: Vec<String> = machined.iter().map(|n| (*n).to_string()).collect();
        seen(&st, &machined, around, &level(), Stop::NEVER)
    }

    /// The area inside an outline, its segments, and the box round it.
    fn shape(r: &Region2) -> (f64, usize, [f64; 4]) {
        let points = as_lines(&r.outer, FINE).unwrap();
        let of = |k: usize| points.iter().fold([f64::INFINITY, f64::NEG_INFINITY], |b, p| [b[0].min(p[k]), b[1].max(p[k])]);
        let (x, y) = (of(0), of(1));
        (r.outer.signed_area(), r.outer.segs.len(), [x[0], x[1], y[0], y[1]])
    }

    fn near(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() <= tol, "{a} is not {b}");
    }

    #[test]
    fn a_part_of_several_heights_has_one_outline_its_pockets_and_holes_not_in_it() {
        let (mut s, _) = plate();
        // A foot out of the front, low, and a round boss half over the right end, high.
        run(&mut s, "solid.box", json!({"length": 20, "width": 12, "height": 6, "corner": [20, -12, 0], "operation": "join", "targets": ["Part"]}));
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": 8, "height": 6, "base": [60, 20, 20], "axis": [0, 0, 1], "operation": "join", "targets": ["Part"]}),
        );
        let out = read(&s, &["Part"], &BoundaryAround::Part).unwrap();
        assert_eq!((out.regions.len(), out.of_faces), (1, false));
        near(out.z[0], 0.0, 1e-9);
        near(out.z[1], 26.0, 1e-9);
        let (area, _, around) = shape(&out.regions[0]);
        near(area, 2400.0 + 240.0 + 32.0 * std::f64::consts::PI, 1e-6);
        assert!(around.iter().zip([0.0, 68.0, -12.0, 40.0]).all(|(a, b)| (a - b).abs() < FINE + 1e-9), "{around:?}");
        // The boss is still an arc.
        assert!(out.regions[0].outer.segs.iter().any(|s| matches!(s, Seg2::Arc { radius, .. } if (radius - 8.0).abs() < 1e-9)));
    }

    #[test]
    fn a_broken_edge_and_a_round_keep_the_wall_under_them() {
        let mut s = Session::default();
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": 20, "height": 10, "base": [0, 0, 0], "axis": [0, 0, 1], "operation": "new", "body_name": "Part"}),
        );
        let rim = |s: &Session, z: f64| {
            let st = s.world_state().unwrap();
            let b = st.body("Part").unwrap();
            let edges = b.body.edge_faces_and_points();
            let (_, p) = edges.iter().find(|(_, p)| p.len() > 4 && p.iter().all(|p| (p.z - z).abs() < 1e-9)).unwrap();
            json!([[p[1].x, p[1].y, p[1].z]])
        };
        let (top, low) = (rim(&s, 10.0), rim(&s, 0.0));
        run(&mut s, "solid.chamfer", json!({"edges": top, "distance": 1.0, "body": "Part"}));
        run(&mut s, "solid.fillet", json!({"edges": low, "radius": 2.0, "body": "Part"}));
        let out = read(&s, &["Part"], &BoundaryAround::Part).unwrap();
        assert_eq!(out.regions.len(), 1);
        let (area, segs, _) = shape(&out.regions[0]);
        near(area, 400.0 * std::f64::consts::PI, 1e-6);
        assert!(segs <= 2, "{segs} pieces for one circle");
    }

    #[test]
    fn a_pin_on_its_side_and_a_ball_are_seen_to_where_they_turn() {
        let mut s = Session::default();
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": 5, "height": 30, "base": [0, 0, 0], "axis": [1, 0, 0], "operation": "new", "body_name": "Pin"}),
        );
        run(&mut s, "solid.sphere", json!({"radius": 6, "center": [60, 0, 0], "operation": "new", "body_name": "Ball"}));
        let out = read(&s, &["Pin"], &BoundaryAround::Bodies { bodies: vec!["Pin".into(), "Ball".into()] }).unwrap();
        assert_eq!(out.regions.len(), 2);
        let (pin, ball) = (shape(&out.regions[0]).0, shape(&out.regions[1]).0);
        near(pin.max(ball), 300.0, 80.0 * 2.0 * FINE);
        near(pin.min(ball), 36.0 * std::f64::consts::PI, 38.0 * 2.0 * FINE);
        assert!(out.regions.iter().all(|r| r.outer.segs.len() < 40), "arcs, not the facets' sides");
    }

    #[test]
    fn a_contour_goes_round_a_pin_lying_at_an_angle() {
        let mut s = Session::default();
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": 5, "height": 30, "base": [0, 0, 5], "axis": [1, 0.3, 0.4], "operation": "new", "body_name": "Part"}),
        );
        run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
        let stock = json!({"side": 2.0, "top": 1.0, "bottom": 0.0});
        let made = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": stock}));
        let around = json!({"what": "part"});
        let kind =
            json!({"kind": "three_axis", "strategy": "contour2d", "edges": [], "side": "outside", "silhouette": around, "passes": passes(21.0, 0.0)});
        let op = add_op(&mut s, made["setup"].as_str().unwrap(), kind);
        run(&mut s, "cam.operation.generate", json!({"operation": op}));
        assert!(moves_of(&mut s, &op).iter().any(|m| m.to[2] < 1e-6));
    }

    #[test]
    fn holes_of_every_size_and_a_ring_over_the_rim_are_covered_over() {
        let (mut s, _) = plate();
        run(&mut s, "solid.torus", json!({"major": 6, "minor": 2, "center": [60, 20, 20], "operation": "join", "targets": ["Part"]}));
        for (i, r) in [1.0, 2.0, 1.5].into_iter().enumerate() {
            let base = [8.0 + 12.0 * i as f64, 35.0, -1.0];
            run(
                &mut s,
                "solid.cylinder",
                json!({"radius": r, "height": 40, "base": base, "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}),
            );
        }
        let out = read(&s, &["Part"], &BoundaryAround::Part).unwrap();
        assert_eq!(out.regions.len(), 1);
        // The plate and half a disc of the ring's outside, its hole covered over.
        near(shape(&out.regions[0]).0, 2400.0 + 32.0 * std::f64::consts::PI, 32.0 * 2.0 * FINE);
    }

    /// A face that can't be read is no matter where the others cover all it reaches.
    #[test]
    fn a_point_on_the_outline_or_inside_it_is_covered() {
        let square = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let held = |points: &[[f64; 2]], a: [f64; 2], b: [f64; 2]| covers(points, sides(points), (a, b), OFF);
        assert!(held(&square, [5.0, 5.0], [6.0, 5.0]) && held(&square, [5.0, 5.0], [10.0 + FINE, 5.0]) && !held(&square, [5.0, 5.0], [10.1, 5.0]));
        // Across a notch: both its ends are on the outline and its middle is not; nor a hair past the edge.
        let notched = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [6.0, 10.0], [6.0, 5.0], [4.0, 5.0], [4.0, 10.0], [0.0, 10.0]];
        assert!(!held(&notched, [1.0, 9.0], [9.0, 9.0]) && !held(&notched, [0.0, 10.0], [10.0, 10.0]) && held(&notched, [1.0, 4.0], [9.0, 4.0]));
        assert!(held(&notched, [0.0, 10.0 + FINE], [4.0, 10.0 + FINE]) && !held(&notched, [0.0, 10.0 + 2.0 * OFF], [4.0, 10.0 + 2.0 * OFF]));
        // Many at once are held where each of them is.
        let area = |points: &[[f64; 2]]| Area { outer: Loop2 { segs: sides(points).map(|(a, b)| line(a, b)).collect() }, points: points.to_vec() };
        let two = [area(&notched), area(&[[20.0, 0.0], [30.0, 0.0], [30.0, 10.0]])];
        let mut many: Vec<Side> = (0..200).map(|k| f64::from(k) / 50.0).map(|x| ([x, 1.0], [10.0 - x, 4.0])).collect();
        many.push(([22.0, 1.0], [29.0, 1.0]));
        assert!(covered(&two, &many, OFF) && !covered(&two[..1], &many, OFF) && !covered(&two[1..], &many, OFF));
        many.insert(77, ([1.0, 9.0], [9.0, 9.0]));
        assert!(!covered(&two, &many, OFF), "one of them crosses the notch");
        let small = [[2.0, 2.0], [4.0, 2.0], [4.0, 4.0]];
        assert!(well_inside(&square, &small) && !well_inside(&small, &square));
        assert!(!well_inside(&square, &[[2.0, 0.0], [4.0, 2.0], [4.0, 4.0]]), "it touches, so it is joined");
    }

    /// A wall that bulges so little that it counts as upright stands past the edges over and under it.
    #[test]
    fn a_wall_that_bulges_a_hair_is_gone_round_at_its_widest() {
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 60, "width": 30, "height": 100, "corner": [-20, 0, -50], "operation": "new", "body_name": "Part"}));
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": 26000, "height": 60, "base": [20.0 - 26000.0, -10, 0], "axis": [0, 1, 0], "operation": "intersect", "targets": ["Part"]}),
        );
        let out = read(&s, &["Part"], &BoundaryAround::Part).unwrap();
        assert_eq!(out.regions.len(), 1);
        let (_, segs, around) = shape(&out.regions[0]);
        assert!((around[1] - 20.0).abs() <= OFF, "{around:?}: its edges are .048 further in");
        assert!(segs < 40, "{segs}");
    }

    /// Its corners a hair off its edges and faces, an imported part still gives the outline it had.
    #[test]
    fn a_loosely_fitted_part_gives_its_outline() {
        let (mut exact, _) = plate();
        let foot = json!({"length": 20, "width": 12, "height": 6, "corner": [20, -12, 0], "operation": "join", "targets": ["Part"]});
        run(&mut exact, "solid.box", foot);
        for (base, axis) in [([60, 20, 20], [0, 0, 1]), ([50, 20, 10], [1, 0, 0])] {
            let pin = json!({"radius": 8, "height": 20, "base": base, "axis": axis, "operation": "join", "targets": ["Part"]});
            run(&mut exact, "solid.cylinder", pin);
        }
        let text = {
            let st = exact.world_state().unwrap();
            solidcraft_kernel::step_export(&[&st.body("Part").unwrap().body], "look-alike").unwrap()
        };
        let (area, _, around) = shape(&read(&exact, &["Part"], &BoundaryAround::Part).unwrap().regions[0]);
        for by in [0.0, 1e-5, 1e-4, 1e-3] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("Part.step");
            std::fs::write(&path, loosened(&text, by)).unwrap();
            let mut s = Session::default();
            run(&mut s, "file.insert_step", json!({"path": path.to_string_lossy()}));
            let out = read(&s, &["Part"], &BoundaryAround::Part).unwrap_or_else(|e| panic!("{by}: {e}"));
            assert_eq!(out.regions.len(), 1, "{by}");
            let (a, _, box_) = shape(&out.regions[0]);
            near(a, area, 400.0 * (by + 2.0 * FINE));
            assert!(around.iter().zip(box_).all(|(a, b)| (a - b).abs() <= 2.0 * by + 2.0 * FINE), "{by}: {box_:?}");
        }
    }

    #[test]
    fn picked_faces_give_their_own_outline_and_what_has_none_says_so() {
        let (s, _) = plate();
        let floor = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 15.0).abs() < 1e-9));
        let out = read(&s, &["Part"], &BoundaryAround::Faces { faces: vec![floor] }).unwrap();
        assert!(out.of_faces);
        assert_eq!(out.z, [15.0, 15.0]);
        near(shape(&out.regions[0]).0, 400.0, 1e-9);
        let wall = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, .. } if normal.y < -0.99));
        assert!(read(&s, &["Part"], &BoundaryAround::Faces { faces: vec![wall] }).unwrap_err().contains("stands upright"));
        assert!(read(&s, &["Part"], &BoundaryAround::Bodies { bodies: vec!["Gone".into()] }).unwrap_err().contains("Gone"));
    }

    #[test]
    fn a_contour_round_the_silhouette_cuts_the_outline_at_the_bottom() {
        let (mut s, setup) = plate();
        run(&mut s, "solid.box", json!({"length": 20, "width": 12, "height": 6, "corner": [20, -12, 0], "operation": "join", "targets": ["Part"]}));
        let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [], "side": "outside", "silhouette": {"what": "part"}, "passes": passes(21.0, 0.0)});
        let op = add_op(&mut s, &setup, kind);
        let said = run(&mut s, "cam.operation.generate", json!({"operation": op})).to_string();
        let low: Vec<[f64; 3]> = moves_of(&mut s, &op).iter().filter(|m| m.to[2] < 1e-6).map(|m| m.to).collect();
        // The 10 mm tool runs 5 clear of the plate's back and of the foot in front.
        let (y0, y1) = low.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p[1]), b.max(p[1])));
        near(y0, -17.0, 1e-3);
        near(y1, 45.0, 1e-3);
        assert!(!said.contains("part_blocked") && !said.contains("not_made"), "{said}");
    }

    /// A block with a shelf lower down beside it, its top picked: where the bottom is under that
    /// shelf the pass round the top goes through it, and says so.
    #[test]
    fn a_bottom_under_a_shelf_beside_the_picked_faces_is_cut_and_said() {
        let (mut s, setup) = plate();
        run(&mut s, "solid.box", json!({"length": 20, "width": 12, "height": 6, "corner": [20, -12, 0], "operation": "join", "targets": ["Part"]}));
        let top = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 20.0).abs() < 1e-9));
        // Stock to leave under zero goes into the block's own walls, and is asked for.
        for (bottom, stock, over) in [(6.0, 0.0, 0), (5.0, 0.0, 1), (0.0, 0.0, 1), (6.0, -0.1, 0), (5.0, -0.1, 1)] {
            let around = json!({"what": "faces", "faces": [top]});
            let mut passes = passes(21.0, bottom);
            passes["radial_stock_to_leave"] = json!(stock);
            let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [], "side": "outside", "silhouette": around, "passes": passes});
            let op = add_op(&mut s, &setup, kind);
            let said = run(&mut s, "cam.operation.generate", json!({"operation": op})).to_string();
            assert_eq!(said.matches("reaches out past the picked faces").count(), over, "{bottom} {stock}: {said}");
            assert!(!said.contains("part_blocked"), "{bottom}: {said}");
            let low = moves_of(&mut s, &op).iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
            near(low, bottom, 1e-9);
        }
    }

    #[test]
    fn the_bar_moves_on_while_an_outline_is_read() {
        let (s, _) = plate();
        let st = s.world_state().unwrap();
        let machined: Vec<String> = st.bodies.iter().map(|b| b.name.clone()).collect();
        let told = std::cell::RefCell::new(Vec::new());
        let tell = |f: f64| told.borrow_mut().push(f);
        seen(&st, &machined, &BoundaryAround::Part, &level(), Stop::NEVER.with_progress(&tell)).unwrap();
        let told = told.into_inner();
        assert!(told.is_sorted() && told.last().is_some_and(|f| *f > 0.4 && *f <= 1.0), "{told:?}");
    }

    #[test]
    fn an_outline_that_takes_too_long_is_given_up_and_a_stop_ends_it() {
        let (s, _) = plate();
        let st = s.world_state().unwrap();
        let (machined, stopped) = (st.bodies.iter().map(|b| b.name.clone()).collect::<Vec<_>>(), std::sync::atomic::AtomicBool::new(true));
        let read = |stop, longest| seen_within(&st, &machined, &BoundaryAround::Part, &level(), stop, longest).map(|o| o.regions.len());
        assert_eq!(read(Stop::NEVER, LONGEST), Ok(1));
        assert_eq!(read(Stop::NEVER, Duration::ZERO), Err(TOO_LONG.to_string()));
        assert_eq!(read(Stop::on(&stopped), Duration::ZERO), Err(STOPPED.to_string()));
    }

    /// A side doubling back on itself by a hair, which the kernel refuses, is left out; and what stood
    /// in a hole covered over is one with the rest.
    #[test]
    fn a_loop_the_kernel_refuses_is_joined_by_its_lines() {
        let of = |outer: Loop2| Area { points: as_lines(&outer, FINE).unwrap(), outer };
        let through = |p: &[[f64; 2]]| of(Loop2 { segs: sides(p).map(|(a, b)| line(a, b)).collect() });
        let mut all = vec![through(&[[0.0, 0.0], [60.0, 0.0], [60.0, 40.0], [50.0, 40.0], [50.0, 10.0], [10.0, 10.0], [10.0, 40.0], [0.0, 40.0]])];
        join(&mut all, &through(&[[20.0, 20.0], [40.0, 20.0], [40.0, 30.0], [20.0, 30.0]])).unwrap();
        assert_eq!(all.len(), 2);
        join(&mut all, &through(&[[0.0, 35.0], [60.0, 35.0], [60.0, 50.0], [0.0, 50.0]])).unwrap();
        assert_eq!(all.len(), 1);
        let (x, h) = (60.0, 4e-5);
        let refused = through(&[[x, 10.0], [70.0, 10.0], [70.0, 20.0], [x, 20.0], [x + h, 20.0], [x, 20.0 - h], [x + h, 20.0 - h]]);
        let whole = |a: &Area| Region2 { outer: a.outer.clone(), holes: Vec::new() };
        let had: Vec<Region2> = all.iter().map(whole).collect();
        assert!(combine(&Solidcore, &had, &[whole(&refused)], BoolOp::Union).is_err(), "the kernel takes it now: find another");
        join(&mut all, &refused).unwrap();
        assert!((area2(&all[0].points).abs() / 2.0 - 3100.0).abs() < 0.01, "{}", area2(&all[0].points));
    }
}
