//! A toolpath's figures and its drawn polylines: lengths at feed and at rapid (arcs and helices
//! measured along the curve), time at feed, holes, the Z reached; and the moves as polylines for
//! display. Read from a finished [`Toolpath`] alone, in its own frame, so the workspace, the setup
//! sheet and the simulation all count the same way.
//!
//! Moves are taken in order from the first one's end (the tool's place before the toolpath is not
//! part of it). A canned cycle goes from the move before to its R plane at rapid, down to the
//! hole's bottom at feed and back to the R plane at rapid, where the next move starts. Engraved
//! text counts and draws as its `strokes` (rapids and moves at feed in the same frame), which is
//! the path a control without an engraving cycle runs and close to one with it.

use std::borrow::Cow;
use std::f64::consts::TAU;

use solidcraft_cam_model::{Move, MoveKind, Toolpath};

type P = [f64; 3];

/// The moves as the tool follows them: engraved text replaced by its strokes (only their rapid
/// and linear moves, the only kinds a stroke may hold), and a probe cycle by its expanded path
/// (cam-model `Move::probe_path`: lines out to each touch's full overtravel and back). A probe
/// cycle whose values make no path is left out, as an unreadable move is.
/// Each comes with the index of the move of `moves` it draws.
fn followed(moves: &[Move]) -> Vec<(usize, Cow<'_, Move>)> {
    let mut out = Vec::with_capacity(moves.len());
    for (i, m) in moves.iter().enumerate() {
        match &m.kind {
            MoveKind::TextEngrave { strokes, .. } => {
                out.extend(strokes.iter().filter(|s| matches!(s.kind, MoveKind::Rapid | MoveKind::Linear)).map(|s| (i, Cow::Borrowed(s))));
            }
            MoveKind::Probe { .. } => {
                if let Some(Ok(path)) = m.probe_path() {
                    out.push((i, Cow::Owned(Move { kind: MoveKind::Linear, ..m.clone() })));
                    out.extend(path.into_iter().map(|p| (i, Cow::Owned(p))));
                }
            }
            _ => out.push((i, Cow::Borrowed(m))),
        }
    }
    out
}

fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn scale(a: P, k: f64) -> P {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: P, b: P) -> P {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn len(a: P) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: P) -> Option<P> {
    let l = len(a);
    (l.is_finite() && l > 1e-12).then(|| scale(a, 1.0 / l))
}

/// An arc move from `from`, worked out: the angle it sweeps (radians, positive; a move ending
/// where it starts is a whole turn), its radius in the arc's plane, its rise along the normal,
/// the start's direction from the axis and the unit normal. `None` for an arc of no radius or a
/// normal of no length.
struct Sweep {
    angle: f64,
    radius: f64,
    rise: f64,
    start: P,
    normal: P,
}

fn sweep(from: P, to: P, center: P, normal: P, ccw: bool) -> Option<Sweep> {
    let n = unit(normal)?;
    let u = sub(from, center);
    let v = sub(to, center);
    let up = sub(u, scale(n, dot(u, n)));
    let vp = sub(v, scale(n, dot(v, n)));
    let r = len(up);
    if !(r.is_finite() && r > 1e-12) {
        return None;
    }
    let mut a = dot(n, cross(up, vp)).atan2(dot(up, vp));
    if !ccw {
        a = -a;
    }
    if a <= 1e-12 {
        a += TAU;
    }
    Some(Sweep { angle: a, radius: r, rise: dot(sub(to, from), n), start: up, normal: n })
}

/// A toolpath's figures (mm, seconds).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Figures {
    /// Moves in the toolpath, sections included.
    pub moves: usize,
    /// Length moved at feed, arcs and helices along the curve, cycles down to the bottom.
    pub cutting_length: f64,
    /// Length moved at rapid, cycles' returns included.
    pub rapid_length: f64,
    /// Holes made by canned cycles.
    pub holes: usize,
    /// Time at feed: each move's length over its feed. Rapids are left out (their time depends on
    /// the machine); a move with no usable feed counts no time.
    pub feed_time_s: f64,
    /// The lowest and highest Z the tool tip reaches (0 for a toolpath with no moves).
    pub z_min: f64,
    pub z_max: f64,
}

