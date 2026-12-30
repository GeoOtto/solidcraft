//! What a toolpath's moves add up to: distances, time at the programmed feeds and how far the tool
//! tip goes in X, Y and Z, all exact (arcs as arcs, never as chords).
//!
//! A toolpath's moves are in its setup's WCS, or in its 3+2 work plane when it has one; every Z
//! reported here is in the setup's WCS, so the sheet's min Z is the one the operator touches off.

use solidcraft_cam_model::{DrillCycle, Move, MoveKind, Toolpath, Vec3};

/// Totals for one toolpath (or several added together).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    /// Length cut at feed, mm.
    pub cutting_distance: f64,
    /// Length moved at rapid, mm.
    pub rapid_distance: f64,
    /// Time at the programmed feeds, s.
    pub feed_time: f64,
    /// Lowest and highest tool tip Z in the setup's WCS, mm; `None` before any move.
    pub z_range: Option<(f64, f64)>,
    /// How far the tool tip goes in X and in Y of the setup's WCS, lowest and highest, mm; `None`
    /// before any move.
    pub xy_range: [Option<(f64, f64)>; 2],
}

impl Motion {
    /// Adds another toolpath's totals to these.
    pub fn add(&mut self, other: &Motion) {
        self.cutting_distance += other.cutting_distance;
        self.rapid_distance += other.rapid_distance;
        self.feed_time += other.feed_time;
        self.z_range = merge_range(self.z_range, other.z_range);
        for (mine, theirs) in self.xy_range.iter_mut().zip(other.xy_range) {
            *mine = merge_range(*mine, theirs);
        }
    }

    /// The same moves made `n` times over, once in each vise: as far, `n` times.
    #[must_use]
    pub fn times(self, n: usize) -> Motion {
        let n = n as f64;
        Motion { cutting_distance: self.cutting_distance * n, rapid_distance: self.rapid_distance * n, feed_time: self.feed_time * n, ..self }
    }

    /// Time at rapid for `rapid_feed` mm/min; `None` when no usable rapid rate is known.
    pub fn rapid_time(&self, rapid_feed: Option<f64>) -> Option<f64> {
        let rate = rapid_feed.filter(|r| r.is_finite() && *r > 0.0)?;
        Some(self.rapid_distance / rate * 60.0)
    }
}

fn merge_range(a: Option<(f64, f64)>, b: Option<(f64, f64)>) -> Option<(f64, f64)> {
    match (a, b) {
        (Some((a0, a1)), Some((b0, b1))) => Some((a0.min(b0), a1.max(b1))),
        (x, None) | (None, x) => x,
    }
}

/// The frame a toolpath's moves are written in, as seen from the setup's WCS.
#[derive(Clone, Copy, Debug)]
struct Frame {
    origin: Vec3,
    x: Vec3,
    y: Vec3,
    z: Vec3,
}

impl Frame {
    const WCS: Frame = Frame { origin: [0.0; 3], x: [1.0, 0.0, 0.0], y: [0.0, 1.0, 0.0], z: [0.0, 0.0, 1.0] };

    fn of(toolpath: &Toolpath) -> Frame {
        Frame::checked(toolpath).unwrap_or(Frame::WCS)
    }

    /// The toolpath's frame, or `None` for a work plane that is not a usable frame (an axis of
    /// zero length, or X not square to Z). Heights then fall back to the WCS; a point's place is
    /// reported as unknown.
    fn checked(toolpath: &Toolpath) -> Option<Frame> {
        let Some((origin, x, z)) = toolpath.work_plane else { return Some(Frame::WCS) };
        let (x, z) = (unit(x)?, unit(z)?);
        // Y = Z x X, as `Wcs` defines it.
        let y = unit(cross(z, x))?;
        if !(dot(x, z).abs() <= 1e-6) || !finite3(origin) {
            return None;
        }
        Some(Frame { origin, x, y, z })
    }

    /// A point given in this frame, in the WCS.
    fn wcs_point(&self, p: Vec3) -> Vec3 {
        let c = |i: usize| self.origin[i] + self.x[i] * p[0] + self.y[i] * p[1] + self.z[i] * p[2];
        [c(0), c(1), c(2)]
    }

