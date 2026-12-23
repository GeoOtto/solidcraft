//! A toolpath's moves as straight spans of tool motion, and poses sampled along them.
//!
//! Arcs become chords within a stated tolerance (helical arcs climb evenly along their normal). A
//! canned cycle becomes what the control does: a rapid across to above the hole (moving square to
//! the tool axis first, then along it) to the retract plane, a feed to the bottom, a rapid back to
//! the retract plane. A cycle's `to` is the hole's top, its `depth` the distance below `to` along
//! the tool axis and its `retract` the absolute Z of the R plane in the toolpath's frame (the
//! cycle runs along the tool axis through `to`, so the R point is where that line reaches it).
//! The tool axis turns between two moves' axes by normalised interpolation.

use serde::{Deserialize, Serialize};
use solidcraft_cam_model::{Move, MoveKind, Toolpath};
use solidcraft_math::{Rigid3, Vec3, Vec3Geom};

use crate::{MAX_POSES, SimError};

/// Where the tool is: its tip and its unit axis (tip to shank), during move `move_index`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pose {
    pub move_index: usize,
    pub tip: Vec3,
    pub axis: Vec3,
    pub rapid: bool,
}

/// A straight piece of motion inside one move.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Span {
    pub move_index: usize,
    pub from: Vec3,
    pub to: Vec3,
    pub axis_from: Vec3,
    pub axis_to: Vec3,
    pub rapid: bool,
    /// mm/min for a feed span; 0 for a rapid.
    pub feed: f64,
}

impl Span {
    /// The pose a fraction `t` (0..=1) along the span.
    #[must_use]
    pub fn at(&self, t: f64) -> Pose {
        let axis = self.axis_from.lerp(self.axis_to, t).normalized().unwrap_or(self.axis_to);
        Pose { move_index: self.move_index, tip: self.from.lerp(self.to, t), axis, rapid: self.rapid }
    }

    /// Whether the axis stays the same over the span.
    #[must_use]
    pub fn fixed_axis(&self) -> bool {
        (self.axis_from - self.axis_to).len2() < 1e-20
    }

    #[must_use]
    pub fn length(&self) -> f64 {
        self.from.dist(self.to)
    }
}

fn point(index: usize, v: [f64; 3]) -> Result<Vec3, SimError> {
    let p = Vec3::new(v[0], v[1], v[2]);
    if p.x.is_finite() && p.y.is_finite() && p.z.is_finite() && p.len() < 1.0e7 {
        Ok(p)
    } else {
        Err(SimError::Move { index, why: format!("the point {v:?} is not a finite position on a machine") })
    }
}

fn unit(index: usize, v: [f64; 3]) -> Result<Vec3, SimError> {
    point(index, v)?.normalized().ok_or_else(|| SimError::Move { index, why: format!("the tool axis {v:?} has no direction") })
}

/// Where a cycle along `axis` through the hole top `to` meets the R plane at Z `r_plane`.
///
/// # Errors
/// [`SimError::Move`] for an axis that never rises in Z, or an R plane below the hole top.
pub(crate) fn r_point(index: usize, to: Vec3, axis: Vec3, r_plane: f64) -> Result<Vec3, SimError> {
    if !(axis.z > 1e-9) {
        return Err(SimError::Move {
            index,
            why: format!(
                "a cycle's tool axis must rise in Z to reach its R plane, not {axis:?}: give a 3+2 cycle in its work plane (Toolpath.work_plane), where the axis is +Z"
            ),
        });
    }
    if r_plane < to.z - 1e-9 {
        return Err(SimError::Move { index, why: format!("the R plane Z {r_plane} is below the hole top Z {}", to.z) });
    }
    Ok(to + axis * ((r_plane - to.z) / axis.z))
}

