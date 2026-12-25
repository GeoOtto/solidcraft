//! Toolpath smoothing (plan `cam-plan/Plan - Toolpath smoothing (2026-12-06).md`): runs of short
//! feed lines are fitted with fewer lines and circular arcs that stay within a smoothing tolerance
//! of the original path, both ways (every fitted point within the tolerance of the original path,
//! and every original point, chords included, within it of the fitted move).
//!
//! Fitting moves the path, so no fitted move replaces the points under it until the strategy that
//! made the path proves it clear with its [`Guard`]. A refused move keeps the original moves of
//! its stretch exactly as they were. Rapids, plunges along the tool axis, canned cycles,
//! engraving, sections, feed changes and axis changes are never changed and always end a run; a
//! strategy marks its own boundaries (passes, levels, leads, links) with `keep_apart`.
//!
//! Arcs lie only in the toolpath frame's XY, XZ or YZ planes, which the post writes as G17, G18
//! and G19. Their ends are original points and their centres are the same distance from both.

use cad_geom::det::DetMath;
use solidcraft_cam_model::{Move, MoveKind, Toolpath};

/// A point in the toolpath's frame (mm).
pub type P = [f64; 3];

/// No arc with a radius under this (mm): a line is used instead.
pub const MIN_ARC_RADIUS: f64 = 0.25;
/// No arc with a radius over this (mm): a line is used instead.
pub const MAX_ARC_RADIUS: f64 = 5000.0;
/// No arc sweeping less than this (radians).
pub const MIN_ARC_SWEEP: f64 = 1.0e-3;
/// The most original points one fitted move replaces, so fitting stays quick on long runs.
pub const MAX_FIT_POINTS: usize = 4096;
/// The largest smoothing tolerance taken (mm), as the operation's check allows.
pub const MAX_TOLERANCE: f64 = 5.0;

/// A fitted circular arc from the move before it to `to`, about `center`, in the plane normal to
/// `normal` (a unit axis of the toolpath frame), counter-clockwise seen from +`normal` when `ccw`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arc {
    pub to: P,
    pub center: P,
    pub normal: P,
    pub ccw: bool,
}

impl Arc {
    /// The plane's axes: (u, v, out of plane), with u x v = +out, and whether `normal` points
    /// along +out. `None` when `normal` is not a unit axis.
    fn axes(&self) -> Option<(usize, usize, usize, bool)> {
        let c = (0..3).find(|&c| (self.normal[c].abs() - 1.0).abs() < 1.0e-12)?;
        if (0..3).any(|k| k != c && self.normal[k] != 0.0) {
            return None;
        }
        let (u, v) = plane_axes(c);
        Some((u, v, c, self.normal[c] > 0.0))
    }

    /// The radius, from the arc's start.
    pub fn radius(&self, from: P) -> f64 {
        dist(from, self.center)
    }

    /// The signed sweep from `from` to `to` (radians, positive counter-clockwise about +out),
    /// never zero and at most a full turn. `None` for an arc with no plane.
    pub fn sweep(&self, from: P) -> Option<f64> {
        let (u, v, _, plus) = self.axes()?;
        let a = (from[v] - self.center[v]).det_atan2(from[u] - self.center[u]);
        let b = (self.to[v] - self.center[v]).det_atan2(self.to[u] - self.center[u]);
        let ccw = self.ccw == plus;
        let tau = std::f64::consts::TAU;
        let mut s = (b - a).rem_euclid(tau);
        if ccw {
            if s == 0.0 {
                s = tau;
            }
            Some(s)
        } else {
            let mut s = s - tau;
            if s == -tau || s == 0.0 {
                s = -tau;
            }
            Some(s)
        }
    }

    /// Points along the arc from `from` (not included) to `to` (included, exactly), so that each
    /// chord between them sags at most `max_sag` from the arc. A guard checks these chords with
    /// the tool grown by the sag.
    pub fn points(&self, from: P, max_sag: f64) -> Vec<P> {
        let (Some((u, v, _, _)), Some(sweep)) = (self.axes(), self.sweep(from)) else {
            return vec![self.to];
        };
        // The radius in the plane: a helix's centre may stand at another height than its start.
        let r = (from[u] - self.center[u]).det_hypot(from[v] - self.center[v]);
        let sag = max_sag.max(1.0e-9);
        // A chord over angle phi sags r (1 - cos(phi / 2)).
        let phi = if sag >= r { std::f64::consts::PI } else { 2.0 * (1.0 - sag / r).det_acos() };
        let n = if phi > 0.0 { ((sweep.abs() / phi).ceil() as usize).clamp(1, 1 << 20) } else { 1 << 20 };
        let a = (from[v] - self.center[v]).det_atan2(from[u] - self.center[u]);
        let mut out = Vec::with_capacity(n);
        for k in 1..n {
            let t = a + sweep * k as f64 / n as f64;
            let mut p = from;
            p[u] = self.center[u] + r * t.det_cos();
            p[v] = self.center[v] + r * t.det_sin();
            out.push(p);
        }
        out.push(self.to);
        out
    }
}