    /// The WCS X, Y or Z (`i`) component of a direction given in this frame.
    fn wcs_along(&self, d: Vec3, i: usize) -> f64 {
        self.x[i] * d[0] + self.y[i] * d[1] + self.z[i] * d[2]
    }
}

/// A point given in a toolpath's own frame (its 3+2 work plane, when it has one), in the setup's
/// WCS; `None` when the work plane is not a usable frame or the point is not finite.
pub fn to_wcs(toolpath: &Toolpath, p: Vec3) -> Option<Vec3> {
    Some(Frame::checked(toolpath)?.wcs_point(p)).filter(|q| finite3(*q))
}

/// Adds up one toolpath. The first move only sets where the tool is; it has no length (the post
/// decides how the tool gets there from the tool change).
pub fn of_toolpath(toolpath: &Toolpath) -> Motion {
    let frame = Frame::of(toolpath);
    let mut m = Motion::default();
    let mut at: Option<Vec3> = None;
    for mv in &toolpath.moves {
        if !finite3(mv.to) {
            continue;
        }
        if mv.kind.is_marker() {
            continue;
        }
        // A canned cycle is reached at its R plane, and ends there.
        if let MoveKind::Cycle { cycle, depth, retract } = &mv.kind {
            let Some(r_point) = cycle_motion(&mut m, &frame, mv, *cycle, *depth, *retract) else { continue };
            if let Some(from) = at {
                m.rapid_distance += dist(from, r_point);
            }
            at = Some(r_point);
            continue;
        }
        // A Manual NC entry moves nothing; where the tool is after it is not known.
        if matches!(mv.kind, MoveKind::Manual { .. }) {
            at = None;
            continue;
        }
        // A probe cycle: its expanded path (cam-model `Move::probe_path`), each touch to its full
        // overtravel. A cycle whose values cannot make one is skipped, like any unreadable move.
        if let Some(path) = mv.probe_path() {
            let Ok(path) = path else { continue };
            if let Some(from) = at {
                feed_move(&mut m, dist(from, mv.to), mv.feed);
            }
            note_at(&mut m, frame.wcs_point(mv.to));
            let mut prev = mv.to;
            for s in path.iter().filter(|s| finite3(s.to)) {
                feed_move(&mut m, dist(prev, s.to), s.feed);
                note_at(&mut m, frame.wcs_point(s.to));
                prev = s.to;
            }
            at = Some(prev);
            continue;
        }
        // Engraved text: its strokes, in this move's frame, hold only rapids and lines
        // (`cam-model`'s contract; anything else is skipped). A control's own engraving cycle
        // draws its own font, so this is close to what it cuts, not exact.
        if let MoveKind::TextEngrave { strokes, .. } = &mv.kind {
            for s in strokes.iter().filter(|s| finite3(s.to)) {
                match (&s.kind, at) {
                    (MoveKind::Rapid, Some(from)) => m.rapid_distance += dist(from, s.to),
                    (MoveKind::Linear, Some(from)) => feed_move(&mut m, dist(from, s.to), s.feed),
                    (MoveKind::Rapid | MoveKind::Linear, None) => {}
                    _ => continue,
                }
                note_at(&mut m, frame.wcs_point(s.to));
                at = Some(s.to);
            }
            continue;
        }
        let Some(from) = at else {
            at = Some(mv.to);
            note_at(&mut m, frame.wcs_point(mv.to));
            continue;
        };
        match &mv.kind {
            MoveKind::Rapid => {
                m.rapid_distance += dist(from, mv.to);
                note_at(&mut m, frame.wcs_point(mv.to));
            }
            MoveKind::Linear | MoveKind::ProbeMove => {
                let len = dist(from, mv.to);
                feed_move(&mut m, len, mv.feed);
                note_at(&mut m, frame.wcs_point(mv.to));
            }
            MoveKind::Arc { center, normal, ccw } => match arc(from, mv.to, *center, *normal, *ccw) {
                Some(a) => {
                    feed_move(&mut m, a.length(), mv.feed);
                    let ranges = [a.range(&frame, 0), a.range(&frame, 1), a.range(&frame, 2)];
                    note_at(&mut m, ranges.map(|r| r.0));
                    note_at(&mut m, ranges.map(|r| r.1));
                }
                // Not a real arc (a zero radius, a bad normal): the straight line is the honest
                // fallback for a length, and both ends still count for height.
                None => {
                    feed_move(&mut m, dist(from, mv.to), mv.feed);
                    note_at(&mut m, frame.wcs_point(from));
                    note_at(&mut m, frame.wcs_point(mv.to));
                }
            },
            MoveKind::Cycle { .. }
            | MoveKind::Section { .. }
            | MoveKind::Compensation { .. }
            | MoveKind::TextEngrave { .. }
            | MoveKind::Probe { .. }
            | MoveKind::Manual { .. } => {}
        }
        at = Some(mv.to);
    }
    m
}