/// The toolpath as straight spans in its setup's WCS. `start` is where the tool is before the first
/// move (a pose with axis +Z), in the toolpath's own frame; without one the first move's end is
/// taken as the start and that move sweeps nothing, except a first cycle, which is drilled from
/// its R plane as the posts begin it.
///
/// A 3+2 toolpath (`work_plane` set) is followed in its work plane, where its moves and its
/// cycles' R plane are given, and every span is then placed in the WCS by the plane's frame
/// (origin, X, Z; Y = Z × X): a rigid motion, so the spans stay straight and exact.
///
/// # Errors
/// [`SimError::Move`] for a non-finite point, a zero axis, a degenerate arc or a negative cycle
/// depth; [`SimError::Option`] for a bad `chord_tol` or a work plane whose axes are not unit and
/// square; [`SimError::TooMuchWork`] past [`MAX_POSES`] spans.
pub fn spans(toolpath: &Toolpath, start: Option<[f64; 3]>, chord_tol: f64) -> Result<Vec<Span>, SimError> {
    let (spans, left_out) = spans_through(toolpath, start, chord_tol)?;
    match left_out.into_iter().next() {
        Some(MoveLeftOut { move_index, why }) => Err(SimError::Move { index: move_index, why }),
        None => Ok(spans),
    }
}

/// A move a run could not follow or check, and why in plain words. The run went on past it: the
/// tool is taken to be at the move's end when that is a place (else the next move that says where
/// the tool is is left out too), and nothing the move did is cut, checked or shown.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MoveLeftOut {
    pub move_index: usize,
    pub why: String,
}

/// As [`spans`], but a move that cannot be followed (a non-finite point, a zero axis, a bad arc
/// or cycle, an arc too fine to follow) does not end the toolpath: it is listed, left out, and the
/// moves after it are followed (George's rule, 2026-12-08: a run goes to the end and marks every
/// problem).
///
/// # Errors
/// [`SimError::Option`] for a bad `chord_tol`, start or work plane, and
/// [`SimError::TooMuchWork`] past [`MAX_POSES`] spans: then nothing can be followed.
pub fn spans_through(toolpath: &Toolpath, start: Option<[f64; 3]>, chord_tol: f64) -> Result<(Vec<Span>, Vec<MoveLeftOut>), SimError> {
    let (mut out, left_out) = spans_in_frame(toolpath, start, chord_tol)?;
    if let Some((o, x, z)) = toolpath.work_plane {
        let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
        let (o, x, z) = (v(o), v(x), v(z));
        let y = z.cross(x);
        let frame = Rigid3::frame(o, x, y).ok_or_else(|| SimError::Option {
            name: "work_plane",
            why: format!("its X {x:?} and Z {z:?} are not unit vectors square to each other"),
        })?;
        for s in &mut out {
            s.from = frame.point(s.from);
            s.to = frame.point(s.to);
            s.axis_from = frame.vector(s.axis_from);
            s.axis_to = frame.vector(s.axis_to);
        }
    }
    Ok((out, left_out))
}

