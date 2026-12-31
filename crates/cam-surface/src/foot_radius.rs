//! A radius left where a wall meets a flat floor and the part is drawn sharp there: roughing keeps
//! off it as if it were drawn.
//!
//! The part is read as triangles. Along every edge of a flat floor with a wall standing on it, a ball
//! of the asked radius is rolled on the floor against the wall, and what it can't reach is filled
//! with facets that go in with the part's own. Everything that keeps the tool off the part then keeps
//! it off the radius too. A corner drawn with a radius of its own keeps that one.

use crate::SurfaceError;
use crate::facets::Facets;
use cad_geom::det::DetMath;
use std::collections::BTreeMap;

type P3 = [f64; 3];

/// A wall leaning no more than about 30 degrees off upright makes a sharp corner (its tangent).
const STEEP: f64 = 1.732;
/// How far behind the edge a wall is told from a radius drawn there (mm): a drawn one has hardly
/// risen by then.
const BEHIND: f64 = 0.05;
/// How far over or under a floor (mm) the foot of another body's wall still stands on it: bodies drawn
/// apart seldom meet to the last digit.
const SEAM: f64 = 0.03;
/// Most pieces a long edge is worked in.
const MOST_PIECES: usize = 256;
/// Most facets over a profile, and most round an outside corner.
const MOST_SIDES: usize = 24;
/// Most heights one radius is stepped up in: with a sharp tool a 1/4 in radius is left within .010 in.
const MOST_STEPS: usize = 12;

/// What [`fill`] gives.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filled {
    /// The facets to add to the part's.
    pub facets: Vec<[P3; 3]>,
    /// The floors with a radius on them, lowest first.
    pub floors: Vec<f64>,
}

/// The profile of the radius over one piece of an edge: points off the edge (in over the floor) and
/// up from the floor, from the floor to the wall.
type Profile = Vec<[f64; 2]>;