/// The strategy's proof that a fitted move is clear. Each answers true only when the move is
/// proved clear of everything the strategy kept the tool off (the whole tool, holder included):
/// unknown, unproved or out of work means false, and the original points stay.
pub trait Guard {
    fn line(&self, from: P, to: P) -> bool;
    fn arc(&self, from: P, arc: &Arc) -> bool;
}

/// What a run of points became.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fitted {
    /// The original point at this index of the run, kept (a refused fit or nothing to fit).
    Kept(usize),
    Line(P),
    Arc(Arc),
}

/// Why smoothing stopped.
#[derive(Clone, Debug, PartialEq)]
pub enum SmoothError {
    /// The tolerance is not a number in (0, [`MAX_TOLERANCE`]].
    Tolerance(f64),
    Cancelled,
}

impl std::fmt::Display for SmoothError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SmoothError::Tolerance(t) => write!(f, "the smoothing tolerance {t} mm is not above 0 and at most {MAX_TOLERANCE} mm"),
            SmoothError::Cancelled => write!(f, "smoothing was stopped"),
        }
    }
}

impl std::error::Error for SmoothError {}

/// The smoothed moves: `fitted` new lines and arcs stand where `replaced` original moves were.
#[derive(Clone, Debug, PartialEq)]
pub struct Smoothed {
    pub moves: Vec<Move>,
    pub replaced: usize,
    pub fitted: usize,
}

fn plane_axes(c: usize) -> (usize, usize) {
    match c {
        0 => (1, 2),
        1 => (2, 0),
        _ => (0, 1),
    }
}

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn dist(a: P, b: P) -> f64 {
    dot(sub(a, b), sub(a, b)).sqrt()
}
fn finite(p: P) -> bool {
    p.iter().all(|v| v.is_finite())
}

fn check_tolerance(tolerance: f64) -> Result<(), SmoothError> {
    if tolerance.is_finite() && tolerance > 0.0 && tolerance <= MAX_TOLERANCE { Ok(()) } else { Err(SmoothError::Tolerance(tolerance)) }
}

/// Whether one line from `pts[i]` to `pts[j]` holds every point between within `tol`, both ways.
/// Exact: each point within `tol` of the line, and their projections on it running forward from
/// 0 to 1. Then every original chord crosses each plane square to the line within `tol` of it (a
/// mix of two points within `tol` of a line is within `tol` of it), so the line is within `tol`
/// of the original path and the path within `tol` of the line.
fn line_holds(pts: &[P], i: usize, j: usize, tol: f64) -> bool {
    let a = pts[i];
    let d = sub(pts[j], a);
    let l2 = dot(d, d);
    if !(l2 > 1.0e-24) {
        return false;
    }
    let mut last = 0.0;
    for p in &pts[i + 1..j] {
        let w = sub(*p, a);
        let t = dot(w, d) / l2;
        if !(t >= last && t <= 1.0) {
            return false;
        }
        last = t;
        let off = [w[0] - t * d[0], w[1] - t * d[1], w[2] - t * d[2]];
        if !(dot(off, off).sqrt() <= tol) {
            return false;
        }
    }
    true
}