/// [`spans`] in the toolpath's own frame (its work plane for a 3+2 toolpath).
fn spans_in_frame(toolpath: &Toolpath, start: Option<[f64; 3]>, chord_tol: f64) -> Result<(Vec<Span>, Vec<MoveLeftOut>), SimError> {
    let chord_tol = crate::positive("chord_tol", chord_tol)?;
    // `moves` is always the tool-centre path, a Control toolpath's too (its posted profile rides
    // in `control_profile`, which only the post reads); markers must still sit where the post
    // would accept them, so a hand-edited toolpath is refused here as well.
    solidcraft_cam_model::compensation_spans(&toolpath.moves).map_err(|why| SimError::Move { index: 0, why })?;
    if let Some(profile) = &toolpath.control_profile {
        solidcraft_cam_model::check_control_profile(&toolpath.moves, profile).map_err(|why| SimError::Move { index: 0, why })?;
    }
    let mut out: Vec<Span> = Vec::new();
    let mut left_out: Vec<MoveLeftOut> = Vec::new();
    // `moves` is always the tool-centre path, a Control toolpath's too (its posted profile rides
    // in `control_profile`, which only the post reads); markers must still sit where the post
    // would accept them, so a hand-edited toolpath is named here as well. The run goes on (George's
    // rule, 2026-12-08), listing it first; `spans` refuses it.
    if let Err(why) = solidcraft_cam_model::compensation_spans(&toolpath.moves) {
        left_out.push(MoveLeftOut { move_index: 0, why });
    }
    if let Some(profile) = &toolpath.control_profile
        && let Err(why) = solidcraft_cam_model::check_control_profile(&toolpath.moves, profile)
    {
        left_out.push(MoveLeftOut { move_index: 0, why });
    }
    let mut at: Option<(Vec3, Vec3)> = match start {
        Some(s) => Some((point(0, s)?, Vec3::Z)),
        None => None,
    };
    // Whether the move before could not be followed, so the tool's place is unknown.
    let mut lost = false;
    let first_move = toolpath.moves.iter().position(|m| !m.kind.is_marker());
    for (index, m) in toolpath.moves.iter().enumerate() {
        let mut spans = Vec::new();
        // A toolpath that begins with a cycle: the posts write `G43 Z<R>` there, so the cycle's
        // initial level (where G98 returns) is its R plane.
        let first_cycle = first_move == Some(index) && matches!(m.kind, MoveKind::Cycle { .. });
        match follow(index, m, at, first_cycle, chord_tol, &mut spans) {
            Ok(next) => {
                if lost && at.is_none() && !m.kind.is_marker() && next.is_some() {
                    // The first move after a lost place only says where the tool is again.
                    left_out.push(MoveLeftOut {
                        move_index: index,
                        why: "the move before it could not be followed, so where this move starts is not known".into(),
                    });
                    lost = false;
                }
                if out.len() + spans.len() > MAX_POSES {
                    return Err(SimError::TooMuchWork(format!("more than {MAX_POSES} spans")));
                }
                out.extend(spans);
                at = next;
            }
            Err(SimError::Move { why, .. }) | Err(SimError::TooMuchWork(why)) => {
                left_out.push(MoveLeftOut { move_index: index, why });
                // Go on from where the move ends when that is a place; else from the next move's end.
                at = point(index, m.to).ok().zip(unit(index, m.axis).ok());
                if !matches!(m.kind, MoveKind::Arc { .. } | MoveKind::Linear | MoveKind::Rapid | MoveKind::ProbeMove) {
                    // A cycle ends at its R plane, an engraving or a probe cycle at its own last
                    // point: none of them is the move's `to`.
                    at = None;
                }
                lost = at.is_none();
            }
            Err(e) => return Err(e),
        }
    }
    Ok((out, left_out))
}