/// The facets that leave `radius` (mm) at the foot of every wall drawn sharp on a flat floor of
/// `part` (its facets, turning counter-clockwise seen from outside, in the toolpath's frame), corners
/// closer than `weld` taken as one, no further than `bound` from the true radius and never inside it.
pub fn fill(part: &[[P3; 3]], radius: f64, weld: f64, bound: f64) -> Result<Filled, SurfaceError> {
    for (name, value) in [("corner radius to leave", radius), ("weld", weld), ("facet bound", bound)] {
        if !(value.is_finite() && value > 0.0) {
            return Err(SurfaceError::Parameter { name, value });
        }
    }
    let column = Facets::new(part.iter().map(|t| (*t, 0)), 0.0)?;
    let key = |p: &P3| p.map(|v| (v / weld).round() as i64);
    // The sides of the flat facets, those between two of them left out: the floors' edges, the floor
    // on their left.
    let mut sides: BTreeMap<([i64; 3], [i64; 3]), (P3, P3)> = BTreeMap::new();
    for t in part {
        let [a, b, c] = *t;
        let turn = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        let level = (a[2] - b[2]).abs() <= weld && (a[2] - c[2]).abs() <= weld;
        if !(level && turn > weld * weld) {
            continue;
        }
        for (p, q) in [(a, b), (b, c), (c, a)] {
            let (from, to) = (key(&p), key(&q));
            if from != to && sides.remove(&(to, from)).is_none() {
                sides.insert((from, to), (p, q));
            }
        }
    }
    // The feet of walls that stand on a floor going on under them: another body's (a hub drawn by
    // itself on a plate), which the floor has no edge for.
    for (from, to) in standing(part, radius, weld, &column)? {
        sides.entry((key(&from), key(&to))).or_insert((from, to));
    }
    let mut out = Filled::default();
    // The profile and the way in at each end of a side, for the outside corners.
    let mut starts: BTreeMap<[i64; 3], (P3, [f64; 2], Profile)> = BTreeMap::new();
    let mut ends: BTreeMap<[i64; 3], (P3, [f64; 2], Profile)> = BTreeMap::new();
    for ((from, to), (a, b)) in &sides {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let long = (dx * dx + dy * dy).sqrt();
        if !(long > weld) {
            continue;
        }
        let inward = [-dy / long, dx / long];
        let pieces = ((long / (2.0 * radius)).ceil() as usize).clamp(1, MOST_PIECES);
        let on = |f: f64| [a[0] + dx * f, a[1] + dy * f, a[2]];
        let got: Vec<Option<Profile>> =
            (0..pieces).map(|k| profile(&column, on((k as f64 + 0.5) / pieces as f64), inward, radius, weld, bound)).collect();
        for (k, p) in got.iter().enumerate() {
            let Some(p) = p else { continue };
            let (from, to) = (on(k as f64 / pieces as f64), on((k + 1) as f64 / pieces as f64));
            for w in p.windows(2) {
                let [low, high] = w else { continue };
                let at = |foot: P3, s: &[f64; 2]| [foot[0] + inward[0] * s[0], foot[1] + inward[1] * s[0], foot[2] + s[1]];
                quad(&mut out.facets, [at(from, low), at(from, high), at(to, high), at(to, low)]);
            }
            out.floors.push(a[2]);
        }
        if let Some(Some(p)) = got.first() {
            starts.insert(*from, (*a, inward, p.clone()));
        }
        if let Some(Some(p)) = got.last() {
            ends.insert(*to, (*b, inward, p.clone()));
        }
    }
    // Round an outside corner the ball rolls about the corner itself.
    for (corner, (at, n0, p)) in &ends {
        let Some((_, n1, q)) = starts.get(corner) else { continue };
        let (cross, dot) = (n0[0] * n1[1] - n0[1] * n1[0], n0[0] * n1[0] + n0[1] * n1[1]);
        if cross >= 0.0 {
            continue;
        }
        let turn = cross.det_atan2(dot);
        // The lower of the two where they differ, so nothing past what the ball leaves is kept.
        let p = if p.first().map(|s| s[0]) <= q.first().map(|s| s[0]) { p } else { q };
        let reach = p.first().map_or(radius, |s| s[0]).max(bound);
        let sides = arc_sides(reach, turn.abs(), bound);
        let way = |k: usize| {
            let (s, c) = (turn * k as f64 / sides as f64).det_sin_cos();
            [n0[0] * c - n0[1] * s, n0[0] * s + n0[1] * c]
        };
        for k in 0..sides {
            let (u, v) = (way(k), way(k + 1));
            for w in p.windows(2) {
                let [low, high] = w else { continue };
                let on = |n: [f64; 2], s: &[f64; 2]| {
                    let off = s[0].max(0.0);
                    [at[0] + n[0] * off, at[1] + n[1] * off, at[2] + s[1]]
                };
                quad(&mut out.facets, [on(u, low), on(u, high), on(v, high), on(v, low)]);
            }
        }
    }
    out.floors.sort_by(f64::total_cmp);
    out.floors.dedup_by(|a, b| (*a - *b).abs() <= weld);
    Ok(out)
}