/// The arc from `pts[i]` through the middle point to `pts[j]` in the plane normal to axis `c`, if
/// it holds every point and chord between within `tol`, both ways, and keeps the arc limits.
///
/// Exact as a bound: the points' angles about the centre run one way, and every original chord
/// stays within `tol` of the circle along its whole length. Then the arc point at any angle is
/// the circle's nearest point to the chord's crossing at that angle (within `tol`), and every
/// chord point is within `tol` of the arc at its own angle. Along a chord the distance to the
/// circle is at most the larger of its ends' plus `L^2 / (8 rho_min)`, how far the distance from
/// the centre can fall below its straight-line mix (`rho_min` the chord's least distance from the
/// centre, in the plane).
fn arc_holds(pts: &[P], i: usize, j: usize, c: usize, tol: f64) -> Option<Arc> {
    if j < i + 2 {
        return None;
    }
    let (a, b) = (pts[i], pts[j]);
    if (a[c] - b[c]).abs() > 1.0e-9 {
        return None;
    }
    let w = a[c];
    let (u, v) = plane_axes(c);
    let m = pts[(i + j) / 2];
    // Circumcentre of a, m, b in the plane.
    let (ax, ay) = (a[u], a[v]);
    let (bx, by) = (m[u] - ax, m[v] - ay);
    let (cx, cy) = (b[u] - ax, b[v] - ay);
    let det = 2.0 * (bx * cy - by * cx);
    if !(det.abs() > 1.0e-18) {
        return None;
    }
    let (b2, c2) = (bx * bx + by * by, cx * cx + cy * cy);
    let ux = (cy * b2 - by * c2) / det;
    let uy = (bx * c2 - cx * b2) / det;
    let mut center = a;
    center[u] = ax + ux;
    center[v] = ay + uy;
    center[c] = w;
    let r = dist(a, center);
    let r_end = dist(b, center);
    if !(r.is_finite() && (r - r_end).abs() <= 1.0e-6 && (MIN_ARC_RADIUS..=MAX_ARC_RADIUS).contains(&r) && r > 2.0 * tol) {
        return None;
    }
    let ccw = bx * cy - by * cx > 0.0;
    let sign = if ccw { 1.0 } else { -1.0 };
    let angle = |p: P| (p[v] - center[v]).det_atan2(p[u] - center[u]);
    let to_circle = |p: P| {
        let rho = ((p[u] - center[u]).det_powi(2) + (p[v] - center[v]).det_powi(2)).sqrt();
        ((p[c] - w).det_powi(2) + (rho - r).det_powi(2)).sqrt()
    };
    let pi = std::f64::consts::PI;
    let mut swept = 0.0;
    let mut prev = a;
    let mut prev_off = 0.0;
    for &p in &pts[i + 1..=j] {
        let mut d = (angle(p) - angle(prev)) * sign;
        if d <= -pi {
            d += 2.0 * pi;
        } else if d > pi {
            d -= 2.0 * pi;
        }
        if !(d >= 0.0) {
            return None;
        }
        swept += d;
        if swept > pi {
            return None;
        }
        let off = to_circle(p);
        // The chord's least distance from the centre, in the plane.
        let (ex, ey) = (p[u] - prev[u], p[v] - prev[v]);
        let (fx, fy) = (center[u] - prev[u], center[v] - prev[v]);
        let l2 = ex * ex + ey * ey;
        let t = if l2 > 0.0 { ((fx * ex + fy * ey) / l2).clamp(0.0, 1.0) } else { 0.0 };
        let rho_min = ((fx - t * ex).det_powi(2) + (fy - t * ey).det_powi(2)).sqrt();
        if !(rho_min > 0.0) {
            return None;
        }
        let bound = off.max(prev_off) + l2 / (8.0 * rho_min);
        if !(bound <= tol) {
            return None;
        }
        prev = p;
        prev_off = off;
    }
    if swept < MIN_ARC_SWEEP {
        return None;
    }
    let mut normal = [0.0; 3];
    normal[c] = 1.0;
    Some(Arc { to: b, center, normal, ccw })
}

