//! Cycle-time estimate: feed moves at their feed (arcs and helices by their true length), rapids
//! with every linear axis at the machine's rapid rate independently (the slowest axis sets the
//! time), canned cycles as the control runs them. A 3+2 toolpath is timed in its work plane, where
//! its moves are given: with the table tilted so the plane faces the spindle, those are the
//! directions the linear axes move in. Acceleration, tool changes and rotary-axis
//! rapids are not counted.

use cad_geom::det::DetMath;
use serde::{Deserialize, Serialize};
use solidcraft_cam_model::{DrillCycle, MoveKind, Toolpath};
use solidcraft_math::Vec3;

use crate::SimError;

/// The time a toolpath takes, seconds, and the distances behind it, mm.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CycleTime {
    pub feed_s: f64,
    pub rapid_s: f64,
    pub dwell_s: f64,
    pub feed_length: f64,
    pub rapid_length: f64,
}

impl CycleTime {
    #[must_use]
    pub fn total_s(&self) -> f64 {
        self.feed_s + self.rapid_s + self.dwell_s
    }
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn len(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}
fn add_scaled(a: [f64; 3], b: [f64; 3], k: f64) -> [f64; 3] {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}

/// The time of `toolpath` with rapids at `rapid_rate` mm/min per axis. `start` is where the tool
/// is before the first move (none: the first move only positions it and takes no time, except a first cycle,
/// drilled from its R plane).
///
/// # Errors
/// [`SimError::Option`] for a rapid rate that is not above zero; [`SimError::Move`] for a feed
/// move without a feed above zero or a non-finite point.
pub fn cycle_time(toolpath: &Toolpath, rapid_rate: f64, start: Option<[f64; 3]>) -> Result<CycleTime, SimError> {
    let rapid_rate = crate::positive("rapid_rate", rapid_rate)?;
    let mut t = CycleTime::default();
    let mut at = start;
    let rapid = |t: &mut CycleTime, from: [f64; 3], to: [f64; 3]| {
        let d = sub(to, from);
        t.rapid_length += len(d);
        t.rapid_s += d.iter().fold(0.0_f64, |m, v| m.max(v.abs())) / rapid_rate * 60.0;
    };
    let first_move = toolpath.moves.iter().position(|m| !matches!(m.kind, MoveKind::Section { .. }));
    for (index, m) in toolpath.moves.iter().enumerate() {
        if m.kind.is_marker() {
            continue;
        }
        // A Manual NC entry moves nothing here (the post took Z to machine home before it, which
        // the program's join counts); a dwell adds its seconds, a stop adds nothing (the operator's
        // time is not known). Where the tool is after it is not known: the next move starts afresh.
        if let MoveKind::Manual { action } = &m.kind {
            if let solidcraft_cam_model::ManualAction::Dwell { seconds } = action
                && seconds.is_finite()
                && *seconds > 0.0
            {
                t.dwell_s += seconds;
            }
            at = None;
            continue;
        }
        if !m.to.iter().all(|v| v.is_finite()) {
            return Err(SimError::Move { index, why: format!("the point {:?} is not finite", m.to) });
        }
        // A probe cycle is timed by its expanded path, each touch to its full overtravel (the
        // longest it can take; a touch that finds the surface returns sooner).
        if let Some(path) = m.probe_path() {
            let path = path.map_err(|why| SimError::Move { index, why })?;
            let mut prev = m.to;
            if let Some(from) = at {
                let l = len(sub(m.to, from));
                if l > 0.0 {
                    if !(m.feed.is_finite() && m.feed > 0.0) {
                        return Err(SimError::Move { index, why: format!("a probe cycle needs a feed above zero, not {}", m.feed) });
                    }
                    t.feed_length += l;
                    t.feed_s += l / m.feed * 60.0;
                }
            }
            for s in &path {
                let l = len(sub(s.to, prev));
                t.feed_length += l;
                t.feed_s += l / s.feed * 60.0;
                prev = s.to;
            }
            at = Some(prev);
            continue;
        }
        // Engraved text is timed by its strokes (cam-model: rapids and lines only); a control's
        // own engraving cycle draws its own font, so this is close, not exact.
        if let MoveKind::TextEngrave { strokes, .. } = &m.kind {
            for s in strokes {
                if !s.to.iter().all(|v| v.is_finite()) {
                    return Err(SimError::Move { index, why: format!("a stroke point {:?} is not finite", s.to) });
                }
                if let Some(from) = at {
                    match s.kind {
                        MoveKind::Rapid => rapid(&mut t, from, s.to),
                        MoveKind::Linear if s.feed.is_finite() && s.feed > 0.0 => {
                            let l = len(sub(s.to, from));
                            t.feed_length += l;
                            t.feed_s += l / s.feed * 60.0;
                        }
                        MoveKind::Linear => {
                            return Err(SimError::Move { index, why: format!("a stroke needs a feed above zero, not {}", s.feed) });
                        }
                        _ => return Err(SimError::Move { index, why: "a text engraving's strokes hold only rapids and lines".into() }),
                    }
                }
                at = Some(s.to);
            }
            continue;
        }
        // A toolpath that begins with a cycle starts at its R plane (`G43 Z<R>` in the posts):
        // drilled from there even with no start, and G98 returns there (see `motion::spans`).
        let first_cycle = first_move == Some(index) && matches!(m.kind, MoveKind::Cycle { .. });
        let at_now = match (at, &m.kind) {
            (None, MoveKind::Cycle { retract, .. }) if retract.is_finite() && len(m.axis) > 0.0 => {
                let l = len(m.axis);
                let a = Vec3::new(m.axis[0] / l, m.axis[1] / l, m.axis[2] / l);
                let r = crate::motion::r_point(index, Vec3::new(m.to[0], m.to[1], m.to[2]), a, *retract)?;
                Some([r.x, r.y, r.z])
            }
            _ => at,
        };
        let Some(from) = at_now else {
            at = Some(m.to);
            continue;
        };
        let feed = || {
            if m.feed.is_finite() && m.feed > 0.0 {
                Ok(m.feed)
            } else {
                Err(SimError::Move { index, why: format!("a feed move needs a feed above zero, not {}", m.feed) })
            }
        };
        match &m.kind {
            MoveKind::Section { .. }
            | MoveKind::Compensation { .. }
            | MoveKind::TextEngrave { .. }
            | MoveKind::Probe { .. }
            | MoveKind::Manual { .. } => {}
            MoveKind::Rapid => rapid(&mut t, from, m.to),
            MoveKind::Linear | MoveKind::ProbeMove => {
                let l = len(sub(m.to, from));
                t.feed_length += l;
                t.feed_s += l / feed()? * 60.0;
            }
            MoveKind::Arc { center, normal, ccw } => {
                let n_len = len(*normal);
                if !(n_len > 0.0) || !n_len.is_finite() {
                    return Err(SimError::Move { index, why: "the arc's normal has no direction".into() });
                }
                let n = [normal[0] / n_len, normal[1] / n_len, normal[2] / n_len];
                let (rs, re) = (sub(from, *center), sub(m.to, *center));
                let (hs, he) = (dot(rs, n), dot(re, n));
                let (ps, pe) = (add_scaled(rs, n, -hs), add_scaled(re, n, -he));
                let r = len(ps);
                if !(r > 1e-9) {
                    return Err(SimError::Move { index, why: "the arc starts at its centre".into() });
                }
                let x = [ps[0] / r, ps[1] / r, ps[2] / r];
                let y = [n[1] * x[2] - n[2] * x[1], n[2] * x[0] - n[0] * x[2], n[0] * x[1] - n[1] * x[0]];
                let end = dot(pe, y).det_atan2(dot(pe, x));
                let mut sweep = if *ccw { end.rem_euclid(std::f64::consts::TAU) } else { (-end).rem_euclid(std::f64::consts::TAU) };
                if sweep < 1e-12 {
                    sweep = std::f64::consts::TAU;
                }
                let l = (r * sweep).det_hypot(he - hs);
                t.feed_length += l;
                t.feed_s += l / feed()? * 60.0;
            }
            MoveKind::Cycle { cycle, depth, retract } => {
                let axis_len = len(m.axis);
                if !(axis_len > 0.0) || !depth.is_finite() || !retract.is_finite() {
                    return Err(SimError::Move { index, why: "a cycle needs a tool axis, a depth and a retract".into() });
                }
                let a = [m.axis[0] / axis_len, m.axis[1] / axis_len, m.axis[2] / axis_len];
                let r = crate::motion::r_point(index, Vec3::new(m.to[0], m.to[1], m.to[2]), Vec3::new(a[0], a[1], a[2]), *retract)?;
                let r_plane = [r.x, r.y, r.z];
                // From the R point down to the hole top, along the axis.
                let clear = len(sub(r_plane, m.to));
                // Across, square to the axis, then along it to the retract plane.
                let d = sub(r_plane, from);
                let across = add_scaled(r_plane, a, -dot(d, a));
                rapid(&mut t, from, across);
                rapid(&mut t, across, r_plane);
                let stroke = clear + depth;
                let f = feed()?;
                let rapid_axis = |t: &mut CycleTime, l: f64| {
                    let l = l.max(0.0);
                    t.rapid_length += l;
                    t.rapid_s += a.iter().fold(0.0_f64, |m, v| m.max(v.abs())) * l / rapid_rate * 60.0;
                };
                let feed_axis = |t: &mut CycleTime, l: f64| {
                    let l = l.max(0.0);
                    t.feed_length += l;
                    t.feed_s += l / f * 60.0;
                };
                match *cycle {
                    DrillCycle::Drill { dwell_s } => {
                        feed_axis(&mut t, stroke);
                        t.dwell_s += dwell_s.max(0.0);
                        rapid_axis(&mut t, stroke);
                    }
                    DrillCycle::Peck { peck } => {
                        feed_axis(&mut t, stroke);
                        if peck.is_finite() && peck > 0.0 {
                            let pecks = (depth / peck).ceil().clamp(1.0, 1.0e6) as usize;
                            // Out to the retract plane and back down after every peck but the last.
                            for i in 1..pecks {
                                rapid_axis(&mut t, 2.0 * (clear + i as f64 * peck));
                            }
                        }
                        rapid_axis(&mut t, stroke);
                    }
                    DrillCycle::ChipBreak { .. } => {
                        feed_axis(&mut t, stroke);
                        rapid_axis(&mut t, stroke);
                    }
                    DrillCycle::Tap { .. } => {
                        feed_axis(&mut t, 2.0 * stroke);
                    }
                    DrillCycle::Bore { dwell_s } => {
                        feed_axis(&mut t, 2.0 * stroke);
                        t.dwell_s += dwell_s.max(0.0);
                    }
                }
                // G98, as the posts write cycles: back up along the axis to where it came in.
                let rise = if first_cycle { 0.0 } else { dot(sub(from, r_plane), a) };
                if rise > 0.0 {
                    rapid_axis(&mut t, rise);
                    at = Some(add_scaled(r_plane, a, rise));
                } else {
                    at = Some(r_plane);
                }
                continue;
            }
        }
        at = Some(m.to);
    }
    Ok(t)
}