/// The lines, the floor on their left, along which a wall of `part` stands on a flat floor or goes
/// down through it, the floor going on under the wall. A foot within [`SEAM`] of the floor stands on
/// it. `column` is the whole of `part`.
fn standing(part: &[[P3; 3]], radius: f64, weld: f64, column: &Facets) -> Result<Vec<(P3, P3)>, SurfaceError> {
    let mut floors: Vec<(f64, Vec<([P3; 3], usize)>)> = Vec::new();
    let mut level: Vec<[P3; 3]> = part
        .iter()
        .filter(|[a, b, c]| {
            let turn = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            (a[2] - b[2]).abs() <= weld && (a[2] - c[2]).abs() <= weld && turn > weld * weld
        })
        .copied()
        .collect();
    level.sort_by(|a, b| a[0][2].total_cmp(&b[0][2]));
    for t in level {
        match floors.last_mut() {
            Some((z, all)) if t[0][2] - *z <= weld => all.push((t, 0)),
            _ => floors.push((t[0][2], vec![(t, 0)])),
        }
    }
    let floors: Vec<(f64, Facets)> = floors.into_iter().map(|(z, all)| Ok((z, Facets::new(all, 0.0)?))).collect::<Result<_, SurfaceError>>()?;
    let seam = SEAM.max(weld);
    let mut out = Vec::new();
    for t in part {
        let [a, b, c] = *t;
        let (u, v) = ([0, 1, 2].map(|i| b[i] - a[i]), [0, 1, 2].map(|i| c[i] - a[i]));
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        let flat = (n[0] * n[0] + n[1] * n[1]).sqrt();
        // Upright enough to make a sharp corner, and not an undercut.
        if !(flat > 0.0 && n[2].abs() * STEEP <= flat) {
            continue;
        }
        let (low, high) = (a[2].min(b[2]).min(c[2]), a[2].max(b[2]).max(c[2]));
        let first = floors.partition_point(|(z, _)| *z < low - seam);
        for (z, floor) in floors.iter().skip(first).take_while(|(z, _)| *z < high - seam) {
            let Some((p, q)) = cut_at(t, *z, seam) else { continue };
            let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
            let long = (dx * dx + dy * dy).sqrt();
            if !(long > weld) {
                continue;
            }
            // The wall faces the floor's side: that side on the left.
            let (p, q) = if n[1] * dx - n[0] * dy >= 0.0 { (p, q) } else { (q, p) };
            // Anywhere along it: another body may cover its middle, or the floor end before it does.
            let stands = |f: f64| {
                let out_by = |off: f64| [p[0] + (q[0] - p[0]) * f + n[0] / flat * off, p[1] + (q[1] - p[1]) * f + n[1] / flat * off];
                floor.top_at(out_by(-BEHIND)).is_some() && column.top_at(out_by(BEHIND)).is_some_and(|top| (top - z).abs() <= 4.0 * weld)
            };
            let places = ((long / (2.0 * radius)).ceil() as usize).clamp(1, MOST_PIECES);
            if (0..places).any(|k| stands((k as f64 + 0.5) / places as f64)) {
                out.push((p, q));
            }
        }
    }
    Ok(out)
}

/// Where the facet `t` meets the height `z` with some of it over that height: a line, or its own
/// lowest side where that is within `seam` of the height.
fn cut_at(t: &[P3; 3], z: f64, seam: f64) -> Option<(P3, P3)> {
    let on = |p: &P3| (p[2] - z).abs() <= seam;
    let mut met: Vec<P3> = t.iter().filter(|p| on(p)).map(|p| [p[0], p[1], z]).collect();
    for (p, q) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
        if on(&p) || on(&q) || (p[2] > z) == (q[2] > z) {
            continue;
        }
        // From the lower end, so the facet across this side gives the very same point.
        let (low, high) = if p[2] < q[2] { (p, q) } else { (q, p) };
        let f = (z - low[2]) / (high[2] - low[2]);
        met.push([low[0] + (high[0] - low[0]) * f, low[1] + (high[1] - low[1]) * f, z]);
    }
    match met[..] {
        [p, q] => Some((p, q)),
        _ => None,
    }
}

/// The two facets of a flat-sided piece, one with no area left out.
fn quad(out: &mut Vec<[P3; 3]>, [a, b, c, d]: [P3; 4]) {
    out.extend([[a, b, c], [a, c, d]].into_iter().filter(|t| t[0] != t[1] && t[1] != t[2] && t[2] != t[0]));
}

/// How many flat sides an arc of `radius` turning by `angle` takes to stay within `bound`.
fn arc_sides(radius: f64, angle: f64, bound: f64) -> usize {
    let each = 2.0 * (1.0 - (bound / radius).min(0.5)).det_acos();
    ((angle / each).ceil() as usize).clamp(1, MOST_SIDES)
}