/// The figures of `t`.
pub fn figures(t: &Toolpath) -> Figures {
    let mut f = Figures { moves: t.moves.len(), z_min: f64::INFINITY, z_max: f64::NEG_INFINITY, ..Default::default() };
    let reach = |f: &mut Figures, z: f64| {
        if z.is_finite() {
            f.z_min = f.z_min.min(z);
            f.z_max = f.z_max.max(z);
        }
    };
    let mut at: Option<P> = None;
    for (_, m) in followed(&t.moves) {
        let time = |l: f64| if m.feed.is_finite() && m.feed > 0.0 { l / m.feed * 60.0 } else { 0.0 };
        match &m.kind {
            // A probe cycle is already its expanded lines (`followed`).
            MoveKind::Section { .. } | MoveKind::Compensation { .. } | MoveKind::TextEngrave { .. } | MoveKind::Probe { .. } => continue,
            // A Manual NC entry moves nothing here; where the tool is after it is not known.
            MoveKind::Manual { .. } => {
                at = None;
                continue;
            }
            MoveKind::Rapid => {
                if let Some(p) = at {
                    f.rapid_length += len(sub(m.to, p));
                }
            }
            MoveKind::Linear | MoveKind::ProbeMove => {
                if let Some(p) = at {
                    let l = len(sub(m.to, p));
                    f.cutting_length += l;
                    f.feed_time_s += time(l);
                }
            }
            MoveKind::Arc { center, normal, ccw } => {
                if let Some(p) = at {
                    let l = match sweep(p, m.to, *center, *normal, *ccw) {
                        Some(s) => ((s.radius * s.angle).powi(2) + s.rise * s.rise).sqrt(),
                        None => len(sub(m.to, p)),
                    };
                    f.cutting_length += l;
                    f.feed_time_s += time(l);
                }
            }
            MoveKind::Cycle { depth, retract, .. } => {
                let axis = unit(m.axis).unwrap_or([0.0, 0.0, 1.0]);
                let r_plane = [m.to[0], m.to[1], *retract];
                if let Some(p) = at {
                    f.rapid_length += len(sub(r_plane, p));
                }
                let bottom = sub(m.to, scale(axis, *depth));
                let down = len(sub(bottom, r_plane));
                f.cutting_length += down;
                f.feed_time_s += time(down);
                f.rapid_length += down;
                f.holes += 1;
                reach(&mut f, bottom[2]);
                reach(&mut f, *retract);
                // G98: back up to the height the tool came in at.
                let back = match at {
                    Some(p) if p[2] > *retract => [r_plane[0], r_plane[1], p[2]],
                    _ => r_plane,
                };
                f.rapid_length += back[2] - r_plane[2];
                at = Some(back);
                continue;
            }
        }
        reach(&mut f, m.to[2]);
        at = Some(m.to);
    }
    if !f.z_min.is_finite() {
        f.z_min = 0.0;
        f.z_max = 0.0;
    }
    f
}

/// One drawn piece of a toolpath: points in the toolpath's frame (mm).
#[derive(Clone, Debug, PartialEq)]
pub struct Polyline {
    /// At rapid (drawn dashed) rather than at feed.
    pub rapid: bool,
    /// The feed of its moves (mm/min); 0 for a rapid. A change of feed starts a new polyline,
    /// so a drawing can colour each by its feed.
    pub feed: f64,
    pub points: Vec<P>,
    /// For each point, the index in the toolpath's `moves` of the move that draws the piece
    /// ending there (the first point carries the first piece's move), so a picked piece names its
    /// move. An engraving's strokes carry the engraving move's index.
    pub moves: Vec<usize>,
}