/// Fits a run: `pts[0]` is where the run starts and each later point the end of one original feed
/// move. Greedy: from each point, the line or arc reaching the furthest point within `tolerance`
/// wins, if the guard proves it. After a refusal the fit is tried again reaching half as far, down
/// to the single original move, which is kept as it was.
pub fn fit_run(pts: &[P], tolerance: f64, guard: &dyn Guard, cancelled: &dyn Fn() -> bool) -> Result<Vec<Fitted>, SmoothError> {
    check_tolerance(tolerance)?;
    let mut out = Vec::new();
    if pts.len() < 2 {
        return Ok(out);
    }
    if !pts.iter().all(|p| finite(*p)) {
        out.extend((1..pts.len()).map(Fitted::Kept));
        return Ok(out);
    }
    let mut i = 0;
    // How far the next fit may reach: after a refusal, half as far, down to one original move.
    let mut reach = MAX_FIT_POINTS;
    while i + 1 < pts.len() {
        if cancelled() {
            return Err(SmoothError::Cancelled);
        }
        let (j, fit) = longest_fit(pts, i, (pts.len() - 1).min(i + reach), tolerance);
        let proved = match fit {
            Some(Fitted::Line(to)) => guard.line(pts[i], to),
            Some(Fitted::Arc(arc)) => guard.arc(pts[i], &arc),
            _ => false,
        };
        match fit {
            Some(f) if proved => {
                out.push(f);
                i = j;
                reach = MAX_FIT_POINTS;
            }
            // Refused: try again reaching half as far, so the rest of the run still fits and only
            // the original moves the guard would not let go of are kept.
            Some(_) => reach = ((j - i) / 2).max(1),
            None => {
                out.push(Fitted::Kept(i + 1));
                i += 1;
                reach = MAX_FIT_POINTS;
            }
        }
    }
    Ok(out)
}

/// The line or arc from `pts[i]` reaching the furthest point up to `last` within `tolerance`
/// (`None` when only the next original move fits, given as `i + 1`).
fn longest_fit(pts: &[P], i: usize, last: usize, tolerance: f64) -> (usize, Option<Fitted>) {
    let mut best: (usize, Option<Fitted>) = (i + 1, None);
    let (mut line_on, mut arc_on) = (true, [true; 3]);
    for j in i + 2..=last {
        if line_on {
            if line_holds(pts, i, j, tolerance) {
                best = (j, Some(Fitted::Line(pts[j])));
            } else {
                line_on = false;
            }
        }
        for (c, on) in arc_on.iter_mut().enumerate() {
            if *on {
                match arc_holds(pts, i, j, c, tolerance) {
                    Some(arc) if j > best.0 || best.1.is_none() => best = (j, Some(Fitted::Arc(arc))),
                    Some(_) => {}
                    None => *on = false,
                }
            }
        }
        if !line_on && arc_on.iter().all(|on| !on) {
            break;
        }
    }
    best
}

/// Whether a move can be part of a run starting at `from`: a feed line that does not run along
/// the tool axis.
fn fits_in_run(m: &Move, from: P) -> bool {
    if !matches!(m.kind, MoveKind::Linear) || !finite(m.to) || !finite(m.axis) || !(m.feed.is_finite() && m.feed > 0.0) {
        return false;
    }
    let d = sub(m.to, from);
    let len = dot(d, d).sqrt();
    let al = dot(m.axis, m.axis).sqrt();
    if !(len > 0.0 && al > 0.0) {
        return false;
    }
    // Not along the tool axis: the move's direction more than 1e-6 rad off it.
    let along = dot(d, m.axis).abs() / (len * al);
    along < 1.0 - 1.0e-12
}

/// Where the tool is after `m`, starting at `from`, when that is known exactly.
fn end_of(m: &Move, from: Option<P>) -> Option<P> {
    match m.kind {
        // A probe cycle ends back where it starts (cam-model `ProbeCycle::expanded`).
        MoveKind::Rapid | MoveKind::Linear | MoveKind::Arc { .. } | MoveKind::ProbeMove | MoveKind::Probe { .. } => Some(m.to),
        MoveKind::Section { .. } | MoveKind::Compensation { .. } => from,
        // After a Manual NC entry the post has sent Z home and forgotten where the tool is.
        MoveKind::Cycle { .. } | MoveKind::TextEngrave { .. } | MoveKind::Manual { .. } => None,
    }
}

/// Whether a toolpath may be smoothed: not when it carries a `control_profile` (Control
/// compensation posts that profile, so its centre path must stay as checked).
pub fn may_smooth(t: &Toolpath) -> bool {
    t.control_profile.is_none()
}

