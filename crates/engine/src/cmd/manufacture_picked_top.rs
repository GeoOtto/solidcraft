//! Where the stock stands inside the faces and edges a pocket or 2D Adaptive is picked by. The part's
//! highest point says nothing of it: beside a tall boss, the stock an earlier toolpath took down to the
//! flange stands far under it, and the tool ramped down to it through air.

use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::Setup;

use super::manufacture_surface::StockLeft;
use super::manufacture_toolpath::{Frame, RefKind, locate};

/// A line as seen along the tool: from, to.
type Line = ([f64; 2], [f64; 2]);

/// The most places across the picks the stock is read at.
const ACROSS: f64 = 60.0;
/// Ends this close (mm) meet.
const MEET: f64 = 0.01;
/// Two heights this close (mm) are the same.
const SAME: f64 = 1e-3;

/// The outlines `picks` close, one list of lines each: a face's edges, and all the picked edges
/// together. One that doesn't close is left out.
pub(super) fn loops(st: &ModelState, setup: &Setup, frame: &Frame, picks: &[String]) -> Vec<Vec<Line>> {
    let mut out = Vec::new();
    let mut edges = Vec::new();
    for pick in picks {
        if let Ok((b, face)) = locate(st, &setup.part_bodies, pick, RefKind::Face) {
            let all = b.edge_points();
            let of_face = all.iter().filter(|(faces, _)| faces.iter().any(|f| *f as usize == face));
            out.push(of_face.flat_map(|(_, pts)| lines(pts, frame)).collect());
        } else if let Ok((b, edge)) = locate(st, &setup.part_bodies, pick, RefKind::Edge)
            && let Some((_, pts)) = b.edge_points().get(edge)
        {
            edges.extend(lines(pts, frame));
        }
    }
    out.push(edges);
    out.retain(|soup| closes(soup));
    out
}

fn lines(pts: &[solidcraft_math::Vec3], frame: &Frame) -> Vec<Line> {
    let at = |p: &solidcraft_math::Vec3| {
        let q = frame.point_in([p.x, p.y, p.z]);
        [q[0], q[1]]
    };
    pts.windows(2).filter_map(|w| Some((at(w.first()?), at(w.get(1)?)))).filter(|(a, b)| a != b).collect()
}

/// Whether every end meets another, so that inside can be told from outside.
fn closes(soup: &[Line]) -> bool {
    let mut ends: Vec<[f64; 2]> = soup.iter().flat_map(|(a, b)| [*a, *b]).collect();
    if ends.is_empty() {
        return false;
    }
    ends.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let mut met = vec![false; ends.len()];
    for i in 0..ends.len() {
        if met[i] {
            continue;
        }
        let near = (i + 1..ends.len())
            .take_while(|&j| ends[j][0] - ends[i][0] <= MEET)
            .filter(|&j| !met[j] && (ends[j][1] - ends[i][1]).abs() <= MEET)
            .min_by(|&j, &k| apart(ends[i], ends[j]).total_cmp(&apart(ends[i], ends[k])));
        let Some(j) = near else { return false };
        (met[i], met[j]) = (true, true);
    }
    true
}

fn apart(a: [f64; 2], b: [f64; 2]) -> f64 {
    let (x, y) = (a[0] - b[0], a[1] - b[1]);
    (x * x + y * y).sqrt()
}

/// How far `q` is from the line `l`.
fn off(q: [f64; 2], (a, b): Line) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let long = d[0] * d[0] + d[1] * d[1];
    let t = if long > 0.0 { (((q[0] - a[0]) * d[0] + (q[1] - a[1]) * d[1]) / long).clamp(0.0, 1.0) } else { 0.0 };
    apart(q, [a[0] + t * d[0], a[1] + t * d[1]])
}