/// The radius at `foot`, on a floor's edge with the floor on the side `inward`: `None` where no wall
/// drawn sharp stands there.
fn profile(part: &Facets, foot: P3, inward: [f64; 2], radius: f64, weld: f64, bound: f64) -> Option<Profile> {
    let over = |off: f64| part.top_at([foot[0] + inward[0] * off, foot[1] + inward[1] * off]).map(|z| z - foot[2]);
    let behind = BEHIND.max(4.0 * weld).min(0.25 * radius);
    if over(-behind)? < behind * STEEP {
        return None;
    }
    // How far off the edge the ball's center stands, and where it touches: against the highest the
    // part reaches at each distance behind the edge, up to the ball's middle.
    let (mut out, mut touch) = (0.0f64, 0.0f64);
    let mut meet = |off: f64, up: f64| {
        let short = radius - up.min(radius);
        let reach = (radius * radius - short * short).max(0.0).sqrt() - off;
        if reach > out {
            (out, touch) = (reach, off);
        }
    };
    // An upright wall is met at the edge itself; one that leans is met further back.
    if over(-behind)? > 8.0 * behind.max(weld) || over(-0.5 * behind).is_some_and(|h| h >= over(-behind).unwrap_or(h) - weld) {
        meet(0.0, over(-behind)?);
    }
    for k in 0..6 {
        let off = radius / f64::from(1 << k);
        if let Some(up) = over(-off) {
            meet(off, up);
        }
    }
    if !(out > weld) {
        return None;
    }
    // From the floor up to where it touches, flat sides on the air's side of the arc.
    let up = |off: f64| radius - (radius * radius - (out - off) * (out - off)).max(0.0).sqrt();
    let whole = ((out + touch) / radius).clamp(0.0, 1.0).det_asin();
    let sides = arc_sides(radius, whole, bound).max(2);
    let mut p: Profile = Vec::new();
    for k in 0..=sides {
        let off = out - radius * (whole * k as f64 / sides as f64).det_sin();
        // Past the end of the floor there is nothing to leave it on.
        if off > 0.0 && over(off).is_none_or(|h| h < -4.0 * weld) {
            p.clear();
            continue;
        }
        p.push([off, up(off)]);
    }
    (p.len() > 1).then_some(p)
}

/// The heights over the floor to step the radius up in, from just over the floor to where the tool
/// (its own corner `corner`) reaches the wall again, so that no ridge over `ridge` stands on it
/// (all mm). None where the tool's corner is as big already.
pub fn steps(radius: f64, corner: f64, ridge: f64) -> Vec<f64> {
    let corner = corner.max(0.0);
    let more = radius - corner;
    if !(more > ridge && ridge > 0.0 && more.is_finite()) {
        return Vec::new();
    }
    let quarter = std::f64::consts::FRAC_PI_2;
    // The middle of the tool's corner goes up an arc of what is more. Two rounded cuts `apart` on it
    // leave apart^2 / 8 (1/corner - 1/radius) between them.
    let apart = if corner > 0.0 { (8.0 * ridge / (1.0 / corner - 1.0 / radius)).sqrt() } else { 0.0 };
    if apart > 2.0 * ridge {
        let n = ((more * quarter / apart).ceil().min(MOST_STEPS as f64) as usize).max(1);
        return (1..=n).map(|k| more * (1.0 - (quarter * k as f64 / n as f64).det_cos())).collect();
    }
    // Two sharp ones leave the step between them, `apart` times the sine and cosine of the arc's slope
    // there: next to nothing where it lies flat or stands upright. These leave the same all the way up,
    // half of `more / n`.
    let n = ((0.5 * more / ridge).ceil().min(MOST_STEPS as f64) as usize).max(1);
    (1..=n).map(|k| more * (1.0 - (1.0 - k as f64 / n as f64).max(0.0).sqrt())).collect()
}