/// Pieces of a drawn arc: one per this angle at most (radians).
const ARC_STEP: f64 = TAU / 72.0;
/// Most pieces one drawn arc has.
const MAX_ARC_PIECES: usize = 256;

/// The moves of `t` as polylines for display, rapids apart from moves at feed, consecutive moves
/// of one kind joined. Arcs are drawn in pieces whose ends lie on the arc; each move ends exactly
/// at its `to`. Stops adding once `max_points` points are drawn.
pub fn polylines(t: &Toolpath, max_points: usize) -> Vec<Polyline> {
    let mut out: Vec<Polyline> = Vec::new();
    let mut drawn = 0usize;
    let mut push = |out: &mut Vec<Polyline>, index: usize, rapid: bool, feed: f64, pts: Vec<P>| {
        let feed = if rapid || !feed.is_finite() { 0.0 } else { feed.max(0.0) };
        if drawn >= max_points || pts.len() < 2 {
            return;
        }
        drawn += pts.len();
        match out.last_mut() {
            Some(last) if last.rapid == rapid && last.feed == feed && last.points.last() == pts.first() => {
                last.moves.extend(std::iter::repeat_n(index, pts.len() - 1));
                last.points.extend(pts.into_iter().skip(1))
            }
            _ => out.push(Polyline { rapid, feed, moves: vec![index; pts.len()], points: pts }),
        }
    };
    let mut at: Option<P> = None;
    for (i, m) in followed(&t.moves) {
        match &m.kind {
            MoveKind::Section { .. } | MoveKind::Compensation { .. } | MoveKind::TextEngrave { .. } | MoveKind::Probe { .. } => continue,
            // A Manual NC entry moves nothing here; where the tool is after it is not known.
            MoveKind::Manual { .. } => {
                at = None;
                continue;
            }
            MoveKind::Rapid | MoveKind::Linear | MoveKind::ProbeMove => {
                if let Some(p) = at {
                    push(&mut out, i, matches!(m.kind, MoveKind::Rapid), m.feed, vec![p, m.to]);
                }
            }
            MoveKind::Arc { center, normal, ccw } => {
                if let Some(p) = at {
                    match sweep(p, m.to, *center, *normal, *ccw) {
                        Some(s) => {
                            let pieces = ((s.angle / ARC_STEP).ceil() as usize).clamp(2, MAX_ARC_PIECES);
                            let base = add(*center, scale(s.normal, dot(sub(p, *center), s.normal)));
                            let side = cross(s.normal, s.start);
                            let sign = if *ccw { 1.0 } else { -1.0 };
                            let mut pts: Vec<P> = (0..=pieces)
                                .map(|i| {
                                    let k = i as f64 / pieces as f64;
                                    let phi = sign * s.angle * k;
                                    add(add(base, add(scale(s.start, phi.cos()), scale(side, phi.sin()))), scale(s.normal, s.rise * k))
                                })
                                .collect();
                            if let Some(last) = pts.last_mut() {
                                *last = m.to;
                            }
                            push(&mut out, i, false, m.feed, pts);
                        }
                        None => push(&mut out, i, false, m.feed, vec![p, m.to]),
                    }
                }
            }
            MoveKind::Cycle { depth, retract, .. } => {
                let axis = unit(m.axis).unwrap_or([0.0, 0.0, 1.0]);
                let r_plane = [m.to[0], m.to[1], *retract];
                if let Some(p) = at {
                    push(&mut out, i, true, 0.0, vec![p, r_plane]);
                }
                push(&mut out, i, false, m.feed, vec![r_plane, sub(m.to, scale(axis, *depth))]);
                // G98: the tool goes back up to the height it came in at, then across.
                let back = match at {
                    Some(p) if p[2] > *retract => [r_plane[0], r_plane[1], p[2]],
                    _ => r_plane,
                };
                if back != r_plane {
                    push(&mut out, i, true, 0.0, vec![r_plane, back]);
                }
                at = Some(back);
                continue;
            }
        }
        at = Some(m.to);
    }
    out
}
