//! What the toolpaths of an earlier setup leave on a flat side of the part that a later setup's
//! vise closes on or that stands on its bed: the jaws and the zero are placed on the finished
//! side, so stock still on it puts them off by that much.
//!
//! By the toolpaths alone, on a few places over the side; the stock itself is not cut.

use solidcraft_cam_model::{MoveKind, Tool, ToolKind, Toolpath};
use solidcraft_math::{Vec3, Vec3Geom};

/// Stock no thicker than this, mm, is a side cut to size (.0004 in).
pub const CUT_TO_SIZE: f64 = 0.01;
/// A tool further from the side than this, mm, leaves nothing worth telling apart from the bar.
const FAR: f64 = 25.4;
/// Squareness of a tool to a side it cuts with its end or its flank.
const SQUARE: f64 = 1e-6;
/// The least straight pieces an arc is looked at as.
const ARC_STEPS: usize = 48;

/// A place on the side, with the least stock a toolpath leaves on it, mm (infinite: none cuts it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub at: Vec3,
    pub left: f64,
}

impl Spot {
    #[must_use]
    pub fn uncut(at: Vec3) -> Spot {
        Spot { at, left: f64::INFINITY }
    }
}

/// Whether the end and flank of `kind` leave the flat they pass, as a mill's do.
fn mills_flat(kind: ToolKind) -> bool {
    matches!(kind, ToolKind::FlatEndMill | ToolKind::BallEndMill | ToolKind::BullNoseEndMill | ToolKind::FaceMill | ToolKind::SlotMill)
}

/// Lowers what is left on each of `spots`, places of one flat side facing `out` (unit), by what
/// `path`, cut with `tool`, takes off it. All in the toolpath's own frame.
pub fn take_off(spots: &mut [Spot], out: Vec3, path: &Toolpath, tool: &Tool) {
    let r = tool.diameter / 2.0;
    if !mills_flat(tool.kind) || !(r > 0.0 && out.is_finite()) {
        return;
    }
    let mut from: Option<Vec3> = None;
    for m in &path.moves {
        let to = Vec3::from(m.to);
        let start = from.replace(to);
        let (Some(a), axis) = (start, Vec3::from(m.axis)) else { continue };
        match &m.kind {
            MoveKind::Linear => pass(spots, out, (a, to), axis, r, tool),
            MoveKind::Arc { center, normal, ccw } if near_side(spots, out, (a, to), (Vec3::from(*center), Vec3::from(*normal)), r) => {
                let mut p = a;
                for q in arc_points(a, to, Vec3::from(*center), Vec3::from(*normal), *ccw) {
                    pass(spots, out, (p, q), axis, r, tool);
                    p = q;
                }
            }
            _ => {}
        }
    }
}

/// Whether an arc from `a` to `b` can come nearer the side than what is left on some spot: most are
/// nowhere near it, and following one takes as long as many straight moves.
fn near_side(spots: &[Spot], out: Vec3, (a, b): (Vec3, Vec3), (center, normal): (Vec3, Vec3), r: f64) -> bool {
    let (Some(side), Some(most)) = (spots.first().map(|s| s.at.dot(out)), spots.iter().map(|s| s.left).max_by(f64::total_cmp)) else { return false };
    // Its circle's furthest reach toward the side, or its end's on one that goes down.
    let over = normal.dot(out).clamp(-1.0, 1.0);
    let nearest = center.dot(out) - (a - center).len() * (1.0 - over * over).sqrt();
    nearest.min(a.dot(out)).min(b.dot(out)) - r - side <= most.min(FAR)
}

/// Points along an arc from `a` to `b`, `b` the last: halved until there are enough of them.
fn arc_points(a: Vec3, b: Vec3, center: Vec3, normal: Vec3, ccw: bool) -> Vec<Vec3> {
    let n = if ccw { normal } else { normal * -1.0 };
    let radius = (a - center).len();
    let on = |d: Vec3| (d.len() > 0.0).then(|| center + d * (radius / d.len()));
    // The middle of the arc between two points of it, the way it turns.
    let middle = |p: Vec3, q: Vec3| {
        let (u, w) = (p - center, q - center);
        let turn = n.cross(u).dot(w);
        let across = if turn.abs() <= 1e-9 * radius * radius {
            // Half a turn, or a whole one.
            if u.dot(w) < 0.0 { n.cross(u) } else { u * -1.0 }
        } else if turn > 0.0 {
            u + w
        } else {
            (u + w) * -1.0
        };
        // Any rise along the arc's axis is shared evenly.
        let rise = n * ((p + q) * 0.5 - center).dot(n);
        on(across - n * across.dot(n)).map(|m| m + rise)
    };
    let mut points = vec![a, b];
    while points.len() <= ARC_STEPS {
        let mut next = Vec::with_capacity(points.len() * 2);
        for w in points.windows(2) {
            if let [p, q] = w {
                next.push(*p);
                next.extend(middle(*p, *q));
            }
        }
        next.push(b);
        if next.len() == points.len() {
            break;
        }
        points = next;
    }
    points.split_off(1)
}

/// One straight cutting move over the spots.
fn pass(spots: &mut [Spot], out: Vec3, (a, b): (Vec3, Vec3), axis: Vec3, r: f64, tool: &Tool) {
    let up = axis.dot(out);
    let by_end = up > 1.0 - SQUARE;
    if !by_end && up.abs() > SQUARE {
        return;
    }
    let reach = if by_end { 0.0 } else { r };
    // The spots are of one flat side: most moves are nowhere near it.
    let Some(side) = spots.first().map(|s| s.at.dot(out)) else { return };
    if a.dot(out).min(b.dot(out)) - reach - side > FAR {
        return;
    }
    let along = b - a;
    let long = along.dot(along);
    for s in spots.iter_mut() {
        // The nearest the tool's middle comes to the spot, looking square at the side.
        let off = |p: Vec3| {
            let d = p - s.at;
            d - out * d.dot(out)
        };
        let share = if by_end {
            let flat = along - out * along.dot(out);
            let l = flat.dot(flat);
            if l > 0.0 { (-off(a).dot(flat) / l).clamp(0.0, 1.0) } else { 0.0 }
        } else {
            // The flank touches a line along the tool: the spot is passed where the tool's middle
            // is beside it.
            let t = out.cross(axis);
            let (at, by) = (off(a).dot(t), along.dot(t));
            if by == 0.0 || long == 0.0 {
                continue;
            }
            let share = -at / by;
            if !(0.0..=1.0).contains(&share) {
                continue;
            }
            share
        };
        let p = a + along * share;
        let left = (p - s.at).dot(out) - reach;
        if !(left < s.left && left <= FAR) {
            continue;
        }
        // Along the part's other side the tool never meets this one.
        if !by_end && left <= -2.0 * r {
            continue;
        }
        let covers = if by_end {
            let o = off(p);
            o.dot(o) <= r * r
        } else {
            let deep = (s.at - p).dot(axis);
            (tool.corner_radius - CUT_TO_SIZE..=tool.flute_length + CUT_TO_SIZE).contains(&deep)
        };
        if covers {
            s.left = left.max(0.0);
        }
    }
}

/// What is left on a side by its `spots`: the most on any of them, since that is where a jaw or the
/// bed touches; `Some(0.0)` when all are cut to size, `None` when no toolpath comes near one.
#[must_use]
pub fn left(spots: &[Spot]) -> Option<f64> {
    let most = spots.iter().map(|s| s.left).max_by(f64::total_cmp)?;
    if most <= CUT_TO_SIZE {
        return Some(0.0);
    }
    most.is_finite().then_some(most)
}