/// Smooths a strategy's moves. `start` is where the tool is before the first move (`None` when
/// unknown, so a run can start only after a move that ends at a known point). `keep_apart(k)`
/// says a run may not join move `k - 1` to move `k` (the strategy's passes, levels, leads and
/// links). A run is consecutive feed lines with one feed and one tool axis, none along the axis.
///
/// Moves inside a cutter compensation span (from a `Compensation { side: Some(..) }` marker to
/// the next `Compensation { side: None }`) are kept as they are: the control offsets them, and the
/// lead-in and lead-out must stay the straight lines the contract asks for. A toolpath with a
/// `control_profile` is not smoothed at all ([`may_smooth`]); its moves are only the checked
/// centre path, and smoothing them would part them from the profile that is posted.
pub fn smooth(
    moves: &[Move],
    start: Option<P>,
    tolerance: f64,
    guard: &dyn Guard,
    keep_apart: &dyn Fn(usize) -> bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<Smoothed, SmoothError> {
    check_tolerance(tolerance)?;
    let runs = runs_of(moves, start, keep_apart);
    let fits = runs.iter().map(|r| fit_run(&r.pts, tolerance, guard, cancelled)).collect::<Result<Vec<_>, _>>()?;
    Ok(put_together(moves, &runs, fits))
}

/// [`smooth`] with the runs fitted on every core at once (`solidcraft_cam_par`): a run's fit
/// depends on nothing but the run, so the result is the same, move for move. For a guard and a
/// cancel that may be asked from several threads.
///
/// # Errors
/// As [`smooth`].
pub fn smooth_spread(
    moves: &[Move],
    start: Option<P>,
    tolerance: f64,
    guard: &(dyn Guard + Sync),
    keep_apart: &dyn Fn(usize) -> bool,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Smoothed, SmoothError> {
    check_tolerance(tolerance)?;
    let runs = runs_of(moves, start, keep_apart);
    let fits = solidcraft_cam_par::try_map(runs.len(), |k| match runs.get(k) {
        Some(r) => fit_run(&r.pts, tolerance, guard, cancelled),
        None => Ok(Vec::new()),
    })?;
    Ok(put_together(moves, &runs, fits))
}

/// A run of moves to fit: moves `first..end`, and the points they pass (the start, then each
/// move's end).
struct Run {
    first: usize,
    end: usize,
    pts: Vec<P>,
}

/// The runs of `moves`, in order (what [`smooth`] says a run is). Where a run ends does not depend
/// on how it is fitted.
fn runs_of(moves: &[Move], start: Option<P>, keep_apart: &dyn Fn(usize) -> bool) -> Vec<Run> {
    let mut runs = Vec::new();
    let mut pos = start;
    let mut i = 0;
    let mut in_comp = false;
    while i < moves.len() {
        let m = &moves[i];
        if let MoveKind::Compensation { side } = &m.kind {
            in_comp = side.is_some();
        }
        let Some(from) = pos.filter(|p| !in_comp && finite(*p) && fits_in_run(m, *p)) else {
            pos = end_of(m, pos);
            i += 1;
            continue;
        };
        let mut j = i + 1;
        let mut pts = vec![from, m.to];
        while j < moves.len() && j - i < MAX_FIT_POINTS * 16 {
            let n = &moves[j];
            if keep_apart(j)
                || matches!(n.kind, MoveKind::Compensation { .. })
                || n.feed != m.feed
                || n.axis != m.axis
                || !fits_in_run(n, moves[j - 1].to)
            {
                break;
            }
            pts.push(n.to);
            j += 1;
        }
        runs.push(Run { first: i, end: j, pts });
        pos = Some(moves[j - 1].to);
        i = j;
    }
    runs
}

/// The moves with each run replaced by its fit.
fn put_together(moves: &[Move], runs: &[Run], fits: Vec<Vec<Fitted>>) -> Smoothed {
    let mut out = Vec::with_capacity(moves.len());
    let (mut replaced, mut fitted) = (0, 0);
    let mut i = 0;
    for (r, fit) in runs.iter().zip(fits) {
        out.extend(moves[i..r.first].iter().cloned());
        let m = &moves[r.first];
        let mut kept = 0;
        for f in fit {
            match f {
                Fitted::Kept(k) => {
                    kept += 1;
                    out.push(moves[r.first + k - 1].clone());
                }
                Fitted::Line(to) => {
                    fitted += 1;
                    out.push(Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to, axis: m.axis, feed: m.feed });
                }
                Fitted::Arc(a) => {
                    fitted += 1;
                    out.push(Move {
                        role: solidcraft_cam_model::MoveRole::Auto,
                        kind: MoveKind::Arc { center: a.center, normal: a.normal, ccw: a.ccw },
                        to: a.to,
                        axis: m.axis,
                        feed: m.feed,
                    });
                }
            }
        }
        replaced += (r.end - r.first) - kept;
        i = r.end;
    }
    out.extend(moves[i..].iter().cloned());
    Smoothed { moves: out, replaced, fitted }
}