/// A canned cycle at `mv.to`, the hole's top (`cam-model`'s contract): `depth` is how deep the
/// hole goes below the top, and `retract` is the R plane, as the height along the tool axis in
/// the toolpath's frame (the absolute Z of R for a plain +Z axis). Counted the way a Haas control
/// runs its cycles (Haas mill programming manual, canned cycles G81 to G89): the tool comes in at
/// rapid to R, feeds from R to the bottom, and leaves back to R: at rapid for a drill (G81/G82)
/// and a peck (G83, which also rapids out to R and back down between pecks), at feed for a tap
/// (G84, the spindle reversed) and a bore (G85/G89). A chip break (G73) backs off only a little
/// between pecks, which is not counted. Returns where the tool ends, the point on R above the
/// hole, or `None` for a cycle that cannot be read.
fn cycle_motion(m: &mut Motion, frame: &Frame, mv: &Move, cycle: DrillCycle, depth: f64, retract: f64) -> Option<Vec3> {
    let axis = unit(mv.axis)?;
    if !(depth.is_finite() && depth > 0.0 && retract.is_finite()) {
        return None;
    }
    let along = |d: f64| [mv.to[0] + axis[0] * d, mv.to[1] + axis[1] * d, mv.to[2] + axis[2] * d];
    // R's height above the hole top along the axis; R below the top is fed from as if at the top.
    let r_above = retract - dot(mv.to, axis);
    if !r_above.is_finite() {
        return None;
    }
    let r_point = along(r_above);
    note_at(m, frame.wcs_point(along(-depth)));
    note_at(m, frame.wcs_point(r_point));
    note_at(m, frame.wcs_point(mv.to));
    let approach = r_above.max(0.0);
    let stroke = depth + approach;
    feed_move(m, stroke, mv.feed);
    match cycle {
        DrillCycle::Tap { .. } | DrillCycle::Bore { .. } => feed_move(m, stroke, mv.feed),
        DrillCycle::Drill { .. } | DrillCycle::ChipBreak { .. } => m.rapid_distance += stroke,
        DrillCycle::Peck { peck } => {
            let pecks = if peck.is_finite() && peck > 0.0 { (depth / peck).ceil().min(10_000.0) } else { 1.0 };
            // After each peck but the last: out to R and back down to the depth reached.
            let mut reached = 0.0;
            for _ in 1..(pecks as u32) {
                reached += peck;
                m.rapid_distance += 2.0 * (reached + approach);
            }
            m.rapid_distance += stroke;
        }
    }
    let dwell = match cycle {
        DrillCycle::Drill { dwell_s } | DrillCycle::Bore { dwell_s } => dwell_s,
        _ => 0.0,
    };
    if dwell.is_finite() && dwell > 0.0 {
        m.feed_time += dwell;
    }
    Some(r_point)
}

fn feed_move(m: &mut Motion, len: f64, feed: f64) {
    if !len.is_finite() {
        return;
    }
    m.cutting_distance += len;
    if feed.is_finite() && feed > 0.0 {
        m.feed_time += len / feed * 60.0;
    }
}