/// One move's spans pushed onto `out`, and where the tool is after it. `first_cycle`: the move is
/// a cycle that begins the toolpath (its initial level is its R plane).
fn follow(
    index: usize,
    m: &Move,
    mut at: Option<(Vec3, Vec3)>,
    first_cycle: bool,
    chord_tol: f64,
    out: &mut Vec<Span>,
) -> Result<Option<(Vec3, Vec3)>, SimError> {
    let push = |out: &mut Vec<Span>, span: Span| -> Result<(), SimError> {
        if span.from != span.to || span.axis_from != span.axis_to {
            out.push(span);
        }
        Ok(())
    };
    if m.kind.is_marker() {
        return Ok(at);
    }
    // A probe cycle runs as its expanded path (cam-model `Move::probe_path`): every move the
    // stylus can make, each touch to its full overtravel, never only the nominal touch.
    if let Some(path) = m.probe_path() {
        let path = path.map_err(|why| SimError::Move { index, why })?;
        let to = point(index, m.to)?;
        let axis = unit(index, m.axis)?;
        let feed = |f: f64| if f.is_finite() && f > 0.0 { f } else { 0.0 };
        if let Some((from, axis_from)) = at {
            push(out, Span { move_index: index, from, to, axis_from, axis_to: axis, rapid: false, feed: feed(m.feed) })?;
        }
        let mut prev = to;
        for s in &path {
            let p = point(index, s.to)?;
            push(out, Span { move_index: index, from: prev, to: p, axis_from: axis, axis_to: axis, rapid: false, feed: feed(s.feed) })?;
            prev = p;
        }
        return Ok(Some((prev, axis)));
    }
    // A Manual NC entry: no motion of its own. Before it the post took Z to machine home and
    // stopped the spindle; where the tool is after it is not known here, so the next move
    // starts afresh (the program's join puts the tool at machine Z home between toolpaths).
    if matches!(m.kind, MoveKind::Manual { .. }) {
        return Ok(None);
    }
    // Engraved text runs as its strokes (cam-model: rapids and lines only, in this move's
    // frame); a control's own engraving cycle draws its own font, close to these.
    if let MoveKind::TextEngrave { strokes, .. } = &m.kind {
        for s in strokes {
            let rapid = match s.kind {
                MoveKind::Rapid => true,
                MoveKind::Linear => false,
                _ => return Err(SimError::Move { index, why: "a text engraving's strokes hold only rapids and lines".into() }),
            };
            let to = point(index, s.to)?;
            let axis = unit(index, s.axis)?;
            if let Some((from, axis_from)) = at {
                let feed = if !rapid && s.feed.is_finite() && s.feed > 0.0 { s.feed } else { 0.0 };
                push(out, Span { move_index: index, from, to, axis_from, axis_to: axis, rapid, feed })?;
            }
            at = Some((to, axis));
        }
        return Ok(at);
    }
    let to = point(index, m.to)?;
    let axis = unit(index, m.axis)?;
    // With no start, a cycle is still drilled, from its R plane.
    let at = match (at, &m.kind) {
        (None, MoveKind::Cycle { retract, .. }) if retract.is_finite() => Some((r_point(index, to, axis, *retract)?, axis)),
        _ => at,
    };
    let Some((from, axis_from)) = at else {
        return Ok(Some((to, axis)));
    };
    let feed = if m.feed.is_finite() && m.feed > 0.0 { m.feed } else { 0.0 };
    let span = |from: Vec3, to: Vec3, axis_from: Vec3, axis_to: Vec3, rapid: bool| Span {
        move_index: index,
        from,
        to,
        axis_from,
        axis_to,
        rapid,
        feed: if rapid { 0.0 } else { feed },
    };
    match &m.kind {
        MoveKind::Section { .. }
        | MoveKind::Compensation { .. }
        | MoveKind::TextEngrave { .. }
        | MoveKind::Probe { .. }
        | MoveKind::Manual { .. } => {}
        MoveKind::Rapid => push(out, span(from, to, axis_from, axis, true))?,
        // A protected probe move is a feed move the control stops on a touch.
        MoveKind::Linear | MoveKind::ProbeMove => push(out, span(from, to, axis_from, axis, false))?,
        MoveKind::Arc { center, normal, ccw } => {
            let c = point(index, *center)?;
            let n = unit(index, *normal)?;
            let (rs, re) = (from - c, to - c);
            let (hs, he) = (rs.dot(n), re.dot(n));
            let (ps, pe) = (rs - n * hs, re - n * he);
            let (radius, radius_end) = (ps.len(), pe.len());
            if !(radius > 1e-9) || (radius - radius_end).abs() > 1e-3 * radius.max(1.0) + 1e-6 {
                return Err(SimError::Move { index, why: format!("the arc's ends are {radius} and {radius_end} mm from its centre") });
            }
            let x = ps / radius;
            let y = n.cross(x);
            let end_angle = pe.dot(y).atan2(pe.dot(x));
            let mut sweep = if *ccw { end_angle.rem_euclid(std::f64::consts::TAU) } else { -(-end_angle).rem_euclid(std::f64::consts::TAU) };
            if sweep.abs() < 1e-12 {
                sweep = if *ccw { std::f64::consts::TAU } else { -std::f64::consts::TAU };
            }
            let step = 2.0 * (1.0 - (chord_tol / radius).min(1.0)).acos();
            let pieces = (sweep.abs() / step.max(1e-9)).ceil();
            if !(pieces < MAX_POSES as f64) {
                return Err(SimError::TooMuchWork(format!("an arc of radius {radius} mm at chord tolerance {chord_tol}")));
            }
            let pieces = (pieces as usize).max(1);
            let mut prev = from;
            for i in 1..=pieces {
                let t = i as f64 / pieces as f64;
                let ang = sweep * t;
                let p = if i == pieces { to } else { c + (x * ang.cos() + y * ang.sin()) * radius + n * (hs + (he - hs) * t) };
                let a0 = axis_from.lerp(axis, (i - 1) as f64 / pieces as f64).normalized().unwrap_or(axis);
                let a1 = axis_from.lerp(axis, t).normalized().unwrap_or(axis);
                push(out, span(prev, p, a0, a1, false))?;
                prev = p;
            }
        }
        MoveKind::Cycle { depth, retract, .. } => {
            if !(depth.is_finite() && *depth >= 0.0 && retract.is_finite()) {
                return Err(SimError::Move { index, why: format!("cycle depth {depth} and R plane {retract} are not lengths") });
            }
            let r_plane = r_point(index, to, axis, *retract)?;
            let bottom = to - axis * *depth;
            // Across, square to the axis, then down to the retract plane.
            let across = from + (r_plane - from) - axis * (r_plane - from).dot(axis);
            push(out, span(from, across, axis_from, axis, true))?;
            push(out, span(across, r_plane, axis, axis, true))?;
            push(out, span(r_plane, bottom, axis, axis, false))?;
            push(out, span(bottom, r_plane, axis, axis, true))?;
            // The posts write cycles with G98: the tool goes back up to the height it came in
            // at, then across to the next hole (never a diagonal from the R plane). This
            // mirrors the posts' start of a toolpath (`G43 Z<R>` when the first move is a
            // cycle, so that cycle's level is its R plane): whoever changes one changes the
            // other (Vera, #208).
            let rise = if first_cycle { 0.0 } else { (from - r_plane).dot(axis) };
            if rise > 0.0 {
                let up = r_plane + axis * rise;
                push(out, span(r_plane, up, axis, axis, true))?;
                return Ok(Some((up, axis)));
            }
            return Ok(Some((r_plane, axis)));
        }
    }
    Ok(Some((to, axis)))
}