fn inside(q: [f64; 2], soup: &[Line]) -> bool {
    let crossed = |(a, b): &&Line| (a[1] > q[1]) != (b[1] > q[1]) && q[0] < a[0] + (q[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
    soup.iter().filter(crossed).count() % 2 == 1
}

/// The highest `left` stands inside one of `loops`, clear of the walls round it, and how much of that can
/// be its own skin over a cut floor. `None` when nothing stands there, it can't be read, or `stopped`.
pub(super) fn top_inside(left: &StockLeft<'_>, loops: &[Vec<Line>], stopped: &dyn Fn() -> bool) -> Option<(f64, f64)> {
    use solidcraft_cam_toolpath::remaining::Remaining;
    let mut best: Option<f64> = None;
    for soup in loops {
        let ends = || soup.iter().flat_map(|(a, b)| [*a, *b]);
        let low = |k: usize| ends().map(|p| p[k]).fold(f64::INFINITY, f64::min);
        let high = |k: usize| ends().map(|p| p[k]).fold(f64::NEG_INFINITY, f64::max);
        let (lo, hi) = ([low(0), low(1)], [high(0), high(1)]);
        let step = ((hi[0] - lo[0]).max(hi[1] - lo[1]) / ACROSS).max(left.cell());
        if !(step.is_finite() && step > 0.0) {
            return None;
        }
        // All of a square is in its disc, so no spot inside goes unread but beside the walls.
        let r = std::f64::consts::FRAC_1_SQRT_2 * step;
        let clear = r + left.wall_skin() + 2.0 * left.cell();
        let n = |k: usize| ((hi[k] - lo[k]) / step).ceil().max(1.0) as usize;
        for i in 0..n(0) {
            if stopped() {
                return None;
            }
            for j in 0..n(1) {
                let q = [lo[0] + (i as f64 + 0.5) * step, lo[1] + (j as f64 + 0.5) * step];
                if inside(q, soup) && soup.iter().all(|l| off(q, *l) > clear) {
                    best = left.top_near(q[0], q[1], r).ok()?.into_iter().chain(best).reduce(f64::max);
                }
            }
        }
    }
    best.map(|top| (top, left.floor_skin()))
}

/// A wall to bore as the stock over it is read: its middle and radius, its own top, and for one that is
/// not round the places along it.
pub(super) struct Bored {
    at: [f64; 2],
    radius: f64,
    pub(super) top: f64,
    along: Vec<[f64; 2]>,
}

/// The walls `picks` name, each one's own top. One that can't be read is left out.
pub(super) fn bored_walls(st: &ModelState, setup: &Setup, frame: &Frame, picks: &[String]) -> Vec<Bored> {
    let wall = |pick: &String| {
        let (b, face) = locate(st, &setup.part_bodies, pick, RefKind::Face).ok()?;
        if let Ok((h, diameter)) = super::manufacture_toolpath::hole(frame, b, face, pick) {
            return Some(Bored { at: [h.at.x, h.at.y], radius: diameter / 2.0, top: h.top, along: Vec::new() });
        }
        let edges = b.edge_points();
        let of_face = edges.iter().filter(|(faces, _)| faces.iter().any(|f| *f as usize == face));
        let along: Vec<[f64; 3]> = of_face.flat_map(|(_, pts)| pts).map(|p| frame.point_in([p.x, p.y, p.z])).collect();
        let top = along.iter().map(|p| p[2]).reduce(f64::max)?;
        Some(Bored { at: [0.0; 2], radius: 0.0, top, along: along.into_iter().map(|p| [p[0], p[1]]).collect() })
    };
    picks.iter().filter_map(wall).collect()
}

/// The highest `left` stands over `walls`, to `outside` (mm) past them, and its skin; `Some(None)` where
/// nothing does, and `None` when it can't be read.
pub(super) fn top_over(left: &StockLeft<'_>, walls: &[Bored], outside: f64) -> Option<Option<(f64, f64)>> {
    use solidcraft_cam_toolpath::remaining::Remaining;
    let beside = left.wall_skin() + 2.0 * left.cell();
    let mut best: Option<f64> = None;
    let mut read = |[x, y]: [f64; 2], r: f64| -> Option<()> {
        best = left.top_near(x, y, r).ok()?.into_iter().chain(best).reduce(f64::max);
        Some(())
    };
    for w in walls {
        if w.along.is_empty() {
            read(w.at, (w.radius + if outside > 0.0 { outside } else { -beside }).max(left.cell()))?;
        }
        for at in &w.along {
            read(*at, beside)?;
        }
    }
    Some(best.map(|top| (top, left.floor_skin())))
}

/// `top`, or the flat of the part it is the skin (`skin`) over: a height read off the stock is never less
/// than there is, and a hair over the face that was cut.
pub(super) fn level_near(st: &ModelState, setup: &Setup, frame: &Frame, top: f64, skin: f64) -> f64 {
    let bodies = setup.part_bodies.iter().filter_map(|n| st.body(n));
    let near = |z: &f64| *z <= top + SAME && *z >= top - skin - SAME;
    let ends = bodies.flat_map(|b| {
        b.edge_points()
            .iter()
            .flat_map(|(_, pts)| pts.first().into_iter().chain(pts.last()).map(|p| frame.point_in([p.x, p.y, p.z])[2]))
            .collect::<Vec<_>>()
    });
    ends.filter(near).reduce(f64::max).unwrap_or(top)
}