/// Counts the tool tip at `p`, in the setup's WCS.
fn note_at(m: &mut Motion, p: Vec3) {
    let [x, y] = &mut m.xy_range;
    for (range, c) in [(x, p[0]), (y, p[1]), (&mut m.z_range, p[2])] {
        if c.is_finite() {
            *range = merge_range(*range, Some((c, c)));
        }
    }
}

/// A circular (or helical) arc: centre, in-plane unit vectors from the centre to the start (`u`)
/// and a quarter turn on (`v`, in the direction of travel), radius, swept angle and the rise
/// along the normal.
struct Arc {
    center: Vec3,
    u: Vec3,
    v: Vec3,
    n: Vec3,
    radius: f64,
    sweep: f64,
    rise: f64,
    start_offset: f64,
}

/// The arc from `from` to `to` about `center` and `normal`; a start that equals the end is a full
/// circle. The end's distance along the normal makes it a helix.
fn arc(from: Vec3, to: Vec3, center: Vec3, normal: Vec3, ccw: bool) -> Option<Arc> {
    let n = unit(normal)?;
    let n = if ccw { n } else { scale(n, -1.0) };
    let rs = sub(from, center);
    let re = sub(to, center);
    let start_offset = dot(rs, n);
    let rise = dot(re, n) - start_offset;
    let ps = sub(rs, scale(n, start_offset));
    let pe = sub(re, scale(n, dot(re, n)));
    let radius = norm(ps);
    if !(radius > 1e-9) {
        return None;
    }
    let u = scale(ps, 1.0 / radius);
    let v = cross(n, u);
    let mut sweep = dot(pe, v).atan2(dot(pe, u));
    if sweep <= 1e-12 {
        sweep += std::f64::consts::TAU;
    }
    Some(Arc { center, u, v, n, radius, sweep, rise, start_offset })
}

impl Arc {
    fn length(&self) -> f64 {
        (self.radius * self.sweep).hypot(self.rise)
    }

    /// Lowest and highest WCS X, Y or Z (`i`) over the arc (or helix): the ends, plus every turning
    /// point that falls inside the sweep, found in closed form.
    fn range(&self, frame: &Frame, i: usize) -> (f64, f64) {
        let at = |t: f64| {
            let k = self.start_offset + self.rise * (t / self.sweep);
            let p = [
                self.center[0] + self.radius * (self.u[0] * t.cos() + self.v[0] * t.sin()) + self.n[0] * k,
                self.center[1] + self.radius * (self.u[1] * t.cos() + self.v[1] * t.sin()) + self.n[1] * k,
                self.center[2] + self.radius * (self.u[2] * t.cos() + self.v[2] * t.sin()) + self.n[2] * k,
            ];
            frame.wcs_point(p)[i]
        };
        let mut lo = at(0.0).min(at(self.sweep));
        let mut hi = at(0.0).max(at(self.sweep));
        // z(t) = A cos t + B sin t + C t + const, so z'(t) = 0 where sin(t - t0) = C / R.
        let a = self.radius * frame.wcs_along(self.u, i);
        let b = self.radius * frame.wcs_along(self.v, i);
        let c = frame.wcs_along(self.n, i) * self.rise / self.sweep;
        let r = a.hypot(b);
        if r > 1e-12 && (c / r).abs() <= 1.0 {
            let t0 = b.atan2(a);
            let s = (c / r).asin();
            for base in [t0 + s, t0 + std::f64::consts::PI - s] {
                for k in -2..=2 {
                    let t = base + f64::from(k) * std::f64::consts::TAU;
                    if t > 0.0 && t < self.sweep {
                        let z = at(t);
                        lo = lo.min(z);
                        hi = hi.max(z);
                    }
                }
            }
        }
        (lo, hi)
    }
}

fn finite3(v: Vec3) -> bool {
    v.iter().all(|c| c.is_finite())
}
fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn scale(a: Vec3, s: f64) -> Vec3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}
fn dist(a: Vec3, b: Vec3) -> f64 {
    norm(sub(a, b))
}
fn unit(a: Vec3) -> Option<Vec3> {
    let l = norm(a);
    (l.is_finite() && l > 1e-12).then(|| scale(a, 1.0 / l))
}