/// Poses along the toolpath at most `step` mm apart (by tip travel and by the axis's turn times
/// `reach`, the tool's length, so no point of the tool moves more than about `step` between two
/// poses). Every span's end is a pose.
///
/// # Errors
/// As [`spans`], and [`SimError::TooMuchWork`] past [`MAX_POSES`] poses.
pub fn poses(toolpath: &Toolpath, start: Option<[f64; 3]>, step: f64, chord_tol: f64, reach: f64) -> Result<Vec<Pose>, SimError> {
    let step = crate::positive("step", step)?;
    let reach = crate::finite("reach", reach)?.max(0.0);
    let spans = spans(toolpath, start, chord_tol)?;
    let mut out = Vec::new();
    for s in &spans {
        let n = span_samples(s, step, reach)?;
        if out.len() + n > MAX_POSES {
            return Err(SimError::TooMuchWork(format!("more than {MAX_POSES} poses at step {step} mm")));
        }
        if out.is_empty() {
            out.push(s.at(0.0));
        }
        out.extend((1..=n).map(|i| s.at(i as f64 / n as f64)));
    }
    Ok(out)
}

/// How many pieces a span is cut into so that no point of a tool `reach` long moves more than
/// `step` per piece.
pub(crate) fn span_samples(s: &Span, step: f64, reach: f64) -> Result<usize, SimError> {
    let turn = s.axis_from.dot(s.axis_to).clamp(-1.0, 1.0).acos();
    let travel = s.length() + turn * reach;
    let n = (travel / step).ceil();
    if !(n < MAX_POSES as f64) {
        return Err(SimError::TooMuchWork(format!("move {} needs more than {MAX_POSES} poses at step {step} mm", s.move_index)));
    }
    Ok((n as usize).max(1))
}
